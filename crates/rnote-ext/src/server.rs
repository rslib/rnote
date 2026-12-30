//! The scripts of one vault and the windows that use them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use rnote_client::safe_fs::RNOTE_DIR;
use rnote_client::script::theme::ThemeRun;
use rnote_client::script::{
    Call, CanvasAct, ConfigAnswer, ConfigChange, ConfigHashes, ExtError, ExtManifest, ExtUiCommand,
    FromScript, HttpRequest, HttpResponse, ScriptState, ToScript, WorkspaceAction, read_line,
    validate_vault_path, validate_workspace_action,
};
use rnote_client::trust::{CodeTrust, CommandTrust, TrustStore};
use rnote_core::Hash;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinSet;

use crate::canvas::CanvasRuntime;
use crate::change::change_config;
use crate::command::Commands;
use crate::discover::{
    DiscoveredExtensions, discover_extensions, ensure_user_ext_types, ensure_vault_ext_types,
};
use crate::host::{ExtHost, HostFuture};
use crate::http::HttpPolicy;
use crate::runtime::{Every, ExtRuntime, LoadTime, ModuleFiles, ModuleSource, OwnFiles, WINDOW};
use crate::storage::ExtStorage;
use crate::vault::VaultBackend;
use crate::watch::ExtWatcher;

const WINDOW_QUEUE: usize = 64;
const MAX_NOTICE_BYTES: usize = 1024;
const MAX_INSERT_BYTES: usize = 256 * 1024;
/// How long the first load waits for the watch of the files.
const WATCH_WAIT: Duration = Duration::from_millis(500);
/// The time to the next try when the watch cannot start.
const WATCH_AGAIN: Duration = Duration::from_secs(5);
/// The time of a call that the window waits for.
const EVENT_TIMEOUT: Duration = Duration::from_secs(2);
/// The time of a call that the user started, which can use the network.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// The shortest time between two draws that a change of a state asks for.
const REFRESH: Duration = Duration::from_millis(100);
/// Stands for all windows, in the calls of a timer.
const ALL_WINDOWS: u64 = u32::MAX as u64;

/// What the scripts of a vault may use.
pub struct ServerConfig {
    pub root: PathBuf,
    /// The folder with the user's own scripts.
    pub global_dir: Option<PathBuf>,
    pub code: CodeTrust,
    /// Which vaults may use `Http`. With none, no vault may.
    pub network: Option<TrustStore>,
    /// Which commands the scripts may run once one of them is from the vault.
    pub commands: CommandTrust,
    /// Where the commands of a load run.
    pub home: Option<PathBuf>,
    /// The folder with the values that scripts keep. With none, they keep none.
    pub state_dir: Option<PathBuf>,
    pub vault: Arc<dyn VaultBackend>,
}

/// Runs the scripts of one vault for the windows that connect. A drop stops them.
pub struct Server {
    shared: Arc<Shared>,
    _tasks: JoinSet<()>,
    serving: Mutex<JoinSet<()>>,
}

struct Window {
    revoked: Arc<Notify>,
    refresh: Arc<Notify>,
    refresh_pending: Arc<AtomicBool>,
    send: mpsc::Sender<FromScript>,
    note: Option<String>,
    state: Value,
    /// The commands that its user refused.
    refused: Vec<Hash>,
}

impl Window {
    fn tell(&self, command: ExtUiCommand) -> Result<(), ExtError> {
        if command == ExtUiCommand::Refresh {
            if !self.refresh_pending.swap(true, Ordering::Relaxed) {
                self.refresh.notify_one();
            }
            return Ok(());
        }
        self.send
            .try_send(FromScript::Ui(command))
            .map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => {
                    ExtError::Host("the window queue is full. Try again later".into())
                }
                mpsc::error::TrySendError::Closed(_) => ExtError::Host("the window closed".into()),
            })
    }
}

/// Why the scripts are looked at again.
enum Ask {
    /// A file changed, which can also be one that is no script.
    Files,
    /// The answers of the user changed.
    Trust,
    /// The app wrote a config.
    Written,
    Reload {
        /// The commands of the load run again too.
        fresh: bool,
    },
    /// The user allowed a command that these scripts want to run.
    Command,
}

#[derive(Default)]
struct Loaded {
    /// With the version of the vault's scripts that it runs.
    runtime: Option<(Arc<ExtRuntime>, Option<Hash>)>,
    /// The timers of the last load, until they start.
    every: Vec<Every>,
    /// The scripts of the vault that may run, and their version.
    files: Option<(Arc<ModuleFiles>, Hash)>,
    /// The fingerprint of the scripts that were tried last.
    tried: Option<u64>,
    /// What the user's own scripts imported then.
    own: Arc<OwnFiles>,
}

impl Loaded {
    /// The versions of the vault's scripts that are in use.
    fn codes(&self) -> Vec<Hash> {
        let runs = self.runtime.as_ref().and_then(|r| r.1);
        runs.into_iter()
            .chain(self.files.as_ref().map(|f| f.1))
            .collect()
    }
}

struct Shared {
    config: ServerConfig,
    /// The values of the user's own scripts alone, and those that the vault can change.
    storage: [ExtStorage; 2],
    commands: Arc<Commands>,
    loaded: Mutex<Loaded>,
    /// `None` until the first load ended.
    state: watch::Sender<Option<Box<ScriptState>>>,
    /// Goes up when calls that run must end at once.
    stops: watch::Sender<u64>,
    /// Goes up when the user may have changed an answer. Changes under the lock of `loaded`.
    answers: watch::Sender<u64>,
    windows: Mutex<HashMap<u64, Window>>,
    /// The number of windows, for [`Server::idle`].
    open: watch::Sender<usize>,
    next: AtomicU64,
    asks: mpsc::UnboundedSender<Ask>,
    stale: Notify,
    /// The last stamp after a save of the owner failed, and the windows know it.
    stamp_failed: AtomicBool,
    /// One change of a config at a time.
    changing: Mutex<()>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn new(config: ServerConfig) -> (Arc<Self>, mpsc::UnboundedReceiver<Ask>) {
        let (asks, asked) = mpsc::unbounded_channel();
        let (root, home) = (config.root.clone(), config.home.clone());
        let commands = Commands::new(root, home, config.commands.clone());
        let shared = Arc::new(Shared {
            storage: [false, true]
                .map(|mixed| ExtStorage::new(config.state_dir.as_deref(), &config.root, mixed)),
            commands: Arc::new(commands),
            config,
            loaded: Mutex::default(),
            state: watch::Sender::new(None),
            stops: watch::Sender::new(0),
            answers: watch::Sender::new(0),
            windows: Mutex::default(),
            open: watch::Sender::new(0),
            next: AtomicU64::new(1),
            asks,
            stale: Notify::new(),
            stamp_failed: AtomicBool::new(false),
            changing: Mutex::default(),
        });
        (shared, asked)
    }
}

