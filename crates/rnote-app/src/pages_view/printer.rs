//! The `rnote-pages` program, which lays out the pages. It starts with the first note and
//! ends with the last tab that uses it.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rnote_pages::{Job, Pages, read_pages, write_job};

/// The most time that a note takes. The other notes of the window wait for it.
const MAX_WAIT: Duration = Duration::from_secs(30);

/// The tabs own it, and the program ends with the last one.
#[derive(Default)]
pub struct Printer(Arc<Press>);

impl Printer {
    /// What a job uses. It does not keep the program alive.
    pub fn press(&self) -> Arc<Press> {
        self.0.clone()
    }
}

impl Drop for Printer {
    fn drop(&mut self) {
        self.0.end(true);
    }
}

#[derive(Default)]
enum Program {
    #[default]
    None,
    Runs(Child),
    /// No tab needs one.
    Stopped,
}

#[derive(Default)]
pub struct Press {
    /// One job has it at a time.
    socket: Mutex<Option<UnixStream>>,
    /// Apart from the socket, so that a stop does not wait for a job.
    program: Mutex<Program>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Press {
    fn start(&self) -> io::Result<UnixStream> {
        let mut program = lock(&self.program);
        if matches!(*program, Program::Stopped) {
            return Err(io::Error::other("the tab is closed"));
        }
        let (socket, theirs) = UnixStream::pair()?;
        socket.set_read_timeout(Some(MAX_WAIT))?;
        socket.set_write_timeout(Some(MAX_WAIT))?;
        let child = Command::new(rnote_client::client::program("RNOTE_PAGES", "rnote-pages"))
            .current_dir("/")
            .stdin(OwnedFd::from(theirs))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        *program = Program::Runs(child);
        Ok(socket)
    }

    /// Ends the program at once, for good when `is_last`.
    fn end(&self, is_last: bool) {
        let mut program = lock(&self.program);
        let next = match is_last || matches!(*program, Program::Stopped) {
            true => Program::Stopped,
            false => Program::None,
        };
        if let Program::Runs(mut child) = std::mem::replace(&mut *program, next) {
            child.kill().ok();
            std::thread::spawn(move || child.wait());
        }
    }

    /// Waits for the pages, so it must not run on the UI thread.
    pub fn lay_out(&self, job: &Job) -> Result<Pages, String> {
        #[cfg(test)]
        if let Some(pages) = super::tests::fake_pages(job) {
            return pages;
        }
        let mut slot = lock(&self.socket);
        // One that stopped since the last note gets another try.
        let tries = if slot.is_some() { 2 } else { 1 };
        let mut stopped = String::new();
        for _ in 0..tries {
            let socket = match &mut *slot {
                Some(socket) => socket,
                None => slot.insert(self.start().map_err(|e| {
                    format!("rnote-pages did not start: {e}. Install it next to rnote.")
                })?),
            };
            let pages = write_job(socket, job).and_then(|()| read_pages(socket));
            let e = match pages {
                Ok(pages) => return Ok(pages),
                Err(e) => e,
            };
            *slot = None;
            self.end(false);
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) {
                return Err("This note takes too long to lay out.".into());
            }
            stopped = format!("rnote-pages stopped: {e}");
        }
        Err(stopped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeps(press: &Press) -> u32 {
        let child = Command::new("sleep").arg("60").spawn().unwrap();
        let id = child.id();
        *lock(&press.program) = Program::Runs(child);
        id
    }

    fn is_there(id: u32) -> bool {
        let mut kill = Command::new("kill");
        kill.args(["-0", &id.to_string()]).stderr(Stdio::null());
        kill.status().unwrap().success()
    }

    #[test]
    fn the_program_ends_with_its_last_tab_while_a_job_waits() {
        let printer = Printer::default();
        let press = printer.press();
        let id = sleeps(&press);
        let _job = lock(&press.socket);
        drop(printer);
        let gone = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            !is_there(id)
        });
        assert!(gone);
        assert!(press.start().is_err(), "no other one starts");
        press.end(false);
        assert!(press.start().is_err());
    }
}
