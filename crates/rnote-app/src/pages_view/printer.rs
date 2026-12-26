//! The `rnote-pages` program, which lays out the pages. It starts with the first note and
//! ends with the last tab that uses it.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rnote_pages::{Job, Pages, read_pages, write_job};

/// The most time that a note takes.
const MAX_WAIT: Duration = Duration::from_secs(60);

struct Helper {
    socket: UnixStream,
    child: Child,
}

impl Helper {
    fn start() -> io::Result<Helper> {
        let (socket, theirs) = UnixStream::pair()?;
        socket.set_read_timeout(Some(MAX_WAIT))?;
        socket.set_write_timeout(Some(MAX_WAIT))?;
        let child = Command::new(rnote_client::client::program("RNOTE_PAGES", "rnote-pages"))
            .current_dir("/")
            .stdin(OwnedFd::from(theirs))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Helper { socket, child })
    }

    fn lay_out(&mut self, job: &Job) -> io::Result<Pages> {
        write_job(&mut self.socket, job)?;
        read_pages(&mut self.socket)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

#[derive(Default)]
pub struct Printer(Mutex<Option<Helper>>);

impl Printer {
    /// Waits for the pages, so it must not run on the UI thread.
    pub fn lay_out(&self, job: &Job) -> Result<Pages, String> {
        #[cfg(test)]
        if let Some(pages) = super::tests::fake_pages(job) {
            return pages;
        }
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // One that stopped since the last note gets another try.
        let tries = if slot.is_some() { 2 } else { 1 };
        let mut stopped = String::new();
        for _ in 0..tries {
            let helper = match &mut *slot {
                Some(helper) => helper,
                None => slot.insert(Helper::start().map_err(|e| {
                    format!("rnote-pages did not start: {e}. Install it next to rnote.")
                })?),
            };
            match helper.lay_out(job) {
                Ok(pages) => return Ok(pages),
                Err(e) => {
                    *slot = None;
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) {
                        return Err("This note takes too long to lay out.".into());
                    }
                    stopped = format!("rnote-pages stopped: {e}");
                }
            }
        }
        Err(stopped)
    }
}
