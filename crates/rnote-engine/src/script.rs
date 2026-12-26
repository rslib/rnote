//! The script program of a vault, `rnote-engine script`. It is a process of its own, so a script
//! can neither stop the engine nor fill its memory.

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
/// How long the program has to end the commands of the scripts.
const END_WAIT: Duration = Duration::from_millis(200);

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
            let stdin = child.stdin.take();
            let status = tokio::select! {
                status = child.wait() => status,
                _ = stopped => {
                    drop(stdin);
                    if tokio::time::timeout(END_WAIT, child.wait()).await.is_err() {
                        let _ = child.kill().await;
                    }
                    return None;
                }
            };
            match status {
                Ok(status) if status.success() => return None,
                Ok(status) => eprintln!("rnote-engine: the script program of {vault}: {status}"),
                Err(e) => eprintln!("rnote-engine: the script program of {vault}: {e}"),
            }
            Some(Instant::now())
        });
        Self { stop, ended }
    }
}

/// This program itself, or `RNOTE_SCRIPT` for a test.
fn exe() -> io::Result<PathBuf> {
    match std::env::var_os("RNOTE_SCRIPT") {
        Some(path) => Ok(path.into()),
        // The path of a program that an update replaced ends in " (deleted)" on Linux.
        None if cfg!(target_os = "linux") => Ok("/proc/self/exe".into()),
        None => std::env::current_exe(),
    }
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
        let mut child = Command::new(exe()?)
            .arg0("rnote-engine")
            .arg("script")
            .arg(&self.root)
            .arg(&self.vault)
            .arg(&self.socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Ctrl+C ends the engine, and the program must still end its commands then.
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                io::Error::new(e.kind(), format!("cannot start the script program: {e}"))
            })?;
        let mut line = String::new();
        if let Some(out) = child.stdout.take() {
            let mut out = BufReader::new(out);
            // An error reads as no line.
            let _ = tokio::time::timeout(START_WAIT, out.read_line(&mut line)).await;
        }
        if line.trim() != "ready" {
            self.crashes.push(Instant::now());
            return Err(io::Error::other(
                "the script program did not start; engine.log says why",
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