impl Server {
    /// Starts the first load. Needs a tokio runtime.
    pub fn start(config: ServerConfig) -> Self {
        let (shared, asked) = Shared::new(config);
        let mut tasks = JoinSet::new();
        tasks.spawn(shared.clone().load_all(asked));
        tasks.spawn(watch_files(shared.clone()));
        tasks.spawn(shared.clone().run_timers());
        tasks.spawn(shared.clone().refresh_windows());
        tasks.spawn(shared.clone().tell_commands());
        Self {
            shared,
            _tasks: tasks,
            serving: Mutex::default(),
        }
    }

    /// Serves the window at the other end of `stream` until it goes away.
    pub fn serve(&self, stream: UnixStream) {
        let mut serving = lock(&self.serving);
        while serving.try_join_next().is_some() {}
        serving.spawn(self.shared.clone().serve(stream));
    }

    /// Ends when no window was here and no command ran for `time`.
    pub async fn idle(&self, time: Duration) {
        let mut open = self.shared.open.subscribe();
        let mut commands = self.shared.commands.open();
        loop {
            let _ = open.wait_for(|n| *n == 0).await;
            let _ = commands.wait_for(|n| *n == 0).await;
            tokio::select! {
                () = tokio::time::sleep(time) => return,
                _ = open.wait_for(|n| *n > 0) => {}
                _ = commands.wait_for(|n| *n > 0) => {}
            }
        }
    }

    /// Kills the commands that run. It comes before each exit of the process, because the
    /// commands would go on without it.
    pub fn end(&self) {
        self.shared.commands.end();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.end();
    }
}

/// Asks for a look at the scripts when one of their files changes.
async fn watch_files(shared: Arc<Shared>) {
    let mut failed = false;
    loop {
        let (root, global) = (&shared.config.root, shared.config.global_dir.as_deref());
        // macOS can take seconds to start a watch when it is busy.
        let started = tokio::task::spawn_blocking({
            let (root, global) = (root.clone(), global.map(Path::to_path_buf));
            move || ExtWatcher::start(&root, global.as_deref())
        });
        let started = started
            .await
            .unwrap_or_else(|e| Err(ExtError::Io(e.to_string())));
        let (watcher, mut changes) = match started {
            Ok(started) => started,
            Err(e) => {
                if !std::mem::replace(&mut failed, true) {
                    let _ = shared.asks.send(Ask::Files);
                    eprintln!("rnote-engine script: cannot watch the scripts: {e}");
                }
                // The disk of the vault can come back.
                tokio::time::sleep(WATCH_AGAIN).await;
                continue;
            }
        };
        failed = false;
        let _ = shared.asks.send(Ask::Files);
        while !watcher.is_stale(root, global) {
            if changes.recv().await.is_none() {
                return;
            }
            let _ = shared.asks.send(Ask::Files);
        }
    }
}

impl Shared {
    async fn load_all(self: Arc<Self>, mut asked: mpsc::UnboundedReceiver<Ask>) {
        // The watch comes first, so the first look misses no change. A busy system can start it
        // late, and then its `Ask::Files` looks again.
        let _ = tokio::time::timeout(WATCH_WAIT, asked.recv()).await;
        let mut ask = Ask::Reload { fresh: true };
        loop {
            self.look(&ask).await;
            ask = match asked.recv().await {
                Some(ask) => ask,
                None => return,
            };
        }
    }

    /// Reads the scripts and loads them when they changed.
    async fn look(self: &Arc<Self>, ask: &Ask) {
        let (root, global) = (self.config.root.clone(), self.config.global_dir.clone());
        let code = self.config.code.clone();
        let answers = self.answers.subscribe();
        if let Ask::Reload { fresh: true } = ask {
            self.commands.forget_results();
        }
        let own = lock(&self.loaded).own.clone();
        let read = tokio::task::spawn_blocking(move || {
            let mut found = discover_extensions(&root, global.as_deref())?;
            let waiting = found.vault_code.filter(|hash| !code.allows(&root, hash));
            let mut types = Ok(());
            if let Some(dir) = global.filter(|_| found.global > 0) {
                types = ensure_user_ext_types(&dir);
            }
            if waiting.is_some() {
                found.hold_vault_code();
            } else if found.scripts.is_some() {
                types = types.and(ensure_vault_ext_types(&root));
            }
            let notice = types.err();
            let notice = notice.map(|e| format!("Could not update extension types: {e}"));
            Ok::<_, ExtError>((found, waiting, notice, own.changed()))
        });
        let read = read
            .await
            .unwrap_or_else(|e| Err(ExtError::Io(e.to_string())));
        let (found, waiting, notice, own_changed) = match read {
            Ok(read) => read,
            Err(e) => {
                // The scripts keep running, but only while the user allows them.
                self.refuse().await;
                let mut loaded = lock(&self.loaded);
                (loaded.files, loaded.tried) = (None, None);
                self.tell(|state| {
                    state.notice = Some(format!("Extensions did not load: {e}"));
                    state.failed = true;
                    state.code = None;
                });
                return;
            }
        };
        let force = match ask {
            Ask::Files | Ask::Trust | Ask::Written => own_changed,
            Ask::Reload { .. } | Ask::Command => true,
        };
        let was_waiting = self.state.borrow().as_ref().and_then(|s| s.waiting);
        // A reload can drop the state of the scripts, so late file events must not cause one.
        let tried = lock(&self.loaded).tried;
        if force || tried != Some(found.fingerprint) || was_waiting != waiting {
            self.load(found, waiting, notice, answers).await;
        } else if !matches!(ask, Ask::Files) {
            self.state.send_modify(|_| {});
        } else {
            // A picture is no script, so only the skins draw again.
            let runtime = lock(&self.loaded).runtime.clone();
            let read = tokio::task::spawn_blocking(move || {
                runtime.is_some_and(|(runtime, _)| runtime.has_new_picture())
            });
            if read.await.unwrap_or(false) {
                self.state.send_if_modified(|state| {
                    let is_there = state.is_some();
                    state.iter_mut().for_each(|state| state.pictures += 1);
                    is_there
                });
            }
        }
    }

