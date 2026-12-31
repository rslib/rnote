//! The engine process: the lock, the socket, the open vaults, their file watch
//! and their start passes, in the design's start order.

mod secret;
mod settings;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use notify::Watcher;
use rnote_client::trust::BotKeys;
use rnote_core::Hash;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, OwnedRwLockReadGuard, mpsc, watch};

use crate::collab::hides_card;
use crate::gate::Gate;
use crate::history::{Record, Writer};
use crate::proto::{ErrorBody, Event, Op, Request, ScriptReply, UiAction};
use crate::registry::{self, Entry, Registry};
use crate::script::Script;
use crate::settings::Queue;
use crate::write::{Outcome, Vault, Who};
use crate::{Error, Result, vault};

/// Threads for the hash pass, kept low so the pass never slows a reply.
const HASH_THREADS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Starting,
    Ready,
    Failed(String),
}

/// A batch of file events, or `Rescan` when the watcher lost events.
enum Watched {
    Paths(Vec<PathBuf>),
    Rescan,
    Detached,
}

/// A file that is there while a vault starts, so it stays when the start ends the engine.
struct StartMark {
    path: PathBuf,
    /// The hash pass and the first pass over the PDF files.
    left: AtomicU8,
}

impl StartMark {
    fn path(data: &Path, vault_id: &str) -> PathBuf {
        data.join(vault_id).join("starting")
    }

    fn new(data: &Path, vault_id: &str) -> io::Result<Self> {
        let path = Self::path(data, vault_id);
        fs::create_dir_all(data.join(vault_id))?;
        fs::write(&path, "")?;
        let left = AtomicU8::new(2);
        Ok(Self { path, left })
    }

    fn end_pass(&self) {
        let less = |left: u8| left.checked_sub(1);
        if self
            .left
            .try_update(Ordering::AcqRel, Ordering::Acquire, less)
            == Ok(1)
        {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn end(&self) {
        self.end_pass();
        self.end_pass();
    }
}

impl Drop for StartMark {
    fn drop(&mut self) {
        self.end();
    }
}

struct Slot {
    vault: Arc<Vault>,
    /// Requests wait while this is `Starting`, which ends with the quick pass.
    state: watch::Sender<State>,
    /// True once the hash pass ends; until then the engine is not idle.
    hashed: AtomicBool,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    rewatch: AtomicU64,
    vault_id: String,
    /// Each piece of work on the vault holds a read guard; `close` takes the write
    /// guard, so it returns only when the work in flight has ended.
    gate: Arc<tokio::sync::RwLock<()>>,
    /// Set by `close`; new work is refused and the hash pass stops early.
    stop: Arc<AtomicBool>,
    /// Coalesces triggers for the vault's background PDF text indexer.
    pdf_notify: Arc<Notify>,
    /// Turns true at `close`, which ends each `subscribe` stream of the vault.
    closed: watch::Sender<bool>,
    script: tokio::sync::Mutex<Script>,
    gate_of_agents: Gate,
    relay: secret::Relay,
    settings: Mutex<Queue>,
    mark: StartMark,
}

pub(crate) fn closing() -> Error {
    Error::Io(io::Error::other("the vault is closing; try again"))
}

impl Slot {
    /// Admits one piece of work, or refuses it once the vault or the engine closes.
    async fn enter(&self, engine_stopping: &AtomicBool) -> Result<OwnedRwLockReadGuard<()>> {
        let g = self.gate.clone().read_owned().await;
        if self.stop.load(Ordering::Acquire) || engine_stopping.load(Ordering::Acquire) {
            return Err(closing());
        }
        Ok(g)
    }

    fn same_vault(&self) -> Result<bool> {
        let root = &self.vault.root;
        Ok(fs::symlink_metadata(root).is_ok_and(|m| m.is_dir())
            && registry::vault_id(root)?.as_ref() == Some(&self.vault_id))
    }

    fn resume_watch(&self) -> Result<()> {
        let mut watcher = self.watcher.lock().unwrap_or_else(|e| e.into_inner());
        let w = watcher.as_mut().ok_or_else(closing)?;
        if self.stop.load(Ordering::Acquire) {
            return Err(closing());
        }
        let lost = self.rewatch.load(Ordering::Acquire);
        if lost == 0 {
            return Ok(());
        }
        let root = &self.vault.root;
        if !self.same_vault()? {
            return Err(Error::NotFound("the vault folder is missing".into()));
        }
        let _ = w.unwatch(root);
        w.watch(root, notify::RecursiveMode::Recursive)
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.vault.recover()?;
        self.vault.pass_quick()?;
        // The watch can go away again during the scan.
        let _ = self
            .rewatch
            .compare_exchange(lost, 0, Ordering::AcqRel, Ordering::Acquire);
        self.pdf_notify.notify_one();
        Ok(())
    }

    /// Refuses new work, stops the watch and the hash pass, and waits for the
    /// work in flight, so no second writer can overlap this one.
    async fn close(&self) {
        self.stop.store(true, Ordering::Release);
        self.pdf_notify.notify_one();
        self.closed.send_replace(true);
        // A resume holds the watcher through the scan on a blocking thread.
        drop(self.gate.write().await);
        self.watcher
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.gate_of_agents.close().await;
        self.script.lock().await.stop().await;
        self.mark.end();
    }
}

pub struct Engine {
    trash: Option<crate::write::trash::Mover>,
    data: PathBuf,
    registry: Mutex<Registry>,
    vaults: Mutex<HashMap<String, Arc<Slot>>>,
    /// Held across a vault's open, so two opens of one vault start it once.
    starting: tokio::sync::Mutex<()>,
    hash_pool: Arc<rayon::ThreadPool>,
    shutdown: Notify,
    /// Set at shutdown; requests are refused from then on.
    stopping: AtomicBool,
    /// The agent of each open connection that named one, by connection number.
    agents: Mutex<HashMap<u64, String>>,
    /// The sorted, deduplicated names of `agents`, watched by each `subscribe` stream.
    agent_list: watch::Sender<Vec<String>>,
    next_conn: AtomicU64,
    bots: BotKeys,
    /// Wakes the trimmer after work, so freed heap goes back once the engine is quiet.
    worked: Notify,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::Io(io::Error::other(e.to_string())))?
}

impl Engine {
    pub fn new(data: PathBuf) -> io::Result<Arc<Engine>> {
        Self::with_trash(data, None)
    }

    fn with_trash(
        data: PathBuf,
        trash: Option<crate::write::trash::Mover>,
    ) -> io::Result<Arc<Engine>> {
        let registry = Registry::load(&data)?;
        let hash_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(HASH_THREADS)
            .thread_name(|i| format!("rnote-hash-{i}"))
            .build()
            .map_err(io::Error::other)?;
        Ok(Arc::new(Engine {
            trash,
            data,
            registry: Mutex::new(registry),
            vaults: Mutex::new(HashMap::new()),
            starting: tokio::sync::Mutex::new(()),
            hash_pool: Arc::new(hash_pool),
            shutdown: Notify::new(),
            stopping: AtomicBool::new(false),
            agents: Mutex::new(HashMap::new()),
            agent_list: watch::Sender::new(Vec::new()),
            next_conn: AtomicU64::new(0),
            bots: BotKeys::new(BotKeys::default_path()),
            worked: Notify::new(),
        }))
    }

    /// Opens every vault in `vaults.json`. Each one runs its start in the background. One that
    /// ended the engine the last time starts with its first request, so the others stay usable.
    pub async fn open_registered(self: &Arc<Self>) {
        let entries: Vec<(String, Entry)> = {
            let r = self.registry.lock().unwrap();
            r.vaults().map(|(n, e)| (n.clone(), e.clone())).collect()
        };
        let _one = self.starting.lock().await;
        for (name, entry) in entries {
            if StartMark::path(&self.data, &entry.id).exists() {
                eprintln!("rnote-engine: vault {name}: the last start did not end, so it waits");
                continue;
            }
            if entry.path.is_dir()
                && let Err(e) = self.start_locked(name.clone(), entry).await
            {
                eprintln!("rnote-engine: vault {name}: {e}");
            }
        }
    }

