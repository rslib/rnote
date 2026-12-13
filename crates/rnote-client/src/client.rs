//! A client of the engine socket, for `rnote-mcp`, the benchmark and tests.

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

use crate::paths::{ensure_runtime_dir, socket_path};
use crate::proto::{ErrorBody, Op, Response};

/// Buffer capacity kept between calls, so one large note does not pin its memory.
const KEEP_BUF: usize = 64 * 1024;

/// How long a starter waits for a new engine's socket before one last try.
const SPAWN_WAIT: Duration = Duration::from_secs(5);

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

/// The engine binary: `RNOTE_ENGINE`, else `rnote-engine` next to this program, else on `PATH`.
fn engine_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("RNOTE_ENGINE") {
        return p.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("rnote-engine")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "rnote-engine".into())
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
    /// socket, then tries once more.
    pub async fn connect_or_spawn() -> io::Result<Client> {
        if let Ok(c) = Self::connect().await {
            return Ok(c);
        }
        spawn_engine()?;
        let until = Instant::now() + SPAWN_WAIT;
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(25)).await;
            if let Ok(c) = Self::connect().await {
                return Ok(c);
            }
        }
        Self::connect().await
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
        self.w
            .write_all(&self.req)
            .await
            .map_err(CallError::Unsent)?;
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

    /// Like `call`, but parses the result into `T`.
    pub async fn call_as<T: DeserializeOwned>(
        &mut self,
        vault: Option<&str>,
        agent: Option<&str>,
        op: &Op,
    ) -> Result<T, CallError> {
        let raw = self.call(vault, agent, op).await?;
        Ok(serde_json::from_str(raw).map_err(io::Error::other)?)
    }
}