    async fn load(
        self: &Arc<Self>,
        found: DiscoveredExtensions,
        waiting: Option<Hash>,
        mut notice: Option<String>,
        mut answers: watch::Receiver<u64>,
    ) {
        self.commands.begin_load();
        let configs = ConfigHashes {
            vault: found.config_hash(&self.config.root.join(RNOTE_DIR)),
            global: (self.config.global_dir.as_ref()).and_then(|dir| found.config_hash(dir)),
        };
        // `None` keeps the manifest.
        let mut manifest = None;
        // A load that fails keeps the code before it, which may be the vault's.
        let dropped = (waiting.is_some() || found.modules.is_empty()) && {
            let mut loaded = lock(&self.loaded);
            loaded.every.clear();
            loaded.runtime.take().is_some()
        };
        if dropped {
            self.stops.send_modify(|n| *n += 1);
            manifest = Some(ExtManifest::default());
        }
        let code = found.vault_code.filter(|_| found.scripts.is_some());
        let codes: Vec<Hash> = code.into_iter().collect();
        let mut runtime = None;
        let mut scripts = None;
        let mut every = Vec::new();
        let mut failed = false;
        if !found.modules.is_empty() {
            self.stamp_failed.store(false, Ordering::Relaxed);
            let mut time = LoadTime::new();
            let Some(mut done) = self
                .run(&found.modules, &codes, &mut answers, &mut time)
                .await
            else {
                return self.drop_code(lock(&self.loaded));
            };
            let mut runs = code;
            if let Err(e @ ExtError::NotAllowed(_)) = &done
                && code.is_some()
                && found.global > 0
            {
                // A question about the vault must not take the user's own config away. The
                // rules of the vault are not there, so agents still wait.
                notice = Some(format!("The scripts of this vault did not load: {e}"));
                (failed, runs) = (true, None);
                let own = &found.modules[..found.global];
                self.commands.settle_load().await;
                match self.run(own, &codes, &mut answers, &mut time).await {
                    Some(own) => done = own,
                    None => return self.drop_code(lock(&self.loaded)),
                }
            }
            match done {
                Ok((rt, new, timers)) => {
                    scripts = Some(rt.scripts().await);
                    (runtime, manifest, every) = (Some((rt, runs)), Some(new), timers);
                }
                Err(e) => {
                    notice = Some(format!("Extensions did not load: {e}"));
                    failed = true;
                }
            }
        }
        self.commands.settle_load().await;
        let mut loaded = loop {
            answers.borrow_and_update();
            let allowed = self.allows(codes.clone()).await;
            let loaded = lock(&self.loaded);
            if answers.has_changed().unwrap_or(false) {
                continue;
            }
            if !allowed {
                return self.drop_code(loaded);
            }
            break loaded;
        };
        if runtime.is_some() {
            (loaded.runtime, loaded.every) = (runtime, every);
        }
        loaded.files = found.scripts.zip(code);
        loaded.tried = Some(found.fingerprint);
        if self.commands.end_load() {
            // It can have written a script, and a busy macOS tells of a change late.
            let _ = self.asks.send(Ask::Files);
        }
        self.tell(|state| {
            (state.notice, state.waiting, state.code) = (notice, waiting, code);
            state.command = self.commands.asked().borrow().clone();
            (state.failed, state.configs) = (failed, configs);
            if let Some(manifest) = manifest {
                state.load += 1;
                state.scripts = scripts;
                state.manifest = manifest;
            }
        });
    }

    /// Runs `modules` in place of the scripts that run now. `None` when the user took the
    /// answer about `codes` back.
    async fn run(
        self: &Arc<Self>,
        modules: &[ModuleSource],
        codes: &[Hash],
        answers: &mut watch::Receiver<u64>,
        time: &mut LoadTime,
    ) -> Option<Result<(Arc<ExtRuntime>, ExtManifest, Vec<Every>), ExtError>> {
        let old = lock(&self.loaded).runtime.as_ref().map(|r| r.0.clone());
        let loaded = async {
            let runtime = match old {
                Some(runtime) => runtime,
                None => {
                    let commands = Some(self.commands.clone());
                    Arc::new(ExtRuntime::with_commands(self.host(None), commands).await?)
                }
            };
            let manifest = runtime.reload_in(modules, time).await;
            lock(&self.loaded).own = runtime.own_files();
            let every = runtime.every().await;
            Ok::<_, ExtError>((runtime, manifest?, every))
        };
        tokio::pin!(loaded);
        // A script can work while it loads, so the load ends when the user takes the answer
        // back.
        loop {
            tokio::select! {
                // An answer that is already here comes before any code runs.
                biased;
                _ = answers.changed() => {
                    if !self.allows(codes.to_vec()).await {
                        return None;
                    }
                }
                loaded = &mut loaded => return Some(loaded),
            }
        }
    }

    fn storage(&self, mixed: bool) -> &ExtStorage {
        &self.storage[usize::from(mixed)]
    }

    /// Tells the windows which command waits for an answer.
    async fn tell_commands(self: Arc<Self>) {
        let mut asked = self.commands.asked();
        while asked.changed().await.is_ok() {
            self.state.send_if_modified(|state| {
                // The end of the first load tells it.
                let Some(state) = state else { return false };
                let command = asked.borrow_and_update().clone();
                let is_new = state.command != command;
                state.command = command;
                is_new
            });
        }
    }

    /// The user allowed the command `key`.
    async fn command_allowed(&self, key: Hash) {
        if self.commands.may_run(key).await && self.commands.allowed(key) {
            let _ = self.asks.send(Ask::Command);
        }
    }

