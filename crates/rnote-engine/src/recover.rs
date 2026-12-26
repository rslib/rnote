//! Recovery at start: settle each pending change record against the disk with
//! the design's table, finish or abort running renames, then delete leftover
//! `.rnote-tmp-*` files. Only the matching record can retire a staged file.

use std::collections::BTreeSet;
use std::io::{self, ErrorKind};

use rnote_core::Hash;

use crate::fsutil;
use crate::history::{Kind, Record, State};
use crate::vault;
use crate::write::{Vault, Who};
use crate::{Error, Result};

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

pub(crate) fn blocked(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ELOOP | libc::ENOTDIR | libc::ENAMETOOLONG)
    ) || (e.raw_os_error().is_none() && e.kind() == ErrorKind::InvalidInput)
}

impl Vault {
    fn at(&self, rel: &str) -> Result<At> {
        match self.hash_exact(rel) {
            Ok(Some(hash)) => Ok(At::Text(hash)),
            Ok(None) => Ok(At::Gone),
            Err(Error::Io(e)) if blocked(&e) => Ok(At::Unknown),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn recovery_hash(&self, rel: &str) -> Result<Option<Hash>> {
        Ok(match self.at(rel)? {
            At::Text(h) => Some(h),
            At::Gone | At::Unknown => None,
        })
    }

    // A seal must commit its purge before it can retire the displaced clear text.
    pub(crate) fn settle(&self, r: &mut Record, sealing: bool) -> Result<Outcome> {
        if !self.root.is_dir() {
            return Err(io::Error::new(ErrorKind::NotFound, "the vault folder is missing").into());
        }
        let relocated = self.relocate_stage(r);
        let at = self.at(&r.path)?;
        let new = r.new.map(At::Text);
        let parent = r.parent.map(At::Text);
        let dst = r.path2.as_deref().map_or(Ok(At::Gone), |p| self.at(p))?;
        let held = r.tmp.as_deref().map_or(Ok(At::Gone), |p| self.at(p))?;
        if let Some(tmp) = &r.tmp
            && let At::Text(hash) = held
        {
            self.full(&r.path)?;
            let staged = self.full_any(tmp)?;
            let stored = || match self.store.get(&hash) {
                Ok(_) => Ok(true),
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => {
                    Ok(false)
                }
                Err(e) => Err(e),
            };
            let waiting = if r.kind == Kind::Write && at == At::Gone {
                let tmp = staged.with_file_name(format!("{}{}", vault::TMP_PREFIX, r.id));
                let ready = tmp.with_added_extension("ready");
                if ready.try_exists()? {
                    #[cfg(test)]
                    crate::write_tests::step()?;
                    let to = self.place_staged(&ready, &r.path, 1, None)?;
                    if sealing && Some(self.at(&to)?) == new {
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
                        || ((Some(held) == parent || at == At::Gone) && stored()?)
                    {
                        retire()?;
                    } else {
                        self.place_staged(&staged, &r.path, 1, None)?;
                    }
                }
                Kind::Delete => {
                    let to = self.restore_staged(&staged, &r.path)?;
                    self.observe_locked(&to)?;
                    if to != r.path {
                        self.observe_locked(&r.path)?;
                    }
                    return Ok(Outcome::Drop);
                }
                Kind::Move if held == dst => {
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
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    ErrorKind::AlreadyExists
                                        | ErrorKind::NotFound
                                        | ErrorKind::PermissionDenied
                                        | ErrorKind::CrossesDevices
                                ) => {}
                            Err(e) => return Err(e.into()),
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
            let full = self.full(p)?;
            match fsutil::open_in_vault(&self.root, p) {
                Ok(f) => f.sync_all()?,
                Err(e) if e.kind() == ErrorKind::NotFound || blocked(&e) => {}
                Err(e) => return Err(e.into()),
            }
            if let Some(dir) = full.parent() {
                crate::write::seal::sync_kept_dir(dir)?;
            }
        }
        Ok(())
    }

    pub(crate) fn recover_record(&self, r: &mut Record) -> Result<Outcome> {
        let outcome = self
            .settle(r, false)
            .and_then(|outcome| {
                if matches!(outcome, Outcome::Done) {
                    self.make_durable(r)?;
                }
                for p in std::iter::once(&r.path).chain(r.path2.iter()) {
                    if vault::join(&self.root, p).is_some() && !vault::is_ignored(p) {
                        self.reindex(p)?;
                    }
                }
                Ok(outcome)
            })
            .or_else(|e| match e {
                Error::Io(_) => Err(e),
                Error::NotFound(msg) if !self.root.is_dir() => {
                    Err(io::Error::new(ErrorKind::NotFound, msg).into())
                }
                _ => {
                    eprintln!("rnote-engine: keeping change {}: {e}", r.id);
                    Ok(Outcome::Keep)
                }
            })?;
        match outcome {
            Outcome::Done => self.history.set_state(r.id, State::Done)?,
            Outcome::Drop => {
                if let Err(e) = self.restore_highlights(r, false) {
                    if matches!(e, Error::Io(_)) {
                        return Err(e);
                    }
                    eprintln!(
                        "rnote-engine: cannot restore highlights for change {}: {e}",
                        r.id
                    );
                }
                self.history.drop_record(r.id)?;
            }
            Outcome::Keep => {
                // Save the third text, so the owner can restore any side.
                match self.open_exact(&r.path) {
                    Ok(Some(file)) => {
                        if let Some(bytes) = vault::read_limited(&file, vault::LARGE_FILE)? {
                            self.snap(&bytes)?;
                        }
                    }
                    Ok(None) => {}
                    Err(Error::Io(e)) if blocked(&e) => {}
                    Err(e) => return Err(e),
                }
                self.history.set_state(r.id, State::Kept)?;
            }
            Outcome::Abort => self.history.set_state(r.id, State::Aborted)?,
        }
        Ok(outcome)
    }

    fn reverse_undo(&self, row: &mut Record, group: i64, who: &Who) -> Result<bool> {
        let restored = |r: &Record| -> Result<bool> {
            Ok(r.kind != Kind::Move
                || (crate::write::seal::regular(&self.full(&r.path)?)?
                    && self.exists_exact(&r.path)?))
        };
        match row.state {
            State::Done => {}
            State::Pending => match self.recover_record(row)? {
                Outcome::Done => {}
                Outcome::Drop => return Ok(true),
                Outcome::Abort => return restored(row),
                Outcome::Keep => return Ok(false),
            },
            State::Kept => return Ok(false),
            State::Aborted => return restored(row),
        }
        let last = self.history.last_id()?;
        if self.undo(row, Some(group), who).is_ok() {
            return Ok(true);
        }
        // The reversal too can land before its folder sync fails.
        let Some(mut back) = self.history.group(group)?.pop().filter(|r| r.id > last) else {
            return Ok(false);
        };
        if back.state != State::Pending {
            return Ok(back.state == State::Done);
        }
        match self.recover_record(&mut back)? {
            Outcome::Done => Ok(true),
            Outcome::Abort => restored(row),
            Outcome::Drop | Outcome::Keep => Ok(false),
        }
    }

    pub(crate) fn cancel_rollback(
        &self,
        group: i64,
        who: &Who,
        tried: &[Record],
        error: Error,
    ) -> Error {
        let failed = &tried[0];
        let path = failed.path2.as_ref().unwrap_or(&failed.path);
        let mut msg = format!("Could not undo {path}. {error}");
        match self.history.group(group) {
            Err(e) => {
                let paths: Vec<_> = tried
                    .iter()
                    .flat_map(|r| std::iter::once(r.path.as_str()).chain(r.path2.as_deref()))
                    .collect();
                msg.push_str(&format!(". Could not check {}. {e}", paths.join(", ")));
            }
            Ok(rows) => {
                let mut changed = Vec::new();
                let mut remaining = rows.into_iter().rev();
                while let Some(mut row) = remaining.next() {
                    if !matches!(self.reverse_undo(&mut row, group, who), Ok(true)) {
                        let moved_target =
                            row.kind == Kind::Move && !rnote_pdf::is_highlights_sidecar(&row.path);
                        changed.push(row.path);
                        changed.extend(row.path2);
                        if moved_target {
                            // Restoring the links now would point them at the wrong file.
                            changed.extend(
                                remaining.flat_map(|r| std::iter::once(r.path).chain(r.path2)),
                            );
                            break;
                        }
                    }
                }
                if !changed.is_empty() {
                    msg.push_str(&format!(". Could not restore {}", changed.join(", ")));
                } else if let Err(e) = self.history.abort_group(group) {
                    msg.push_str(&format!(". Could not cancel undo group {group}. {e}"));
                }
            }
        }
        if let Err(e) = self.history.publish_now() {
            msg.push_str(&format!(". Could not publish undo group {group}. {e}"));
        }
        match error {
            Error::Conflict(_) => Error::Conflict(msg),
            Error::NotFound(_) => Error::NotFound(msg),
            Error::Bad(_) => Error::Bad(msg),
            Error::Denied(_) => Error::Denied(msg),
            Error::Io(e) => io::Error::new(e.kind(), msg).into(),
            _ => io::Error::other(msg).into(),
        }
    }

    pub(crate) fn recover_highlights(&self, path: Option<&str>) -> Result<()> {
        for pdf in self.history.pdf_deletes(path)? {
            if let Err(e) = self.restore_highlights(&pdf, false) {
                eprintln!(
                    "rnote-engine: cannot restore highlights for change {}: {e}",
                    pdf.id
                );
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
            let outcome = if self.awaiting_purge(&r) {
                None
            } else {
                match self.recover_record(&mut r) {
                    Err(Error::Io(e)) => {
                        eprintln!("rnote-engine: retry change {}: {e}", r.id);
                        None
                    }
                    result => Some(result?),
                }
            };
            let Some(outcome) = outcome else {
                claimed.insert(format!("{}{}", vault::TMP_PREFIX, r.id));
                claimed.insert(format!("{}{}.ready", vault::TMP_PREFIX, r.id));
                continue;
            };
            match outcome {
                Outcome::Done => rep.done.push(r.id),
                Outcome::Drop => rep.dropped.push(r.id),
                Outcome::Keep => rep.kept.push(r.id),
                Outcome::Abort => rep.aborted.push(r.id),
            }
        }
        self.recover_highlights(None)?;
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
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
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
