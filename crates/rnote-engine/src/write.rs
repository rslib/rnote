//! The write path of one vault. Every change goes through here in the order the
//! design sets: snapshot, pending change record, temp file, hash check, rename,
//! done. One lock per vault keeps the writes in one order.

use std::fs;
use std::io::{self, Read, Write as _};
use std::ops::Range;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rnote_core::Hash;

use crate::fsutil::{self, open_in_vault, sync_dir};
use crate::history::{History, Kind, NewRecord, Record, State, Writer};
use crate::index::{Index, Update};
use crate::rules::{Action, Rules};
use crate::store::Store;
use crate::vault::{self, FileMeta, LARGE_FILE, MOVE_PREFIX, TMP_PREFIX};
use crate::{Error, Result};

/// Records younger than this always stay.
pub const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
/// The prune removes older records while the store is over this size.
pub const STORE_CAP: u64 = 1 << 30;
/// A stored text that no record uses (a `read` snapshot kept for an edit rebase) goes after this age.
const LOOSE_TEXT_MS: u128 = 24 * 3600 * 1000;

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

    /// Folder rules bind MCP clients only.
    pub(crate) fn check(&self, rules: &Rules, path: &str, action: Action) -> Result<()> {
        match self.writer {
            Writer::Agent(_) => rules.check(path, action),
            _ => Ok(()),
        }
    }
}

/// A file as read from disk, from one open.
pub(crate) struct Disk {
    pub bytes: Vec<u8>,
    pub hash: Hash,
    pub nlink: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Change {
    pub record: i64,
    /// The text hash after the change; none for a delete.
    pub hash: Option<Hash>,
}

pub struct Vault {
    pub root: PathBuf,
    pub index: Index,
    pub history: History,
    pub store: Store,
    pub rules: Rules,
    pub store_cap: u64,
    writer: Mutex<()>,
}

fn conflict(path: &str, why: &str) -> Error {
    Error::Conflict(format!("{path}: {why}"))
}

fn parent(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("."))
}

impl Vault {
    /// Opens a vault at `root` with its index, history and store under `data`.
    pub fn open(root: &Path, data: &Path) -> Result<Vault> {
        fs::create_dir_all(data)?;
        Ok(Vault {
            root: root.to_path_buf(),
            index: Index::open(&data.join("index.db"))?,
            history: History::open(&data.join("history.db"))?,
            store: Store::open(&data.join("store"))?,
            rules: Rules::new(root),
            store_cap: STORE_CAP,
            writer: Mutex::new(()),
        })
    }