    /// Opens a vault and runs its start in the background: watch (held), recovery,
    /// quick pass, then the held events, then the hash pass.
    /// The caller holds `starting`.
    async fn start_locked(self: &Arc<Self>, name: String, entry: Entry) -> Result<Arc<Slot>> {
        let old = self.vaults.lock().unwrap().get(&name).cloned();
        if let Some(old) = old {
            if old.vault.root == entry.path && !matches!(*old.state.borrow(), State::Failed(_)) {
                let v = old.vault.clone();
                blocking(move || {
                    v.retry_purge(true);
                    Ok(())
                })
                .await?;
                return Ok(old);
            }
            // A moved or failed vault: its work ends before the new slot opens.
            old.close().await;
        }
        let data = self.data.join(&entry.id);
        let root = entry.path.clone();
        let trash = self.trash.clone();
        let mark = StartMark::new(&self.data, &entry.id)?;
        let v = Arc::new(blocking(move || Vault::open_with_trash(&root, &data, trash)).await?);
        let (tx, rx) = mpsc::unbounded_channel::<Watched>();
        let root = v.root.clone();
        let mut w = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            let msg = match ev {
                Ok(ev) if ev.need_rescan() => Watched::Rescan,
                Ok(ev) if ev.kind.is_access() => return,
                Ok(ev)
                    if ev.paths.contains(&root)
                        && (ev.kind.is_remove()
                            || matches!(
                                ev.kind,
                                notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                            )) =>
                {
                    Watched::Detached
                }
                Ok(ev) => Watched::Paths(ev.paths),
                Err(_) => Watched::Rescan,
            };
            let _ = tx.send(msg);
        })
        .map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        w.watch(&v.root, notify::RecursiveMode::Recursive)
            .map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        let script = Script::new(v.root.clone(), name.clone(), &entry.id);
        let closed = watch::Sender::new(false);
        let slot = Arc::new(Slot {
            relay: secret::Relay::default(),
            settings: Mutex::default(),
            mark,
            gate_of_agents: Gate::new(v.clone(), closed.subscribe()),
            vault: v,
            script: tokio::sync::Mutex::new(script),
            state: watch::Sender::new(State::Starting),
            hashed: AtomicBool::new(false),
            watcher: Mutex::new(Some(w)),
            rewatch: AtomicU64::new(0),
            vault_id: entry.id,
            gate: Arc::new(tokio::sync::RwLock::new(())),
            stop: Arc::new(AtomicBool::new(false)),
            pdf_notify: Arc::new(Notify::new()),
            closed,
        });
        self.vaults
            .lock()
            .unwrap()
            .insert(name.clone(), slot.clone());
        let me = self.clone();
        let s = slot.clone();
        tokio::spawn(async move {
            if let Err(e) = me.run_start(&s, rx).await {
                eprintln!("rnote-engine: vault {name}: {e}");
                s.watcher.lock().unwrap().take();
                s.mark.end();
                s.state.send_replace(State::Failed(e.to_string()));
            }
        });
        tokio::spawn(self.clone().run_pdf_indexer(slot.clone()));
        tokio::spawn(self.clone().run_stamps(slot.clone()));
        Ok(slot)
    }

    /// Stamps the notes that the owner saved, each when its saves pause.
    async fn run_stamps(self: Arc<Self>, s: Arc<Slot>) {
        let mut closed = s.closed.subscribe();
        loop {
            tokio::select! {
                _ = closed.wait_for(|closed| *closed) => return,
                _ = s.vault.stamps.pause() => {}
            }
            let Ok(guard) = s.enter(&self.stopping).await else {
                return;
            };
            let Ok(busy) = s.gate_of_agents.ready(&s.script).await else {
                return;
            };
            let v = s.vault.clone();
            let done = blocking(move || {
                let _guard = (guard, busy);
                for (path, of) in v.stamps.due() {
                    if let Err(e) = v.stamp_saved(&path, &of) {
                        eprintln!("rnote-engine: stamp of {path}: {e}");
                    }
                }
                v.after_write();
                Ok(())
            });
            if let Err(e) = done.await {
                // The notes still wait, so another round would fail at once again.
                return eprintln!("rnote-engine: stamps: {e}");
            }
            self.worked.notify_one();
        }
    }

    async fn run_pdf_indexer(self: Arc<Self>, s: Arc<Slot>) {
        let mut is_first = true;
        loop {
            s.pdf_notify.notified().await;
            if s.stop.load(Ordering::Acquire) || self.stopping.load(Ordering::Acquire) {
                return;
            }
            let Ok(guard) = s.enter(&self.stopping).await else {
                return;
            };
            let v = s.vault.clone();
            let stop = s.stop.clone();
            let slot = s.clone();
            let ends_pass = std::mem::take(&mut is_first);
            let r = blocking(move || {
                let _guard = guard;
                let done = v.index_pending_pdfs(&stop);
                if ends_pass {
                    slot.mark.end_pass();
                }
                done
            })
            .await;
            if let Err(e) = r {
                eprintln!("rnote-engine: pdf index: {e}");
            }
            self.worked.notify_one();
        }
    }

    async fn run_start(
        &self,
        s: &Arc<Slot>,
        mut rx: mpsc::UnboundedReceiver<Watched>,
    ) -> Result<()> {
        let v = s.vault.clone();
        let guard = s.enter(&self.stopping).await?;
        blocking(move || {
            let _guard = guard;
            v.recover()?;
            v.pass_quick()
        })
        .await?;
        s.state.send_replace(State::Ready);
        s.pdf_notify.notify_one();
        let v = s.vault.clone();
        let pool = self.hash_pool.clone();
        let stop = s.stop.clone();
        let guard = s.enter(&self.stopping).await?;
        let slot = s.clone();
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let r = v.pass_hash(&pool, &stop);
            slot.mark.end_pass();
            let _ = done_tx.send(r);
        });
        let mut hashing = true;
        loop {
            tokio::select! {
                r = &mut done_rx, if hashing => {
                    hashing = false;
                    if let Ok(Err(e)) = r {
                        eprintln!("rnote-engine: hash pass: {e}");
                    }
                    s.hashed.store(true, Ordering::Release);
                    self.worked.notify_one();
                }
                msg = rx.recv() => {
                    let Some(msg) = msg else { break };
                    let mut rescan = false;
                    let mut all = BTreeSet::new();
                    for m in std::iter::once(msg).chain(std::iter::from_fn(|| rx.try_recv().ok())) {
                        match m {
                            Watched::Paths(p) => all.extend(p),
                            Watched::Rescan => rescan = true,
                            Watched::Detached => {
                                s.rewatch.fetch_add(1, Ordering::AcqRel);
                            }
                        }
                    }
                    if rescan && !s.vault.root.is_dir() {
                        s.rewatch.fetch_add(1, Ordering::AcqRel);
                    }
                    let slot = s.clone();
                    let Ok(guard) = s.enter(&self.stopping).await else { break };
                    let (pool, stop) = (self.hash_pool.clone(), s.stop.clone());
                    let r = blocking(move || {
                        let _guard = guard;
                        let v = &slot.vault;
                        if slot.rewatch.load(Ordering::Acquire) != 0 {
                            if !slot.same_vault()? {
                                return Ok(false);
                            }
                            slot.resume_watch()?;
                        }
                        if rescan {
                            // Lost events may hide an edit that kept size and mtime.
                            v.pass_quick()?;
                            v.pass_hash(&pool, &stop)?;
                            Ok(true)
                        } else {
                            observe_paths(v, &all)
                        }
                    })
                    .await;
                    match r {
                        Ok(true) => s.pdf_notify.notify_one(),
                        Ok(false) => {}
                        Err(e) => eprintln!("rnote-engine: watch: {e}"),
                    }
                    self.worked.notify_one();
                }
            }
        }
        Ok(())
    }

    /// The vaults that are there but did not start, all or the one with this name.
    async fn waiting(&self, name: Option<&str>) -> BTreeMap<String, Entry> {
        let started: Vec<String> = self.vaults.lock().unwrap().keys().cloned().collect();
        let mut waiting: BTreeMap<String, Entry> = {
            let r = self.registry.lock().unwrap();
            let all = r.vaults().filter(|(n, _)| !started.contains(n));
            let asked = all.filter(|(n, _)| name.is_none_or(|name| name == n.as_str()));
            asked.map(|(n, e)| (n.clone(), e.clone())).collect()
        };
        let there = blocking(move || {
            waiting.retain(|_, e| e.path.is_dir());
            Ok(waiting)
        });
        // A disk that may not answer. A client waits 2 s for all vaults.
        let limit = std::time::Duration::from_millis(name.map_or(500, |_| 2000));
        let there = tokio::time::timeout(limit, there).await;
        there.ok().and_then(Result::ok).unwrap_or_default()
    }

    fn started(&self, name: &str) -> Option<Arc<Slot>> {
        self.vaults.lock().unwrap().get(name).cloned()
    }

    /// Starts a vault that [`Engine::open_registered`] left out or could not open.
    async fn start_waiting(self: &Arc<Self>, name: &str) -> Result<Arc<Slot>> {
        let _one = self.starting.lock().await;
        if let Some(s) = self.started(name) {
            return Ok(s);
        }
        match self.waiting(Some(name)).await.remove(name) {
            Some(entry) if !self.stopping.load(Ordering::Acquire) => {
                self.start_locked(name.into(), entry).await
            }
            _ => Err(Error::NotFound(format!("vault {name}"))),
        }
    }

    async fn slot(self: &Arc<Self>, name: Option<&str>) -> Result<Arc<Slot>> {
        let name = name.ok_or_else(|| Error::Bad("the request names no vault".into()))?;
        let s = match self.started(name) {
            Some(s) => s,
            None => self.start_waiting(name).await?,
        };
        let mut rx = s.state.subscribe();
        let state = rx
            .wait_for(|st| *st != State::Starting)
            .await
            .map(|st| st.clone())
            .unwrap_or(State::Failed("the vault stopped".into()));
        if let State::Failed(e) = state {
            return Err(Error::Io(io::Error::other(format!(
                "vault {name} failed to start: {e}"
            ))));
        }
        if s.rewatch.load(Ordering::Acquire) != 0 {
            let guard = s.enter(&self.stopping).await?;
            let slot = s.clone();
            blocking(move || {
                let _guard = guard;
                slot.resume_watch()
            })
            .await?;
        }
        Ok(s)
    }

    /// Runs one request and writes its result as JSON into `out`.
    pub async fn handle(self: &Arc<Self>, req: Request, out: &mut Vec<u8>) -> Result<()> {
        if self.stopping.load(Ordering::Acquire) && !matches!(req.op, Op::Status | Op::Shutdown) {
            return Err(Error::Io(io::Error::other("the engine is stopping")));
        }
        match req.op {
            Op::OpenVault { path } => {
                let one = self.starting.lock().await;
                if self.stopping.load(Ordering::Acquire) {
                    return Err(Error::Io(io::Error::other("the engine is stopping")));
                }
                let (name, entry) = {
                    let mut r = self.registry.lock().unwrap();
                    r.open(Path::new(&path))?
                };
                self.start_locked(name.clone(), entry.clone()).await?;
                drop(one);
                self.slot(Some(&name)).await?;
                put(
                    out,
                    json!({ "name": name, "id": entry.id, "path": entry.path }),
                )
            }
            Op::Status => {
                let waiting = self.waiting(None).await;
                let vaults = self.vaults.lock().unwrap();
                let mut list: Vec<Value> = vaults
                    .iter()
                    .map(|(n, s)| {
                        json!({
                            "name": n,
                            "path": s.vault.root,
                            "ready": *s.state.borrow() == State::Ready,
                            "hashed": s.hashed.load(Ordering::Acquire),
                        })
                    })
                    .collect();
                let waiting = waiting.iter().filter(|(n, _)| !vaults.contains_key(*n));
                list.extend(waiting.map(
                    |(n, e)| json!({ "name": n, "path": e.path, "ready": false, "hashed": false }),
                ));
                put(
                    out,
                    json!({
                        "pid": std::process::id(),
                        "protocol": rnote_client::proto::PROTOCOL_VERSION,
                        "time": rnote_client::release::time(),
                        "vaults": list,
                    }),
                )
            }
            Op::Shutdown => put(out, json!({})),
            Op::Agents => put(out, &*self.agent_list.borrow()),
            Op::Script { again } => {
                if req.agent.is_some() {
                    return Err(Error::Denied("only the app can run scripts".into()));
                }
                let s = self.slot(req.vault.as_deref()).await?;
                let _guard = s.enter(&self.stopping).await?;
                let mut closed = s.closed.subscribe();
                // A program that starts slowly must not hold up the close.
                let socket = tokio::select! {
                    socket = async { s.script.lock().await.socket(again).await.cloned() } => socket?,
                    _ = closed.wait_for(|closed| *closed) => return Err(closing()),
                };
                put(out, ScriptReply { socket })
            }
            op => {
                let s = self.slot(req.vault.as_deref()).await?;
                let agent = req.agent;
                let guard = s.enter(&self.stopping).await?;
                let ruled = agent.is_some() || matches!(op, Op::AcceptSuggestion { .. });
                let busy = match ruled {
                    true => s.gate_of_agents.ready(&s.script).await?,
                    false => None,
                };
                let mut buf = std::mem::take(out);
                let (buf, r) = tokio::task::spawn_blocking(move || {
                    let _guard = (guard, busy);
                    let r = run_op(&s.vault, agent, op, &mut buf);
                    (buf, r)
                })
                .await
                .map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
                *out = buf;
                r
            }
        }
    }
}

