//! Runs the `stamp`s of the config after the owner saved a note. A save never waits for a
//! script, so the properties come in a second write when the saves pause.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rnote_client::script::Saved;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::write::{Outcome, Vault, Who};
use crate::{Error, Result, vault};

/// The app saves about 1 s after the last key, so a shorter pause would stamp while the owner
/// writes.
const PAUSE: Duration = Duration::from_secs(5);
const REASON: &str = "stamp";

struct Waiting {
    due: Instant,
    /// The first save since the last stamp. Its record knows the text before.
    first: i64,
}

/// The notes that wait for their stamps.
#[derive(Default)]
pub(crate) struct Stamps {
    waiting: Mutex<HashMap<String, Waiting>>,
    changed: Notify,
}

impl Stamps {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn saved(&self, path: &str, record: i64) {
        let due = Instant::now() + PAUSE;
        let mut waiting = self.lock();
        let first = Waiting { due, first: record };
        waiting.entry(path.into()).or_insert(first).due = due;
        self.changed.notify_one();
    }

    /// The note or the folder `from` is now `to`.
    pub(crate) fn moved(&self, from: &str, to: &str) {
        let mut waiting = self.lock();
        let under = |path: &str| {
            let rest = path.strip_prefix(from)?;
            (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
        };
        let moved: Vec<_> = (waiting.keys())
            .filter_map(|path| Some((path.clone(), under(path)?)))
            .collect();
        for (old, new) in moved {
            if let Some(of) = waiting.remove(&old) {
                waiting.insert(new, of);
            }
        }
    }

    /// Waits until a note is due.
    pub(crate) async fn pause(&self) {
        loop {
            let next = self.lock().values().map(|w| w.due).min();
            match next {
                None => self.changed.notified().await,
                Some(due) if due <= Instant::now() => return,
                Some(due) => tokio::time::sleep_until(due).await,
            }
        }
    }

    pub(crate) fn due(&self) -> Vec<(String, i64)> {
        let now = Instant::now();
        let due = self
            .lock()
            .extract_if(|_, w| w.due <= now)
            .collect::<Vec<_>>();
        due.into_iter().map(|(path, w)| (path, w.first)).collect()
    }
}

impl Vault {
    /// Notes a save of the owner. A write with a reason is no such save: it is a rollback, a
    /// script or a stamp.
    pub(crate) fn await_stamp(&self, rel: &str, who: &Who, done: &Outcome) {
        if let Outcome::Applied(change) = done
            && who.agent_name().is_none()
            && who.reason.is_none()
            && vault::is_note(rel)
        {
            self.stamps.saved(rel, change.record);
        }
    }

    /// Stamps `rel`, which the owner saved first with the record `first`.
    pub(crate) fn stamp_saved(&self, rel: &str, first: i64) -> Result<()> {
        // The app shows why a config does not load or waits for its owner.
        let Some(stamper) = self.rules.now().ok().and_then(|r| r.stamper.clone()) else {
            return Ok(());
        };
        let Some(cur) = self.read_exact(rel)? else {
            return Ok(());
        };
        let Ok(text) = String::from_utf8(cur.bytes) else {
            return Ok(());
        };
        let before = self.history.get(first)?.and_then(|r| r.parent);
        let before = before.map(|hash| self.store.get(&hash)).transpose()?;
        let before = before.map(|b| String::from_utf8_lossy(&b).into_owned());
        if before.as_ref() == Some(&text) {
            return Ok(());
        }
        let saved = Saved {
            path: rel.into(),
            before,
            text,
            agent: None,
        };
        // The script program tells the windows of a stamp that fails.
        let Ok(Some(new)) = stamper(&saved) else {
            return Ok(());
        };
        let who = Who {
            reason: Some(REASON.into()),
            ..Who::app()
        };
        let done = {
            let _w = self.lock();
            self.do_write(rel, cur.hash, new.as_bytes(), true, None, &who)
        };
        match done {
            Ok(_) => self.after_write(),
            // It changed while the script ran, so its stamps start from the new text.
            Err(Error::Conflict(_)) => self.stamps.saved(rel, first),
            Err(Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}
