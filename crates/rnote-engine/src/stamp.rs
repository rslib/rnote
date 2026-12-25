//! Runs the `stamp`s of the config after the owner saved a note. A save never waits for a
//! script, so the properties come in a second write when the saves pause.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rnote_client::script::Saved;
use rnote_core::Hash;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::write::{Vault, Who};
use crate::{Error, Result, vault};

/// The app saves about 1 s after the last key, so a shorter pause would stamp while the owner
/// writes.
const PAUSE: Duration = Duration::from_secs(5);
const REASON: &str = "stamp";

/// A note that waits for its stamps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Waiting {
    due: Instant,
    /// The first save since the last stamp. Its record knows the text before.
    pub(crate) first: i64,
    /// The text of the last save. With another text on the disk, another writer had the last word.
    last: Hash,
}

/// The notes that wait, by path. They change only under the lock of the vault.
#[derive(Default)]
pub(crate) struct Stamps {
    waiting: Mutex<HashMap<String, Waiting>>,
    changed: Notify,
}

impl Stamps {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Another file or the text of another writer is at `path` now.
    pub(crate) fn forget(&self, path: &str) {
        self.lock().remove(path);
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
            if let Some(of) = waiting.remove(&old)
                && vault::is_note(&new)
            {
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

    /// The notes that are due. They wait on until `stamp_saved` ends with them.
    pub(crate) fn due(&self) -> Vec<(String, Waiting)> {
        let now = Instant::now();
        let waiting = self.lock();
        let due = waiting.iter().filter(|(_, w)| w.due <= now);
        due.map(|(path, w)| (path.clone(), *w)).collect()
    }

    /// Ends the wait of `path`. False when it was saved again or moved since `of`.
    fn end(&self, path: &str, of: &Waiting) -> bool {
        let mut waiting = self.lock();
        let same = waiting.get(path) == Some(of);
        if same {
            waiting.remove(path);
        }
        same
    }
}

impl Vault {
    /// Notes a save of the owner, under the lock of the vault. `base` is the text that it
    /// replaced. A write with a reason is no such save: it is a rollback, a script or a stamp.
    pub(crate) fn await_stamp(
        &self,
        rel: &str,
        who: &Who,
        record: i64,
        base: Option<Hash>,
        last: Hash,
    ) {
        if who.agent_name().is_some() || who.reason.is_some() || !vault::is_note(rel) {
            return;
        }
        let mut waiting = self.stamps.lock();
        let old = waiting.get(rel).filter(|w| Some(w.last) == base);
        let now = Waiting {
            due: Instant::now() + PAUSE,
            first: old.map_or(record, |w| w.first),
            last,
        };
        waiting.insert(rel.into(), now);
        self.stamps.changed.notify_one();
    }

    /// Stamps `rel`, unless it changed since `of`.
    pub(crate) fn stamp_saved(&self, rel: &str, of: &Waiting) -> Result<()> {
        let stamped = self.stamped(rel, of);
        let _w = self.lock();
        if !self.stamps.end(rel, of) {
            return Ok(());
        }
        let Some(new) = stamped? else { return Ok(()) };
        let who = Who {
            reason: Some(REASON.into()),
            ..Who::app()
        };
        match self.do_write(rel, of.last, new.as_bytes(), true, None, &who) {
            Ok(_) | Err(Error::Conflict(_) | Error::NotFound(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// The text of `rel` with its stamps, or `None` when there is nothing to write.
    fn stamped(&self, rel: &str, of: &Waiting) -> Result<Option<String>> {
        // The app shows why a config does not load or waits for its owner.
        let Some(stamper) = self.rules.now().ok().and_then(|r| r.stamper.clone()) else {
            return Ok(None);
        };
        let Some(cur) = self.read_exact(rel)?.filter(|cur| cur.hash == of.last) else {
            return Ok(None);
        };
        let Ok(text) = String::from_utf8(cur.bytes) else {
            return Ok(None);
        };
        let before = self.history.get(of.first)?.and_then(|r| r.parent);
        let before = before.map(|hash| self.store.get(&hash)).transpose()?;
        let before = before.map(|b| String::from_utf8_lossy(&b).into_owned());
        if before.as_ref() == Some(&text) {
            return Ok(None);
        }
        let saved = Saved {
            path: rel.into(),
            before,
            text,
            agent: None,
        };
        // The script program tells the windows of a stamp that fails.
        Ok(stamper(&saved).ok().flatten())
    }
}