fn who(agent: &Option<String>, reason: Option<String>) -> Who {
    Who {
        writer: agent.clone().map_or(Writer::App, Writer::Agent),
        reason,
    }
}

/// Serializes an iterator as a JSON array without collecting it first.
struct Seq<I>(I);

impl<I> serde::Serialize for Seq<I>
where
    I: Iterator + Clone,
    I::Item: serde::Serialize,
{
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_seq(self.0.clone())
    }
}

/// Serializes a result straight into the connection's reply buffer.
fn put<T: serde::Serialize>(out: &mut Vec<u8>, v: T) -> Result<()> {
    serde_json::to_writer(out, &v).map_err(|e| Error::Io(io::Error::other(e)))
}

fn put_outcome(out: &mut Vec<u8>, outcome: Outcome<impl serde::Serialize>) -> Result<()> {
    match outcome {
        Outcome::Applied(change) => put(out, change),
        Outcome::Suggested(suggestion) => {
            if suggestion.held {
                put(out, json!({ "suggestion": suggestion, "held": true }))
            } else {
                put(out, json!({ "suggestion": suggestion }))
            }
        }
    }
}

fn validate_ui_path(root: &Path, path: &str) -> Result<()> {
    if path.contains('\\')
        || path.chars().any(char::is_control)
        || path.starts_with('@')
        || path.starts_with("ext-pane:")
        || rnote_pdf::is_highlights_sidecar(path)
        || vault::join(root, path).is_none()
    {
        return Err(Error::Bad(format!("invalid path: {path:?}")));
    }
    Ok(())
}

fn validate_split(split: Option<&str>) -> Result<()> {
    match split {
        None | Some("right" | "down") => Ok(()),
        Some(other) => Err(Error::Bad(format!(
            "invalid split direction {other:?}; use right or down"
        ))),
    }
}

const MAX_NOTICE_BYTES: usize = 1024;

fn validate_ui_action(v: &Vault, w: &Who, action: &UiAction) -> Result<()> {
    match action {
        UiAction::OpenTab { path, split } => {
            validate_ui_path(&v.root, path)?;
            validate_split(split.as_deref())?;
            w.check_seen(&v.rules, path)?;
        }
        UiAction::CloseTab { path } => {
            if let Some(p) = path {
                validate_ui_path(&v.root, p)?;
            }
        }
        UiAction::Split { direction } => match direction.as_str() {
            "right" | "down" => {}
            other => {
                return Err(Error::Bad(format!(
                    "invalid split direction {other:?}; use right or down"
                )));
            }
        },
        UiAction::FocusPane { direction } => match direction.as_str() {
            "left" | "right" | "up" | "down" => {}
            other => {
                return Err(Error::Bad(format!(
                    "invalid focus direction {other:?}; use left, right, up or down"
                )));
            }
        },
        UiAction::ToggleSidebar { .. }
        | UiAction::ToggleRightPanel { .. }
        | UiAction::ToggleBottomPanel { .. }
        | UiAction::ReloadExtensions { .. } => {}
        UiAction::OpenPane { id, split } => {
            let valid_id = !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !valid_id {
                return Err(Error::Bad(format!("invalid pane id: {id:?}")));
            }
            validate_split(split.as_deref())?;
        }
        UiAction::RunCommand { name } => {
            if name.is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) {
                return Err(Error::Bad(format!("invalid command name: {name:?}")));
            }
            if matches!(w.writer, Writer::Agent(_)) {
                return Err(Error::Denied("agents cannot run extension commands".into()));
            }
        }
        UiAction::Notice { message } => {
            if message.is_empty()
                || message.len() > MAX_NOTICE_BYTES
                || message.chars().any(char::is_control)
            {
                return Err(Error::Bad("invalid notice message".into()));
            }
        }
    }
    Ok(())
}