    /// Holds the vault's writer; a rename keeps it for its whole group.
    pub(crate) fn lock(&self) -> MutexGuard<'_, ()> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn full(&self, rel: &str) -> Result<PathBuf> {
        let p =
            vault::join(&self.root, rel).ok_or_else(|| Error::Bad(format!("bad path: {rel}")))?;
        if vault::is_ignored(rel) {
            return Err(Error::Denied(format!("{rel} is not a vault file")));
        }
        Ok(p)
    }

    pub(crate) fn read_disk(&self, rel: &str) -> Result<Option<Disk>> {
        match open_in_vault(&self.root, rel) {
            Ok(mut f) => {
                let nlink = f.metadata()?.nlink();
                let mut bytes = Vec::new();
                f.read_to_end(&mut bytes)?;
                Ok(Some(Disk {
                    hash: rnote_core::hash(&bytes),
                    bytes,
                    nlink,
                }))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Like `read_disk`, but only for the exact name: on a case-insensitive disk
    /// `note.md` also opens `Note.md`, and a write through it would rename the file.
    pub(crate) fn read_exact(&self, rel: &str) -> Result<Option<Disk>> {
        let d = self.read_disk(rel)?;
        if d.is_some() && self.index.file(rel)?.is_none() && !self.exists_exact(rel)? {
            return Ok(None);
        }
        Ok(d)
    }

    /// True when the folder holds an entry named exactly like the last segment of `rel`.
    pub(crate) fn exists_exact(&self, rel: &str) -> Result<bool> {
        let full = self.full_any(rel)?;
        let name = full.file_name().unwrap_or_default();
        match fs::read_dir(parent(&full)) {
            Ok(rd) => Ok(rd.flatten().any(|e| e.file_name() == name)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// A vault path, ignored names allowed, for the temp names recovery looks at.
    pub(crate) fn full_any(&self, rel: &str) -> Result<PathBuf> {
        vault::join(&self.root, rel).ok_or_else(|| Error::Bad(format!("bad path: {rel}")))
    }

    /// Saves a text in the store when it is small enough and returns its hash.
    pub(crate) fn snap(&self, bytes: &[u8]) -> Result<Hash> {
        if bytes.len() as u64 > LARGE_FILE {
            return Ok(rnote_core::hash(bytes));
        }
        let (h, n) = self.store.put(bytes)?;
        self.history.add_store_bytes(n as i64)?;
        Ok(h)
    }

    /// Brings the index entry of `rel` in line with the disk.
    pub(crate) fn reindex(&self, rel: &str) -> Result<()> {
        match open_in_vault(&self.root, rel) {
            Ok(mut f) => {
                let meta = FileMeta::of(&f.metadata()?);
                let up = if vault::is_text(rel) {
                    let mut bytes = Vec::new();
                    f.read_to_end(&mut bytes)?;
                    Update::prepare(rel, meta, &bytes)
                } else {
                    Update::attachment(rel, meta)
                };
                self.index.apply(vec![up])
            }
            Err(_) => self.index.remove(&[rel.to_string()]),
        }
    }

    fn begin(&self, r: NewRecord) -> Result<i64> {
        self.history.begin(&r)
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

    /// Replaces the text of `rel`, which must still hash to `expect`.
    pub(crate) fn do_write(
        &self,
        rel: &str,
        expect: Hash,
        new: &[u8],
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
        self.snap(&cur.bytes)?;
        let new_hash = self.snap(new)?;
        let id = self.begin(NewRecord {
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
        fsutil::write_new(&tmp, new)?;
        fsutil::copy_attrs(&full, &tmp)?;
        fs::File::open(&tmp)?.sync_all()?;
        let now = self.read_disk(rel)?;
        let Some(now) = now.filter(|d| d.hash == cur.hash) else {
            fs::remove_file(&tmp)?;
            self.history.drop_record(id)?;
            return Err(conflict(rel, "the note changed during the write"));
        };
        if now.nlink > 1 {
            fs::remove_file(&tmp)?;
            let mut f = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&full)?;
            f.write_all(new)?;
            f.sync_all()?;
            if self.read_disk(rel)?.map(|d| d.hash) != Some(new_hash) {
                self.history.set_state(id, State::Kept)?;
                self.reindex(rel)?;
                return Err(conflict(
                    rel,
                    "changed while written in place; both texts are in history",
                ));
            }
        } else {
            fsutil::rename_synced(&tmp, &full, false)?;
        }
        self.history.set_state(id, State::Done)?;
        self.reindex(rel)?;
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
        if let Some(other) = self.index.same_fold(rel)?.first() {
            return Err(conflict(rel, &format!("{other} already exists")));
        }
        if self.read_disk(rel)?.is_some() {
            return Err(conflict(rel, "a file with this name exists"));
        }
        let h = self.snap(bytes)?;
        let id = self.begin(NewRecord {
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
        self.history.set_state(id, State::Done)?;
        self.reindex(rel)?;
        Ok(id)
    }

    pub(crate) fn do_delete(
        &self,
        rel: &str,
        expect: Option<Hash>,
        group: Option<i64>,
        who: &Who,
    ) -> Result<i64> {
        let full = self.full(rel)?;
        let cur = self
            .read_exact(rel)?
            .ok_or_else(|| Error::NotFound(rel.to_string()))?;
        if expect.is_some_and(|e| e != cur.hash) {
            return Err(conflict(rel, "the note changed since it was read"));
        }
        self.snap(&cur.bytes)?;
        let id = self.begin(NewRecord {
            group,
            kind: Kind::Delete,
            path: rel,
            path2: None,
            parent: Some(cur.hash),
            new: None,
            writer: &who.writer,
            reason: who.reason.as_deref(),
        })?;
        if self.read_disk(rel)?.map(|d| d.hash) != Some(cur.hash) {
            self.history.drop_record(id)?;
            return Err(conflict(rel, "the note changed during the delete"));
        }
        fs::remove_file(&full)?;
        sync_dir(parent(&full))?;
        self.history.set_state(id, State::Done)?;
        self.index.remove(&[rel.to_string()])?;
        Ok(id)
    }

    /// Moves the file `from` to `to`. A move that only changes case passes through a temporary name.
    pub(crate) fn do_move(
        &self,
        from: &str,
        to: &str,
        expect: Option<Hash>,
        group: Option<i64>,
        who: &Who,
    ) -> Result<i64> {
        let (src, dst) = (self.full(from)?, self.full(to)?);
        let cur = self
            .read_exact(from)?
            .ok_or_else(|| Error::NotFound(from.to_string()))?;
        if expect.is_some_and(|e| e != cur.hash) {
            return Err(conflict(from, "the file changed since it was read"));
        }
        let case_only = from != to && from.to_lowercase() == to.to_lowercase();
        if !case_only && let Some(other) = self.index.same_fold(to)?.into_iter().find(|p| p != from)
        {
            return Err(conflict(to, &format!("{other} already exists")));
        }
        if vault::is_text(from) {
            self.snap(&cur.bytes)?;
        }
        let id = self.begin(NewRecord {
            group,
            kind: Kind::Move,
            path: from,
            path2: Some(to),
            parent: Some(cur.hash),
            new: Some(cur.hash),
            writer: &who.writer,
            reason: who.reason.as_deref(),
        })?;
        let moved = if case_only {
            let tmp_rel = match from.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{MOVE_PREFIX}{id}"),
                None => format!("{MOVE_PREFIX}{id}"),
            };
            let tmp = self.full_any(&tmp_rel)?;
            self.history.set_tmp(id, &tmp_rel)?;
            fsutil::rename_synced(&src, &tmp, true).and_then(|()| {
                fsutil::rename_synced(&tmp, &dst, true).inspect_err(|_| {
                    // Put the file back under its old name; recovery handles a failure here too.
                    let _ = fsutil::rename_synced(&tmp, &src, true);
                })
            })
        } else {
            self.make_dirs(&dst)?;
            fsutil::rename_synced(&src, &dst, true)
        };
        match moved {
            Ok(()) => {}
            Err(e) => {
                self.history.drop_record(id)?;
                return Err(match e.kind() {
                    io::ErrorKind::AlreadyExists => conflict(to, "a file with this name exists"),
                    _ => e.into(),
                });
            }
        }
        self.history.set_state(id, State::Done)?;
        self.index.remove(&[from.to_string()])?;
        self.reindex(to)?;
        Ok(id)
    }

    /// Reads a file. A small text also goes in the store, so a later edit with
    /// this hash can rebase on it.
    pub fn read(&self, rel: &str, who: &Who) -> Result<(Vec<u8>, Hash)> {
        who.check(&self.rules, rel, Action::Read)?;
        self.full(rel)?;
        let d = self
            .read_exact(rel)?
            .ok_or_else(|| Error::NotFound(rel.to_string()))?;
        if vault::is_text(rel) {
            self.snap(&d.bytes)?;
        }
        Ok((d.bytes, d.hash))
    }

    /// Replaces the whole text; a conflict when the note no longer hashes to `base`.
    pub fn write(&self, rel: &str, base: Hash, text: &[u8], who: &Who) -> Result<Change> {
        who.check(&self.rules, rel, Action::Edit)?;
        text_only(rel)?;
        let id = {
            let _w = self.lock();
            self.do_write(rel, base, text, None, who)?
        };
        self.after_write();
        Ok(Change {
            record: id,
            hash: Some(rnote_core::hash(text)),
        })
    }

    /// Replaces `old`, which must occur once, with `new`. With a stale `base` it
    /// still applies when `old` occurs once now and lies outside every range
    /// that changed since `base`.
    pub fn edit(&self, rel: &str, base: Hash, old: &str, new: &str, who: &Who) -> Result<Change> {
        who.check(&self.rules, rel, Action::Edit)?;
        text_only(rel)?;
        let (id, hash) = {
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
            let id = self.do_write(rel, cur.hash, text.as_bytes(), None, who)?;
            (id, rnote_core::hash(text.as_bytes()))
        };
        self.after_write();
        Ok(Change {
            record: id,
            hash: Some(hash),
        })
    }

    pub fn create(&self, rel: &str, text: &[u8], who: &Who) -> Result<Change> {
        who.check(&self.rules, rel, Action::Create)?;
        text_only(rel)?;
        let id = {
            let _w = self.lock();
            self.do_create(rel, text, None, who)?
        };
        self.after_write();
        Ok(Change {
            record: id,
            hash: Some(rnote_core::hash(text)),
        })
    }

    /// Deletes a file; with `base`, only while it still hashes to it.
    pub fn delete(&self, rel: &str, base: Option<Hash>, who: &Who) -> Result<Change> {
        who.check(&self.rules, rel, Action::Delete)?;
        let id = {
            let _w = self.lock();
            self.do_delete(rel, base, None, who)?
        };
        self.after_write();
        Ok(Change {
            record: id,
            hash: None,
        })
    }

    /// Change records, newest first, for one path or the whole vault.
    pub fn history(&self, rel: Option<&str>, limit: usize, who: &Who) -> Result<Vec<Record>> {
        if let Some(p) = rel {
            who.check(&self.rules, p, Action::Read)?;
        }
        self.history.list(rel, limit)
    }

    /// Undoes record `id` through the normal steps, so it never overwrites a newer text.
    /// A record in a group (a rename) undoes the whole group, newest record first.
    pub fn rollback(&self, id: i64, who: &Who) -> Result<Vec<i64>> {
        let out = {
            let _w = self.lock();
            let rec = self
                .history
                .get(id)?
                .ok_or_else(|| Error::NotFound(format!("change {id}")))?;
            let recs = match rec.group {
                Some(g) => self.history.group(g)?,
                None => vec![rec],
            };
            if let Some(r) = recs.iter().find(|r| r.state != State::Done) {
                return Err(Error::Bad(format!(
                    "change {} is {:?}, not done",
                    r.id, r.state
                )));
            }
            for r in &recs {
                let (path, action) = match r.kind {
                    Kind::Write => (&r.path, Action::Edit),
                    Kind::Create => (&r.path, Action::Delete),
                    Kind::Delete => (&r.path, Action::Create),
                    Kind::Move => (&r.path, Action::Rename),
                };
                who.check(&self.rules, path, action)?;
            }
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
            for r in recs.iter().rev() {
                out.push(self.undo(r, group, &who)?);
            }
            out
        };
        self.after_write();
        Ok(out)
    }

    fn undo(&self, r: &Record, group: Option<i64>, who: &Who) -> Result<i64> {
        let text = |h: Option<Hash>| -> Result<Vec<u8>> {
            let h =
                h.ok_or_else(|| Error::Bad(format!("change {} has no text to restore", r.id)))?;
            self.store.get(&h).map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => {
                    Error::NotFound(format!("the text of change {} is not in history", r.id))
                }
                _ => e.into(),
            })
        };
        let new = r.new.unwrap_or(Hash([0; 32]));
        match r.kind {
            Kind::Write => self.do_write(&r.path, new, &text(r.parent)?, group, who),
            Kind::Create => self.do_delete(&r.path, Some(new), group, who),
            Kind::Delete => self.do_create(&r.path, &text(r.parent)?, group, who),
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
    /// already in the index with the same hash, so they add no record.
    pub fn observe(&self, rel: &str) -> Result<Option<i64>> {
        if vault::is_ignored(rel) || vault::join(&self.root, rel).is_none() {
            return Ok(None);
        }
        let _w = self.lock();
        let row = self.index.file(rel)?;
        let outside = Who {
            writer: Writer::Outside,
            reason: None,
        };
        let file = match open_in_vault(&self.root, rel) {
            Ok(f) => f,
            Err(_) => {
                let Some(row) = row else { return Ok(None) };
                self.index.remove(&[rel.to_string()])?;
                if !vault::is_text(rel) {
                    return Ok(None);
                }
                let id = self.history.record_done(&NewRecord {
                    group: None,
                    kind: Kind::Delete,
                    path: rel,
                    path2: None,
                    parent: Some(row.hash),
                    new: None,
                    writer: &outside.writer,
                    reason: None,
                })?;
                return Ok(Some(id));
            }
        };
        let meta = FileMeta::of(&file.metadata()?);
        if !vault::is_text(rel) {
            if row.is_none_or(|r| r.size != meta.size || r.mtime_ns != meta.mtime_ns) {
                self.index.apply(vec![Update::attachment(rel, meta)])?;
            }
            return Ok(None);
        }
        let mut bytes = Vec::new();
        (&file).read_to_end(&mut bytes)?;
        let hash = rnote_core::hash(&bytes);
        let changed = row.as_ref().is_none_or(|r| r.hash != hash);
        let mut id = None;
        if changed {
            self.snap(&bytes)?;
            id = Some(self.history.record_done(&NewRecord {
                group: None,
                kind: if row.is_some() {
                    Kind::Write
                } else {
                    Kind::Create
                },
                path: rel,
                path2: None,
                parent: row.as_ref().map(|r| r.hash),
                new: Some(hash),
                writer: &outside.writer,
                reason: None,
            })?);
        }
        if changed || row.is_some_and(|r| r.size != meta.size || r.mtime_ns != meta.mtime_ns) {
            self.index.apply(vec![Update::prepare(rel, meta, &bytes)])?;
        }
        Ok(id)
    }

    fn after_write(&self) {
        // The write already landed; a failed prune runs again after the next write.
        let _ = self.prune();
    }

    /// Removes old history while the store is over its cap, as the design says:
    /// whole records, whole rename groups, never a text a kept record uses.
    pub fn prune(&self) -> Result<u64> {
        if self.history.store_bytes()? as u64 <= self.store_cap {
            return Ok(0);
        }
        let _w = self.lock();
        let now = std::time::SystemTime::now();
        let mut total = 0u64;
        let mut freed = 0u64;
        for h in self.store.hashes()? {
            let Some((size, mtime)) = self.store.stat(&h) else {
                continue;
            };
            let age = now.duration_since(mtime).map_or(0, |d| d.as_millis());
            if age > LOOSE_TEXT_MS && !self.history.uses(&h)? {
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
                    if !self.history.uses(&h)? {
                        let n = self.store.remove(&h)?;
                        total -= n.min(total);
                        freed += n;
                    }
                }
            }
        }
        self.history.set_store_bytes(total as i64)?;
        Ok(freed)
    }
}

fn text_only(rel: &str) -> Result<()> {
    if vault::is_text(rel) {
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
    Ok(first)
}

/// Where `old` lies in `cur` for an edit made against `base`: it must occur
/// once in `cur` and touch no line that changed between `base` and `cur`.
pub(crate) fn rebase(base: &str, cur: &str, old: &str) -> std::result::Result<usize, String> {
    let at = locate(cur, old)?;
    let hit = at..at + old.len();
    let starts: Vec<usize> = std::iter::once(0)
        .chain(cur.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line = |i: usize| starts.get(i).copied().unwrap_or(cur.len()).min(cur.len());
    let diff = similar::TextDiff::from_lines(base, cur);
    for op in diff.ops() {
        let (tag, _, new) = op.as_tag_tuple();
        let changed: Range<usize> = line(new.start)..line(new.end);
        let overlaps = match tag {
            similar::DiffTag::Equal => false,
            similar::DiffTag::Delete => hit.start < changed.start && changed.start < hit.end,
            _ => changed.start < hit.end && hit.start < changed.end,
        };
        if overlaps {
            return Err("the old text is in a part that changed since it was read".into());
        }
    }
    Ok(at)
}