    /// All windows of one app know the same refused commands, and other apps have their own.
    fn commands_refused(&self) {
        let windows = lock(&self.windows);
        let refused: HashSet<Hash> = windows.values().flat_map(|w| w.refused.clone()).collect();
        self.commands.refuse(refused);
    }

    /// Changes what the windows know. A caller that changes `loaded` too holds its lock, so
    /// both change as one.
    fn tell(&self, change: impl FnOnce(&mut ScriptState)) {
        self.state.send_modify(|state| {
            let state = state.get_or_insert_default();
            state.notice = None;
            change(state);
        });
    }

    async fn allows(&self, codes: Vec<Hash>) -> bool {
        let (code, root) = (self.config.code.clone(), self.config.root.clone());
        let allowed =
            tokio::task::spawn_blocking(move || codes.iter().all(|c| code.allows(&root, c)));
        allowed.await.unwrap_or(false)
    }

    /// Stops the vault's scripts when the user no longer allows them. A load that runs looks at
    /// `answers` itself.
    async fn refuse(&self) {
        let codes = {
            let loaded = lock(&self.loaded);
            self.answers.send_modify(|n| *n += 1);
            loaded.codes()
        };
        if self.allows(codes.clone()).await {
            return;
        }
        let loaded = lock(&self.loaded);
        if loaded.codes() == codes {
            self.drop_code(loaded);
        }
    }

    fn drop_code(&self, mut loaded: MutexGuard<'_, Loaded>) {
        *loaded = Loaded::default();
        self.stops.send_modify(|n| *n += 1);
        self.commands.stop();
        self.tell(|state| {
            state.load += 1;
            (state.manifest, state.scripts) = (ExtManifest::default(), None);
            (state.code, state.command) = (None, None);
            // The rules went away too, so agents must not take this for a vault with none.
            state.failed = true;
        });
        // The user's own scripts load again.
        let _ = self.asks.send(Ask::Trust);
    }

    fn host(self: &Arc<Self>, window: Option<u64>) -> Arc<dyn ExtHost> {
        Arc::new(Host {
            shared: Arc::downgrade(self),
            window,
        })
    }