fn put_text(out: &mut Vec<u8>, path: &str, hash: Hash, bytes: &[u8]) -> Result<()> {
    #[derive(serde::Serialize)]
    struct Text<'a> {
        path: &'a str,
        hash: Hash,
        text: std::borrow::Cow<'a, str>,
        /// True when bytes that are not valid UTF-8 became U+FFFD, so `text`
        /// does not hash to `hash`.
        lossy: bool,
    }
    let text = String::from_utf8_lossy(bytes);
    put(
        out,
        Text {
            path,
            hash,
            lossy: matches!(text, std::borrow::Cow::Owned(_)),
            text,
        },
    )
}

fn run_op(v: &Vault, agent: Option<String>, op: Op, out: &mut Vec<u8>) -> Result<()> {
    let w = who(&agent, None);
    let filter = w.read_filter(&v.rules)?;
    let parse_hash = |path: &str, s: &str| -> Result<Hash> {
        s.parse().or_else(|_| {
            w.check_access(&v.rules, path)?;
            Err(Error::Bad(format!("bad hash: {s}")))
        })
    };
    match op {
        Op::List { folder } => {
            w.check_seen(&v.rules, folder.trim_matches('/'))?;
            let mut rows = v.index.list(&folder)?;
            if let Some(f) = &filter {
                rows.retain(|r| !f.hides(&r.path));
            }
            #[derive(serde::Serialize)]
            struct Row<'a> {
                path: &'a str,
                size: u64,
                mtime_ns: i64,
            }
            put(
                out,
                Seq(rows.iter().map(|r| Row {
                    path: &r.path,
                    size: r.size,
                    mtime_ns: r.mtime_ns,
                })),
            )
        }
        Op::Read { path } => {
            let (bytes, hash) = v.read(&path, &w)?;
            if let Some(a) = &agent {
                v.record_presence(a, &path, "read", None);
            }
            put_text(out, &path, hash, &bytes)
        }
        Op::Search { query, limit } => {
            let keep = filter.as_ref().map(|f| move |p: &str| !f.hides(p));
            let keep = keep.as_ref().map(|k| k as &dyn Fn(&str) -> bool);
            put(out, v.index.search_where(&v.root, &query, limit, keep)?)
        }
        Op::PurgeVersions { notes } => {
            let notes = notes
                .into_iter()
                .map(|(path, base)| Ok((parse_hash(&path, &base)?, path)))
                .map(|r: Result<_>| r.map(|(base, path)| (path, base)))
                .collect::<Result<_>>()?;
            put(out, json!({"kept": v.purge_versions(notes, &w)?}))
        }
        Op::SealPart { path, base, text } => {
            let hash = v.seal_part(&path, parse_hash(&path, &base)?, &text.0, &w)?;
            put(out, json!({"hash":hash}))
        }
        Op::SealNote { path, base, armor } => {
            let (hash, purge_pending) =
                v.seal_note(&path, parse_hash(&path, &base)?, &armor.0, &w)?;
            put(out, json!({"hash": hash,"purge_pending":purge_pending}))
        }
        Op::Create { path, text, reason } => {
            let outcome = v.create_or_suggest(&path, &text, &who(&agent, reason))?;
            if let Some(a) = &agent {
                v.record_presence(a, &path, "edit", None);
            }
            put_outcome(out, outcome)
        }
        Op::Write {
            path,
            base,
            text,
            reason,
            lossy,
        } => {
            let outcome = v.write_or_suggest(
                &path,
                parse_hash(&path, &base)?,
                &text,
                lossy,
                &who(&agent, reason),
            )?;
            if let Some(a) = &agent {
                v.record_presence(a, &path, "edit", None);
            }
            put_outcome(out, outcome)
        }
        Op::Edit {
            path,
            base,
            old,
            new,
            reason,
        } => {
            let outcome = v.edit_or_suggest(
                &path,
                parse_hash(&path, &base)?,
                &old,
                &new,
                &who(&agent, reason),
            )?;
            if let Some(a) = &agent {
                v.record_presence(a, &path, "edit", None);
            }
            put_outcome(out, outcome)
        }
        Op::Rename {
            from,
            to,
            folder,
            reason,
        } => {
            let who = who(&agent, reason);
            match folder {
                Some(folder) => put(out, v.rename_with_folder(&from, &to, &folder, &who)?),
                None => put_outcome(out, v.rename_or_suggest(&from, &to, &who)?),
            }
        }
        Op::Delete {
            path,
            base,
            with,
            reason,
        } => {
            let base = base.as_deref().map(|s| parse_hash(&path, s)).transpose()?;
            let who = who(&agent, reason);
            match with.is_empty() {
                true => put_outcome(out, v.delete_or_suggest(&path, base, &who)?),
                false => put(out, v.delete_with(&path, base, &with, &who)?),
            }
        }
        Op::Backlinks { path } => {
            w.check_seen(&v.rules, &path)?;
            let mut rows = v.index.backlinks(&path)?;
            if let Some(f) = &filter {
                rows.retain(|r| !f.hides(&r.src));
            }
            put(out, rows)
        }
        Op::Outlinks { path } => {
            w.check_seen(&v.rules, &path)?;
            let mut rows = v.index.outlinks(&path)?;
            if let Some(f) = &filter {
                // The link text is in the readable note; only where it leads is hidden.
                for r in &mut rows {
                    if r.resolved.as_ref().is_some_and(|p| f.hides(p)) {
                        r.resolved = None;
                    }
                }
            }
            put(out, rows)
        }
        Op::Nearby { path, depth } => {
            w.check_seen(&v.rules, &path)?;
            let keep = filter.as_ref().map(|f| move |p: &str| !f.hides(p));
            let keep = keep.as_ref().map(|k| k as &dyn Fn(&str) -> bool);
            put(out, v.index.nearby_where(&path, depth.min(5), keep)?)
        }
        Op::Tags => {
            #[derive(serde::Serialize)]
            struct Tag<'a> {
                tag: &'a str,
                count: u32,
            }
            let tags = match &filter {
                None => v.index.tags()?,
                Some(f) => {
                    let mut tags: Vec<(String, u32)> = Vec::new();
                    for (tag, p) in v.index.tag_paths()? {
                        if f.hides(&p) {
                            continue;
                        }
                        match tags.last_mut() {
                            Some((t, n)) if *t == tag => *n += 1,
                            _ => tags.push((tag, 1)),
                        }
                    }
                    tags
                }
            };
            put(
                out,
                Seq(tags.iter().map(|(tag, count)| Tag { tag, count: *count })),
            )
        }
        Op::Papers => {
            let reads = |p: &str| filter.as_ref().is_none_or(|f| !f.hides(p));
            let finds = |p: &str| reads(p) && filter.as_ref().is_none_or(|f| !f.hides(p));
            put(out, v.papers(&finds, &reads)?)
        }
        Op::CitedBy { key } => {
            let mut rows = v.index.cited_by(&key)?;
            if let Some(f) = &filter {
                rows.retain(|r| !f.hides(&r.src));
            }
            put(out, rows)
        }
        Op::PaperPdf { key } => {
            if matches!(w.writer, Writer::Agent(_)) {
                return Err(Error::Denied("only the app can find a paper's PDF".into()));
            }
            let path = v.paper_pdf(&key)?;
            put(
                out,
                rnote_client::proto::PaperPdfReply {
                    path: path.map(|p| p.to_string_lossy().into_owned()),
                },
            )
        }
        Op::PaperEntries { keys } => {
            if matches!(w.writer, Writer::Agent(_)) {
                return Err(Error::Denied("only the app can read whole entries".into()));
            }
            put(out, v.paper_entries(&keys)?)
        }
        Op::Tasks => {
            let keep = filter.as_ref().map(|f| move |p: &str| !f.hides(p));
            let keep = keep.as_ref().map(|k| k as &dyn Fn(&str) -> bool);
            put(out, v.index.tasks(keep)?)
        }
        Op::History {
            path,
            limit,
            after: None,
        } => put(out, v.history(path.as_deref(), limit, &w)?),
        Op::History {
            path,
            limit,
            after: Some(after),
        } => put(out, v.history_after(path.as_deref(), after, limit, &w)?),
        Op::Rollback { change } => put(out, v.rollback(change, &w)?),
        Op::Snapshot { hash } => put(
            out,
            rnote_client::proto::SnapshotReply {
                text: v.snapshot(&hash, &w)?,
            },
        ),
        Op::Suggestions { path } => put(out, v.suggestions(path.as_deref(), &w)?),
        Op::Reviews => put(out, v.reviews(&w)?),
        Op::AcceptSuggestion { id } => put(out, v.accept_suggestion(id, &w)?),
        Op::RejectSuggestion { id } => {
            v.reject_suggestion(id, &w)?;
            put(out, json!({}))
        }
        Op::Presence => put(out, v.presence(&w)?),
        Op::Caret { path, line } => {
            v.set_caret(path, line, &w)?;
            put(out, json!({}))
        }
        Op::UiCommand { mut action } => {
            validate_ui_action(v, &w, &action)?;
            if let UiAction::ReloadExtensions { by_agent } = &mut action {
                *by_agent |= matches!(w.writer, Writer::Agent(_));
            }
            if let (UiAction::Notice { message }, Some(agent)) = (&mut action, w.agent_name()) {
                message.retain(|c| !rnote_client::is_hidden_char(c));
                message.insert_str(0, &format!("Agent {}: ", rnote_client::agent_label(agent)));
                if message.len() > MAX_NOTICE_BYTES {
                    message.truncate(message.floor_char_boundary(MAX_NOTICE_BYTES - 3));
                    message.push_str("...");
                }
            }
            let delivered = v
                .collab_events
                .send(Event::UiCommand { action })
                .unwrap_or(0);
            put(out, json!({ "ok": true, "delivered": delivered }))
        }
        Op::OpenVault { .. }
        | Op::SecretText { .. }
        | Op::Status
        | Op::Shutdown
        | Op::Subscribe
        | Op::Script { .. }
        | Op::Hello { .. }
        | Op::SettingsRead { .. }
        | Op::SettingsSuggest { .. }
        | Op::SettingsCards
        | Op::SettingsAnswer { .. }
        | Op::Agents => Err(Error::Bad("not a vault request".into())),
    }
}

