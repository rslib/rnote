//! The write path of one vault. Every change goes through here in the order the
//! design sets. One lock per vault keeps the writes in one order.

pub(crate) mod seal;

macro_rules! step {
    ($($hook:ident, $path:expr)?) => {
        #[cfg(test)]
        {
            crate::write_tests::step()?;
            $(if let Some(f) = crate::write_tests::$hook.take() { f($path); })?
        }
    };
    (truncate) => {
        #[cfg(test)]
        {
            step!();
            assert!(!crate::write_tests::STOP_AFTER_TRUNCATE.replace(false), "simulated crash");
            if crate::write_tests::FAIL_AFTER_TRUNCATE.replace(false) {
                return Err(io::Error::from_raw_os_error(libc::ENOSPC).into());
            }
        }
    };
}

pub(crate) mod trash;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Seek, Write as _};
use std::ops::Range;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rnote_client::proto::{Ask, Event, SuggestedAct, Suggestion};
use rnote_client::script::ChangeAction;
use rnote_core::Hash;

use crate::collab::CollabState;

use crate::fsutil::{self, open_in_vault, sync_dir};
use crate::history::{History, Kind, NewRecord, Record, State, Writer};
use crate::index::{Index, Update};
use crate::passes::hash_file;
use crate::rules::{Judged, RuleSet, Rules, Ruling};
use crate::stamp::Stamps;
use crate::store::Store;
use crate::vault::{self, FileMeta, LARGE_FILE, MOVE_PREFIX, TMP_PREFIX};

use crate::{Error, Result};

/// Records younger than this always stay.
pub const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
/// The prune removes older records while the store is over this size.
pub const STORE_CAP: u64 = 1 << 30;
/// A stored text that no record uses (a `read` snapshot kept for an edit rebase) goes after this age.
const LOOSE_TEXT_MS: u128 = 24 * 3600 * 1000;
/// Records read per page when history is filtered for an agent.
const HISTORY_PAGE: usize = 200;
const SNAPSHOT_LIMIT: usize = 1024 * 1024;

/// Who asks for a change, and the optional one-line reason it gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    pub writer: Writer,
    pub reason: Option<String>,
}

impl Who {
    pub fn app() -> Who {
        Who {
            writer: Writer::App,
            reason: None,
        }
    }

    pub fn agent(name: &str, reason: Option<&str>) -> Who {
        Who {
            writer: Writer::Agent(name.to_string()),
            reason: reason.map(str::to_string),
        }
    }

    /// The name of the agent, which the rules of the vault bind.
    pub(crate) fn agent_name(&self) -> Option<&str> {
        match &self.writer {
            Writer::Agent(name) => Some(name),
            _ => None,
        }
    }

    /// Fails for a path that this writer cannot see.
    pub(crate) fn check_seen(&self, rules: &Rules, path: &str) -> Result<()> {
        match self.agent_name() {
            Some(_) => rules.check_seen(path),
            None => Ok(()),
        }
    }

    pub(crate) fn check_access(&self, rules: &Rules, path: &str) -> Result<()> {
        self.check_seen(rules, path)?;
        if self.agent_name().is_some() && vault::is_sealed(path) {
            return Err(Error::Denied(rnote_client::proto::SEALED_DENIAL.into()));
        }
        Ok(())
    }

    /// The rules that filter what this writer sees, or `None` when it sees every file.
    pub fn read_filter(&self, rules: &Rules) -> Result<Option<Arc<RuleSet>>> {
        if self.agent_name().is_none() {
            return Ok(None);
        }
        Ok(Some(rules.now()?).filter(|r| !r.hides_nothing()))
    }
}

/// A file as read from disk, from one open.
pub(crate) struct Disk {
    pub bytes: Vec<u8>,
    pub hash: Hash,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Change {
    pub record: i64,
    /// The text hash after the change; none for a delete.
    pub hash: Option<Hash>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome<T = Change> {
    Applied(T),
    /// The change waits for the answer of the owner.
    Suggested(Suggestion),
}

impl<T> Outcome<T> {
    /// The change of a call with [`Answer::None`], which makes no suggestion.
    pub(crate) fn applied(self) -> T {
        match self {
            Outcome::Applied(done) => done,
            Outcome::Suggested(_) => unreachable!("only a call with Answer::Later suggests"),
        }
    }
}

/// How the owner answers when a rule asks.
#[derive(Clone, Copy)]
pub(crate) enum Answer<'a> {
    /// There is nobody to ask, so the change fails.
    None,
    /// The change becomes a suggestion.
    Later,
    /// The owner, or the bot `by`, accepted this suggestion, and so what it asks.
    Given {
        card: &'a Suggestion,
        by: Option<&'a str>,
    },
}

/// True when all of `asks` are for `bot`, so that it may answer them. An empty list is the
/// built-in question to the owner.
pub(crate) fn asks_only(asks: &[Ask], bot: &str) -> bool {
    !asks.is_empty() && asks.iter().all(|a| a.to.as_deref() == Some(bot))
}

/// A change as a suggestion keeps it.
pub(crate) struct Card<'a> {
    pub act: SuggestedAct,
    pub path: &'a str,
    pub base: Option<Hash>,
    pub text: &'a str,
}

/// The files that a delete moved to Trash.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Trashed {
    /// The change record of the last one, which is the note itself.
    pub record: i64,
    pub files: Vec<String>,
}

pub(crate) struct Deleted {
    id: i64,
    highlights: Option<i64>,
}

pub struct Vault {
    pub(crate) trash: trash::Mover,
    pub root: PathBuf,
    data: PathBuf,
    /// When to finish a purge that failed, in ms. 0 when none waits.
    purge_at: std::sync::atomic::AtomicI64,
    pub index: Index,
    pub history: History,
    pub store: Store,
    pub rules: Rules,
    pub store_cap: u64,
    writer: Mutex<()>,
    pub(crate) bibs: crate::bib::BibCache,
    pub collab: Mutex<CollabState>,
    pub(crate) collab_events: tokio::sync::broadcast::Sender<Event>,
    pub(crate) stamps: Stamps,
}

enum Stage {
    Empty,
    Discard,
    Taken,
    Exchanged(Hash),
    Truncated,
    Installed,
}

impl Stage {
    fn install(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if !fsutil::exclusive(from, to)? {
            // After this rename a missing target can be an outside delete after link.
            let ready = from.with_added_extension("ready");
            fsutil::fallback(from, &ready)?;
            let installed = sync_dir(parent(&ready)).and_then(|()| {
                step!();
                fsutil::fallback(&ready, to)
            });
            if let Err(e) = installed {
                if fs::symlink_metadata(&ready).is_ok_and(|m| fsutil::same_file(&m, to)) {
                    *self = Stage::Installed;
                } else {
                    fsutil::fallback(&ready, from)?;
                }
                return Err(e);
            }
        }
        *self = Stage::Installed;
        Ok(())
    }
}

fn conflict(path: &str, why: &str) -> Error {
    Error::Conflict(format!("{path}: {why}"))
}

fn parent(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("."))
}

/// A file of papers or of a citation style, which only the engine tells the app about.
fn is_for_papers(rel: &str) -> bool {
    rnote_core::is_bib_path(rel) || rnote_core::is_style_path(rel)
}