    async fn serve(self: Arc<Self>, stream: UnixStream) {
        let (read, mut write) = stream.into_split();
        let (send, mut lines) = mpsc::channel(WINDOW_QUEUE);
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let revoked = Arc::new(Notify::new());
        let refresh = Arc::new(Notify::new());
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let window = Window {
            revoked: revoked.clone(),
            refresh: refresh.clone(),
            refresh_pending: refresh_pending.clone(),
            send: send.clone(),
            note: None,
            state: Value::Null,
            refused: Vec::new(),
        };
        lock(&self.windows).insert(id, window);
        self.open.send_modify(|n| *n += 1);
        let mut canvas = Canvas::new(self.clone(), id, send.clone());
        let active = canvas.active.clone();
        // The calls of the window. They stop with it.
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            let mut buf = Vec::new();
            loop {
                let line = tokio::select! {
                    biased;
                    _ = revoked.notified() => FromScript::Revoked,
                    line = lines.recv() => match line {
                        Some(line) => line,
                        None => break,
                    }
                };
                if matches!(line, FromScript::Ui(ExtUiCommand::Refresh)) {
                    refresh_pending.store(false, Ordering::Relaxed);
                }
                if let FromScript::Canvas { run, .. } = &line
                    && *lock(&active) != Some(*run)
                {
                    continue;
                }
                buf.clear();
                buf.shrink_to(64 * 1024);
                if serde_json::to_writer(&mut buf, &line).is_err() {
                    return;
                }
                buf.push(b'\n');
                let mut rest = buf.as_slice();
                while !rest.is_empty() {
                    let sent =
                        tokio::time::timeout(Duration::from_secs(5), write.write(rest)).await;
                    match sent {
                        Ok(Ok(n)) if n > 0 => rest = &rest[n..],
                        _ => return,
                    }
                }
            }
        });
        let refresh_send = send.clone();
        tasks.spawn(async move {
            loop {
                refresh.notified().await;
                if refresh_send
                    .send(FromScript::Ui(ExtUiCommand::Refresh))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        });
        tasks.spawn(tell_states(self.state.subscribe(), send.clone()));
        let mut read = BufReader::new(read);
        let mut line = Vec::new();
        loop {
            // The tasks that ended free their answers.
            while tasks.try_join_next().is_some() {}
            let next = tokio::select! {
                _ = send.closed() => break,
                next = read_line(&mut read, &mut line) => next,
            };
            match next {
                Ok(Some(ToScript::Call { id: call_id, call })) => {
                    let (shared, send) = (self.clone(), send.clone());
                    tasks.spawn(WINDOW.scope(id, async move {
                        let result = shared.call(call).await;
                        let _ = send
                            .send(FromScript::Answer {
                                id: call_id,
                                result,
                            })
                            .await;
                    }));
                }
                Ok(Some(ToScript::ChangeConfig { id, change })) => {
                    let (shared, send) = (self.clone(), send.clone());
                    // A window that closes must not stop it halfway.
                    let answer = tokio::task::spawn_blocking(move || shared.change_config(&change));
                    tasks.spawn(async move {
                        if let Ok(result) = answer.await {
                            let _ = send.send(FromScript::Answer { id, result }).await;
                        }
                    });
                }
                Ok(Some(ToScript::Window { note, state })) => {
                    if let Some(window) = lock(&self.windows).get_mut(&id) {
                        (window.note, window.state) = (note, state);
                    }
                }
                Ok(Some(ToScript::Trust { revoked })) => {
                    if revoked {
                        self.commands.stop();
                        // Before the new state, as a window waits for that state after this.
                        for (&other, window) in lock(&self.windows).iter() {
                            if other != id {
                                window.revoked.notify_one();
                            }
                        }
                    }
                    self.refuse().await;
                    let _ = self.asks.send(Ask::Trust);
                }
                Ok(Some(ToScript::Reload { fresh })) => {
                    let _ = self.asks.send(Ask::Reload { fresh });
                }
                Ok(Some(ToScript::ConfigWritten)) => {
                    let _ = self.asks.send(Ask::Written);
                }
                Ok(Some(ToScript::CommandAllowed(key))) => self.command_allowed(key).await,
                Ok(Some(ToScript::CommandsRefused(refused))) => {
                    if let Some(window) = lock(&self.windows).get_mut(&id) {
                        window.refused = refused;
                    }
                    self.commands_refused();
                }
                Ok(Some(ToScript::Canvas { run, act })) => canvas.act(run, act, &mut tasks).await,
                Ok(None) => break,
                Err(e) => {
                    eprintln!("rnote-engine script: {e}");
                    break;
                }
            }
        }
        lock(&self.windows).remove(&id);
        self.commands_refused();
        self.open.send_modify(|n| *n -= 1);
    }

    /// Runs each `every` of the scripts that are loaded, until the next load or a stop.
    async fn run_timers(self: Arc<Self>) {
        let (mut states, mut stops) = (self.state.subscribe(), self.stops.subscribe());
        let mut timers = JoinSet::new();
        let mut now = 0;
        loop {
            let load = states.borrow_and_update().as_ref().map_or(0, |s| s.load);
            if load != now {
                timers.shutdown().await;
                // A load or a stop that came meanwhile changed these under this lock.
                let new = {
                    let mut loaded = lock(&self.loaded);
                    stops.borrow_and_update();
                    now = states.borrow_and_update().as_ref().map_or(0, |s| s.load);
                    std::mem::take(&mut loaded.every)
                };
                for every in new {
                    let timer = self.clone().repeat(every);
                    timers.spawn(WINDOW.scope(ALL_WINDOWS, timer));
                }
            }
            tokio::select! {
                _ = stops.changed() => timers.shutdown().await,
                changed = states.changed() => if changed.is_err() {
                    return;
                }
            }
        }
    }

    async fn repeat(self: Arc<Self>, every: Every) {
        let mut failed = false;
        loop {
            let done = every.run(COMMAND_TIMEOUT).await;
            if let Err(e) = &done
                && !failed
            {
                eprintln!("rnote-engine script: {e}");
                failed = self.tell_all(ExtUiCommand::Notice(e.to_string())).is_ok();
            } else if done.is_ok() {
                failed = false;
            }
            tokio::time::sleep(every.time).await;
        }
    }

    async fn refresh_windows(self: Arc<Self>) {
        loop {
            self.stale.notified().await;
            let _ = self.tell_all(ExtUiCommand::Refresh);
            tokio::time::sleep(REFRESH).await;
        }
    }

    fn change_config(&self, change: &ConfigChange) -> Result<Value, ExtError> {
        let _one = lock(&self.changing);
        let answer = match change_config(&self.config, change) {
            Ok(hash) => {
                let _ = self.asks.send(Ask::Written);
                ConfigAnswer::Written { hash }
            }
            Err(why) => ConfigAnswer::Refused { why },
        };
        serde_json::to_value(answer).map_err(|e| ExtError::Output(e.to_string()))
    }

    fn tell_all(&self, command: ExtUiCommand) -> Result<(), ExtError> {
        let mut result = Ok(());
        for window in lock(&self.windows).values() {
            result = result.and(window.tell(command.clone()));
        }
        result
    }

    async fn call(&self, call: Call) -> Result<Value, ExtError> {
        let mut stops = self.stops.subscribe();
        let Some((rt, _)) = lock(&self.loaded).runtime.clone() else {
            return Err(ExtError::Host("no script is loaded".into()));
        };
        let of_owner = matches!(&call, Call::Stamp(saved) if saved.agent.is_none());
        let result = tokio::select! {
            result = run(&rt, call) => result,
            _ = stops.changed() => return Err(ExtError::Host("the scripts were stopped".into())),
        };
        // The save of the owner is done, so nobody waits for this answer.
        if of_owner {
            if let Err(e) = &result {
                if !self.stamp_failed.load(Ordering::Relaxed)
                    && self.tell_all(ExtUiCommand::Notice(e.to_string())).is_ok()
                {
                    self.stamp_failed.store(true, Ordering::Relaxed);
                }
            } else {
                self.stamp_failed.store(false, Ordering::Relaxed);
            }
        }
        result
    }
}

async fn run(rt: &ExtRuntime, call: Call) -> Result<Value, ExtError> {
    fn json(value: impl serde::Serialize) -> Result<Value, ExtError> {
        serde_json::to_value(value).map_err(|e| ExtError::Output(e.to_string()))
    }
    match call {
        Call::Skin(ask) => rt.draw_skin(ask).await,
        Call::Block { name, source, note } => {
            json(rt.eval_block(&name, &source, &note, EVENT_TIMEOUT).await?)
        }
        Call::Command { name, note } => json(rt.run_command(&name, &note, COMMAND_TIMEOUT).await?),
        Call::Slash { name, note } => json(rt.run_slash(&name, &note).await?),
        Call::Variable { name, ctx } => json(rt.run_var(&name, ctx).await?),
        Call::Hook { event, payload } => json(rt.emit_hook(&event, payload, EVENT_TIMEOUT).await?),
        Call::Theme { mode, palette } => {
            let before = rt.scripts().await;
            let calls = rt.eval_theme(&mode, palette).await?;
            let now = rt.scripts().await;
            let scripts = (before == now).then_some(now);
            json(ThemeRun { scripts, calls })
        }
        Call::Daily { input } => json(rt.eval_daily_note(input).await?),
        Call::Attachments { note } => json(rt.eval_attachments_dir(&note).await?),
        Call::Render { kind, id, ctx } => {
            json(rt.render_surface(kind, &id, ctx, EVENT_TIMEOUT).await?)
        }
        Call::Action {
            kind,
            id,
            action,
            payload,
        } => {
            let done = rt.dispatch_surface_action(kind, &id, &action, payload, COMMAND_TIMEOUT);
            json(done.await?)
        }
        Call::Key { id, key } => json(rt.dispatch_surface_key(&id, &key, EVENT_TIMEOUT).await?),
        Call::Pointer { id, event } => json(
            rt.dispatch_surface_pointer(&id, event, EVENT_TIMEOUT)
                .await?,
        ),
        Call::Tick { id, ms } => json(rt.tick_surface(&id, ms, EVENT_TIMEOUT).await?),
        Call::Judge(change) => json(rt.judge(&change, COMMAND_TIMEOUT).await?),
        Call::Stamp(saved) => json(rt.stamp(&saved, COMMAND_TIMEOUT).await?),
        Call::Problems(file) => json(rt.problems(&file, COMMAND_TIMEOUT).await?),
    }
}

