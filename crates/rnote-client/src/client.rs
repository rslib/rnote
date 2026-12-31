//! A client of the engine socket, for `rnote-mcp`, the benchmark and tests.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

use crate::paths::{ensure_runtime_dir, socket_path};
use crate::proto::{ErrorBody, Event, Op, PROTOCOL_VERSION, Response, StatusReply};

/// Buffer capacity kept between calls, so one large note does not pin its memory.
const KEEP_BUF: usize = 64 * 1024;

/// How long a starter waits for a new engine's socket before one last try.
const SPAWN_WAIT: Duration = Duration::from_secs(5);

/// How long a starter waits for a stale engine to leave before it gives up.
const STOP_WAIT: Duration = SPAWN_WAIT;

/// The oldest package whose engine this process takes. It is 0 after this process started
/// an engine, so an old `rnote-engine` on the disk is not started again and again.
static OLDEST: LazyLock<AtomicU64> = LazyLock::new(|| AtomicU64::new(crate::release::time()));

/// How long a starter waits for `Status` or `Shutdown` on an existing engine.
const HANDSHAKE_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// The request did not reach the engine, so sending it again on a new
    /// connection cannot apply it twice.
    #[error("engine connection: {0}")]
    Unsent(io::Error),
    /// The connection failed after the request went out; it may have been applied.
    #[error("engine connection: {0}")]
    Io(#[from] io::Error),
    #[error("{}", .0.message)]
    Engine(ErrorBody),
}

/// One connection. The request and reply buffers are kept and reused for every call.
pub struct Client {
    r: BufReader<OwnedReadHalf>,
    w: OwnedWriteHalf,
    next: u64,
    req: Vec<u8>,
    reply: String,
}

/// The wire form of `proto::Request`, borrowed so a call copies nothing before it is serialized.
#[derive(Serialize)]
struct Req<'a> {
    id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    vault: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<&'a str>,
    #[serde(flatten)]
    op: &'a Op,
}

/// The process ID of the app in this variable makes the engine that it starts end with it.
pub const END_WITH_APP: &str = "RNOTE_ENGINE_WITH_APP";

/// The program of the engine, which also checks scripts.
pub fn engine_exe() -> PathBuf {
    program("RNOTE_ENGINE", "rnote-engine")
}

/// The binary `name`: the path in the variable `var`, else next to this program, else on `PATH`.
pub fn program(var: &str, name: &str) -> PathBuf {
    if let Some(p) = std::env::var_os(var) {
        return p.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| beside(&exe, name))
        .unwrap_or_else(|| name.into())
}

/// The file `name` next to `exe`, or next to the file that `exe` links to.
fn beside(exe: &Path, name: &str) -> Option<PathBuf> {
    let real = exe.canonicalize().ok();
    [Some(exe), real.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(|exe| Some(crate::install::folder_of(exe)?.join(name)))
        .find(|path| path.is_file())
}

fn spawn_engine() -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let rt = ensure_runtime_dir()?;
    let log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(rt.join("engine.log"))?;
    std::process::Command::new(engine_exe())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()?;
    Ok(())
}

impl Client {
    /// Connects to the engine of this user, after checking its runtime folder.
    pub async fn connect() -> io::Result<Client> {
        Self::connect_to(&socket_path(&ensure_runtime_dir()?)).await
    }