fn name_of(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

impl Vault {
    /// Opens a vault at `root` with its index, history and store under `data`.
    pub fn open(root: &Path, data: &Path) -> Result<Vault> {
        Self::open_with_trash(root, data, None)
    }

    /// Uses a private folder in the test data directory for all moves to Trash.
    pub fn open_for_test(root: &Path, data: &Path) -> Result<Vault> {
        Self::open_with_trash(root, data, Some(trash::temporary(data)?))
    }

    pub(crate) fn open_with_trash(
        root: &Path,
        data: &Path,
        trash: Option<trash::Mover>,
    ) -> Result<Vault> {
        fs::create_dir_all(data)?;
        let vault = Vault {
            #[cfg(test)]
            trash: trash.unwrap_or(trash::temporary(data)?),
            #[cfg(not(test))]
            trash: trash.unwrap_or_else(|| Arc::new(trash::native)),
            data: data.to_owned(),
            purge_at: std::sync::atomic::AtomicI64::new(1),
            root: root.to_path_buf(),
            index: Index::open(&data.join("index.db"))?,
            history: History::open(&data.join("history.db"))?,
            store: Store::open(&data.join("store"))?,
            rules: Rules::default(),
            store_cap: STORE_CAP,
            writer: Mutex::new(()),
            bibs: Default::default(),
            collab: Mutex::new(CollabState::new()),
            collab_events: tokio::sync::broadcast::channel(1024).0,
            stamps: Stamps::default(),
        };
        vault.retry_purge(true);
        Ok(vault)
    }

    /// Holds the vault's writer; a rename keeps it for its whole group.
    pub(crate) fn lock(&self) -> MutexGuard<'_, ()> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The full path of a vault file that changes may touch. No folder on the way
    /// may be a symlink, so a create or move cannot land outside the vault.
    pub(crate) fn full(&self, rel: &str) -> Result<PathBuf> {
        let p = self.full_any(rel)?;
        if vault::is_ignored(rel) {
            return Err(Error::Denied(format!("{rel} is not a vault file")));
        }
        let mut dir = self.root.clone();
        let folders: Vec<&str> = rel.split('/').collect();
        for f in &folders[..folders.len() - 1] {
            dir.push(f);
            match fs::symlink_metadata(&dir) {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(Error::Denied(format!("{rel} goes through a symlink")));
                }
                Ok(m) if !m.is_dir() => return Err(Error::Bad(format!("{rel}: {f} is a file"))),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(p)
    }

    /// A vault path, ignored names allowed, for the temp names recovery looks at.
    pub(crate) fn full_any(&self, rel: &str) -> Result<PathBuf> {
        vault::join(&self.root, rel).ok_or_else(|| Error::Bad(format!("bad path: {rel}")))
    }

    /// Opens `rel` when an entry with exactly that name exists: on a
    /// case-insensitive disk `note.md` also opens `Note.md`, and a write through
    /// it would rename the file.
    pub(crate) fn open_exact(&self, rel: &str) -> Result<Option<fs::File>> {
        let f = match open_in_vault(&self.root, rel) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !fsutil::has_name(&f, name_of(rel).as_ref()) && !self.exists_exact(rel)? {
            return Ok(None);
        }
        Ok(Some(f))
    }

    pub(crate) fn read_exact(&self, rel: &str) -> Result<Option<Disk>> {
        let Some(f) = self.open_exact(rel)? else {
            return Ok(None);
        };
        let limit = vault::read_limit(rel);
        let bytes = vault::read_limited(&f, limit)?.ok_or_else(|| {
            if vault::is_sealed(rel) {
                return Error::Bad("rnote cannot open this file.".into());
            }
            Error::Bad(format!(
                "Cannot open {rel} as text. The file exceeds {} MiB.",
                limit >> 20
            ))
        })?;
        Ok(Some(Disk {
            hash: rnote_core::hash(&bytes),
            bytes,
        }))
    }

    pub(crate) fn read_for_change(&self, rel: &str, limit: u64) -> Result<(Hash, Option<Vec<u8>>)> {
        let mut file = self
            .open_exact(rel)?
            .ok_or_else(|| Error::NotFound(rel.into()))?;
        if limit > 0
            && let Some(bytes) = vault::read_limited(&file, limit)?
        {
            return Ok((rnote_core::hash(&bytes), Some(bytes)));
        }
        file.rewind()?;
        Ok((hash_file(file)?, None))
    }

    pub(crate) fn hash_exact(&self, rel: &str) -> Result<Option<Hash>> {
        #[cfg(test)]
        if name_of(rel).starts_with(MOVE_PREFIX) {
            crate::write_tests::STAGE_HASHES.set(crate::write_tests::STAGE_HASHES.get() + 1);
        }
        Ok(self.open_exact(rel)?.map(hash_file).transpose()?)
    }

    /// True when the folder holds an entry named exactly like the last segment of `rel`.
    pub(crate) fn exists_exact(&self, rel: &str) -> Result<bool> {
        let full = self.full_any(rel)?;
        let name = full.file_name().unwrap_or_default();
        match fs::read_dir(parent(&full)) {
            Ok(rd) => {
                for entry in rd {
                    if entry?.file_name() == name {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Another entry in the folder of `rel` with the same name when case is
    /// ignored, other than `except` (the source of a case-only move).
    pub(crate) fn clash(&self, rel: &str, except: Option<&str>) -> Result<Option<String>> {
        let full = self.full_any(rel)?;
        let want = name_of(rel).to_lowercase();
        let skip = except.map(name_of);
        let rd = match fs::read_dir(parent(&full)) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        Ok(rd.flatten().find_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (n.to_lowercase() == want && Some(n.as_str()) != skip).then_some(n)
        }))
    }

    /// Refuses a new path whose folders exist on disk under another spelling,
    /// so the index never holds two spellings of one folder.
    fn check_folder_case(&self, rel: &str) -> Result<()> {
        let parts: Vec<&str> = rel.split('/').collect();
        let mut dir = self.root.clone();
        for part in &parts[..parts.len() - 1] {
            let Ok(rd) = fs::read_dir(&dir) else {
                return Ok(());
            };
            let names: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            if names.iter().any(|n| n == part) {
                dir.push(part);
                continue;
            }
            if let Some(n) = names
                .iter()
                .find(|n| n.to_lowercase() == part.to_lowercase())
            {
                return Err(Error::Bad(format!(
                    "{rel}: the folder {part} is spelled {n} on disk"
                )));
            }
            return Ok(());
        }
        Ok(())
    }

    pub(crate) fn check_destination(&self, to: &str, from: Option<&str>) -> Result<bool> {
        let case_only = from.filter(|&p| {
            p != to
                && parent(Path::new(p)) == parent(Path::new(to))
                && name_of(p).to_lowercase() == name_of(to).to_lowercase()
        });
        if case_only.is_none() {
            self.check_folder_case(to)?;
        }
        if let Some(other) = self.clash(to, case_only)? {
            return Err(conflict(to, &format!("{other} already exists")));
        }
        Ok(case_only.is_some())
    }

    /// Saves a text in the store when it is small enough and returns its hash.
    pub(crate) fn snap(&self, bytes: &[u8]) -> Result<Hash> {
        if bytes.len() as u64 > LARGE_FILE {
            return Ok(rnote_core::hash(bytes));
        }
        self.keep(bytes)
    }

    /// Saves a text in the store whatever its size, for data a replay needs.
    pub(crate) fn keep(&self, bytes: &[u8]) -> Result<Hash> {
        let (h, n) = self.store.put(bytes)?;
        self.history.add_store_bytes(n as i64)?;
        Ok(h)
    }

    pub(crate) fn read_for_index(&self, rel: &str) -> Result<Option<(FileMeta, Option<Vec<u8>>)>> {
        let f = match open_in_vault(&self.root, rel) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound || crate::recover::blocked(&e) => {
                if !self.root.is_dir() {
                    return Err(Error::NotFound("the vault folder is missing".into()));
                }
                return Ok(None);
            }
            Err(e) => {
                if self
                    .full(rel)
                    .is_ok_and(|p| fs::symlink_metadata(p).is_ok_and(|m| !m.is_file()))
                {
                    return Ok(None);
                }
                return Err(e.into());
            }
        };
        if !fsutil::has_name(&f, name_of(rel).as_ref()) && !self.exists_exact(rel)? {
            return Ok(None);
        }
        let meta = FileMeta::of(&f.metadata()?);
        let bytes = if vault::reads_bytes(rel, meta.size) {
            vault::read_limited(&f, vault::read_limit(rel))?
        } else {
            None
        };
        Ok(Some((meta, bytes)))
    }

    /// Brings the index entry of `rel` in line with the disk, by its exact name.
    pub(crate) fn reindex(&self, rel: &str) -> Result<()> {
        let (meta, bytes) = match self.read_for_index(rel) {
            Ok(Some(file)) => file,
            Ok(None) => return self.index.remove(&[rel.to_string()]),
            Err(Error::Io(e)) => {
                eprintln!("rnote-engine: cannot read {rel}: {e}");
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let up = if let Some(bytes) = bytes {
            Update::prepare(rel, meta, &bytes)
        } else {
            Update::attachment(rel, meta)
        };
        self.index.apply(vec![up])
    }

    /// Creates the folders above `full` and makes each new entry durable.
    fn make_dirs(&self, full: &Path) -> Result<()> {
        let dir = parent(full);
        if dir.is_dir() {
            return Ok(());
        }
        fs::create_dir_all(dir)?;
        let mut d = dir;
        while d != self.root && d.starts_with(&self.root) {
            let up = parent(d);
            sync_dir(up)?;
            d = up;
        }
        Ok(())
    }

    fn stage_path(&self, rel: &str, id: i64) -> Result<String> {
        let suffix = match Path::new(rel).extension().and_then(|s| s.to_str()) {
            Some(ext)
                if ["pdf", "canvas", "rboard", "enc"]
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(ext)) =>
            {
                format!(".{}", ext.to_ascii_lowercase())
            }
            _ => String::new(),
        };
        let tmp = match rel.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{MOVE_PREFIX}{id}{suffix}"),
            None => format!("{MOVE_PREFIX}{id}{suffix}"),
        };
        let full = self.full_any(&tmp)?;
        if full.try_exists()? {
            self.history.drop_record(id)?;
            return Err(conflict(rel, "temporary file exists"));
        }
        self.history.set_tmp(id, &tmp)?;
        Ok(tmp)
    }

    pub(crate) fn restore_staged(&self, staged: &Path, rel: &str) -> Result<String> {
        self.place_staged(staged, rel, 0, None)
    }

    pub(crate) fn place_staged(
        &self,
        staged: &Path,
        rel: &str,
        mut n: usize,
        replay: Option<Hash>,
    ) -> Result<String> {
        let mut stem = rel
            .trim_end_matches(['.', ' '])
            .rsplit_once('.')
            .filter(|(_, ext)| !ext.contains('/'))
            .map_or(rel, |(stem, _)| stem);
        let ext = &rel[stem.len()..];
        loop {
            let to = if n == 0 {
                rel.to_owned()
            } else {
                format!("{stem} (recovered {n}){ext}")
            };
            match fsutil::rename_synced(staged, &self.full(&to)?, true) {
                Ok(()) => return Ok(to),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if replay.is_some() && self.recovery_hash(&to)? == replay {
                        fsutil::remove_synced(staged)?;
                        return Ok(to);
                    }
                    n += 1;
                }
                Err(e) if n > 0 && e.kind() == io::ErrorKind::InvalidFilename => {
                    match stem.char_indices().next_back() {
                        Some((end, c)) if c != '/' => stem = &stem[..end],
                        _ => return Err(e.into()),
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn with_stage(
        &self,
        rel: &str,
        id: i64,
        change: impl FnOnce(&str, &Path, &mut Stage) -> Result<()>,
    ) -> Result<()> {
        step!();
        let name = self.stage_path(rel, id)?;
        step!();
        let staged = self.full_any(&name)?;
        let mut state = Stage::Empty;
        let Err(error) = change(&name, &staged, &mut state) else {
            return Ok(());
        };
        match state {
            Stage::Empty => {}
            Stage::Discard => fsutil::remove_synced(&staged)?,
            Stage::Taken if staged.try_exists()? => {
                self.restore_staged(&staged, rel)?;
            }
            Stage::Exchanged(new) => self.undo_exchange(rel, &name, new)?,
            Stage::Truncated => {
                self.place_staged(&staged, rel, 1, None)?;
                self.finish(id, State::Kept, || self.reindex(rel))?;
                return Err(error);
            }
            // A rename or unlink may have landed before its folder sync failed.
            Stage::Taken | Stage::Installed => return Err(error),
        }
        self.history.drop_record(id)?;
        Err(error)
    }

    fn checked_meta(&self, rel: &str, expect: Hash, why: &str) -> Result<(fs::File, fs::Metadata)> {
        let f = open_in_vault(&self.root, rel).map_err(|_| conflict(rel, why))?;
        #[cfg(test)]
        if crate::write_tests::RENAME_OPEN.replace(false) {
            let full = self.full(rel)?;
            fs::rename(&full, full.with_file_name("A.md"))?;
            #[cfg(not(target_os = "macos"))]
            crate::write_tests::CHECK_NAME.set(true);
        }
        let seen = f.metadata()?;
        if (!fsutil::has_name(&f, name_of(rel).as_ref()) && !self.exists_exact(rel)?)
            || hash_file(&f)? != expect
        {
            return Err(conflict(rel, why));
        }
        Ok((f, seen))
    }

    fn take_checked(
        &self,
        rel: &str,
        stage: &str,
        state: &mut Stage,
        moving: Option<(&fs::File, &fs::Metadata)>,
        expect: Hash,
        why: &str,
    ) -> Result<()> {
        let full = self.full(rel)?;
        let staged = self.full_any(stage)?;
        #[cfg(test)]
        if let Some(action) = crate::write_tests::AFTER_CHECK.take() {
            action(&full);
        }
        // A rename changes ctime, so compare it while the old name is still in place.
        let seen = moving.and_then(|(f, before)| {
            let m = f.metadata().ok()?;
            ((m.ctime(), m.ctime_nsec()) == (before.ctime(), before.ctime_nsec())).then_some(before)
        });
        if let Err(e) = fsutil::rename_noreplace(&full, &staged) {
            return match e.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::AlreadyExists => Err(conflict(rel, why)),
                _ => Err(e.into()),
            };
        }
        *state = Stage::Taken;
        step!();
        sync_dir(parent(&full))?;
        step!(AFTER_STAGE, &full);
        if let Some(seen) = seen {
            let m = fs::symlink_metadata(&staged)?;
            if (m.dev(), m.ino(), FileMeta::of(&m)) == (seen.dev(), seen.ino(), FileMeta::of(seen))
            {
                return Ok(());
            }
        }
        if self.hash_exact(stage)? != Some(expect) {
            return Err(conflict(rel, why));
        }
        Ok(())
    }

    pub(crate) fn undo_exchange(&self, rel: &str, stage: &str, new: Hash) -> Result<()> {
        let full = self.full(rel)?;
        let staged = self.full_any(stage)?;
        if self.hash_exact(rel).ok().flatten() == Some(new) {
            match fsutil::exchange(&staged, &full) {
                Ok(true) => {
                    sync_dir(parent(&full))?;
                    // Another sync can replace the note even during the undo.
                    if self.hash_exact(stage).ok().flatten() == Some(new) {
                        return Ok(fsutil::remove_synced(&staged)?);
                    }
                }
                Ok(false) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.restore_staged(&staged, rel)?;
        Ok(())
    }

    /// Replaces the text of `rel`, which must still hash to `expect`.
    /// With `utf8`, refuses when the current bytes are not valid UTF-8.
    pub(crate) fn do_write(
        &self,
        rel: &str,
        expect: Hash,
        new: &[u8],
        utf8: bool,
        group: Option<i64>,
        who: &Who,
    ) -> Result<i64> {
        let full = self.full(rel)?;
        let cur = self
            .read_exact(rel)?
            .ok_or_else(|| Error::NotFound(rel.to_string()))?;
        if cur.hash != expect {
            return Err(conflict(rel, "the note changed since it was read"));
        }
        if utf8 && std::str::from_utf8(&cur.bytes).is_err() {
            return Err(Error::Bad(format!(
                "{rel} is not valid UTF-8 and its read text was lossy; write with lossy to replace it"
            )));
        }
        self.snap(&cur.bytes)?;
        drop(cur.bytes);
        let new_hash = self.snap(new)?;
        let id = self.history.begin(&NewRecord {
            group,
            kind: Kind::Write,
            path: rel,
            path2: None,
            parent: Some(cur.hash),
            new: Some(new_hash),
            writer: &who.writer,
            reason: who.reason.as_deref(),
        })?;
        let tmp = parent(&full).join(format!("{TMP_PREFIX}{id}"));
        let mut temp_live = false;
        let why = "the note changed during the write";
        let missing = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => conflict(rel, why),
            _ => e.into(),
        };
        let result = self.with_stage(rel, id, |stage, staged, state| {
            fsutil::write_new(&tmp, new)?;
            temp_live = true;
            step!();
            fsutil::copy_attrs(&full, &tmp)?;
            fs::File::open(&tmp)?.sync_all()?;
            let (_open, seen) = self.checked_meta(rel, expect, why)?;
            step!();
            fsutil::rename_noreplace(&tmp, staged)?;
            temp_live = false;
            *state = Stage::Discard;
            step!(AFTER_CHECK, &full);
            if seen.nlink() > 1 {
                sync_dir(parent(&full))?;
                let mut w = fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&full)
                    .map_err(missing)?;
                let m = w.metadata()?;
                if (m.dev(), m.ino()) != (seen.dev(), seen.ino())
                    || self.hash_exact(rel)? != Some(expect)
                {
                    return Err(conflict(rel, "the note was replaced during the write"));
                }
                w.set_len(0)?;
                *state = Stage::Truncated;
                step!(truncate);
                w.write_all(new)?;
                step!();
                w.sync_all()?;
                if self.hash_exact(rel)? != Some(new_hash) {
                    return Err(conflict(rel, why));
                }
            } else if fsutil::exchange(staged, &full).map_err(missing)? {
                *state = Stage::Exchanged(new_hash);
                step!();
                sync_dir(parent(&full))?;
                step!(AFTER_STAGE, &full);
                if self.hash_exact(stage)? != Some(expect) {
                    return Err(conflict(rel, why));
                }
            } else {
                fsutil::rename_noreplace(staged, &tmp)?;
                temp_live = true;
                *state = Stage::Empty;
                step!();
                self.take_checked(rel, stage, state, None, expect, why)?;
                if let Err(e) = state.install(&tmp, &full) {
                    if matches!(state, Stage::Installed) {
                        temp_live = false;
                        return Err(e.into());
                    }
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        if self.store.get(&expect).is_ok()
                            && self.hash_exact(stage)? == Some(expect)
                        {
                            *state = Stage::Discard;
                        }
                        return Err(conflict(rel, why));
                    }
                    return Err(e.into());
                }
                temp_live = false;
                step!();
                sync_dir(parent(&full))?;
            }
            *state = Stage::Installed;
            self.commit_part(rel, expect, new_hash)?;
            step!();
            Ok(fsutil::remove_synced(staged)?)
        });
        if temp_live {
            fsutil::remove_synced(&tmp)?;
        }
        result?;
        if who.agent_name().is_some() || who.reason.is_some() {
            self.stamps.forget(rel);
        }
        self.finish(id, State::Done, || self.reindex(rel))?;
        Ok(id)
    }

    pub(crate) fn do_create(
        &self,
        rel: &str,
        bytes: &[u8],
        group: Option<i64>,
        who: &Who,
    ) -> Result<i64> {
        let full = self.full(rel)?;
        self.check_destination(rel, None)?;
        let h = self.snap(bytes)?;
        let id = self.history.begin(&NewRecord {
            group,
            kind: Kind::Create,
            path: rel,
            path2: None,
            parent: None,
            new: Some(h),
            writer: &who.writer,
            reason: who.reason.as_deref(),
        })?;
        self.make_dirs(&full)?;
        let tmp = parent(&full).join(format!("{TMP_PREFIX}{id}"));
        fsutil::write_new(&tmp, bytes)?;
        match fsutil::rename_synced(&tmp, &full, true) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                fs::remove_file(&tmp)?;
                self.history.drop_record(id)?;
                return Err(conflict(rel, "a file with this name exists"));
            }
            Err(e) => return Err(e.into()),
        }
        self.stamps.forget(rel);
        self.finish(id, State::Done, || self.reindex(rel))?;
        Ok(id)
    }

    fn begin_delete(&self, rel: &str, hash: Hash, group: Option<i64>, who: &Who) -> Result<i64> {
        self.history.begin(&NewRecord {
            group,
            kind: Kind::Delete,
            path: rel,
            path2: None,
            parent: Some(hash),
            new: None,
            writer: &who.writer,
            reason: who.reason.as_deref(),
        })
    }

    fn retire_highlights(&self, rel: &str, hash: Hash, id: i64) -> Result<()> {
        self.with_stage(rel, id, |stage, staged, state| {
            let why = "the note changed during the delete";
            self.checked_meta(rel, hash, why)?;
            self.take_checked(rel, stage, state, None, hash, why)?;
            Ok(fsutil::remove_synced(staged)?)
        })?;
        self.stamps.forget(rel);
        self.finish(id, State::Done, || self.index.remove(&[rel.to_string()]))
    }

    fn do_delete(
        &self,
        rel: &str,
        hash: Hash,
        sidecar: Option<(String, Disk)>,
        group: Option<i64>,
        who: &Who,
    ) -> Result<Deleted> {
        self.full(rel)?;
        // Both records must exist before the highlights can leave the vault.
        let side = if let Some((s, disk)) = &sidecar {
            self.keep(&disk.bytes)?;
            Some(self.begin_delete(s, disk.hash, group, who)?)
        } else {
            None
        };
        let id = self.begin_delete(rel, hash, group, who)?;
        if let (Some((s, disk)), Some(side)) = (&sidecar, side)
            && let Err(e) = self.retire_highlights(s, disk.hash, side)
        {
            if !self.exists_exact(s)? {
                self.do_create(s, &disk.bytes, None, &Who::app())?;
            }
            self.history.drop_record(id)?;
            return Err(e);
        }
        let name = sidecar.as_ref().map(|(s, _)| s.as_str());
        self.trash_file(rel, hash, id, name)?;
        Ok(Deleted {
            id,
            highlights: side,
        })
    }

    pub(crate) fn restore_highlights(&self, pdf: &Record, cancelled: bool) -> Result<()> {
        let Some(group) = pdf.group else {
            return Ok(());
        };
        if pdf.kind != Kind::Delete || !rnote_pdf::is_pdf_path(&pdf.path) {
            return Ok(());
        }
        let Ok(file) = open_in_vault(&self.root, &pdf.path) else {
            return Ok(());
        };
        let path = rnote_pdf::sidecar_path(&pdf.path);
        if (fsutil::has_name(&file, name_of(&pdf.path).as_ref()) || self.exists_exact(&pdf.path)?)
            && !self.exists_exact(&path)?
            && let Some(side) = self.history.last_at(&path)?
            && side.group == Some(group)
            && side.kind == Kind::Delete
            && side.state == State::Done
            && (cancelled || Some(hash_file(file)?) == pdf.parent)
        {
            self.undo(&side, None, &Who::app())?;
        }
        Ok(())
    }

    /// Moves the file `from` to `to` without replacing an existing destination.
    pub(crate) fn do_move(
        &self,
        from: &str,
        to: &str,
        expect: Option<Hash>,
        group: Option<i64>,
        who: &Who,
    ) -> Result<i64> {
        self.full(from)?;
        let dst = self.full(to)?;
        let limit = if vault::has_text_history(from) {
            LARGE_FILE
        } else {
            0
        };
        let (hash, bytes) = self.read_for_change(from, limit)?;
        if expect.is_some_and(|e| e != hash) {
            return Err(conflict(from, "the file changed since it was read"));
        }
        let case_only = self.check_destination(to, Some(from))?;
        if let Some(bytes) = bytes {
            self.snap(&bytes)?;
        }
        let id = self.history.begin(&NewRecord {
            group,
            kind: Kind::Move,
            path: from,
            path2: Some(to),
            parent: Some(hash),
            new: Some(hash),
            writer: &who.writer,
            reason: who.reason.as_deref(),
        })?;
        if !case_only {
            self.make_dirs(&dst)?;
        }
        self.with_stage(from, id, |stage, staged, state| {
            let why = "the file changed during the move";
            let (open, seen) = self.checked_meta(from, hash, why)?;
            self.take_checked(from, stage, state, Some((&open, &seen)), hash, why)?;
            match state.install(staged, &dst) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(conflict(to, "a file with this name exists"));
                }
                other => other?,
            }
            step!();
            sync_dir(parent(&dst))?;
            if parent(staged) != parent(&dst) {
                sync_dir(parent(staged))?;
            }
            Ok(())
        })?;
        self.finish(id, State::Done, || {
            self.move_presence(from, to);
            self.index.remove(&[from.to_string()])?;
            self.reindex(to)
        })?;
        Ok(id)
    }

    /// Marks record `id` final, runs `index`, then publishes it, so a subscriber or
    /// a `history` reader that reads the index sees this change. A failed index
    /// update still publishes: the change landed, and `observe` later fixes the
    /// index without a second record.
    fn finish(&self, id: i64, s: State, index: impl FnOnce() -> Result<()>) -> Result<()> {
        step!();
        self.history.set_state_quiet(id, s)?;
        step!();
        let r = index();
        step!();
        self.history.publish()?;
        r
    }

    /// Reads a file. A small text also goes in the store, so a later edit with
    /// this hash can rebase on it.
    pub fn read(&self, rel: &str, who: &Who) -> Result<(Vec<u8>, Hash)> {
        self.reach(rel, who)?;
        let d = self
            .read_exact(rel)?
            .ok_or_else(|| Error::NotFound(rel.to_string()))?;
        if vault::has_text_history(rel) {
            self.snap(&d.bytes)?;
        }
        Ok((d.bytes, d.hash))
    }

    /// The full path of `rel` for a writer that may see it. An agent must spell the folders as
    /// the disk does, else a rule for `Journal/` would not see a change in `JOURNAL/`.
    pub(crate) fn reach(&self, rel: &str, who: &Who) -> Result<PathBuf> {
        who.check_access(&self.rules, rel)?;
        let full = self.full(rel)?;
        if who.agent_name().is_some()
            && let Some((folder, _)) = rel.rsplit_once('/')
            && !fsutil::is_spelled(&self.root, folder)
        {
            return Err(Error::Bad(format!(
                "{rel}: the vault spells this folder in another way"
            )));
        }
        Ok(full)
    }

    /// Replaces the whole text; a conflict when the note no longer hashes to `base`.
    /// Refuses a note whose bytes are not valid UTF-8, since its read text was lossy.
    pub fn write(&self, rel: &str, base: Hash, text: &[u8], who: &Who) -> Result<Change> {
        let done = self.write_inner(rel, base, text, false, who, Answer::None)?;
        Ok(done.applied())
    }

    /// Whole-file write for daemon ops: queues a `Suggestion` when a rule asks or when an
    /// active user caret overlaps the edited lines.
    pub fn write_or_suggest(
        &self,
        rel: &str,
        base: Hash,
        text: &str,
        lossy: bool,
        who: &Who,
    ) -> Result<Outcome> {
        self.write_inner(rel, base, text.as_bytes(), lossy, who, Answer::Later)
    }

    /// Stops a change that a rule denies or asks about. It gives the suggestion when the
    /// change waits for the owner and `None` when it may go on.
    pub(crate) fn answer_ruling(
        &self,
        ruling: Ruling,
        answer: Answer<'_>,
        card: Card<'_>,
        who: &Who,
    ) -> Result<Option<Suggestion>> {
        let why = match ruling {
            Ruling::Allow => None,
            Ruling::Deny(why) => return Err(Error::Denied(why)),
            Ruling::Ask(why) => Some(why),
        };
        // The yes of a bot is for the file as the bot saw it, also when no rule asks now.
        if let Answer::Given { card: s, by } = answer
            && by.is_some()
            && s.base != card.base.map(|b| b.to_string()).unwrap_or_default()
        {
            self.renew_suggestion(s, card, why.unwrap_or_else(|| s.why.clone()));
            return Err(conflict(
                &s.path,
                "the file changed after the agent asked; look at the change again",
            ));
        }
        let Some(why) = why else { return Ok(None) };
        match answer {
            Answer::None => {
                let what = match card.act {
                    SuggestedAct::Edit => "edit",
                    SuggestedAct::Create => "create",
                    SuggestedAct::Rename { .. } => "rename",
                    SuggestedAct::Delete => "delete",
                };
                let what = std::iter::once(format!("{what} {}", card.path));
                let what = what.chain(why.into_iter().map(|w| w.text));
                Err(Error::NeedsApproval(what.collect::<Vec<_>>().join(": ")))
            }
            Answer::Later => self.queue_suggestion(card, who, why, false).map(Some),
            Answer::Given { card: shown, by }
                if why.iter().all(|w| shown.why.contains(w))
                    && by.is_none_or(|bot| asks_only(&why, bot)) =>
            {
                Ok(None)
            }
            Answer::Given { card: shown, .. } => {
                self.renew_suggestion(shown, card, why);
                Err(conflict(
                    &shown.path,
                    "the rules ask something new about this change; look at it again",
                ))
            }
        }
    }

    /// Stamps the edit of `rel` from `cur` to `new` and judges it. Gives the text to write, or
    /// the suggestion that waits.
    pub(crate) fn suggest_edit<'t>(
        &self,
        j: &mut Judged<'_>,
        rel: &str,
        cur: &Disk,
        typed: &'t str,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome<Cow<'t, str>>> {
        if !j.binds() {
            return Ok(Outcome::Applied(typed.into()));
        }
        let new = match answer {
            // The suggestion has its stamps already.
            Answer::Given { .. } => typed.into(),
            _ => j.stamp(rel, Some(&cur.bytes), typed)?,
        };
        let (before, after) = (
            j.file(rel, Some(&cur.bytes)),
            j.file(rel, Some(new.as_bytes())),
        );
        let ruling = j.rule(ChangeAction::Edit, Some(before), Some(after))?;
        let card = Card {
            act: SuggestedAct::Edit,
            path: rel,
            base: Some(cur.hash),
            text: &new,
        };
        if matches!(ruling, Ruling::Ask(_)) || matches!(answer, Answer::Given { .. }) {
            self.snap(&cur.bytes)?;
        }
        if let Some(s) = self.answer_ruling(ruling, answer, card, who)? {
            return Ok(Outcome::Suggested(s));
        }
        let cur_text = String::from_utf8_lossy(&cur.bytes);
        let by_bot = matches!(answer, Answer::Given { by: Some(_), .. });
        let typing = (by_bot || matches!(answer, Answer::Later))
            && self.lock_collab().caret_overlaps(rel, &cur_text, typed);
        if !typing {
            return Ok(Outcome::Applied(new));
        }
        if by_bot {
            return Err(conflict(rel, "the owner types there now; try again"));
        }
        self.snap(&cur.bytes)?;
        let card = Card {
            act: SuggestedAct::Edit,
            path: rel,
            base: Some(cur.hash),
            text: &new,
        };
        self.queue_suggestion(card, who, Vec::new(), true)
            .map(Outcome::Suggested)
    }

    fn write_inner(
        &self,
        rel: &str,
        base: Hash,
        given: &[u8],
        lossy: bool,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome> {
        let done = self.judged(who, |j| {
            self.reach(rel, who)?;
            text_only(rel)?;
            let _w = self.lock();
            let mut text = Cow::Borrowed(given);
            if j.binds() {
                let cur = self
                    .read_exact(rel)?
                    .ok_or_else(|| Error::NotFound(rel.to_string()))?;
                if cur.hash != base {
                    return Err(conflict(rel, "the note changed since it was read"));
                }
                if !lossy && std::str::from_utf8(&cur.bytes).is_err() {
                    return Err(Error::Bad(format!(
                        "{rel} is not valid UTF-8 and its read text was lossy; write with lossy to replace it"
                    )));
                }
                let new = std::str::from_utf8(given)
                    .map_err(|_| Error::Bad(format!("{rel}: text is not valid UTF-8")))?;
                match self.suggest_edit(j, rel, &cur, new, who, answer)? {
                    Outcome::Suggested(s) => return Ok(Outcome::Suggested(s)),
                    Outcome::Applied(Cow::Owned(new)) => text = Cow::Owned(new.into_bytes()),
                    Outcome::Applied(Cow::Borrowed(_)) => {}
                }
            }
            let id = self.do_write(rel, base, &text, !lossy, None, who)?;
            let hash = rnote_core::hash(&text);
            self.await_stamp(rel, who, id, Some(base), hash);
            Ok(Outcome::Applied(Change {
                record: id,
                hash: Some(hash),
            }))
        })?;
        self.after_write();
        Ok(done)
    }

    /// Replaces `old`, which must occur once, with `new`. With a stale `base` it
    /// still applies when `old` occurs once now and lies outside every byte range
    /// that changed since `base`.
    pub fn edit(&self, rel: &str, base: Hash, old: &str, new: &str, who: &Who) -> Result<Change> {
        let done = self.edit_inner(rel, base, old, new, who, Answer::None)?;
        Ok(done.applied())
    }

    /// Targeted edit for daemon ops: queues a `Suggestion` when a rule asks or when an
    /// active user caret overlaps the edited lines.
    pub fn edit_or_suggest(
        &self,
        rel: &str,
        base: Hash,
        old: &str,
        new: &str,
        who: &Who,
    ) -> Result<Outcome> {
        self.edit_inner(rel, base, old, new, who, Answer::Later)
    }

    fn edit_inner(
        &self,
        rel: &str,
        base: Hash,
        old: &str,
        new: &str,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome> {
        let done = self.judged(who, |j| {
            self.reach(rel, who)?;
            text_only(rel)?;
            if vault::is_sealed(rel) {
                return Err(Error::Bad("Replace the whole encrypted note.".into()));
            }
            let _w = self.lock();
            let cur = self
                .read_exact(rel)?
                .ok_or_else(|| Error::NotFound(rel.to_string()))?;
            let cur_text = std::str::from_utf8(&cur.bytes).map_err(|_| {
                Error::Bad(format!("{rel} is not valid UTF-8; use a whole-file write"))
            })?;
            let at = if cur.hash == base {
                locate(cur_text, old).map_err(Error::Bad)?
            } else {
                let base_bytes = match self.store.get(&base) {
                    Ok(b) => b,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        return Err(conflict(
                            rel,
                            "the note changed and the text you read is unknown; read it again",
                        ));
                    }
                    Err(e) => return Err(e.into()),
                };
                let base_text = String::from_utf8_lossy(&base_bytes);
                rebase(&base_text, cur_text, old).map_err(|why| conflict(rel, &why))?
            };
            let mut text = String::with_capacity(cur_text.len() + new.len());
            text.push_str(&cur_text[..at]);
            text.push_str(new);
            text.push_str(&cur_text[at + old.len()..]);
            let text = match self.suggest_edit(j, rel, &cur, &text, who, answer)? {
                Outcome::Suggested(s) => return Ok(Outcome::Suggested(s)),
                Outcome::Applied(text) => text,
            };
            let id = self.do_write(rel, cur.hash, text.as_bytes(), false, None, who)?;
            let hash = rnote_core::hash(text.as_bytes());
            self.await_stamp(rel, who, id, Some(cur.hash), hash);
            Ok(Outcome::Applied(Change {
                record: id,
                hash: Some(hash),
            }))
        })?;
        self.after_write();
        Ok(done)
    }

    pub fn create(&self, rel: &str, text: &[u8], who: &Who) -> Result<Change> {
        Ok(self.create_inner(rel, text, who, Answer::None)?.applied())
    }

    /// Like `create`, and queues a `Suggestion` when a rule asks.
    pub fn create_or_suggest(&self, rel: &str, text: &str, who: &Who) -> Result<Outcome> {
        self.create_inner(rel, text.as_bytes(), who, Answer::Later)
    }

    fn create_inner(
        &self,
        rel: &str,
        text: &[u8],
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome> {
        let done = self.judged(who, |j| {
            let _w = self.lock();
            self.create_locked(j, rel, text, who, answer)
        })?;
        self.after_write();
        Ok(done)
    }

    pub(crate) fn create_locked(
        &self,
        j: &mut Judged<'_>,
        rel: &str,
        given: &[u8],
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome> {
        self.reach(rel, who)?;
        text_only(rel)?;
        let mut text = Cow::Borrowed(given);
        if j.binds() {
            if let Some(other) = self.clash(rel, None)? {
                return Err(conflict(rel, &format!("{other} already exists")));
            }
            if !matches!(answer, Answer::Given { .. })
                && let Ok(typed) = std::str::from_utf8(given)
                && let Cow::Owned(new) = j.stamp(rel, None, typed)?
            {
                text = Cow::Owned(new.into_bytes());
            }
            let after = j.file(rel, Some(&text));
            let ruling = j.rule(ChangeAction::Create, None, Some(after))?;
            let card = Card {
                act: SuggestedAct::Create,
                path: rel,
                base: None,
                text: &String::from_utf8_lossy(&text),
            };
            if let Some(s) = self.answer_ruling(ruling, answer, card, who)? {
                return Ok(Outcome::Suggested(s));
            }
        }
        let id = self.do_create(rel, &text, None, who)?;
        let hash = rnote_core::hash(&text);
        self.await_stamp(rel, who, id, None, hash);
        Ok(Outcome::Applied(Change {
            record: id,
            hash: Some(hash),
        }))
    }

    /// Deletes a file; with `base`, only while it still hashes to it.
    /// A PDF delete also removes its hidden highlights sidecar in the same group.
    pub fn delete(&self, rel: &str, base: Option<Hash>, who: &Who) -> Result<Change> {
        Ok(self.delete_inner(rel, base, who, Answer::None)?.applied())
    }

    /// Like `delete`, and queues a `Suggestion` when a rule asks.
    pub fn delete_or_suggest(&self, rel: &str, base: Option<Hash>, who: &Who) -> Result<Outcome> {
        self.delete_inner(rel, base, who, Answer::Later)
    }

    fn delete_inner(
        &self,
        rel: &str,
        base: Option<Hash>,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome> {
        let done = self.judged(who, |j| {
            let _w = self.lock();
            self.delete_locked(j, rel, base, who, answer)
        })?;
        let done = self.finish_delete(done)?;
        self.after_write();
        Ok(done)
    }

    /// Deletes `rel` as `delete` does and the files `with` in the same group. A file that is gone
    /// already is no error. A file too large for the history is in no group, so the rest can
    /// come back without it.
    pub fn delete_with(
        &self,
        rel: &str,
        base: Option<Hash>,
        with: &[String],
        who: &Who,
    ) -> Result<Trashed> {
        if who.agent_name().is_some() {
            return Err(Error::Denied("An agent deletes files one by one.".into()));
        }
        let done = {
            let _w = self.lock();
            self.full(rel)?;
            let read = |rel: &str| {
                let (hash, bytes) = self.read_for_change(rel, LARGE_FILE)?;
                Ok((hash, bytes, self.highlights_of(rel)?))
            };
            let note = read(rel)?;
            if base.is_some_and(|base| base != note.0) {
                return Err(conflict(rel, "the note changed since it was read"));
            }
            let mut files = Vec::new();
            let with: std::collections::BTreeSet<_> = with.iter().filter(|p| *p != rel).collect();
            for rel in with.iter().copied() {
                self.full(rel)?;
                // The highlights go with their PDF.
                if rnote_pdf::is_highlights_sidecar(rel) {
                    continue;
                }
                match read(rel) {
                    Ok(file) => files.push((rel.as_str(), file)),
                    Err(Error::NotFound(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            files.push((rel, note));
            let group = Some(self.history.new_group()?);
            let mut done = Trashed::default();
            for (rel, (hash, bytes, side)) in files {
                let group = match (&bytes, &side) {
                    (None, None) => None,
                    (None, Some(_)) => Some(self.history.new_group()?),
                    (Some(_), _) => group,
                };
                if let Some(bytes) = bytes {
                    self.snap(&bytes)?;
                }
                done.record = self.do_delete(rel, hash, side, group, who)?.id;
                done.files.push(rel.to_string());
            }
            self.drop_empty_folders(rel, with.iter().map(|p| p.as_str()));
            done
        };
        self.after_write();
        Ok(done)
    }

    /// The highlights of the PDF `rel`, when they could come back after a delete.
    fn highlights_of(&self, rel: &str) -> Result<Option<(String, Disk)>> {
        if !rnote_pdf::is_pdf_path(rel) {
            return Ok(None);
        }
        let side = rnote_pdf::sidecar_path(rel);
        let Some(disk) = self.read_exact(&side)? else {
            return Ok(None);
        };
        self.check_highlights(&side)?;
        Ok(Some((side, disk)))
    }

    /// Refuses a delete of the highlights `side` that could not come back.
    fn check_highlights(&self, side: &str) -> Result<()> {
        self.full(side)?;
        self.check_folder_case(side)?;
        match self.clash(side, Some(side))? {
            Some(other) => Err(conflict(side, &format!("{other} already exists"))),
            None => Ok(()),
        }
    }

    pub(crate) fn finish_delete(&self, done: Outcome<Deleted>) -> Result<Outcome> {
        Ok(match done {
            Outcome::Suggested(s) => Outcome::Suggested(s),
            Outcome::Applied(done) => Outcome::Applied(Change {
                record: done.id,
                hash: None,
            }),
        })
    }

    pub(crate) fn delete_locked(
        &self,
        j: &mut Judged<'_>,
        rel: &str,
        base: Option<Hash>,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome<Deleted>> {
        self.reach(rel, who)?;
        if rnote_pdf::is_highlights_sidecar(rel) {
            return Err(Error::Denied(
                "Move the PDF to Trash with its highlights.".into(),
            ));
        }
        let sidecar = rnote_pdf::is_pdf_path(rel).then(|| rnote_pdf::sidecar_path(rel));
        let sidecar = match sidecar {
            Some(s) => self.read_exact(&s)?.map(|disk| (s, disk)),
            None => None,
        };
        let limit = if j.binds() && vault::is_text(rel) {
            vault::read_limit(rel)
        } else {
            LARGE_FILE
        };
        let (hash, bytes) = self.read_for_change(rel, limit)?;
        if base.is_some_and(|base| base != hash) {
            return Err(conflict(rel, "the note changed since it was read"));
        }
        if j.binds() {
            let before = j.file(rel, bytes.as_deref());
            let ruling = j.rule(ChangeAction::Delete, Some(before), None)?;
            // The highlights of a PDF go with it, so the owner answers for both.
            let both = match &sidecar {
                Some((_, side)) => rnote_core::hash(format!("{} {}", hash, side.hash).as_bytes()),
                None => hash,
            };
            let card = Card {
                act: SuggestedAct::Delete,
                path: rel,
                base: Some(both),
                text: "",
            };
            if let Answer::Given { card: s, .. } = answer
                && s.base != both.to_string()
            {
                let why = match ruling {
                    Ruling::Deny(why) => return Err(Error::Denied(why)),
                    Ruling::Ask(why) => why,
                    Ruling::Allow => s.why.clone(),
                };
                self.renew_suggestion(s, card, why);
                return Err(conflict(
                    rel,
                    "the file changed after the agent asked to delete it; look at it again",
                ));
            }
            if let Some(s) = self.answer_ruling(ruling, answer, card, who)? {
                return Ok(Outcome::Suggested(s));
            }
        }
        if let Some((s, _)) = &sidecar {
            self.check_highlights(s)?;
        }
        let group = sidecar
            .is_some()
            .then(|| self.history.new_group())
            .transpose()?;
        if let Some(bytes) = bytes {
            self.snap(&bytes)?;
        }
        Ok(Outcome::Applied(
            self.do_delete(rel, hash, sidecar, group, who)?,
        ))
    }

    /// Change records, newest first, for one path or the whole vault. An agent
    /// sees only records whose every path its read rule allows. All pages come
    /// from one snapshot, so a record published meanwhile cannot split them.
    pub fn history(&self, rel: Option<&str>, limit: usize, who: &Who) -> Result<Vec<Record>> {
        if let Some(p) = rel {
            who.check_seen(&self.rules, p)?;
        }
        self.history.snapshot(|snap| {
            let mut out = Vec::new();
            let mut before = None;
            while out.len() < limit {
                let page = snap.list_before(rel, before.as_ref(), HISTORY_PAGE)?;
                let Some(last) = page.last() else { break };
                before = Some(last.clone());
                for r in page {
                    if self.visible(&r, who)? && out.len() < limit {
                        out.push(r);
                    }
                }
            }
            Ok(out)
        })
    }

    /// Final records after record `after`, oldest first, that `who` may read.
    pub fn history_after(
        &self,
        rel: Option<&str>,
        after: i64,
        limit: usize,
        who: &Who,
    ) -> Result<Vec<Record>> {
        if let Some(p) = rel {
            who.check_seen(&self.rules, p)?;
        }
        self.history.snapshot(|snap| {
            let mut out = Vec::new();
            let mut from = after;
            while out.len() < limit {
                let page = snap.list_after(rel, from, HISTORY_PAGE)?;
                let Some(last) = page.last() else { break };
                from = last.seq.unwrap_or(from);
                for r in page {
                    if self.visible(&r, who)? && out.len() < limit {
                        out.push(r);
                    }
                }
            }
            Ok(out)
        })
    }

    /// Reads one snapshot's UTF-8 text by blake3 hash for the desktop app's diff view.
    /// Agents are refused because a hash says nothing of a hidden path.
    pub fn snapshot(&self, hex: &str, who: &Who) -> Result<Option<String>> {
        if !matches!(who.writer, Writer::App) {
            return Err(Error::Denied("Only the app can read snapshots.".into()));
        }
        let h: Hash = hex
            .parse()
            .map_err(|e: String| Error::Bad(format!("hash: {e}")))?;
        let bytes = match self.store.get(&h) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if bytes.len() > SNAPSHOT_LIMIT {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// True when `who` may read each path that record `r` names.
    pub fn visible(&self, r: &Record, who: &Who) -> Result<bool> {
        let Some(rules) = who.read_filter(&self.rules)? else {
            return Ok(true);
        };
        let mut paths = std::iter::once(&r.path).chain(&r.path2);
        Ok(!paths.any(|p| rules.hides(p)))
    }

    /// Undoes record `id` through the normal steps, so it never overwrites a newer text.
    /// Only the owner can restore highlights alone when a PDF move is unverified.
    pub fn rollback(&self, id: i64, who: &Who) -> Result<Vec<i64>> {
        let out = self.judged(who, |j| {
            let _w = self.lock();
            // Gives each final record a seq first, so `check_later` sees them all.
            self.history.publish()?;
            let rec = self
                .history
                .get(id)?
                .ok_or_else(|| Error::NotFound(format!("change {id}")))?;
            let group = rec.group;
            let recs = match group {
                Some(g) => {
                    let mut rows = self.history.group(g)?;
                    if who.agent_name().is_none()
                        && rec.kind == Kind::Delete
                        && rec.state == State::Done
                        && let Some(pdf) = rnote_pdf::pdf_of_sidecar(&rec.path)
                    {
                        if self.exists_exact(&rec.path)? {
                            return Err(conflict(
                                &rec.path,
                                "the highlights are already in the vault",
                            ));
                        }
                        rows.retain(|r| {
                            !(r.path == pdf && r.kind == Kind::Delete && r.state == State::Kept)
                        });
                    }
                    rows
                }
                None => vec![rec],
            };
            if let Some(r) = recs.iter().find(|r| r.state != State::Done) {
                return Err(Error::Bad(format!(
                    "change {} is {:?}, not done",
                    r.id, r.state
                )));
            }
            for path in recs
                .iter()
                .flat_map(|r| std::iter::once(&r.path).chain(&r.path2))
            {
                if who.check_seen(&self.rules, path).is_err() {
                    return Err(Error::Denied(format!("change {id} is hidden from agents")));
                }
                who.check_access(&self.rules, path)?;
            }
            self.check_later(id, &recs, group)?;
            self.check_undo(&recs)?;
            self.judge_undo(j, &recs, who)?;
            let group = if recs.len() > 1 {
                Some(self.history.new_group()?)
            } else {
                None
            };
            let who = Who {
                writer: who.writer.clone(),
                reason: Some(format!("rollback of change {id}")),
            };
            let mut out = Vec::new();
            if let [pdf, side] = recs.as_slice()
                && pdf.kind == Kind::Create
                && side.kind == Kind::Create
                && rnote_pdf::pdf_of_sidecar(&side.path).as_deref() == Some(&pdf.path)
            {
                let cur = self.created_file(pdf)?;
                let highlights = self.created_file(side)?;
                self.snap(&cur.bytes)?;
                let gone = self.do_delete(
                    &pdf.path,
                    cur.hash,
                    Some((side.path.clone(), highlights)),
                    group,
                    &who,
                )?;
                out.extend(gone.highlights);
                out.push(gone.id);
            } else if let Some(group) = group {
                let _batch = self.history.defer_publish();
                for (i, r) in recs.iter().enumerate().rev() {
                    match self.undo(r, Some(group), &who) {
                        Ok(id) => out.push(id),
                        Err(e) => return Err(self.cancel_rollback(group, &who, &recs[i..], e)),
                    }
                }
                if let Err(e) = self.history.publish_now() {
                    return Err(self.cancel_rollback(group, &who, &recs, e));
                }
            } else {
                out.push(self.undo(&recs[0], None, &who)?);
            }
            let paths: Vec<&str> = recs
                .iter()
                .flat_map(|r| std::iter::once(r.path.as_str()).chain(r.path2.as_deref()))
                .collect();
            self.clear_suggestions_for(&paths);
            let moved = recs.iter().filter_map(|r| r.path2.as_deref());
            if let Some(note) = moved.clone().next().filter(|_| recs.len() > 1) {
                self.drop_empty_folders(note, moved);
            }
            Ok(out)
        })?;
        self.after_write();
        Ok(out)
    }

    /// The text with `hash` that `rel` had.
    fn past_text(&self, rel: &str, hash: Option<Hash>) -> Result<Option<Vec<u8>>> {
        let Some(hash) = hash else { return Ok(None) };
        if let Ok(bytes) = self.store.get(&hash) {
            return Ok(Some(bytes));
        }
        match self.read_for_change(rel, vault::read_limit(rel)) {
            Ok((current, bytes)) if current == hash => Ok(bytes),
            Err(e) if !matches!(e, Error::NotFound(_)) => Err(e),
            _ => Err(Error::NotFound(format!(
                "a text of {rel} is not in history"
            ))),
        }
    }

    /// Judges the undo of each record, on the texts that it meets when the records after it are
    /// undone. An `ask` fails, as a rollback makes no suggestion.
    fn judge_undo(&self, j: &mut Judged<'_>, recs: &[Record], who: &Who) -> Result<()> {
        if !j.binds() {
            return Ok(());
        }
        let mut rulings = Vec::new();
        for r in recs {
            let at = r.path2.as_ref().unwrap_or(&r.path);
            // `Judged::file` gives the text only to the side that is a text file.
            let is_text = vault::is_text(&r.path) || vault::is_text(at);
            let now = self.past_text(at, r.new.filter(|_| is_text))?;
            let back = match r.kind {
                Kind::Write | Kind::Delete => {
                    self.past_text(&r.path, r.parent.filter(|_| is_text))?
                }
                Kind::Create | Kind::Move => None,
            };
            let (act, action, before, after) = match r.kind {
                Kind::Write => (
                    SuggestedAct::Edit,
                    ChangeAction::Edit,
                    Some(j.file(&r.path, now.as_deref())),
                    Some(j.file(&r.path, back.as_deref())),
                ),
                Kind::Create => (
                    SuggestedAct::Delete,
                    ChangeAction::Delete,
                    Some(j.file(&r.path, now.as_deref())),
                    None,
                ),
                Kind::Delete => (
                    SuggestedAct::Create,
                    ChangeAction::Create,
                    None,
                    Some(j.file(&r.path, back.as_deref())),
                ),
                Kind::Move => {
                    let from = r.path2.as_deref().unwrap_or_default();
                    let to = r.path.clone();
                    (
                        SuggestedAct::Rename { to },
                        ChangeAction::Rename,
                        Some(j.file(from, now.as_deref())),
                        Some(j.file(&r.path, now.as_deref())),
                    )
                }
            };
            let path = r.path2.as_ref().unwrap_or(&r.path);
            rulings.push((path, act, j.ruling(action, before, after)));
        }
        j.settled()?;
        for (path, act, ruling) in rulings {
            let card = Card {
                act,
                path,
                base: None,
                text: "",
            };
            self.answer_ruling(ruling.unwrap_or(Ruling::Allow), Answer::None, card, who)?;
        }
        Ok(())
    }

    /// Refuses the rollback when a later record names a path of `recs`: the same
    /// bytes may now belong to a newer note, such as one deleted and made again.
    fn check_later(&self, id: i64, recs: &[Record], group: Option<i64>) -> Result<()> {
        let last = recs.iter().filter_map(|r| r.seq).max().unwrap_or(0);
        let highlights: Vec<_> = recs
            .iter()
            .filter(|r| r.kind == Kind::Move)
            .flat_map(|r| std::iter::once(r.path.as_str()).chain(r.path2.as_deref()))
            .filter(|path| rnote_pdf::is_pdf_path(path))
            .map(rnote_pdf::sidecar_path)
            .collect();
        let paths: Vec<&str> = recs
            .iter()
            .flat_map(|r| std::iter::once(r.path.as_str()).chain(r.path2.as_deref()))
            .chain(highlights.iter().map(String::as_str))
            .collect();
        match self.history.touched_after(&paths, last, group)? {
            Some(r) => Err(conflict(
                &r.path,
                &format!("change {} came after change {id}", r.id),
            )),
            None => Ok(()),
        }
    }

    /// Plays the undo of `recs` (newest first) against the disk without changing
    /// it, so a conflict anywhere stops the rollback before its first step.
    fn check_undo(&self, recs: &[Record]) -> Result<()> {
        let mut state: HashMap<String, Option<Hash>> = HashMap::new();
        let at = |s: &mut HashMap<String, Option<Hash>>, p: &str| -> Result<Option<Hash>> {
            if let Some(h) = s.get(p) {
                return Ok(*h);
            }
            self.full(p)?;
            let h = self.hash_exact(p)?;
            s.insert(p.to_string(), h);
            Ok(h)
        };
        for r in recs.iter().rev() {
            let stale = || conflict(&r.path, &format!("changed since change {}", r.id));
            if r.kind != Kind::Move && r.new.is_none() && r.parent.is_none() {
                let msg = format!("change {} of {} kept no text to go back to", r.id, r.path);
                return Err(Error::Bad(msg));
            }
            if recs.len() > 1 && matches!(r.kind, Kind::Write | Kind::Delete) {
                self.undo_text(r)?;
            }
            match r.kind {
                Kind::Write | Kind::Create => {
                    if at(&mut state, &r.path)? != r.new {
                        return Err(stale());
                    }
                    let back = if r.kind == Kind::Write {
                        r.parent
                    } else {
                        None
                    };
                    state.insert(r.path.clone(), back);
                }
                Kind::Delete => {
                    if at(&mut state, &r.path)?.is_some() {
                        return Err(stale());
                    }
                    self.check_destination(&r.path, None)?;
                    state.insert(r.path.clone(), r.parent);
                }
                Kind::Move => {
                    let to = r.path2.clone().unwrap_or_default();
                    if at(&mut state, &to)? != r.new || at(&mut state, &r.path)?.is_some() {
                        return Err(stale());
                    }
                    self.check_destination(&r.path, Some(&to))?;
                    state.insert(to, None);
                    state.insert(r.path.clone(), r.new);
                }
            }
        }
        Ok(())
    }

    fn created_file(&self, r: &Record) -> Result<Disk> {
        self.read_exact(&r.path)?
            .filter(|disk| Some(disk.hash) == r.new)
            .ok_or_else(|| conflict(&r.path, "the file changed since it was created"))
    }

    fn undo_text(&self, r: &Record) -> Result<Vec<u8>> {
        let h = r
            .parent
            .ok_or_else(|| Error::Bad(format!("change {} has no text to restore", r.id)))?;
        self.store.get(&h).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound if r.kind == Kind::Delete => {
                Error::NotFound("History has no copy. Check Trash or a backup.".into())
            }
            io::ErrorKind::NotFound => {
                Error::NotFound(format!("the text of change {} is not in history", r.id))
            }
            _ => e.into(),
        })
    }

    pub(crate) fn undo(&self, r: &Record, group: Option<i64>, who: &Who) -> Result<i64> {
        let new = r.new.unwrap_or(Hash([0; 32]));
        match r.kind {
            Kind::Write => self.do_write(&r.path, new, &self.undo_text(r)?, false, group, who),
            Kind::Create => {
                let cur = self.created_file(r)?;
                if rnote_pdf::is_highlights_sidecar(&r.path) {
                    self.keep(&cur.bytes)?;
                    let id = self.begin_delete(&r.path, cur.hash, group, who)?;
                    self.retire_highlights(&r.path, cur.hash, id)?;
                    Ok(id)
                } else {
                    self.snap(&cur.bytes)?;
                    Ok(self.do_delete(&r.path, cur.hash, None, group, who)?.id)
                }
            }
            Kind::Delete => self.do_create(&r.path, &self.undo_text(r)?, group, who),
            Kind::Move => {
                let to = r
                    .path2
                    .as_deref()
                    .ok_or_else(|| Error::Bad(format!("move {} has no target", r.id)))?;
                self.do_move(to, &r.path, Some(new), group, who)
            }
        }
    }

    /// Takes in a change the engine did not make, from the file watch or a start pass.
    /// Returns the outside record it wrote, if any. The engine's own writes are
    /// already in history with the same hash, so they add no record.
    pub fn observe(&self, rel: &str) -> Result<Option<i64>> {
        let _w = self.lock();
        self.observe_locked(rel)
    }

    /// Records an outside change of a file that gets no snapshots, so clients hear of it.
    fn record_bare(&self, kind: Kind, rel: &str) -> Result<i64> {
        let id = self.history.record_quiet(&NewRecord {
            group: None,
            kind,
            path: rel,
            path2: None,
            parent: None,
            new: None,
            writer: &Writer::Outside,
            reason: None,
        })?;
        self.history.publish()?;
        Ok(id)
    }

    /// The index may lag a change that history holds, when its update failed, so
    /// the text last known on disk comes from history first and the index second.
    pub(crate) fn observe_locked(&self, rel: &str) -> Result<Option<i64>> {
        if vault::is_ignored(rel) || vault::join(&self.root, rel).is_none() {
            return Ok(None);
        }
        let row = self.index.file(rel)?;
        let outside = Writer::Outside;
        let text = vault::has_text_history(rel);
        let indexed = row.as_ref().map(|r| r.hash);
        let indexed = indexed.filter(|h| *h != Hash([0; 32]));
        let was_large = row
            .as_ref()
            .is_some_and(|r| vault::is_text(rel) && !vault::reads_bytes(rel, r.size));
        let (meta, bytes) = match self.read_for_index(rel) {
            Ok(Some(file)) => file,
            Err(Error::Io(e)) => {
                eprintln!("rnote-engine: cannot read {rel}: {e}");
                return Ok(None);
            }
            Err(e) => return Err(e),
            Ok(None) => {
                let recorded = if text { self.recorded(rel)? } else { None };
                let before = recorded.unwrap_or(indexed);
                let Some(before) = before else {
                    if row.is_none() {
                        return Ok(None);
                    }
                    self.index.remove(&[rel.to_string()])?;
                    if rnote_pdf::is_pdf_path(rel)
                        || is_for_papers(rel)
                        || (was_large && recorded.is_none())
                    {
                        return self.record_bare(Kind::Delete, rel).map(Some);
                    }
                    return Ok(None);
                };
                // The old text may be a first copy saved with no fsync.
                self.store.make_durable(&before)?;
                // The row goes only once the delete is durable in history, so a
                // failed record leaves the next `observe` something to compare.
                let id = self.history.record_quiet(&NewRecord {
                    group: None,
                    kind: Kind::Delete,
                    path: rel,
                    path2: None,
                    parent: Some(before),
                    new: None,
                    writer: &outside,
                    reason: None,
                })?;
                let removed = self.index.remove(&[rel.to_string()]);
                self.history.publish()?;
                return removed.map(|()| Some(id));
            }
        };
        let Some(bytes) = bytes else {
            if indexed.is_some()
                || row
                    .as_ref()
                    .is_none_or(|r| r.size != meta.size || r.mtime_ns != meta.mtime_ns)
            {
                let kind = if row.is_some() {
                    Kind::Write
                } else {
                    Kind::Create
                };
                self.index.apply(vec![Update::attachment(rel, meta)])?;
                if rnote_pdf::is_pdf_path(rel) {
                    self.recover_highlights(Some(rel))?;
                } else if !is_for_papers(rel) && !vault::is_text(rel) {
                    return Ok(None);
                }
                return self.record_bare(kind, rel).map(Some);
            }
            return Ok(None);
        };
        let hash = rnote_core::hash(&bytes);
        let before = self.recorded(rel)?.unwrap_or(indexed);
        let mut id = None;
        if before != Some(hash) {
            self.snap(&bytes)?;
            if let Some(h) = &before {
                self.store.make_durable(h)?;
            }
            id = Some(self.history.record_quiet(&NewRecord {
                group: None,
                kind: if was_large || before.is_some() {
                    Kind::Write
                } else {
                    Kind::Create
                },
                path: rel,
                path2: None,
                parent: before,
                new: Some(hash),
                writer: &outside,
                reason: None,
            })?);
        }
        let stale = row
            .as_ref()
            .is_none_or(|r| r.hash != hash || r.size != meta.size || r.mtime_ns != meta.mtime_ns);
        let indexed = if stale {
            self.index.apply(vec![Update::prepare(rel, meta, &bytes)])
        } else {
            Ok(())
        };
        // Also with no new record: an earlier publish may have failed.
        self.history.publish()?;
        indexed.map(|()| id)
    }

    /// What history says is at `rel` after its newest change: `Some(None)` when the
    /// file is gone, `None` when history does not know, such as for a kept change.
    fn recorded(&self, rel: &str) -> Result<Option<Option<Hash>>> {
        let Some(r) = self.history.last_at(rel)? else {
            return Ok(None);
        };
        Ok(match (r.state, r.kind) {
            (State::Done, Kind::Write | Kind::Create) => r.new.map(Some),
            (State::Done, Kind::Delete) => Some(None),
            (State::Done, Kind::Move) if r.path2.as_deref() == Some(rel) => Some(r.new),
            (State::Done, Kind::Move) => Some(None),
            _ => None,
        })
    }

    pub(crate) fn after_write(&self) {
        self.retry_purge(false);
        // The write already landed; a failed prune runs again after the next write.
        let _ = self.prune();
    }

    /// True when the prune must keep `h`: a record uses it, it is the current
    /// text of a file, or a running rename needs it for its replay.
    fn needed(&self, h: &Hash, journal: &std::collections::HashSet<Hash>) -> Result<bool> {
        Ok(journal.contains(h) || self.history.uses(h)? || self.index.has_hash(h)?)
    }

    /// Removes old history while the store is over its cap, as the design says:
    /// whole records, whole rename groups, never a text a kept record uses.
    pub fn prune(&self) -> Result<u64> {
        if self.history.store_bytes()? as u64 <= self.store_cap {
            return Ok(0);
        }
        let _w = self.lock();
        let mut journal = self.history.journal_hashes()?;
        journal.extend(self.pending_base_hashes());
        let now = std::time::SystemTime::now();
        let mut total = 0u64;
        let mut freed = 0u64;
        for h in self.store.hashes()? {
            let Some((size, mtime)) = self.store.stat(&h) else {
                continue;
            };
            let age = now.duration_since(mtime).map_or(0, |d| d.as_millis());
            if age > LOOSE_TEXT_MS && !self.needed(&h, &journal)? {
                freed += self.store.remove(&h)?;
            } else {
                total += size;
            }
        }
        if total > self.store_cap {
            for unit in self.history.old_units(crate::history::now_ms() - KEEP_MS)? {
                if total <= self.store_cap {
                    break;
                }
                let mut hashes = Vec::new();
                for id in &unit {
                    if let Some(r) = self.history.get(*id)? {
                        hashes.extend(r.parent);
                        hashes.extend(r.new);
                    }
                }
                self.history.delete_records(&unit)?;
                hashes.sort_by_key(|h| h.0);
                hashes.dedup();
                for h in hashes {
                    if !self.needed(&h, &journal)? {
                        let n = self.store.remove(&h)?;
                        total -= n.min(total);
                        freed += n;
                    }
                }
            }
        }
        self.history.set_store_bytes(total as i64)?;
        drop(_w);
        if freed > 0
            && let Err(e) = self.store.compact()
        {
            eprintln!("rnote-engine: compact store: {e}");
        }
        Ok(freed)
    }
}

fn text_only(rel: &str) -> Result<()> {
    if vault::has_text_history(rel) {
        Ok(())
    } else {
        Err(Error::Bad(format!("{rel} is not a text file")))
    }
}

/// The offset of `old` in `text` when it occurs exactly once, overlaps included.
fn locate(text: &str, old: &str) -> std::result::Result<usize, String> {
    if old.is_empty() {
        return Err("the old text is empty".into());
    }
    let first = text
        .find(old)
        .ok_or("the old text does not occur in the note")?;
    let step = text[first..].chars().next().map_or(1, char::len_utf8);
    if text[first + step..].contains(old) {
        return Err("the old text occurs more than once".into());
    }
    if rnote_core::secret_parts(text).iter().any(|p| {
        let end = first + old.len();
        (p.range.start < first && first < p.range.end) || (p.range.start < end && end < p.range.end)
    }) {
        return Err("Replace the whole secret part.".into());
    }
    Ok(first)
}

/// Where `old` lies in `cur` for an edit made against `base`: it must occur
/// once in `cur` and touch no byte that changed between `base` and `cur`.
/// A line diff finds the changed hunks, and a byte diff inside each hunk
/// narrows them, so an edit elsewhere on the same line does not block it.
pub(crate) fn rebase(base: &str, cur: &str, old: &str) -> std::result::Result<usize, String> {
    let at = locate(cur, old)?;
    let hit = at..at + old.len();
    let starts = |units: &[&str]| {
        let mut offsets = Vec::with_capacity(units.len() + 1);
        offsets.push(0);
        for line in units {
            offsets.push(offsets.last().copied().unwrap_or(0) + line.len());
        }
        offsets
    };
    let (old_lines, new_lines) = (merge_lines(base), merge_lines(cur));
    let (bs, cs) = (starts(&old_lines), starts(&new_lines));
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, &old_lines, &new_lines) {
        let (tag, o, n) = op.as_tag_tuple();
        if tag == similar::DiffTag::Equal {
            continue;
        }
        let ob = bs[o.start]..bs[o.end];
        let nb = cs[n.start]..cs[n.end];
        if nb.end <= hit.start || hit.end <= nb.start {
            continue;
        }
        if rnote_core::secret_parts(&cur[nb.clone()])
            .iter()
            .any(|p| nb.start + p.range.start < hit.end && hit.start < nb.start + p.range.end)
        {
            return Err("The secret part changed since it was read.".into());
        }
        let bytes = similar::capture_diff_slices(
            similar::Algorithm::Myers,
            &base.as_bytes()[ob],
            &cur.as_bytes()[nb.clone()],
        );
        for b in bytes {
            let (t, _, r) = b.as_tag_tuple();
            let changed: Range<usize> = nb.start + r.start..nb.start + r.end;
            let overlaps = match t {
                similar::DiffTag::Equal => false,
                similar::DiffTag::Delete => hit.start < changed.start && changed.start < hit.end,
                _ => changed.start < hit.end && hit.start < changed.end,
            };
            if overlaps {
                return Err("the old text is in a part that changed since it was read".into());
            }
        }
    }
    Ok(at)
}

fn merge_lines(text: &str) -> Vec<&str> {
    let mut lines = vec![];
    let mut at = 0;
    for p in rnote_core::secret_parts(text) {
        let start = text[..p.range.start].rfind('\n').map_or(0, |n| n + 1);
        lines.extend(text[at..start].split_inclusive('\n'));
        at = text[p.range.end..]
            .find('\n')
            .map_or(text.len(), |n| p.range.end + n + 1);
        lines.push(&text[start..at]);
    }
    lines.extend(text[at..].split_inclusive('\n'));
    lines
}

fn line_hunks(base: &[&str], side: &[&str]) -> Vec<(Range<usize>, String)> {
    let diff = similar::capture_diff_slices(similar::Algorithm::Myers, base, side);
    let mut hunks: Vec<(Range<usize>, String)> = Vec::new();
    for op in diff {
        let (tag, o, n) = op.as_tag_tuple();
        if tag == similar::DiffTag::Equal {
            continue;
        }
        if tag == similar::DiffTag::Replace
            && o.len() == n.len()
            && o.len() > 1
            && side[n.clone()]
                .iter()
                .any(|s| !rnote_core::secret_parts(s).is_empty())
        {
            for (i, j) in o.zip(n) {
                hunks.push((i..i + 1, side[j].to_owned()));
            }
            continue;
        }
        let text = side[n].concat();
        if let Some(last) = hunks.last_mut()
            && o.start <= last.0.end
        {
            last.0.end = last.0.end.max(o.end);
            last.1.push_str(&text);
            continue;
        }
        hunks.push((o, text));
    }
    hunks
}

fn hunk_precedes(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.end <= b.start && !(a.is_empty() && b.is_empty() && a.start == b.start)
}

fn push_old_lines(diff: &[&str], range: Range<usize>, out: &mut String) {
    for line in &diff[range] {
        out.push_str(line);
    }
}

pub(crate) fn merge_three_way(
    base: &str,
    cur: &str,
    proposed: &str,
) -> std::result::Result<String, String> {
    let (base, proposed) = rnote_core::carry_parts(base.into(), proposed.into(), cur);
    let (base, cur) = rnote_core::carry_parts(base, cur.into(), &proposed);
    let (base, cur, proposed) = (base.as_ref(), cur.as_ref(), proposed.as_ref());
    if base == proposed {
        return Ok(cur.to_string());
    }
    if base == cur {
        return Ok(proposed.to_string());
    }
    let diff = merge_lines(base);
    let cur_hunks = line_hunks(&diff, &merge_lines(cur));
    let prop_hunks = line_hunks(&diff, &merge_lines(proposed));

    let mut out = String::with_capacity(cur.len().max(proposed.len()));
    let mut pos = 0usize;
    let mut ci = 0usize;
    let mut pi = 0usize;
    while ci < cur_hunks.len() || pi < prop_hunks.len() {
        match (cur_hunks.get(ci), prop_hunks.get(pi)) {
            (Some(c), Some(p)) if c.0 == p.0 && c.1 == p.1 => {
                push_old_lines(&diff, pos..c.0.start, &mut out);
                out.push_str(&c.1);
                pos = c.0.end;
                ci += 1;
                pi += 1;
            }
            (Some(c), Some(p)) if hunk_precedes(&c.0, &p.0) => {
                push_old_lines(&diff, pos..c.0.start, &mut out);
                out.push_str(&c.1);
                pos = c.0.end;
                ci += 1;
            }
            (Some(c), Some(p)) if hunk_precedes(&p.0, &c.0) => {
                push_old_lines(&diff, pos..p.0.start, &mut out);
                out.push_str(&p.1);
                pos = p.0.end;
                pi += 1;
            }
            (Some(c), Some(p))
                if c.0 == p.0
                    && !rnote_core::secret_parts(&c.1).is_empty()
                    && !rnote_core::secret_parts(&p.1).is_empty() =>
            {
                push_old_lines(&diff, pos..c.0.start, &mut out);
                out.push_str(&c.1);
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&p.1);
                pos = c.0.end;
                ci += 1;
                pi += 1;
            }
            (Some(_), Some(_)) => {
                return Err("the suggestion conflicts with newer edits to the note".into());
            }
            (Some(c), None) => {
                push_old_lines(&diff, pos..c.0.start, &mut out);
                out.push_str(&c.1);
                pos = c.0.end;
                ci += 1;
            }
            (None, Some(p)) => {
                push_old_lines(&diff, pos..p.0.start, &mut out);
                out.push_str(&p.1);
                pos = p.0.end;
                pi += 1;
            }
            (None, None) => unreachable!(),
        }
    }
    push_old_lines(&diff, pos..diff.len(), &mut out);
    Ok(out)
}