/// Takes in file events. A folder event covers every file under it, and any
/// event also covers the indexed files under that path, so a folder that is gone
/// or became a file leaves no rows behind.
fn observe_paths(v: &Vault, paths: &BTreeSet<PathBuf>) -> Result<bool> {
    let mut todo = BTreeSet::new();
    for abs in paths {
        let Ok(rel) = abs.strip_prefix(&v.root) else {
            continue;
        };
        let Some(rel) = rel.to_str().filter(|r| !r.is_empty()) else {
            continue;
        };
        if vault::is_ignored(rel) {
            continue;
        }
        if fs::symlink_metadata(abs).is_ok_and(|m| m.is_dir()) {
            if v.index.file(rel)?.is_some() {
                todo.insert(rel.to_string());
            }
            todo.extend(vault::walk(abs).map(|e| format!("{rel}/{}", e.path)));
        } else {
            todo.insert(rel.to_string());
        }
        todo.extend(v.index.list(rel)?.into_iter().map(|r| r.path));
    }
    let mut saw_pdf = false;
    for rel in &todo {
        if rnote_pdf::is_pdf_path(rel) {
            saw_pdf = true;
        }
        v.observe(rel)?;
    }
    Ok(saw_pdf)
}

/// The longest request line; a whole-note write must fit.
const MAX_LINE: u64 = 64 << 20;
/// Buffer capacity a connection keeps between requests; one large request does not pin its memory.
const KEEP_BUF: usize = 1 << 20;

/// Drops the agent of a connection from `agents` when the connection ends.
struct ConnAgent<'a> {
    engine: &'a Arc<Engine>,
    conn: u64,
}

impl ConnAgent<'_> {
    fn left(&self) {
        for slot in self.engine.vaults.lock().unwrap().values() {
            let _ = slot
                .vault
                .collab_events
                .send(Event::AgentLeft { conn: self.conn });
        }
    }

    /// Tells the vaults that `agent` has no connection when none in `a` is its.
    fn gone(&self, agent: &str, a: &HashMap<u64, String>) {
        if !a.values().any(|name| name == agent) {
            for slot in self.engine.vaults.lock().unwrap().values() {
                slot.vault.agent_left(agent);
            }
        }
    }

    fn set(&self, agent: &str) {
        let mut a = self.engine.agents.lock().unwrap();
        if a.get(&self.conn).map(String::as_str) != Some(agent) {
            if let Some(old) = a.insert(self.conn, agent.to_string()) {
                self.left();
                self.gone(&old, &a);
            }
            self.engine.publish_agents(&a);
        }
    }
}

impl Drop for ConnAgent<'_> {
    fn drop(&mut self) {
        let mut a = self.engine.agents.lock().unwrap();
        if let Some(agent) = a.remove(&self.conn) {
            self.left();
            self.gone(&agent, &a);
            self.engine.publish_agents(&a);
        }
    }
}

impl Engine {
    /// A watch of the agent list that has seen the list as it is now, so only a
    /// change after this call wakes it.
    fn watch_agents(&self) -> watch::Receiver<Vec<String>> {
        let mut rx = self.agent_list.subscribe();
        rx.mark_unchanged();
        rx
    }

    /// Called with `agents` locked, so two updates cannot publish out of order.
    fn publish_agents(&self, a: &HashMap<u64, String>) {
        let mut list: Vec<String> = a.values().cloned().collect();
        list.sort();
        list.dedup();
        self.agent_list.send_if_modified(|l| {
            let changed = *l != list;
            *l = list;
            changed
        });
    }
}

/// How long a `subscribe` stream waits after the agents change before it sends
/// the list, so a burst of connects and leaves sends one event.
const AGENTS_QUIET: std::time::Duration = std::time::Duration::from_millis(100);

/// A `subscribe` stream, made before its reply is sent so it misses no record.
struct Stream {
    app: Option<Arc<()>>,
    slot: Arc<Slot>,
    agent: Option<String>,
    rx: tokio::sync::broadcast::Receiver<i64>,
    collab: tokio::sync::broadcast::Receiver<Event>,
    closed: watch::Receiver<bool>,
    agents: watch::Receiver<Vec<String>>,
}

impl Stream {
    fn new(slot: Arc<Slot>, agent: Option<String>, engine: &Engine) -> Stream {
        Stream {
            app: agent.is_none().then(|| slot.relay.apps.clone()),
            rx: slot.vault.history.events(),
            collab: slot.vault.collab_events(),
            closed: slot.closed.subscribe(),
            agents: engine.watch_agents(),
            slot,
            agent,
        }
    }
}

fn filter_collab_event(v: &Vault, who: &Who, ev: Event) -> Option<Event> {
    if matches!(who.writer, Writer::App) {
        return Some(ev);
    }
    let filter = who.read_filter(&v.rules).ok()?;
    match ev {
        Event::SecretRead { .. } | Event::AgentLeft { .. } | Event::SettingsCards { .. } => None,
        Event::Suggestions {
            path,
            mut suggestions,
        } => {
            if let Some(f) = &filter {
                if f.hides(&path) {
                    return None;
                }
                suggestions.retain(|s| !hides_card(f, s));
            }
            Some(Event::Suggestions { path, suggestions })
        }
        Event::Presence { mut presence } => {
            if let Some(f) = filter {
                presence.retain(|p| !f.hides(&p.path));
            }
            Some(Event::Presence { presence })
        }
        Event::UiCommand { action } => {
            let path = match &action {
                UiAction::OpenTab { path, .. } => Some(path.as_str()),
                UiAction::CloseTab { path } => path.as_deref(),
                _ => None,
            };
            let allowed = path.is_none_or(|p| filter.as_ref().is_none_or(|f| !f.hides(p)));
            allowed.then_some(Event::UiCommand { action })
        }
        ev @ (Event::Change { .. } | Event::Lagged | Event::Agents { .. }) => Some(ev),
    }
}

/// Puts the event line for a record read into `line`, or nothing when the
/// record is gone or hidden. A failed read sends `lagged`, so the subscriber
/// reads `history` and its cursor never passes the record.
fn change_line(
    rec: std::result::Result<Result<Option<Record>>, tokio::task::JoinError>,
    line: &mut Vec<u8>,
) {
    if let Ok(Ok(Some(r))) = rec {
        line.extend_from_slice(b"{\"event\":\"change\",\"record\":");
        if serde_json::to_writer(&mut *line, &r).is_ok() {
            line.extend_from_slice(b"}\n");
            return;
        }
    } else if let Ok(Ok(None)) = rec {
        return;
    }
    line.clear();
    line.extend_from_slice(b"{\"event\":\"lagged\"}\n");
}

