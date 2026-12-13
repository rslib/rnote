//! The engine process: the lock, the socket, the open vaults, their file watch
//! and their start passes, in the design's start order.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use notify::Watcher;
use rnote_core::Hash;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, mpsc, watch};

use crate::history::Writer;
use crate::proto::{ErrorBody, Op, Request};
use crate::registry::{self, Entry, Registry};
use crate::write::{Vault, Who};
use crate::{Error, Result, vault};

/// Threads for the hash pass, kept low so the pass never slows a reply.
const HASH_THREADS: usize = 2;

struct Slot {
    vault: Arc<Vault>,
    /// True once the quick pass ends; requests wait for it.
    ready: watch::Sender<bool>,
    /// True once the hash pass ends; until then the engine is not idle.
    hashed: AtomicBool,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
}

pub struct Engine {
    data: PathBuf,
    registry: Mutex<Registry>,
    vaults: Mutex<HashMap<String, Arc<Slot>>>,
    hash_pool: Arc<rayon::ThreadPool>,
    shutdown: Notify,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::Io(io::Error::other(e.to_string())))?
}

impl Engine {
    pub fn new(data: PathBuf) -> io::Result<Arc<Engine>> {
        let registry = Registry::load(&data)?;
        let hash_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(HASH_THREADS)
            .thread_name(|i| format!("rnote-hash-{i}"))
            .build()
            .map_err(io::Error::other)?;
        Ok(Arc::new(Engine {
            data,
            registry: Mutex::new(registry),
            vaults: Mutex::new(HashMap::new()),
            hash_pool: Arc::new(hash_pool),
            shutdown: Notify::new(),
        }))
    }

    /// Opens every vault in `vaults.toml`. Each one runs its start in the background.
    pub async fn open_registered(self: &Arc<Self>) {
        let entries: Vec<(String, Entry)> = {
            let r = self.registry.lock().unwrap();
            r.vaults().map(|(n, e)| (n.clone(), e.clone())).collect()
        };
        for (name, entry) in entries {
            if entry.path.is_dir()
                && let Err(e) = self.start(name.clone(), entry).await
            {
                eprintln!("rnote-engine: vault {name}: {e}");
            }
        }
    }

