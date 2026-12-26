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

pub(crate) enum Outcome {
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

    // A seal must commit its purge before it can retire the displaced clear text.
    pub(crate) fn settle(&self, r: &mut Record, sealing: bool) -> Result<Outcome> {
        let relocated = self.relocate_stage(r);
        let at = self.at(&r.path);
        let new = r.new.map(At::Text);
        let parent = r.parent.map(At::Text);
        let dst = r.path2.as_deref().map_or(At::Gone, |p| self.at(p));
        let held = r.tmp.as_deref().map_or(At::Gone, |p| self.at(p));
        if let Some(tmp) = &r.tmp
            && held != At::Gone
        {
            self.full(&r.path)?;
            let staged = self.full_any(tmp)?;
            let stored = || matches!(held, At::Text(h) if self.store.get(&h).is_ok());
            let waiting = if r.kind == Kind::Write && at == At::Gone {
                let tmp = staged.with_file_name(format!("{}{}", vault::TMP_PREFIX, r.id));
                let ready = tmp.with_added_extension("ready");
                if ready.try_exists()? {
                    let to = self.place_staged(&ready, &r.path, 1, None)?;
                    if sealing && Some(self.at(&to)) == new {
                        r.path = to;
                    }
                }
                tmp.try_exists()?
            } else {
                false
            };
            let retire = || -> Result<()> {
                self.make_durable(r)?;
                Ok(fsutil::remove_synced(&staged)?)
            };
            match r.kind {
                Kind::Write if waiting && Some(held) == parent => {
                    self.restore_staged(&staged, &r.path)?;
                    return Ok(Outcome::Drop);
                }
                Kind::Write
                    if sealing
                        && (Some(held) == parent || (Some(held) == new && Some(at) != parent)) =>
                {
                    return Ok(Outcome::Done);
                }
                Kind::Write if Some(held) == parent || Some(held) == new => {
                    if Some(at) == new
                        || Some(at) == parent
                        || ((Some(held) == parent || at == At::Gone) && stored())
                    {
                        retire()?;
                    } else {
                        self.place_staged(&staged, &r.path, 1, None)?;
                    }
                }
                Kind::Delete if Some(held) == parent && (at == At::Gone || stored()) => {
                    fsutil::remove_synced(&staged)?;
                    return Ok(Outcome::Done);
                }
                Kind::Move if held == dst && matches!(held, At::Text(_)) => {
                    retire()?;
                    return Ok(Outcome::Done);
                }
                Kind::Move if Some(held) == parent => {
                    if !relocated
                        && !tmp.ends_with(".ready")
                        && at == At::Gone
                        && dst == At::Gone
                        && let Some(to) = &r.path2
                        && let Ok(dest) = self.full(to)
                    {
                        match fsutil::rename_synced(&staged, &dest, true) {
                            Ok(()) => return Ok(Outcome::Done),
                            Err(e) if !staged.try_exists()? => return Err(e.into()),
                            Err(_)
                                if std::fs::symlink_metadata(&staged)
                                    .is_ok_and(|m| fsutil::same_file(&m, &dest)) =>
                            {
                                retire()?;
                                return Ok(Outcome::Done);
                            }
                            Err(_) => {}
                        }
                    }
                    let to = self.restore_staged(&staged, &r.path)?;
                    self.observe_locked(&to)?;
                    return Ok(Outcome::Abort);
                }
                _ => {
                    if r.kind == Kind::Write && at == At::Gone && !waiting {
                        self.place_staged(&staged, &r.path, 1, None)?;
                    } else if let (Kind::Write, Some(h)) = (r.kind, r.new) {
                        self.undo_exchange(&r.path, tmp, h)?;
                    } else {
                        self.restore_staged(&staged, &r.path)?;
                    }
                    self.observe_locked(&r.path)?;
                    return Ok(Outcome::Drop);
                }
            }
        }
        Ok(match r.kind {
            Kind::Write if Some(at) == new => Outcome::Done,
            Kind::Write if Some(at) == parent => Outcome::Drop,
            Kind::Create if at == At::Gone => Outcome::Drop,
            Kind::Create if Some(at) == new => Outcome::Done,
            Kind::Delete if at == At::Gone => Outcome::Done,
            Kind::Delete if Some(at) == parent => Outcome::Drop,
            Kind::Move if at == At::Gone && Some(dst) == new => Outcome::Done,
            Kind::Move if Some(at) == new && dst == At::Gone => Outcome::Drop,
            Kind::Move => Outcome::Abort,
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
        self.retry_purge(true);
        let _w = self.lock();
        let mut rep = Recovered::default();
        let mut claimed = BTreeSet::new();
        for mut r in self.history.pending()? {
            claimed.insert(format!("{}{}", vault::MOVE_PREFIX, r.id));
            if let Some(tmp) = &r.tmp {
                let name = tmp.rsplit('/').next().unwrap_or(tmp);
                claimed.insert(name.to_owned());
                if r.kind == Kind::Move {
                    claimed.insert(format!("{name}.ready"));
                }
            }
            if self.awaiting_purge(&r) {
                claimed.insert(format!("{}{}", vault::TMP_PREFIX, r.id));
                claimed.insert(format!("{}{}.ready", vault::TMP_PREFIX, r.id));
                continue;
            }
            let outcome = self
                .settle(&mut r, false)
                .and_then(|outcome| {
                    if matches!(outcome, Outcome::Done) {
                        self.make_durable(&r)?;
                    }
                    for p in std::iter::once(&r.path).chain(r.path2.iter()) {
                        if vault::join(&self.root, p).is_some() && !vault::is_ignored(p) {
                            self.reindex(p)?;
                        }
                    }
                    Ok(outcome)
                })
                .unwrap_or_else(|e| {
                    eprintln!("rnote-engine: keeping change {}: {e}", r.id);
                    Outcome::Keep
                });
            match outcome {
                Outcome::Done => {
                    self.history.set_state(r.id, State::Done)?;
                    rep.done.push(r.id);
                }
                Outcome::Drop => {
                    self.history.drop_record(r.id)?;
                    rep.dropped.push(r.id);
                }
                Outcome::Keep => {
                    // Save the third text, so the owner can restore any side.
                    if let Ok(Some(d)) = self.read_exact(&r.path)
                        && let Err(e) = self.snap(&d.bytes)
                    {
                        eprintln!("rnote-engine: snapshot of {}: {e}", r.path);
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
        let sealing = self.purge_pending();
        for t in vault::named_files(&self.root, |n| {
            !claimed.contains(n)
                && (n.starts_with(vault::TMP_PREFIX)
                    || (!sealing && n.starts_with(vault::MOVE_PREFIX)))
        }) {
            let name = t.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with(vault::TMP_PREFIX) {
                match fsutil::remove_synced(&t) {
                    Ok(()) => rep.temp_removed += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => eprintln!("rnote-engine: cannot clean {}: {e}", t.display()),
                }
            } else if let Ok(rel) = t.strip_prefix(&self.root) {
                let dest = match name.trim_end_matches(".ready").rsplit('.').next() {
                    Some("enc") => "Recovered.md.enc",
                    Some("pdf") => "Recovered.pdf",
                    Some("canvas") => "Recovered.canvas",
                    Some("rboard") => "Recovered.rboard",
                    _ => "Recovered.md",
                };
                if let Some(path) = rel.with_file_name(dest).to_str()
                    && let Err(e) = self
                        .restore_staged(&t, path)
                        .and_then(|to| self.reindex(&to))
                {
                    eprintln!("rnote-engine: cannot restore {}: {e}", t.display());
                }
            }
        }
        Ok(rep)
    }
}