/// Sends one `Event` line for each final change record that the stream's agent
/// may read, until the client leaves or the vault closes.
async fn stream_events(
    engine: &Engine,
    key: Option<&Hash>,
    st: Stream,
    reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    w: &mut tokio::net::unix::OwnedWriteHalf,
) {
    use tokio::sync::broadcast::error::RecvError;
    let Stream {
        slot: s,
        app: _app,
        agent,
        mut rx,
        mut collab,
        mut closed,
        mut agents,
    } = st;
    let agent_stream = agent.is_some();
    // A key that ended also ends the stream that it opened.
    let known = || match &agent {
        Some(a) => engine.bots.check(a, key).is_ok(),
        None => true,
    };
    let who = who(&agent, None);
    let mut line = Vec::new();
    let mut sink = [0u8; 64];
    while !*closed.borrow_and_update() {
        line.clear();
        tokio::select! {
            r = rx.recv() => match r {
                Ok(id) => {
                    if agent_stream && s.gate_of_agents.ready(&s.script).await.is_err() {
                        break;
                    }
                    let (v, who) = (s.vault.clone(), who.clone());
                    let rec = tokio::task::spawn_blocking(move || -> Result<_> {
                        let Some(r) = v.history.get(id)? else { return Ok(None) };
                        Ok(v.visible(&r, &who)?.then_some(r))
                    })
                    .await;
                    change_line(rec, &mut line);
                    if line.is_empty() {
                        continue;
                    }
                }
                Err(RecvError::Lagged(_)) => line.extend_from_slice(b"{\"event\":\"lagged\"}\n"),
                Err(RecvError::Closed) => break,
            },
            r = collab.recv() => match r {
                Ok(ev) => {
                    if agent_stream && s.gate_of_agents.ready(&s.script).await.is_err() {
                        break;
                    }
                    let Some(ev) = filter_collab_event(&s.vault, &who, ev) else {
                        continue;
                    };
                    if serde_json::to_writer(&mut line, &ev).is_err() {
                        continue;
                    }
                    line.push(b'\n');
                }
                Err(RecvError::Lagged(_)) => line.extend_from_slice(b"{\"event\":\"lagged\"}\n"),
                Err(RecvError::Closed) => break,
            },
            r = closed.changed() => {
                if r.is_err() || *closed.borrow() {
                    break;
                }
                continue;
            }
            r = agents.changed() => {
                if r.is_err() {
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(AGENTS_QUIET) => {}
                    _ = closed.wait_for(|c| *c) => break,
                }
                // Each burst sends the list, even one equal to the last sent: a client
                // may have read the list in between.
                let list = agents.borrow_and_update().clone();
                let ev = Event::Agents { agents: list };
                if serde_json::to_writer(&mut line, &ev).is_err() {
                    continue;
                }
                line.push(b'\n');
            }
            // The client sends nothing on a stream; a read returns only when it leaves.
            n = reader.read(&mut sink) => {
                if matches!(n, Ok(0) | Err(_)) {
                    break;
                }
                continue;
            }
        }
        if !known() {
            break;
        }
        // A client that stops reading must not hold a closed vault open.
        tokio::select! {
            r = w.write_all(&line) => if r.is_err() { break },
            _ = closed.wait_for(|c| *c) => break,
        }
    }
}

async fn serve(engine: Arc<Engine>, stream: UnixStream) {
    use std::io::Write as _;
    let conn = ConnAgent {
        engine: &engine,
        conn: engine.next_conn.fetch_add(1, Ordering::Relaxed),
    };
    let (r, mut w) = stream.into_split();
    let mut reader = BufReader::new(r);
    // The hash of the key that this connection gave.
    let mut key = None;
    let mut agent_role = None;
    // One request line and one reply buffer per connection, reused for every request.
    // The result is serialized straight after the reply header, so it is never copied.
    let mut line = String::new();
    let mut reply = Vec::new();
    loop {
        line.clear();
        reply.clear();
        if line.capacity() > KEEP_BUF {
            line.shrink_to(KEEP_BUF);
        }
        if reply.capacity() > KEEP_BUF {
            reply.shrink_to(KEEP_BUF);
        }
        match (&mut reader).take(MAX_LINE).read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) if !line.ends_with('\n') && line.len() as u64 == MAX_LINE => {
                let _ = w.write_all(b"{\"id\":0,\"error\":{\"kind\":\"bad\",\"message\":\"request too long\"}}\n").await;
                break;
            }
            Ok(_) => {}
        }
        let mut stop = false;
        // A reply that frees no heap does not wake the trimmer.
        let mut quiet = false;
        let mut stream = None;
        let req = serde_json::from_str::<Request>(&line);
        let sensitive = req.as_ref().map_or(true, |r| match &r.op {
            Op::SecretText { .. } => true,
            Op::Read { path } => vault::is_sealed(path),
            _ => false,
        });
        let id = req.as_ref().map_or(0, |r| r.id);
        let _ = write!(reply, "{{\"id\":{id},\"ok\":");
        let outcome = match req {
            Ok(req) => {
                quiet = matches!(req.op, Op::Agents);
                if let Op::Hello { key: given } = &req.op {
                    key = given.as_ref().map(|k| rnote_core::hash(k.as_bytes()));
                }
                let answers = matches!(
                    req.op,
                    Op::Reviews | Op::AcceptSuggestion { .. } | Op::RejectSuggestion { .. }
                );
                let allowed = match &req.agent {
                    _ if *agent_role.get_or_insert(req.agent.is_some()) != req.agent.is_some() => {
                        Err(Error::Denied("the connection cannot change roles".into()))
                    }
                    Some(_) if matches!(req.op, Op::Shutdown) => {
                        Err(Error::Denied("only the app can stop the engine".into()))
                    }
                    Some(a) => match engine.bots.check(a, key.as_ref()) {
                        Ok(false) if answers => {
                            Err(Error::Denied(format!("{a} needs a key to answer")))
                        }
                        Ok(_) => {
                            conn.set(a);
                            Ok(())
                        }
                        Err(why) => Err(Error::Denied(why)),
                    },
                    None => Ok(()),
                };
                stop = allowed.is_ok() && matches!(req.op, Op::Shutdown);
                match req.op {
                    _ if allowed.is_err() => allowed,
                    // The agent is set above, from the request.
                    Op::Hello { .. } => match req.agent {
                        Some(_) => put(&mut reply, json!({})),
                        None => Err(Error::Bad("hello needs an agent".into())),
                    },
                    Op::Subscribe => match engine.slot(req.vault.as_deref()).await {
                        Ok(s) => {
                            stream = Some(Stream::new(s, req.agent, &engine));
                            put(&mut reply, json!({}))
                        }
                        Err(e) => Err(e),
                    },
                    Op::SecretText { .. } if req.agent.is_some() => {
                        Err(Error::Denied("only the app can answer this read".into()))
                    }
                    Op::SecretText { id, text } => match engine.slot(req.vault.as_deref()).await {
                        Ok(s) => s.relay.answer(id, text, &mut reply),
                        Err(e) => Err(e),
                    },
                    Op::Read { path } if req.agent.is_some() && vault::is_sealed(&path) => {
                        conn.read_secret(
                            req.vault.as_deref(),
                            req.agent.unwrap_or_default(),
                            key.is_some(),
                            path,
                            &mut reply,
                        )
                        .await
                    }
                    Op::SettingsRead { .. }
                    | Op::SettingsSuggest { .. }
                    | Op::SettingsCards
                    | Op::SettingsAnswer { .. } => {
                        engine.settings(req, key.is_some(), &mut reply).await
                    }
                    _ => engine.handle(req, &mut reply).await,
                }
            }
            Err(_) => Err(Error::Bad("invalid request".into())),
        };
        if let Err(e) = outcome {
            reply.clear();
            let _ = write!(reply, "{{\"id\":{id},\"error\":");
            let _ = serde_json::to_writer(&mut reply, &ErrorBody::from(&e));
        }
        reply.extend_from_slice(b"}\n");
        let sent = w.write_all(&reply).await;
        if sensitive {
            zeroize::Zeroize::zeroize(&mut line);
            zeroize::Zeroize::zeroize(&mut reply);
        }
        if sent.is_err() {
            break;
        }
        if !quiet {
            engine.worked.notify_one();
        }
        if stop {
            engine.shutdown.notify_one();
        }
        if let Some(st) = stream {
            stream_events(&engine, key.as_ref(), st, &mut reader, &mut w).await;
            break;
        }
    }
    // The buffers go now, also when the client left before its reply.
    engine.worked.notify_one();
}

/// How long the engine must be quiet before it returns freed heap pages.
#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
const QUIET: std::time::Duration = std::time::Duration::from_secs(2);

