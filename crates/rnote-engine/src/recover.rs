//! Recovery at start: settle each pending change record against the disk with
//! the design's table, finish or abort running renames, then delete leftover
//! `.rnote-tmp-*` files. Only the matching record can retire a staged file.

use std::collections::BTreeSet;

use rnote_core::Hash;

use crate::Result;
use crate::fsutil;
use crate::history::{Kind, Record, State};
use crate::vault;
use crate::write::Vault;

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Recovered {
    pub done: Vec<i64>,
    pub dropped: Vec<i64>,
    /// Records left for the owner: the note changed during a crash.
    pub kept: Vec<i64>,
    /// Moves that could not finish; their renames are aborted.
    pub aborted: Vec<i64>,
    /// Notes whose link update a running rename finished.
    pub relinked: Vec<String>,
    /// Notes of a running rename whose new text was not in the store.
    pub rename_missing: Vec<String>,
    pub temp_removed: usize,
}

/// What a path holds on disk, by its exact name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Gone,
    Text(Hash),
    Unknown,
}

enum Outcome {
    Done,
    Drop,
    Keep,
    Abort,
}

impl Vault {
    fn at(&self, rel: &str) -> At {
        match self.exists_exact(rel) {
            Ok(false) => At::Gone,
            Ok(true) => match self.read_exact(rel) {
                Ok(Some(d)) => At::Text(d.hash),
                _ => At::Unknown,
            },
            Err(_) => At::Unknown,
        }
    }

    /// True when the staged file came from outside and the change must be dropped.
    pub(crate) fn settle_stage(&self, r: &Record) -> Result<bool> {
        let Some(tmp) = r.tmp.as_deref() else {
            return Ok(false);
        };
        let held = self.at(tmp);
        if held == At::Gone {
            return Ok(false);
        }
        self.full(&r.path)?;
        let staged = self.full_any(tmp)?;
        let at = self.at(&r.path);
        let parent = r.parent.map(At::Text);
        let new = r.new.map(At::Text);
        match r.kind {
            Kind::Write if Some(held) == new || Some(held) == parent => {
                if Some(at) == new || Some(at) == parent {
                    self.make_durable(r)?;
                    fsutil::remove_synced(&staged)?;
                } else {
                    // This can be the only complete copy of a hard-linked note.
                    self.restore_staged(&staged, &r.path)?;
                }
            }
            Kind::Delete if Some(held) == parent && at == At::Gone => {
                fsutil::remove_synced(&staged)?;
            }
            Kind::Move
                if Some(held) == parent
                    && at == At::Gone
                    && r.path2.as_deref().is_some_and(|to| self.at(to) == At::Gone) => {}
            _ => {
                if let (Kind::Write, Some(h)) = (r.kind, r.new) {
                    self.undo_exchange(&r.path, tmp, h)?;
                } else {
                    self.restore_staged(&staged, &r.path)?;
                }
                self.observe_locked(&r.path)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn settle(&self, r: &Record) -> Result<Outcome> {
        if self.settle_stage(r)? {
            return Ok(Outcome::Drop);
        }
        let at = self.at(&r.path);
        let new = r.new.map(At::Text);
        let parent = r.parent.map(At::Text);
        Ok(match r.kind {
            Kind::Write if Some(at) == new => Outcome::Done,
            Kind::Write if Some(at) == parent => Outcome::Drop,
            Kind::Create if at == At::Gone => Outcome::Drop,
            Kind::Create if Some(at) == new => Outcome::Done,
            Kind::Delete if at == At::Gone => Outcome::Done,
            Kind::Delete if Some(at) == parent => Outcome::Drop,
            Kind::Move => {
                let to = r.path2.as_deref().unwrap_or_default();
                let dst = self.at(to);
                let tmp = r.tmp.as_deref().map_or(At::Gone, |t| self.at(t));
                if at == At::Gone && Some(dst) == new {
                    Outcome::Done
                } else if at == At::Gone && Some(tmp) == new && dst == At::Gone {
                    let t = r.tmp.as_deref().unwrap_or_default();
                    fsutil::rename_synced(&self.full_any(t)?, &self.full(to)?, true)?;
                    Outcome::Done
                } else if Some(at) == new && dst == At::Gone && tmp == At::Gone {
                    Outcome::Drop
                } else {
                    Outcome::Abort
                }
            }
            _ => Outcome::Keep,
        })
    }

    /// Syncs what a landed change touched, since the crash may have come
    /// before its own fsync of the file or the folder.
    fn make_durable(&self, r: &Record) -> Result<()> {
        for p in std::iter::once(&r.path).chain(r.path2.iter()) {
            let full = self.full_any(p)?;
            if let Ok(f) = std::fs::File::open(&full) {
                f.sync_all()?;
            }
            if let Some(dir) = full.parent()
                && dir.is_dir()
            {
                fsutil::sync_dir(dir)?;
            }
        }
        Ok(())
    }

    /// Runs once at start, before the file watch is handled and before the start passes.
    pub fn recover(&self) -> Result<Recovered> {
        let _w = self.lock();
        let mut rep = Recovered::default();
        let mut touched = BTreeSet::new();
        for r in self.history.pending()? {
            touched.insert(r.path.clone());
            touched.extend(r.path2.clone());
            match self.settle(&r)? {
                Outcome::Done => {
                    self.make_durable(&r)?;
                    self.history.set_state(r.id, State::Done)?;
                    rep.done.push(r.id);
                }
                Outcome::Drop => {
                    self.history.drop_record(r.id)?;
                    rep.dropped.push(r.id);
                }
                Outcome::Keep => {
                    // Save the third text, so the owner can restore any side.
                    if let Ok(Some(d)) = self.read_exact(&r.path) {
                        self.snap(&d.bytes)?;
                    }
                    self.history.set_state(r.id, State::Kept)?;
                    rep.kept.push(r.id);
                }
                Outcome::Abort => {
                    self.history.set_state(r.id, State::Aborted)?;
                    rep.aborted.push(r.id);
                }
            }
        }
        let replay = self.recover_renames()?;
        rep.relinked = replay.relinked;
        rep.rename_missing = replay.missing;
        for t in vault::temp_files(&self.root) {
            std::fs::remove_file(&t)?;
            if let Some(dir) = t.parent() {
                fsutil::sync_dir(dir)?;
            }
            rep.temp_removed += 1;
        }
        for p in touched {
            if vault::join(&self.root, &p).is_some() && !vault::is_ignored(&p) {
                self.reindex(&p)?;
            }
        }
        Ok(rep)
    }
}
