//! Brings the rules of `.rnote/config.ts` to the engine. The script program loads the config and
//! judges the changes, and it also runs with no window open while an agent works.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rnote_client::safe_fs::default_config_dir;
use rnote_client::script::{Script, ScriptEvent, ScriptState};
use tokio::runtime::Handle;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::daemon::closing;
use crate::rules::{Judge, RuleSet};
use crate::write::Vault;
use crate::{Error, Result, script};

/// How long the program stays for the agents after the last request of one.
const IDLE: Duration = Duration::from_secs(60);
/// The time for the first load of the config.
const LOAD_WAIT: Duration = Duration::from_secs(20);

const OLD_RULES: &str = "rnote no longer reads .rnote/rules.toml, so agents can do nothing here. \
    Move its rules to .rnote/config.ts with hide, allow, check and guard, then delete the file";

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
        let look = move || {
            let old = root.join(".rnote/rules.toml").symlink_metadata().is_ok();
            (old, rnote_ext::may_have_scripts(&root, global.as_deref()))
        };
        let (old, scripted) = tokio::task::spawn_blocking(look)
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
        let mut link = self.link.lock().await;
        if old || !scripted {
            *link = None;
            let rules = if old {
                Err(OLD_RULES.into())
            } else {
                Ok(RuleSet::default())
            };
            self.vault.rules.set(rules);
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
        let pump = tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                match event {
                    ScriptEvent::State(state) => {
                        vault.rules.set(rules_of(&state, &script, &closed));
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
        Arc::new(move |change| {
            let judged = script.judge(change.clone());
            let mut closed = closed.clone();
            // Requests run on the blocking threads of the runtime.
            Handle::current().block_on(async {
                tokio::select! {
                    judged = judged => judged.map_err(|e| e.to_string()),
                    // The rule may wait for a note that the closing vault no longer gives.
                    _ = closed.wait_for(|closed| *closed) => Err("the vault is closing".into()),
                }
            })
        })
    });
    Ok(RuleSet::new(&rules.hide, judge))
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