/// Returns freed heap pages to the OS after each burst of work. Allocators keep
/// them cached otherwise, which holds RSS at the peak of the last scan or search.
/// It sleeps on `worked`, so an idle engine never wakes for it.
#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
async fn trimmer(engine: Arc<Engine>) {
    loop {
        engine.worked.notified().await;
        while tokio::time::timeout(QUIET, engine.worked.notified())
            .await
            .is_ok()
        {}
        let _ = tokio::task::spawn_blocking(rnote_client::trim_memory).await;
    }
}

/// Runs the engine until a `shutdown` request or SIGTERM.
pub async fn run() -> io::Result<()> {
    serve_vaults(None).await
}

/// Starts the engine or its helper. Tests supply a private data folder for every move.
pub fn start(test_data: Option<&Path>) {
    #[cfg(target_os = "macos")]
    rnote_client::no_large_cache("rnote-engine");
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        None => {}
        #[cfg(all(target_os = "macos", not(test)))]
        Some(role) if role == "trash" && test_data.is_none() => {
            return crate::write::trash::trash_helper();
        }
        Some(role) if role == "check-config" => rnote_ext::program::check_config(),
        Some(role) if role == "check-scripts" => rnote_ext::program::check_scripts(),
        Some(role) if role == "check-types" => rnote_ext::program::check_types(args),
        Some(role) if role == "latest" => rnote_ext::program::latest(args),
        Some(role) if role == "password" => rnote_ext::program::password(args),
        Some(role) if role == "update" => rnote_ext::program::update(args),
        Some(role) if role == "script" => rnote_ext::program::main(args),
        Some(_) => {
            eprintln!("usage: rnote-engine");
            std::process::exit(2);
        }
    }
    let rt = tokio::runtime::Runtime::new().expect("start the tokio runtime");
    if let Err(e) = rt.block_on(async {
        let trash = test_data.map(crate::write::trash::temporary).transpose()?;
        serve_vaults(trash).await
    }) {
        eprintln!("rnote-engine: {e}");
        std::process::exit(1);
    }
}