    /// Opens a vault and runs its start in the background: watch (held), recovery,
    /// quick pass, then the held events, then the hash pass.
    async fn start(self: &Arc<Self>, name: String, entry: Entry) -> Result<Arc<Slot>> {
        if let Some(s) = self.vaults.lock().unwrap().get(&name)
            && s.vault.root == entry.path
        {
            return Ok(s.clone());
        }
        let data = self.data.join(&entry.id);
        let root = entry.path.clone();
        let v = Arc::new(blocking(move || Vault::open(&root, &data)).await?);
        let (tx, rx) = mpsc::unbounded_channel::<Vec<PathBuf>>();
        let mut w = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            if let Ok(ev) = ev
                && !ev.kind.is_access()
            {
                let _ = tx.send(ev.paths);
            }
        })
        .map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        w.watch(&v.root, notify::RecursiveMode::Recursive)
            .map_err(|e| Error::Io(io::Error::other(e.to_string())))?;
        let slot = Arc::new(Slot {
            vault: v,
            ready: watch::Sender::new(false),
            hashed: AtomicBool::new(false),
            watcher: Mutex::new(Some(w)),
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
            }
        });
        Ok(slot)
    }

    async fn run_start(
        &self,
        s: &Arc<Slot>,
        mut rx: mpsc::UnboundedReceiver<Vec<PathBuf>>,
    ) -> Result<()> {
        let v = s.vault.clone();
        let same = blocking(move || {
            v.recover()?;
            v.pass_quick()
        })
        .await?;
        s.ready.send_replace(true);
        let v = s.vault.clone();
        let pool = self.hash_pool.clone();
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let r = v.pass_hash(&same, &pool);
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
                }
                paths = rx.recv() => {
                    let Some(paths) = paths else { break };
                    let mut all: BTreeSet<PathBuf> = paths.into_iter().collect();
                    while let Ok(more) = rx.try_recv() {
                        all.extend(more);
                    }
                    let v = s.vault.clone();
                    if let Err(e) = blocking(move || observe_paths(&v, &all)).await {
                        eprintln!("rnote-engine: watch: {e}");
                    }
                }
            }
        }
        Ok(())
    }

    async fn slot(&self, name: Option<&str>) -> Result<Arc<Slot>> {
        let name = name.ok_or_else(|| Error::Bad("the request names no vault".into()))?;
        let s = self
            .vaults
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("vault {name}")))?;
        let mut rx = s.ready.subscribe();
        let _ = rx.wait_for(|r| *r).await;
        Ok(s)
    }

    /// Runs one request and writes its result as JSON into `out`.
    pub async fn handle(self: &Arc<Self>, req: Request, out: &mut Vec<u8>) -> Result<()> {
        match req.op {
            Op::OpenVault { path } => {
                let (name, entry) = {
                    let mut r = self.registry.lock().unwrap();
                    r.open(Path::new(&path))?
                };
                self.start(name.clone(), entry.clone()).await?;
                self.slot(Some(&name)).await?;
                put(
                    out,
                    json!({ "name": name, "id": entry.id, "path": entry.path }),
                )
            }
            Op::Status => {
                let vaults = self.vaults.lock().unwrap();
                let list: Vec<Value> = vaults
                    .iter()
                    .map(|(n, s)| {
                        json!({
                            "name": n,
                            "path": s.vault.root,
                            "ready": *s.ready.borrow(),
                            "hashed": s.hashed.load(Ordering::Acquire),
                        })
                    })
                    .collect();
                put(out, json!({ "pid": std::process::id(), "vaults": list }))
            }
            Op::Shutdown => put(out, json!({})),
            op => {
                let s = self.slot(req.vault.as_deref()).await?;
                let agent = req.agent;
                let mut buf = std::mem::take(out);
                let (buf, r) = tokio::task::spawn_blocking(move || {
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

fn parse_hash(s: &str) -> Result<Hash> {
    s.parse().map_err(|_| Error::Bad(format!("bad hash: {s}")))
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

fn run_op(v: &Vault, agent: Option<String>, op: Op, out: &mut Vec<u8>) -> Result<()> {
    use crate::rules::Action;
    let w = who(&agent, None);
    match op {
        Op::List { folder } => {
            w.check(&v.rules, folder.trim_matches('/'), Action::Read)?;
            let rows = v.index.list(&folder)?;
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
            #[derive(serde::Serialize)]
            struct Text<'a> {
                path: &'a str,
                hash: Hash,
                text: std::borrow::Cow<'a, str>,
            }
            put(
                out,
                Text {
                    path: &path,
                    hash,
                    text: String::from_utf8_lossy(&bytes),
                },
            )
        }
        Op::Search { query, limit } => {
            w.check(&v.rules, "", Action::Search)?;
            put(out, v.index.search(&v.root, &query, limit)?)
        }
        Op::Create { path, text, reason } => {
            put(out, v.create(&path, text.as_bytes(), &who(&agent, reason))?)
        }
        Op::Write {
            path,
            base,
            text,
            reason,
        } => put(
            out,
            v.write(
                &path,
                parse_hash(&base)?,
                text.as_bytes(),
                &who(&agent, reason),
            )?,
        ),
        Op::Edit {
            path,
            base,
            old,
            new,
            reason,
        } => put(
            out,
            v.edit(&path, parse_hash(&base)?, &old, &new, &who(&agent, reason))?,
        ),
        Op::Rename { from, to, reason } => put(out, v.rename(&from, &to, &who(&agent, reason))?),
        Op::Delete { path, base, reason } => {
            let base = base.as_deref().map(parse_hash).transpose()?;
            put(out, v.delete(&path, base, &who(&agent, reason))?)
        }
        Op::Backlinks { path } => {
            w.check(&v.rules, &path, Action::Read)?;
            put(out, v.index.backlinks(&path)?)
        }
        Op::Outlinks { path } => {
            w.check(&v.rules, &path, Action::Read)?;
            put(out, v.index.outlinks(&path)?)
        }
        Op::Nearby { path, depth } => {
            w.check(&v.rules, &path, Action::Read)?;
            put(out, v.index.nearby(&path, depth.min(5))?)
        }
        Op::Tags => {
            #[derive(serde::Serialize)]
            struct Tag<'a> {
                tag: &'a str,
                count: u32,
            }
            let tags = v.index.tags()?;
            put(
                out,
                Seq(tags.iter().map(|(tag, count)| Tag { tag, count: *count })),
            )
        }
        Op::History { path, limit } => put(out, v.history(path.as_deref(), limit, &w)?),
        Op::Rollback { change } => put(out, v.rollback(change, &w)?),
        Op::OpenVault { .. } | Op::Status | Op::Shutdown => {
            Err(Error::Bad("not a vault request".into()))
        }
    }
}

/// Takes in file events. A folder event covers every file under it, and a path
/// that is gone also covers the indexed files that were under it.
fn observe_paths(v: &Vault, paths: &BTreeSet<PathBuf>) -> Result<()> {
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
        let meta = fs::symlink_metadata(abs);
        if meta.as_ref().is_ok_and(|m| m.is_dir()) {
            for e in vault::walk(abs) {
                v.observe(&format!("{rel}/{}", e.path))?;
            }
        } else {
            v.observe(rel)?;
        }
        if meta.is_err() {
            for row in v.index.list(rel)? {
                v.observe(&row.path)?;
            }
        }
    }
    Ok(())
}

async fn serve(engine: Arc<Engine>, stream: UnixStream) {
    use std::io::Write as _;
    let (r, mut w) = stream.into_split();
    let mut reader = BufReader::new(r);
    // One request line, one result and one reply buffer per connection, reused for every request.
    let mut line = String::new();
    let mut result = Vec::new();
    let mut reply = Vec::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        reply.clear();
        result.clear();
        let mut stop = false;
        let (id, outcome) = match serde_json::from_str::<Request>(&line) {
            Ok(req) => {
                stop = matches!(req.op, Op::Shutdown);
                (req.id, engine.handle(req, &mut result).await)
            }
            Err(e) => (0, Err(Error::Bad(format!("bad request: {e}")))),
        };
        let _ = write!(reply, "{{\"id\":{id},");
        match outcome {
            Ok(()) => {
                reply.extend_from_slice(b"\"ok\":");
                reply.extend_from_slice(&result);
            }
            Err(e) => {
                reply.extend_from_slice(b"\"error\":");
                let _ = serde_json::to_writer(&mut reply, &ErrorBody::from(&e));
            }
        }
        reply.extend_from_slice(b"}\n");
        if w.write_all(&reply).await.is_err() {
            break;
        }
        if stop {
            engine.shutdown.notify_one();
        }
    }
}

/// Runs the engine until a `shutdown` request or SIGTERM.
pub async fn run() -> io::Result<()> {
    let rt = registry::runtime_dir();
    fs::create_dir_all(&rt)?;
    fs::set_permissions(&rt, fs::Permissions::from_mode(0o700))?;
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

    let engine = Engine::new(registry::data_dir())?;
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
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    for s in engine.vaults.lock().unwrap().values() {
        s.watcher.lock().unwrap().take();
    }
    let _ = fs::remove_file(&sock);
    drop(lock);
    Ok(())
}