/// Tells the window what is loaded, now and after each change.
async fn tell_states(
    mut states: watch::Receiver<Option<Box<ScriptState>>>,
    send: mpsc::Sender<FromScript>,
) {
    loop {
        let state = states.borrow_and_update().clone();
        if let Some(state) = state
            && send.send(FromScript::State(state)).await.is_err()
        {
            return;
        }
        if states.changed().await.is_err() {
            return;
        }
    }
}

/// The canvas blocks of one window.
struct Canvas {
    shared: Arc<Shared>,
    window: u64,
    send: mpsc::Sender<FromScript>,
    active: Arc<Mutex<Option<u64>>>,
    now: Option<(u64, CanvasRuntime, tokio::task::AbortHandle)>,
}

impl Canvas {
    fn new(shared: Arc<Shared>, window: u64, send: mpsc::Sender<FromScript>) -> Self {
        Self {
            shared,
            window,
            send,
            now: None,
            active: Arc::default(),
        }
    }

    async fn act(&mut self, run: u64, act: CanvasAct, tasks: &mut JoinSet<()>) {
        if self.now.as_ref().is_some_and(|(now, ..)| *now != run) || act == CanvasAct::End {
            *lock(&self.active) = None;
            if let Some((_, _, forwarder)) = self.now.take() {
                forwarder.abort();
            }
        }
        if matches!(act, CanvasAct::Run { .. }) {
            *lock(&self.active) = Some(run);
        }
        let rt = match (&self.now, act) {
            (_, CanvasAct::End) => return,
            (Some((_, rt, _)), act) => (rt.clone(), act),
            (None, CanvasAct::Run { block, source }) => match self.start(run, tasks) {
                Ok(rt) => (rt, CanvasAct::Run { block, source }),
                Err(e) => {
                    let message = e.to_string();
                    let event = rnote_client::script::CanvasEvent::Error { block, message };
                    let _ = self.send.send(FromScript::Canvas { run, event }).await;
                    return;
                }
            },
            (None, CanvasAct::Draw { id, .. }) => {
                let _ = self
                    .send
                    .send(FromScript::Drawing { id, drawing: None })
                    .await;
                return;
            }
            (None, _) => return,
        };
        let (rt, act) = rt;
        match act {
            CanvasAct::Run { block, source } => rt.run(block, source),
            CanvasAct::Stop(block) => rt.stop(block),
            CanvasAct::Show(block, shown) => rt.show(block, shown),
            CanvasAct::Click(block, spot) => rt.click(block, spot),
            CanvasAct::Tip(block, spot) => rt.tip(block, spot),
            CanvasAct::Changed(paths) => rt.changed(paths),
            CanvasAct::Draw { id, ask } => {
                let drawing = rt.draw(ask);
                let send = self.send.clone();
                tasks.spawn(async move {
                    let drawing = drawing.await;
                    let _ = send.send(FromScript::Drawing { id, drawing }).await;
                });
            }
            CanvasAct::End => {}
        }
    }

    fn start(&mut self, run: u64, tasks: &mut JoinSet<()>) -> Result<CanvasRuntime, ExtError> {
        let (events, mut happened) = mpsc::channel(WINDOW_QUEUE);
        let files = lock(&self.shared.loaded).files.clone().map(|f| f.0);
        let rt = CanvasRuntime::start(self.shared.host(Some(self.window)), files, events)?;
        let send = self.send.clone();
        let forwarder = tasks.spawn(async move {
            while let Some(event) = happened.recv().await {
                if send.send(FromScript::Canvas { run, event }).await.is_err() {
                    return;
                }
            }
        });
        self.now = Some((run, rt.clone(), forwarder));
        Ok(rt)
    }
}

/// What the scripts see of the app. A canvas block has a host of its `window`; the scripts of
/// the config serve all windows, so their calls name one.
struct Host {
    /// The runtime holds the host and `Shared` holds the runtime.
    shared: Weak<Shared>,
    window: Option<u64>,
}

impl Host {
    fn shared(&self) -> Result<Arc<Shared>, ExtError> {
        self.shared
            .upgrade()
            .ok_or_else(|| ExtError::Host("the scripts were stopped".into()))
    }

    /// Runs `f` on the window of the call. `None` while a config loads, when no window asks.
    fn with_window<T>(
        &self,
        window: u64,
        f: impl FnOnce(&mut Window) -> T,
    ) -> Result<Option<T>, ExtError> {
        let shared = self.shared()?;
        let mut windows = lock(&shared.windows);
        Ok(windows.get_mut(&self.window.unwrap_or(window)).map(f))
    }

    fn tell(&self, window: u64, command: ExtUiCommand) -> Result<(), ExtError> {
        self.with_window(window, |w| w.tell(command))?
            .ok_or_else(|| ExtError::Host("no window asked for this; use it in a handler".into()))?
    }
}