    /// Connects to the engine socket at `sock`. The engine must run as this user.
    pub async fn connect_to(sock: &std::path::Path) -> io::Result<Client> {
        let s = UnixStream::connect(sock).await?;
        if s.peer_cred()?.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the engine socket belongs to another user",
            ));
        }
        let (r, w) = s.into_split();
        Ok(Client {
            r: BufReader::new(r),
            w,
            next: 1,
            req: Vec::new(),
            reply: String::new(),
        })
    }

    /// Connects, starting the engine when none answers: waits up to 5 s for its
    /// socket, then tries once more. An engine with an older protocol, or of an older
    /// package than this program, is asked to stop and is replaced, once.
    pub async fn connect_or_spawn() -> io::Result<Client> {
        let sock = socket_path(&ensure_runtime_dir()?);
        Self::connect_or_spawn_at(&sock, &OLDEST, spawn_engine).await
    }

    /// Like `connect_or_spawn` for the socket `sock` and engines of the time `oldest` or
    /// later, starting an engine with `spawn`.
    pub async fn connect_or_spawn_at(
        sock: &Path,
        oldest: &AtomicU64,
        spawn: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<Client> {
        let time = oldest.load(Ordering::Relaxed);
        let is_new = |s: &StatusReply| s.protocol >= PROTOCOL_VERSION && s.time >= time;
        if let Ok(mut c) = Self::connect_to(sock).await {
            let status = tokio::time::timeout(HANDSHAKE_WAIT, c.status())
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "engine status timed out")
                })??;
            if is_new(&status) {
                return Ok(c);
            }
            let _ = tokio::time::timeout(HANDSHAKE_WAIT, c.call(None, None, &Op::Shutdown)).await;
            drop(c);
            let until = Instant::now() + STOP_WAIT;
            loop {
                let is_late = Instant::now() >= until;
                match Self::connect_to(sock).await {
                    Err(_) => break,
                    Ok(mut live) => {
                        if let Ok(Ok(status)) =
                            tokio::time::timeout(HANDSHAKE_WAIT, live.status()).await
                            // An engine that only comes from an older package still works.
                            && (is_new(&status) || is_late && status.protocol >= PROTOCOL_VERSION)
                        {
                            return Ok(live);
                        }
                        drop(live);
                    }
                }
                if is_late {
                    return Err(io::Error::other(
                        "an older engine is running and did not stop",
                    ));
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
        spawn()?;
        oldest.store(0, Ordering::Relaxed);
        let until = Instant::now() + SPAWN_WAIT;
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(25)).await;
            if let Ok(c) = Self::connect_to(sock).await {
                return Ok(c);
            }
        }
        Self::connect_to(sock).await
    }

    async fn status(&mut self) -> io::Result<StatusReply> {
        self.call_as(None, None, &Op::Status)
            .await
            .map_err(io::Error::other)
    }

    /// Sends one request and returns the raw JSON text of its result. The text
    /// borrows the client's reply buffer until the next call.
    pub async fn call(
        &mut self,
        vault: Option<&str>,
        agent: Option<&str>,
        op: &Op,
    ) -> Result<&str, CallError> {
        let id = self.next;
        self.next += 1;
        self.req.clear();
        self.req.shrink_to(KEEP_BUF);
        self.reply.clear();
        self.reply.shrink_to(KEEP_BUF);
        let req = Req {
            id,
            vault,
            agent,
            op,
        };
        serde_json::to_writer(&mut self.req, &req).map_err(io::Error::other)?;
        self.req.push(b'\n');
        let sent = self.w.write_all(&self.req).await;
        if matches!(op, Op::SecretText { .. }) {
            zeroize::Zeroize::zeroize(&mut self.req);
        }
        sent.map_err(CallError::Unsent)?;
        if self.r.read_line(&mut self.reply).await? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the engine closed the connection",
            )
            .into());
        }
        let resp: Response = serde_json::from_str(&self.reply).map_err(io::Error::other)?;
        if resp.id != id {
            return Err(io::Error::other(format!("reply {} for request {id}", resp.id)).into());
        }
        match (resp.ok, resp.error) {
            (_, Some(e)) => Err(CallError::Engine(e)),
            (ok, None) => Ok(ok.map_or("null", |v| v.get())),
        }
    }

    /// Turns this connection into a stream of the vault's change events.
    pub async fn subscribe(
        mut self,
        vault: &str,
        agent: Option<&str>,
    ) -> Result<Subscription, CallError> {
        self.call(Some(vault), agent, &Op::Subscribe).await?;
        self.reply.clear();
        Ok(Subscription {
            r: self.r,
            _w: self.w,
            line: self.reply.into_bytes(),
        })
    }

    /// Like `call`, but parses the result into `T`.
    pub async fn call_as<T: DeserializeOwned>(
        &mut self,
        vault: Option<&str>,
        agent: Option<&str>,
        op: &Op,
    ) -> Result<T, CallError> {
        let raw = self.call(vault, agent, op).await?;
        let v = serde_json::from_str(raw).map_err(io::Error::other);
        // A large reply, such as the list of a 100k-note vault, would stay held until the next call.
        self.reply.clear();
        self.reply.shrink_to(KEEP_BUF);
        Ok(v?)
    }
}

/// The change events of one vault, on a connection of their own.
pub struct Subscription {
    r: BufReader<OwnedReadHalf>,
    /// Held so the engine does not see the client leave.
    _w: OwnedWriteHalf,
    line: Vec<u8>,
}

impl Subscription {
    /// The next event, or `None` when the engine ends the stream (the vault
    /// closed or the engine stopped).
    /// Safe to cancel, such as in `select!`: the bytes of a cut line stay for
    /// the next call.
    pub async fn next(&mut self) -> io::Result<Option<Event>> {
        while self.line.last() != Some(&b'\n') {
            if self.r.read_until(b'\n', &mut self.line).await? == 0 {
                return Ok(None);
            }
        }
        let ev = serde_json::from_slice(&self.line).map_err(io::Error::other);
        self.line.clear();
        if self.line.capacity() > KEEP_BUF {
            self.line.shrink_to(KEEP_BUF);
        }
        ev.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::beside;

    #[test]
    fn a_link_to_a_program_finds_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let (app, bin) = (dir.path().join("app"), dir.path().join("bin"));
        for folder in [&app, &bin] {
            std::fs::create_dir(folder).unwrap();
        }
        for name in ["rnote", "rnote-engine"] {
            std::fs::write(app.join(name), "").unwrap();
        }
        let engine = app.join("rnote-engine").canonicalize().unwrap();
        std::os::unix::fs::symlink(app.join("rnote"), bin.join("rnote")).unwrap();
        assert_eq!(beside(&bin.join("rnote"), "rnote-engine"), Some(engine));
        assert_eq!(beside(&bin.join("rnote"), "rnote-pages"), None);
        std::fs::write(bin.join("rnote-engine"), "").unwrap();
        let near = bin.join("rnote-engine");
        assert_eq!(beside(&bin.join("rnote"), "rnote-engine"), Some(near));
    }
}
