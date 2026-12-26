//! A command that runs for long, with a second process in its group.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(10);
/// Shorter than the longest run of a command, so that limit does not end the group.
const END: Duration = Duration::from_secs(5);

/// Both processes hold the write end of a pipe, so its end says that both are gone.
pub struct Held {
    pub path: PathBuf,
    started: oneshot::Receiver<()>,
    ended: oneshot::Receiver<()>,
}

impl Held {
    pub fn new(dir: &Path) -> Self {
        let path = dir.join("held");
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&path)
            .status();
        assert!(made.unwrap().success());
        let (start, started) = oneshot::channel();
        let (end, ended) = oneshot::channel();
        let from = path.clone();
        // A thread of its own, as the open waits for the command and must not hold up the test.
        std::thread::spawn(move || {
            let mut file = File::open(from).unwrap();
            file.read_exact(&mut [0; 3]).unwrap();
            let _ = start.send(());
            file.read_to_end(&mut Vec::new()).unwrap();
            let _ = end.send(());
        });
        Self {
            path,
            started,
            ended,
        }
    }

    /// The arguments of `/bin/sh`. With `waits` the first process stays too.
    pub fn args(&self, waits: bool) -> Vec<String> {
        let last = if waits { "wait" } else { "echo done" };
        let run = format!("exec 3>\"$1\"; echo up >&3; /bin/sleep 60 & {last}");
        ["-c", &run, "sh", self.path.to_str().unwrap()]
            .map(str::to_owned)
            .into()
    }

    pub async fn started(&mut self) {
        let started = timeout(WAIT, &mut self.started).await;
        started.expect("the command starts").unwrap();
    }

    pub async fn ended(self) {
        let ended = timeout(END, self.ended).await;
        ended.expect("no process of the group is left").unwrap();
    }
}