impl ExtHost for Host {
    fn vault_read(&self, path: String) -> HostFuture<'_, String> {
        Box::pin(async move { self.shared()?.config.vault.read(path).await })
    }

    fn vault_write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move { self.shared()?.config.vault.write(path, text).await })
    }

    fn vault_create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move { self.shared()?.config.vault.create(path, text).await })
    }

    fn vault_query(&self, filter: Option<Value>) -> HostFuture<'_, Value> {
        Box::pin(async move { self.shared()?.config.vault.query(filter).await })
    }

    fn vault_list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        Box::pin(async move { self.shared()?.config.vault.list(folder).await })
    }

    fn editor_open(&self, window: u64, path: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_vault_path(&path)?;
            self.tell(window, ExtUiCommand::OpenNote(path))
        })
    }

    fn editor_insert(&self, window: u64, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            if text.is_empty() || text.len() > MAX_INSERT_BYTES {
                return Err(ExtError::Host(format!(
                    "insert text must be 1..={MAX_INSERT_BYTES} bytes"
                )));
            }
            self.tell(window, ExtUiCommand::InsertText(text))
        })
    }

    fn editor_active_note(&self, window: u64) -> HostFuture<'_, Option<String>> {
        Box::pin(async move { Ok(self.with_window(window, |w| w.note.clone())?.flatten()) })
    }

    fn http_request(&self, req: HttpRequest) -> HostFuture<'_, HttpResponse> {
        Box::pin(async move {
            let shared = self.shared()?;
            // Read for each request, so an answer that the user takes back holds at once.
            let enabled = tokio::task::spawn_blocking(move || {
                let config = &shared.config;
                let trust = config.network.as_ref();
                trust.is_some_and(|trust| trust.is_trusted(&config.root))
            });
            let policy = HttpPolicy {
                enabled: enabled.await.unwrap_or(false),
                allow_private_ips: false,
            };
            policy.execute(req).await
        })
    }

    fn ui_notice(&self, window: u64, message: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            if message.is_empty() || message.len() > MAX_NOTICE_BYTES {
                return Err(ExtError::Host(format!(
                    "notice must be 1..={MAX_NOTICE_BYTES} bytes"
                )));
            }
            if window == ALL_WINDOWS && self.window.is_none() {
                return self.shared()?.tell_all(ExtUiCommand::Notice(message));
            }
            self.tell(window, ExtUiCommand::Notice(message))
        })
    }

    fn storage_get(&self, mixed: bool, key: String) -> HostFuture<'_, Option<Value>> {
        Box::pin(async move { self.shared()?.storage(mixed).get(key).await })
    }

    fn storage_set(&self, mixed: bool, key: String, value: Value) -> HostFuture<'_, ()> {
        Box::pin(async move { self.shared()?.storage(mixed).set(key, value).await })
    }

    fn storage_delete(&self, mixed: bool, key: String) -> HostFuture<'_, ()> {
        Box::pin(async move { self.shared()?.storage(mixed).delete(key).await })
    }

    fn refresh(&self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.stale.notify_one();
        }
    }

    fn workspace_state(&self, window: u64) -> HostFuture<'_, Value> {
        Box::pin(async move {
            let state = self.with_window(window, |w| w.state.clone())?;
            Ok(state.filter(|s| !s.is_null()).unwrap_or_else(
                || json!({ "panes": [], "sidebarOpen": false, "rightPanelOpen": false }),
            ))
        })
    }

    fn workspace_dispatch(&self, window: u64, action: WorkspaceAction) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_workspace_action(&action)?;
            self.tell(window, ExtUiCommand::Workspace(action))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_load_command_asks_to_check_the_files_even_without_a_watcher() {
        let vault = tempfile::tempdir().unwrap();
        let own = tempfile::tempdir().unwrap();
        let script = "import { cmd } from 'rnote';
        export default function* () { yield* cmd('/bin/echo', 'ok'); }";
        std::fs::write(own.path().join("config.ts"), script).unwrap();
        let (shared, mut asked) = Shared::new(ServerConfig {
            root: vault.path().canonicalize().unwrap(),
            global_dir: Some(own.path().into()),
            code: CodeTrust::new(None),
            commands: CommandTrust::default(),
            network: None,
            home: Some(own.path().into()),
            state_dir: None,
            vault: Arc::new(crate::EngineVault::new("v".into())),
        });
        shared.look(&Ask::Reload { fresh: true }).await;
        assert!(!shared.state.borrow().as_ref().unwrap().failed);
        assert!(matches!(asked.try_recv(), Ok(Ask::Files)));
        shared.look(&Ask::Files).await;
        assert!(asked.is_empty());
    }

    fn test_server() -> (tempfile::TempDir, Server) {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(ServerConfig {
            root: dir.path().into(),
            global_dir: None,
            code: CodeTrust::new(None),
            network: None,
            commands: CommandTrust::new(None),
            home: None,
            state_dir: None,
            vault: Arc::new(crate::vault::EngineVault::new("test".into())),
        });
        (dir, server)
    }

    #[tokio::test]
    async fn a_queued_canvas_event_cannot_outlive_its_run() {
        let (_dir, server) = test_server();
        let (stream, client) = UnixStream::pair().unwrap();
        server.serve(stream);
        let mut open = server.shared.open.subscribe();
        open.wait_for(|n| *n == 1).await.unwrap();
        let send = lock(&server.shared.windows)
            .values()
            .next()
            .unwrap()
            .send
            .clone();
        let event = rnote_client::script::CanvasEvent::Quiet { block: 1 };
        send.send(FromScript::Canvas { run: 42, event })
            .await
            .unwrap();
        let notice = FromScript::Ui(ExtUiCommand::Notice("after".into()));
        send.send(notice.clone()).await.unwrap();
        let mut read = BufReader::new(client.into_split().0);
        let mut buf = Vec::new();
        loop {
            let next = tokio::time::timeout(
                Duration::from_secs(5),
                read_line::<FromScript>(&mut read, &mut buf),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap();
            if !matches!(next, FromScript::State(_)) {
                assert_eq!(next, notice);
                break;
            }
        }
    }

    #[tokio::test]
    async fn a_blocked_writer_queues_only_one_refresh_until_it_takes_it() {
        let (_dir, server) = test_server();
        let (stream, client) = UnixStream::pair().unwrap();
        server.serve(stream);
        let mut open = server.shared.open.subscribe();
        open.wait_for(|n| *n == 1).await.unwrap();
        server
            .shared
            .tell_all(ExtUiCommand::Notice("x".repeat(2 * 1024 * 1024)))
            .unwrap();
        for _ in 0..8 {
            server.shared.tell_all(ExtUiCommand::Refresh).unwrap();
            tokio::task::yield_now().await;
        }
        let marker = ExtUiCommand::Notice("done".into());
        server.shared.tell_all(marker.clone()).unwrap();
        let (reader, _write) = client.into_split();
        let mut read = BufReader::new(reader);
        let mut buf = Vec::new();
        for expected in [ExtUiCommand::Refresh, marker, ExtUiCommand::Refresh] {
            loop {
                let next = tokio::time::timeout(
                    Duration::from_secs(5),
                    read_line::<FromScript>(&mut read, &mut buf),
                )
                .await
                .unwrap()
                .unwrap()
                .unwrap();
                if let FromScript::Ui(command) = next {
                    if matches!(&command, ExtUiCommand::Notice(text) if text.len() > 100) {
                        continue;
                    }
                    assert_eq!(command, expected);
                    break;
                }
            }
            if expected == ExtUiCommand::Notice("done".into()) {
                server.shared.tell_all(ExtUiCommand::Refresh).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_refresh_follows_the_queued_notice() {
        let (_dir, server) = test_server();
        let (stream, client) = UnixStream::pair().unwrap();
        server.serve(stream);
        let mut open = server.shared.open.subscribe();
        open.wait_for(|n| *n == 1).await.unwrap();
        let first = ExtUiCommand::Notice("before".into());
        server.shared.tell_all(first.clone()).unwrap();
        server.shared.tell_all(ExtUiCommand::Refresh).unwrap();
        let mut read = BufReader::new(client.into_split().0);
        let mut buf = Vec::new();
        for expected in [first, ExtUiCommand::Refresh] {
            loop {
                let next = tokio::time::timeout(
                    Duration::from_secs(5),
                    read_line::<FromScript>(&mut read, &mut buf),
                )
                .await
                .unwrap()
                .unwrap()
                .unwrap();
                if let FromScript::Ui(command) = next {
                    assert_eq!(command, expected);
                    break;
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_window_that_keeps_reading_can_take_over_five_seconds() {
        use tokio::io::AsyncReadExt;
        let (_dir, server) = test_server();
        let (stream, mut client) = UnixStream::pair().unwrap();
        server.serve(stream);
        let mut open = server.shared.open.subscribe();
        open.wait_for(|n| *n == 1).await.unwrap();
        server
            .shared
            .tell_all(ExtUiCommand::Notice("a".repeat(2 * 1024 * 1024)))
            .unwrap();
        let mut bytes = vec![0; 128 * 1024];
        for _ in 0..12 {
            client.read_exact(&mut bytes).await.unwrap();
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_secs(1)).await;
        }
        assert_eq!(*open.borrow(), 1);
    }

    #[tokio::test]
    async fn ending_a_run_cancels_its_blocked_forwarder() {
        let (_dir, server) = test_server();
        let (send, mut lines) = mpsc::channel(1);
        send.try_send(FromScript::Revoked).unwrap();
        let mut canvas = Canvas::new(server.shared.clone(), 1, send);
        let mut tasks = JoinSet::new();
        canvas
            .act(
                1,
                CanvasAct::Run {
                    block: 1,
                    source: "x".repeat(300000),
                },
                &mut tasks,
            )
            .await;
        canvas.act(1, CanvasAct::End, &mut tasks).await;
        tokio::time::timeout(Duration::from_secs(2), tasks.join_next())
            .await
            .unwrap();
        assert_eq!(lines.try_recv().unwrap(), FromScript::Revoked);
        assert!(lines.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_window_that_never_reads_is_disconnected() {
        let (_dir, server) = test_server();
        let (stream, _stuck) = UnixStream::pair().unwrap();
        stream.writable().await.unwrap();
        while stream.try_write(&[0; 65536]).is_ok() {}
        let shared = server.shared.clone();
        let task = tokio::spawn(shared.clone().serve(stream));
        tokio::task::yield_now().await;
        assert_eq!(lock(&shared.windows).len(), 1);
        shared.tell_all(ExtUiCommand::Refresh).unwrap();
        tokio::time::timeout(Duration::from_secs(20), task)
            .await
            .unwrap()
            .unwrap();
        assert!(lock(&shared.windows).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_window_hears_of_the_answer_taken_back_before_the_new_state() {
        let (_dir, server) = test_server();
        let (stream, caller) = UnixStream::pair().unwrap();
        server.serve(stream);
        let mut open = server.shared.open.subscribe();
        open.wait_for(|n| *n == 1).await.unwrap();
        let mut answers = server.shared.answers.subscribe();
        {
            let _untold = lock(&server.shared.windows);
            let mut line = serde_json::to_vec(&ToScript::Trust { revoked: true }).unwrap();
            line.push(b'\n');
            assert_eq!(caller.try_write(&line).unwrap(), line.len());
            std::thread::sleep(Duration::from_millis(300));
            assert!(!answers.has_changed().unwrap());
        }
        let next = tokio::time::timeout(Duration::from_secs(20), answers.changed()).await;
        assert!(next.unwrap().is_ok());
    }

    #[tokio::test]
    async fn a_full_window_queue_refuses_only_the_next_script_message() {
        let (_dir, server) = test_server();
        let (send, mut lines) = mpsc::channel(WINDOW_QUEUE);
        lock(&server.shared.windows).insert(
            0,
            Window {
                revoked: Arc::default(),
                refresh: Arc::default(),
                refresh_pending: Arc::default(),
                send,
                note: None,
                state: Value::Null,
                refused: vec![],
            },
        );
        let host = server.shared.host(Some(0));
        for _ in 0..WINDOW_QUEUE {
            host.ui_notice(1, "first".into()).await.unwrap();
        }
        server.shared.tell_all(ExtUiCommand::Refresh).unwrap();
        let refresh = lock(&server.shared.windows)[&0].refresh.clone();
        tokio::time::timeout(Duration::from_secs(1), refresh.notified())
            .await
            .unwrap();
        let revoked = lock(&server.shared.windows)[&0].revoked.clone();
        let (stream, caller) = UnixStream::pair().unwrap();
        server.serve(stream);
        let (_, mut write) = caller.into_split();
        rnote_client::script::write_line(
            &mut write,
            &mut Vec::new(),
            &ToScript::Trust { revoked: true },
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), revoked.notified())
            .await
            .unwrap();
        let why = host.ui_notice(1, "next".into()).await.unwrap_err();
        assert!(why.to_string().contains("full"));
        assert_eq!(
            lines.try_recv().unwrap(),
            FromScript::Ui(ExtUiCommand::Notice("first".into()))
        );
        host.ui_notice(1, "retry".into()).await.unwrap();
    }
}
