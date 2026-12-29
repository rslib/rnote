//! Brings the rules of `.rnote/config.ts` to the engine. The script program loads the config and
//! judges the changes, and it also runs with no window open while an agent works.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use rnote_client::safe_fs::default_config_dir;
use rnote_client::script::theme::ThemeValues;
use rnote_client::script::{ConfigHashes, ExtError, Script, ScriptEvent, ScriptState, VaultConfig};
use tokio::runtime::Handle;
use tokio::sync::{Mutex, OnceCell, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::daemon::closing;
use crate::rules::{Judge, RuleSet, Rules, Stamper};
use crate::write::Vault;
use crate::{Error, Result, script};

/// How long the program stays for the agents after the last request of one.
const IDLE: Duration = Duration::from_secs(60);
/// The time for the first load of the config.
const LOAD_WAIT: Duration = Duration::from_secs(20);

/// The connection of the engine to the scripts of one vault.
pub(crate) struct Gate {
    vault: Arc<Vault>,
    /// The folder with the user's own scripts, which can have rules for all vaults.
    global: Option<PathBuf>,
    closed: watch::Receiver<bool>,
    link: Arc<Mutex<Option<Link>>>,
}

struct Link {
    /// Hands each state to the rules, until the program ends.
    pump: JoinHandle<()>,
    /// Turns true with the first state.
    loaded: watch::Receiver<bool>,
    used: Instant,
    /// Each request that uses the rules holds a clone.
    busy: Arc<()>,
    script: Script,
    /// The last state, without what only a window needs.
    state: Arc<std::sync::Mutex<Loaded>>,
}

/// What the loaded scripts say about the settings.
#[derive(Clone, Default)]
pub(crate) struct Loaded {
    pub configs: ConfigHashes,
    /// The number of its scripts.
    pub scripts: Option<u64>,
    pub settings: VaultConfig,
    pub has_theme: bool,
    pub daily_by_code: bool,
    pub attachments_by_code: bool,
    /// The rules of the same load.
    pub rules: Arc<Rules>,
    /// What the theme functions gave, once an agent asked.
    pub theme: Arc<OnceCell<ThemeValues>>,
}

impl Loaded {
    fn of(state: &ScriptState, rules: Rules) -> Self {
        let manifest = &state.manifest;
        Self {
            configs: state.configs,
            scripts: state.scripts,
            settings: manifest.settings.clone(),
            has_theme: manifest.has_theme,
            daily_by_code: manifest.has_daily_note,
            attachments_by_code: manifest.has_attachments_dir,
            rules: Arc::new(rules),
            theme: Arc::default(),
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.pump.abort();
    }
}

impl Gate {
    pub(crate) fn new(vault: Arc<Vault>, closed: watch::Receiver<bool>) -> Self {
        Self {
            vault,
            global: default_config_dir(),
            closed,
            link: Arc::default(),
        }
    }

    /// Makes the rules current before a request of an agent. What fails here is what the
    /// request then fails with. The program stays while the caller holds what this gives.
    pub(crate) async fn ready(&self, scripts: &Mutex<script::Script>) -> Result<Option<Arc<()>>> {
        let (root, global) = (self.vault.root.clone(), self.global.clone());
        let look = move || rnote_ext::may_have_scripts(&root, global.as_deref());
        let scripted = tokio::task::spawn_blocking(look)
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
        let mut link = self.link.lock().await;
        if !scripted {
            *link = None;
            self.vault.rules.set(Ok(RuleSet::default()));
            return Ok(None);
        }
        let mut closed = self.closed.clone();
        tokio::select! {
            r = self.connect(&mut link, scripts) => {
                if let Err(e) = r {
                    *link = None;
                    self.vault.rules.set(Err(format!("the rules of this vault are not known: {e}")));
                }
                Ok(link.as_ref().map(|l| l.busy.clone()))
            }
            _ = closed.wait_for(|closed| *closed) => Err(closing()),
        }
    }

    /// The scripts with what they say about the settings. `None` when the vault has none.
    pub(crate) async fn loaded(&self) -> Option<(Script, Loaded)> {
        let link = self.link.lock().await;
        let link = link.as_ref()?;
        let state = link.state.lock().unwrap_or_else(PoisonError::into_inner);
        Some((link.script.clone(), state.clone()))
    }

    /// The folder with the user's own config.
    pub(crate) fn global(&self) -> Option<PathBuf> {
        self.global.clone()
    }

    async fn connect(
        &self,
        link: &mut Option<Link>,
        scripts: &Mutex<script::Script>,
    ) -> std::result::Result<(), String> {
        if link.as_ref().is_none_or(|l| l.pump.is_finished()) {
            let socket = scripts.lock().await.socket(false).await.cloned();
            let socket = socket.map_err(|e| e.to_string())?;
            let made = self.open(&socket).await.map_err(|e| e.to_string())?;
            *link = Some(made);
            tokio::spawn(leave_when_idle(
                Arc::downgrade(&self.link),
                self.vault.clone(),
            ));
        }
        let Some(link) = link else { return Ok(()) };
        link.used = Instant::now();
        let loaded = link.loaded.wait_for(|loaded| *loaded);
        match tokio::time::timeout(LOAD_WAIT, loaded).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err("the scripts of this vault stopped".into()),
            Err(_) => Err("the config of this vault takes too long to load".into()),
        }
    }

    async fn open(&self, socket: &Path) -> std::io::Result<Link> {
        let (script, mut events) = Script::connect(socket).await?;
        let (first, loaded) = watch::channel(false);
        let (vault, closed) = (self.vault.clone(), self.closed.clone());
        let state = Arc::new(std::sync::Mutex::new(Loaded::default()));
        let (last, judge) = (state.clone(), script.clone());
        let pump = tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                match event {
                    ScriptEvent::State(state) => {
                        let rules = rules_of(&state, &judge, &closed).map(Arc::new);
                        vault.rules.share(rules.clone());
                        let own = Rules::default();
                        own.share(rules);
                        let state = Loaded::of(&state, own);
                        *last.lock().unwrap_or_else(PoisonError::into_inner) = state;
                        first.send_replace(true);
                    }
                    ScriptEvent::Revoked => vault.rules.set(Err(WAITING.into())),
                    ScriptEvent::Ui(_) | ScriptEvent::Canvas { .. } => {}
                }
            }
            vault
                .rules
                .set(Err("the scripts of this vault stopped; try again".into()));
        });
        Ok(Link {
            pump,
            loaded,
            used: Instant::now(),
            busy: Arc::default(),
            script,
            state,
        })
    }

    pub(crate) async fn close(&self) {
        self.link.lock().await.take();
        self.vault.rules.set(Err("the vault is closed".into()));
    }
}

