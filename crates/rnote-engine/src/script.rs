//! The `rnote-script` program of a vault. It runs the vault's scripts, so a script can neither
//! stop the engine nor fill its memory.

use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

/// After `MAX_CRASHES` crashes in this time, only the user can start the program again.
const CRASH_TIME: Duration = Duration::from_secs(5 * 60);
const MAX_CRASHES: usize = 3;
const START_WAIT: Duration = Duration::from_secs(10);

pub(crate) struct Script {
    root: PathBuf,
    vault: String,
    socket: PathBuf,
    /// A drop of its stdin tells the program that the engine is gone.
    child: Option<Child>,
    crashes: Vec<Instant>,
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
    /// `id` is the ID of the vault. The socket has a part of it, as a path of a socket is short.
    pub(crate) fn new(root: PathBuf, vault: String, id: &str) -> Self {
        let short: String = id.chars().take(16).collect();
        Self {
            root,
            vault,
            socket: rnote_client::paths::runtime_dir().join(format!("script-{short}.sock")),
            child: None,
            crashes: Vec::new(),
        }
    }

    /// The socket of the program, which starts when it does not run. `again` forgets the
    /// crashes.
    pub(crate) async fn socket(&mut self, again: bool) -> io::Result<&PathBuf> {
        if again {
            self.crashes.clear();
        }
        if let Some(child) = &mut self.child {
            match child.try_wait()? {
                None => return Ok(&self.socket),
                Some(status) => {
                    self.child = None;
                    if !status.success() {
                        eprintln!("rnote-engine: rnote-script of {}: {status}", self.vault);
                        self.crashes.push(Instant::now());
                    }
                }
            }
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
        self.child = Some(child);
        Ok(&self.socket)
    }

    pub(crate) async fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}