/// Ends once the app is gone, for an engine that a killed app must not leave behind.
async fn app_gone() {
    let app = std::env::var(rnote_client::client::END_WITH_APP).ok();
    let Some(app) = app.and_then(|id| id.parse::<u32>().ok()) else {
        return std::future::pending().await;
    };
    // The new parent is not always process 1: systemd takes the orphans of a desktop session.
    while std::os::unix::process::parent_id() == app {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

async fn serve_vaults(trash: Option<crate::write::trash::Mover>) -> io::Result<()> {
    let rt = registry::ensure_runtime_dir()?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(rt.join("engine.lock"))?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "another engine is running",
        ));
    }
    let sock = registry::socket_path(&rt);
    // Only the lock holder gets here, so a socket file left now is from a dead engine.
    let _ = fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600))?;

    let engine = Engine::with_trash(registry::data_dir(), trash)?;
    #[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
    tokio::spawn(trimmer(engine.clone()));
    engine.open_registered().await;
    let me = unsafe { libc::geteuid() };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        tokio::select! {
            conn = listener.accept() => {
                let Ok((stream, _)) = conn else { continue };
                if stream.peer_cred().map(|c| c.uid()).ok() != Some(me) {
                    continue;
                }
                tokio::spawn(serve(engine.clone(), stream));
            }
            _ = engine.shutdown.notified() => break,
            _ = term.recv() => break,
            () = app_gone() => break,
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    // No vault opens from here on, and every admitted piece of work ends before
    // the socket and the lock go.
    let _one = engine.starting.lock().await;
    engine.stopping.store(true, Ordering::Release);
    let slots: Vec<Arc<Slot>> = engine.vaults.lock().unwrap().values().cloned().collect();
    for s in slots {
        s.close().await;
    }
    let _ = fs::remove_file(&sock);
    drop(lock);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn watched_vault(dir: &Path) -> (Arc<Engine>, Arc<Slot>, String) {
        use tokio::time::{Duration, timeout};
        let root = dir.join("vault");
        fs::create_dir(&root).unwrap();
        let e = Engine::new(dir.join("data")).unwrap();
        let (name, entry) = e.registry.lock().unwrap().open(&root).unwrap();
        let s = e.start_locked(name.clone(), entry).await.unwrap();
        let wait = Duration::from_secs(5);
        timeout(wait, async {
            while !s.hashed.load(Ordering::Acquire) {
                e.worked.notified().await;
            }
        })
        .await
        .unwrap();
        (e, s, name)
    }

    async fn hold_writer(
        vault: Arc<Vault>,
    ) -> (std::sync::mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
        use tokio::time::Duration;
        let (locked, ready) = tokio::sync::oneshot::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let writer = tokio::task::spawn_blocking(move || {
            let _guard = vault.lock();
            locked.send(()).unwrap();
            waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        ready.await.unwrap();
        (release, writer)
    }

    #[tokio::test]
    async fn a_subscriber_reads_a_published_change_while_the_writer_is_busy() {
        use tokio::time::{Duration, timeout};
        let dir = tempfile::tempdir().unwrap();
        let (e, s, _) = watched_vault(dir.path()).await;
        let stream = Stream::new(s.clone(), None, &e);
        s.vault.create("saved.md", b"done", &Who::app()).unwrap();
        let (release, writer) = hold_writer(s.vault.clone()).await;
        let (client, server) = UnixStream::pair().unwrap();
        let (r, mut w) = server.into_split();
        let task = tokio::spawn(async move {
            stream_events(&e, None, stream, &mut BufReader::new(r), &mut w).await;
        });
        let mut input = BufReader::new(client);
        let mut line = String::new();
        let received = timeout(Duration::from_secs(2), input.read_line(&mut line)).await;
        release.send(()).unwrap();
        writer.await.unwrap();
        received.unwrap().unwrap();
        assert!(line.contains("saved.md"), "{line}");
        drop(input);
        task.await.unwrap();
        s.close().await;
    }

    #[tokio::test]
    async fn a_vault_whose_last_start_did_not_end_waits_for_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let mut names = Vec::new();
        {
            let e = Engine::new(data.clone()).unwrap();
            for name in ["good", "bad", "away"] {
                let root = dir.path().join(name);
                fs::create_dir(&root).unwrap();
                fs::write(root.join("a.md"), name).unwrap();
                let (name, entry) = e.registry.lock().unwrap().open(&root).unwrap();
                fs::create_dir_all(data.join(&entry.id)).unwrap();
                names.push((name, StartMark::path(&data, &entry.id)));
            }
        }
        let [(good, _), (bad, mark), (away, _)] = &names[..] else {
            panic!()
        };
        fs::write(mark, "").unwrap();
        fs::rename(dir.path().join("away"), dir.path().join("gone")).unwrap();
        let e = Engine::new(data).unwrap();
        e.open_registered().await;
        assert!(e.started(good).is_some() && e.started(bad).is_none());
        let mut status = Vec::new();
        let ask: Request = serde_json::from_value(json!({ "id": 1, "op": "status" })).unwrap();
        e.handle(ask, &mut status).await.unwrap();
        let status: Value = serde_json::from_slice(&status).unwrap();
        assert_eq!(status["vaults"].as_array().unwrap().len(), 2);
        let s = e.slot(Some(bad)).await.unwrap();
        assert!(s.vault.index.file("a.md").unwrap().is_some());
        while mark.exists() {
            e.worked.notified().await;
        }
        assert!(e.slot(Some(away)).await.is_err());
        fs::rename(dir.path().join("gone"), dir.path().join("away")).unwrap();
        e.slot(Some(away)).await.unwrap().close().await;
        assert!(matches!(
            e.slot(Some("none")).await,
            Err(Error::NotFound(_))
        ));
        s.close().await;
        e.started(good).unwrap().close().await;
    }

    async fn start_resume(
        e: Arc<Engine>,
        s: &Slot,
        name: String,
    ) -> tokio::task::JoinHandle<Result<Arc<Slot>>> {
        use tokio::time::{Duration, timeout};
        let first = tokio::spawn(async move { e.slot(Some(&name)).await });
        let wait = Duration::from_secs(5);
        timeout(wait, async {
            while s.watcher.try_lock().is_ok() && !first.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        first
    }

    #[tokio::test]
    async fn close_leaves_the_runtime_free_to_finish_a_resume() {
        use tokio::time::{Duration, timeout};
        let dir = tempfile::tempdir().unwrap();
        let (e, s, name) = watched_vault(dir.path()).await;
        let (release, writer) = hold_writer(s.vault.clone()).await;
        s.rewatch.fetch_add(1, Ordering::AcqRel);
        let request = start_resume(e, &s, name).await;
        s.rewatch.fetch_add(1, Ordering::AcqRel);
        let close = s.close();
        tokio::pin!(close);
        assert!(
            timeout(Duration::from_millis(100), &mut close)
                .await
                .is_err()
        );
        release.send(()).unwrap();
        writer.await.unwrap();
        request.await.unwrap().unwrap();
        let lost = s.rewatch.load(Ordering::Acquire);
        assert_ne!(lost, 0, "a watch lost during the scan needs another resume");
        timeout(Duration::from_secs(5), close).await.unwrap();
    }

    #[tokio::test]
    async fn requests_wait_for_the_scan_and_retry_a_failed_scan_on_return() {
        use tokio::time::{Duration, timeout};
        let dir = tempfile::tempdir().unwrap();
        let (e, s, name) = watched_vault(dir.path()).await;
        let root = &s.vault.root;
        s.watcher
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .unwatch(root)
            .unwrap();
        fs::write(root.join("offline.md"), "while away").unwrap();
        let db = rusqlite::Connection::open(e.data.join(&s.vault_id).join("index.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER stuck BEFORE INSERT ON files BEGIN SELECT RAISE(ABORT, 'stuck'); END",
        )
        .unwrap();
        s.rewatch.fetch_add(1, Ordering::AcqRel);
        assert!(matches!(e.slot(Some(&name)).await, Err(Error::Sql(_))));
        assert_ne!(s.rewatch.load(Ordering::Acquire), 0);
        db.execute_batch("DROP TRIGGER stuck").unwrap();
        let (release, writer) = hold_writer(s.vault.clone()).await;
        let first = start_resume(e.clone(), &s, name.clone()).await;
        let second = e.slot(Some(&name));
        tokio::pin!(second);
        assert!(
            timeout(Duration::from_millis(100), &mut second)
                .await
                .is_err()
        );
        release.send(()).unwrap();
        writer.await.unwrap();
        first.await.unwrap().unwrap();
        second.await.unwrap();
        assert_eq!(s.rewatch.load(Ordering::Acquire), 0);
        assert!(s.vault.index.file("offline.md").unwrap().is_some());
        timeout(Duration::from_secs(5), s.close()).await.unwrap();
    }

    #[tokio::test]
    async fn a_file_event_can_resume_the_watch_without_a_request() {
        use tokio::time::{Duration, timeout};
        let dir = tempfile::tempdir().unwrap();
        let (e, s, _) = watched_vault(dir.path()).await;
        let root = &s.vault.root;
        {
            let mut guard = s.watcher.lock().unwrap();
            let watcher = guard.as_mut().unwrap();
            watcher.unwatch(root).unwrap();
            s.vault.create("seed.md", b"seed", &Who::app()).unwrap();
            fs::write(root.join("missed.md"), "while away").unwrap();
            watcher
                .watch(root, notify::RecursiveMode::Recursive)
                .unwrap();
        }
        let mut events = s.vault.history.events();
        s.rewatch.fetch_add(1, Ordering::AcqRel);
        fs::write(root.join("wake.md"), "back").unwrap();
        let wait = Duration::from_secs(5);
        timeout(wait, async {
            while s.rewatch.load(Ordering::Acquire) != 0 {
                e.worked.notified().await;
            }
        })
        .await
        .expect("the event did not resume the watch");
        let mut paths = BTreeSet::new();
        while let Ok(id) = events.try_recv() {
            paths.insert(s.vault.history.get(id).unwrap().unwrap().path);
        }
        assert_eq!(
            paths,
            BTreeSet::from(["missed.md".into(), "wake.md".into()])
        );
        timeout(wait, s.close()).await.unwrap();
    }

    #[tokio::test]
    async fn a_request_after_the_vault_returns_restores_file_events() {
        use tokio::time::{Duration, timeout};
        let dir = tempfile::tempdir().unwrap();
        let (e, s, name) = watched_vault(dir.path()).await;
        let root = dir.path().join("vault");
        let away = dir.path().join("away");
        let wait = Duration::from_secs(5);
        fs::rename(&root, &away).unwrap();
        timeout(wait, async {
            while e.slot(Some(&name)).await.is_ok() {
                e.worked.notified().await;
            }
        })
        .await
        .expect("the watch missed the removal of the vault");
        fs::create_dir(&root).unwrap();
        assert!(matches!(e.slot(Some(&name)).await, Err(Error::NotFound(_))));
        fs::remove_dir(&root).unwrap();
        fs::write(away.join("offline.md"), "while away").unwrap();
        {
            let mut guard = s.watcher.lock().unwrap();
            fs::rename(&away, &root).unwrap();
            // Linux drops the watch on unmount.
            let _ = guard.as_mut().unwrap().unwatch(&s.vault.root);
        }
        e.slot(Some(&name)).await.unwrap();
        assert!(s.vault.index.file("offline.md").unwrap().is_some());
        let mut events = s.vault.history.events();
        fs::write(root.join("later.md"), "after return").unwrap();
        timeout(wait, async {
            while s.vault.index.file("later.md").unwrap().is_none() {
                events.recv().await.unwrap();
            }
        })
        .await
        .expect("the watch never resumed");
        s.close().await;
    }

    #[test]
    fn a_folder_event_removes_the_note_it_replaced() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let v = Vault::open_for_test(root.path(), data.path()).unwrap();
        let path = root.path().join("Draft.md");
        fs::write(&path, "needle [[Target]]").unwrap();
        fs::write(root.path().join("Target.md"), "target").unwrap();
        v.pass_quick().unwrap();
        assert_eq!(v.index.backlinks("Target.md").unwrap().len(), 1);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        observe_paths(&v, &BTreeSet::from([path])).unwrap();
        assert!(v.index.file("Draft.md").unwrap().is_none());
        assert!(v.index.backlinks("Target.md").unwrap().is_empty());
        assert!(v.index.search(&v.root, "needle", 5).unwrap().is_empty());
        assert_eq!(
            v.history.last_at("Draft.md").unwrap().unwrap().kind,
            crate::history::Kind::Delete
        );
    }

    #[test]
    fn a_failed_record_read_sends_lagged() {
        let mut line = Vec::new();
        change_line(Ok(Err(Error::Bad("db".into()))), &mut line);
        assert_eq!(line, b"{\"event\":\"lagged\"}\n");
        line.clear();
        change_line(Ok(Ok(None)), &mut line);
        assert!(line.is_empty(), "a hidden or gone record sends nothing");
    }

    #[test]
    fn a_stream_sends_an_agents_change_made_after_its_reply() {
        let dir = tempfile::tempdir().unwrap();
        let e = Engine::new(dir.path().to_path_buf()).unwrap();
        let mut rx = e.watch_agents();
        assert!(!rx.has_changed().unwrap(), "an idle stream does not wake");
        e.publish_agents(&HashMap::from([(1, "a".to_string())]));
        assert!(
            rx.has_changed().unwrap(),
            "a change before the stream starts still wakes it"
        );
        assert_eq!(*rx.borrow_and_update(), ["a"]);
    }

    #[test]
    fn agents_never_receive_secret_requests() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let v = Vault::open(root.path(), data.path()).unwrap();
        let event = Event::SecretRead {
            id: "read".into(),
            conn: 1,
            agent: "reader".into(),
            keyed: false,
            path: "a.md.enc".into(),
        };
        assert!(filter_collab_event(&v, &Who::agent("reader", None), event.clone()).is_none());
        assert!(filter_collab_event(&v, &Who::app(), event).is_some());
        let cards = Event::SettingsCards { cards: vec![] };
        assert!(filter_collab_event(&v, &Who::agent("reader", None), cards.clone()).is_none());
        assert!(filter_collab_event(&v, &Who::app(), cards).is_some());
    }

    #[test]
    fn filter_collab_event_fails_closed_when_rules_invalid() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let v = Vault::open(root.path(), data.path()).unwrap();
        v.rules.set(Err("the config did not load".into()));

        let presence_ev = Event::Presence {
            presence: vec![rnote_client::proto::Presence {
                agent: "other".into(),
                path: "secret.md".into(),
                kind: "read".into(),
                line: None,
                time_ms: 1,
                left: false,
            }],
        };
        let suggestions_ev = Event::Suggestions {
            path: "secret.md".into(),
            suggestions: vec![],
        };

        let bot = Who::agent("bot", None);
        assert!(filter_collab_event(&v, &bot, presence_ev.clone()).is_none());
        assert!(filter_collab_event(&v, &bot, suggestions_ev.clone()).is_none());
        assert!(filter_collab_event(&v, &Who::app(), presence_ev).is_some());
        assert!(filter_collab_event(&v, &Who::app(), suggestions_ev).is_some());
    }
}