const WAITING: &str = "the config of this vault waits for its owner, who must open the vault in \
    rnote and allow it";

fn rules_of(
    state: &ScriptState,
    script: &Script,
    closed: &watch::Receiver<bool>,
) -> std::result::Result<RuleSet, String> {
    if state.waiting.is_some() {
        return Err(WAITING.into());
    }
    if state.failed {
        let why = state.notice.as_deref().unwrap_or("it did not load");
        return Err(format!("the rules of this vault are not known: {why}"));
    }
    let rules = &state.manifest.rules;
    let judges = !(rules.allows.is_empty() && rules.checks.is_empty() && rules.guards.is_empty());
    let judge = judges.then(|| -> Judge {
        let (script, closed) = (script.clone(), closed.clone());
        Arc::new(move |change| wait(script.judge(change.clone()), closed.clone()))
    });
    let stamper = (!rules.stamps.is_empty()).then(|| -> Stamper {
        let (script, closed) = (script.clone(), closed.clone());
        Arc::new(move |saved| wait(script.stamp(saved.clone()), closed.clone()))
    });
    Ok(RuleSet::new(&rules.hide, judge).with_stamper(stamper))
}

/// Waits for an answer of the scripts. Requests run on the blocking threads of the runtime.
fn wait<T>(
    answer: impl Future<Output = std::result::Result<T, ExtError>>,
    mut closed: watch::Receiver<bool>,
) -> std::result::Result<T, String> {
    Handle::current().block_on(async {
        tokio::select! {
            answer = answer => answer.map_err(|e| e.to_string()),
            // The script may wait for a note that the closing vault no longer gives.
            _ = closed.wait_for(|closed| *closed) => Err("the vault is closing".into()),
        }
    })
}

/// Ends the connection when no agent worked for a while, so the program can end.
async fn leave_when_idle(link: std::sync::Weak<Mutex<Option<Link>>>, vault: Arc<Vault>) {
    loop {
        let Some(held) = link.upgrade() else { return };
        let mut held = held.lock().await;
        let Some(open) = held.as_mut().filter(|l| !l.pump.is_finished()) else {
            return;
        };
        if Arc::strong_count(&open.busy) > 1 {
            open.used = Instant::now();
        }
        let left = IDLE.saturating_sub(open.used.elapsed());
        if left.is_zero() {
            *held = None;
            return vault
                .rules
                .set(Err("the rules of this vault rest; try again".into()));
        }
        drop(held);
        tokio::time::sleep(left).await;
    }
}
