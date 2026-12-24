//! The `rnote-script` program of a vault. It runs the vault's scripts, so a script can neither
//! stop the engine nor fill its memory.

use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// After `MAX_CRASHES` crashes in this time, only the user can start the program again.
const CRASH_TIME: Duration = Duration::from_secs(5 * 60);
const MAX_CRASHES: usize = 3;
const START_WAIT: Duration = Duration::from_secs(10);

pub(crate) struct Script {
    root: PathBuf,
    vault: String,
    socket: PathBuf,
    running: Option<Running>,
    crashes: Vec<Instant>,
}

struct Running {
    /// A send or a drop ends the program.
    stop: oneshot::Sender<()>,
    /// Gives the time of the crash when the program crashed.
    ended: JoinHandle<Option<Instant>>,
}

impl Running {
    fn new(mut child: Child, vault: String) -> Self {
        let (stop, stopped) = oneshot::channel();
        let ended = tokio::spawn(async move {
            // `wait` would close it, which tells the program that the engine is gone.
            let _stdin = child.stdin.take();
            let status = tokio::select! {
                status = child.wait() => status,
                _ = stopped => {
                    let _ = child.kill().await;
                    return None;
                }
            };
            match status {
                Ok(status) if status.success() => return None,
                Ok(status) => eprintln!("rnote-engine: rnote-script of {vault}: {status}"),
                Err(e) => eprintln!("rnote-engine: rnote-script of {vault}: {e}"),
            }
            Some(Instant::now())
        });
        Self { stop, ended }
    }
}

/// The program: `RNOTE_SCRIPT`, else `rnote-script` next to the engine, else on `PATH`.
fn exe() -> PathBuf {
    if let Some(path) = std::env::var_os("RNOTE_SCRIPT") {
        return path.into();
    }
    std::env::current_exe()
        .ok()
        .map(|engine| engine.with_file_name("rnote-script"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| "rnote-script".into())
}

impl Script {
    /// `id` is the ID of the vault. The socket has a part of its hash, as the path of a socket
    /// must be short and IDs can start with the same digits.
    pub(crate) fn new(root: PathBuf, vault: String, id: &str) -> Self {
        let mut short = rnote_core::hash(id.as_bytes()).to_string();
        short.truncate(16);
        Self {
            root,
            vault,
            socket: rnote_client::paths::runtime_dir().join(format!("script-{short}.sock")),
            running: None,
            crashes: Vec::new(),
        }
    }

    /// The socket of the program, which starts when it does not run. `again` forgets the
    /// crashes. A drop of the future ends a program that still starts.
    pub(crate) async fn socket(&mut self, again: bool) -> io::Result<&PathBuf> {
        if again {
            self.crashes.clear();
        }
        if let Some(running) = &mut self.running {
            if !running.ended.is_finished() {
                return Ok(&self.socket);
            }
            let crash = (&mut running.ended).await.ok().flatten();
            self.running = None;
            self.crashes.extend(crash);
        }
        self.crashes.retain(|at| at.elapsed() < CRASH_TIME);
        if self.crashes.len() >= MAX_CRASHES {
            return Err(io::Error::other(format!(
                "the scripts of this vault crashed {MAX_CRASHES} times; run \"Reload extensions\" \
                 to start them again"
            )));
        }
        let mut child = Command::new(exe())
            .arg(&self.root)
            .arg(&self.vault)
            .arg(&self.socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("cannot start rnote-script: {e}")))?;
        let mut line = String::new();
        if let Some(out) = child.stdout.take() {
            let mut out = BufReader::new(out);
            // An error reads as no line.
            let _ = tokio::time::timeout(START_WAIT, out.read_line(&mut line)).await;
        }
        if line.trim() != "ready" {
            self.crashes.push(Instant::now());
            return Err(io::Error::other(
                "rnote-script did not start; engine.log says why",
            ));
        }
        self.running = Some(Running::new(child, self.vault.clone()));
        Ok(&self.socket)
    }

    pub(crate) async fn stop(&mut self) {
        if let Some(Running { stop, ended }) = self.running.take() {
            let _ = stop.send(());
            let _ = ended.await;
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vaults_whose_ids_start_alike_have_their_own_sockets() {
        let socket = |id| Script::new("/v".into(), "v".into(), id).socket;
        let (a, b) = (socket("0123456789abcdef0"), socket("0123456789abcdef1"));
        assert_ne!(a, b);
        assert_eq!(a, socket("0123456789abcdef0"));
        assert_eq!(
            a.file_name().unwrap().len(),
            "script-0123456789abcdef.sock".len()
        );
    }
}
