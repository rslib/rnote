//! Content-addressed snapshot store: zstd-compressed copies keyed by the blake3
//! hash of the text. Small copies (`<= PACK_MAX`) are packed in `pack.db` so they
//! do not waste one filesystem block per note; larger copies stay as loose files.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rnote_core::Hash;
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};

use crate::fsutil::{rename_noreplace, rename_synced, sync_dir, write_new};

/// zstd level for snapshots: fast, and notes compress well at it.
const LEVEL: i32 = 3;

/// Copies whose compressed size is at or below this go into `pack.db`.
pub(crate) const PACK_MAX: usize = 16 * 1024;

/// Pages reclaimed per lock acquisition during `compact`.
const VACUUM_STEP: usize = 256;

fn parent_of(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("."))
}

fn db_err(e: rusqlite::Error) -> io::Error {
    io::Error::other(e)
}

fn is_corrupt(e: &rusqlite::Error) -> bool {
    matches!(
        e.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn time_from_ms(ms: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64)
}

fn move_corrupt_aside(path: &Path) {
    let ts = now_ms();
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let dir = parent_of(path);
    for suffix in ["", "-wal", "-shm"] {
        let src = dir.join(format!("{name}{suffix}"));
        if src.exists() {
            let dst = dir.join(format!("{name}.bad-{ts}{suffix}"));
            let _ = fs::rename(&src, &dst);
        }
    }
}

thread_local! {
    /// The compressor of `put_lazy` on each thread, so first copies pack in parallel.
    static LAZY: std::cell::RefCell<Option<Packer>> = const { std::cell::RefCell::new(None) };
}

/// One compressor and one output buffer, reused by every `put`, so a snapshot
/// costs no zstd context and no buffer growth after the first.
struct Packer {
    zstd: zstd::bulk::Compressor<'static>,
    out: Vec<u8>,
}

struct Pack {
    conn: Connection,
    /// True when a non-fsynced insert may exist in the WAL since the last durable checkpoint.
    lazy_dirty: bool,
    /// True when `PRAGMA synchronous` is currently `FULL`.
    sync_full: bool,
}

impl Pack {
    fn open(path: &Path) -> io::Result<Pack> {
        match Self::open_once(path) {
            Ok(p) => Ok(p),
            Err(e) if is_corrupt(&e) => {
                eprintln!(
                    "rnote-engine: store {} is corrupt ({e}), recreating",
                    path.display()
                );
                move_corrupt_aside(path);
                Self::open_once(path).map_err(db_err)
            }
            Err(e) => Err(db_err(e)),
        }
    }

    fn open_once(path: &Path) -> rusqlite::Result<Pack> {
        let conn = Connection::open(path)?;
        // `auto_vacuum` must be set before `journal_mode` creates the database header.
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -512;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS blobs (
                 hash BLOB NOT NULL UNIQUE,
                 data BLOB NOT NULL,
                 mtime_ms INTEGER NOT NULL
             );",
        )?;
        Ok(Pack {
            conn,
            // Assume an existing WAL may hold un-fsynced lazy writes until flushed once.
            lazy_dirty: true,
            sync_full: false,
        })
    }

    fn set_sync(&mut self, full: bool) -> io::Result<()> {
        if self.sync_full == full {
            return Ok(());
        }
        let sql = if full {
            "PRAGMA synchronous = FULL;"
        } else {
            "PRAGMA synchronous = NORMAL;"
        };
        self.conn.execute_batch(sql).map_err(db_err)?;
        self.sync_full = full;
        Ok(())
    }

    /// Runs `PRAGMA wal_checkpoint(<mode>)` and returns `true` when all frames
    /// checkpointed without a busy reader blocking it.
    fn checkpoint(&mut self, mode: &str) -> io::Result<bool> {
        self.set_sync(true)?;
        let (busy, _, _): (i64, i64, i64) = self
            .conn
            .query_row(&format!("PRAGMA wal_checkpoint({mode});"), [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(db_err)?;
        if busy == 0 {
            self.lazy_dirty = false;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn flush_lazy(&mut self) -> io::Result<()> {
        if !self.lazy_dirty {
            return Ok(());
        }
        if !self.checkpoint("FULL")? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "store pack.db checkpoint was busy",
            ));
        }
        Ok(())
    }

    fn has(&self, h: &Hash) -> io::Result<bool> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM blobs WHERE hash = ?1",
                params![h.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        Ok(found.is_some())
    }

    fn get(&self, h: &Hash) -> io::Result<Option<Vec<u8>>> {
        self.conn
            .query_row(
                "SELECT data FROM blobs WHERE hash = ?1",
                params![h.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn insert(&mut self, h: &Hash, packed: &[u8], sync: bool) -> io::Result<u64> {
        self.set_sync(sync)?;
        let changed = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO blobs (hash, data, mtime_ms) VALUES (?1, ?2, ?3)",
                params![h.0.as_slice(), packed, now_ms()],
            )
            .map_err(db_err)?;
        if changed > 0 {
            if !sync {
                self.lazy_dirty = true;
            }
            Ok(packed.len() as u64)
        } else {
            // A lazy writer may have raced us and inserted this row without fsync.
            if sync {
                self.flush_lazy()?;
            }
            Ok(0)
        }
    }

    fn insert_lazy_batch(&mut self, items: &[(Hash, Vec<u8>)]) -> io::Result<u64> {
        if items.is_empty() {
            return Ok(0);
        }
        self.set_sync(false)?;
        let now = now_ms();
        let tx = self.conn.transaction().map_err(db_err)?;
        let mut added = 0u64;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO blobs (hash, data, mtime_ms) VALUES (?1, ?2, ?3)",
                )
                .map_err(db_err)?;
            for (h, packed) in items {
                let changed = stmt
                    .execute(params![h.0.as_slice(), packed.as_slice(), now])
                    .map_err(db_err)?;
                if changed > 0 {
                    added += packed.len() as u64;
                }
            }
        }
        tx.commit().map_err(db_err)?;
        if added > 0 {
            self.lazy_dirty = true;
        }
        Ok(added)
    }

    fn stat(&self, h: &Hash) -> io::Result<Option<(u64, SystemTime)>> {
        let row: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT length(data), mtime_ms FROM blobs WHERE hash = ?1",
                params![h.0.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        Ok(row.map(|(len, ms)| (len.max(0) as u64, time_from_ms(ms))))
    }

    fn remove(&mut self, h: &Hash) -> io::Result<u64> {
        let len: Option<i64> = self
            .conn
            .query_row(
                "DELETE FROM blobs WHERE hash = ?1 RETURNING length(data)",
                params![h.0.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        Ok(len.unwrap_or(0).max(0) as u64)
    }

    fn hashes(&self) -> io::Result<Vec<Hash>> {
        let mut stmt = self
            .conn
            .prepare("SELECT hash FROM blobs")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, Vec<u8>>(0))
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row.map_err(db_err)?;
            if let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
                out.push(Hash(arr));
            }
        }
        Ok(out)
    }

    /// Reclaims up to `VACUUM_STEP` free pages, returning `true` when more may remain.
    fn vacuum_step(&mut self) -> io::Result<bool> {
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA incremental_vacuum({VACUUM_STEP});"))
            .map_err(db_err)?;
        let mut rows = stmt.query([]).map_err(db_err)?;
        while rows.next().map_err(db_err)?.is_some() {}
        drop(rows);
        drop(stmt);
        let free: i64 = self
            .conn
            .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
            .map_err(db_err)?;
        Ok(free > 0)
    }

    fn shrink(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }
}

pub struct Store {
    dir: PathBuf,
    pack: Mutex<Pack>,
    packer: Mutex<Packer>,
    unpacker: Mutex<zstd::bulk::Decompressor<'static>>,
}

impl Store {
    pub fn open(dir: &Path) -> io::Result<Store> {
        fs::create_dir_all(dir)?;
        let pack = Pack::open(&dir.join("pack.db"))?;
        Ok(Store {
            dir: dir.to_path_buf(),
            pack: Mutex::new(pack),
            packer: Mutex::new(Packer {
                zstd: zstd::bulk::Compressor::new(LEVEL)?,
                out: Vec::new(),
            }),
            unpacker: Mutex::new(zstd::bulk::Decompressor::new()?),
        })
    }

    fn path(&self, h: &Hash) -> PathBuf {
        let hex = h.hex();
        let hex = std::str::from_utf8(&hex).expect("hex is ASCII");
        let mut p = PathBuf::with_capacity(self.dir.as_os_str().len() + 66);
        p.push(&self.dir);
        p.push(&hex[..2]);
        p.push(&hex[2..]);
        p
    }

    pub fn has(&self, h: &Hash) -> bool {
        let in_pack = self
            .pack
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .has(h)
            .unwrap_or(false);
        in_pack || self.path(h).exists()
    }

    /// Saves `bytes` durably and returns its hash and the stored size, 0 when it was there already.
    pub fn put(&self, bytes: &[u8]) -> io::Result<(Hash, u64)> {
        self.put_with(bytes, true)
    }

    /// Like `put` with no fsync, for the first copies of a vault's notes; safe to
    /// call from many threads at once. A record that needs such a copy makes it
    /// durable first (`put` of the same text, or `make_durable`), and a copy a crash
    /// tore fails its hash check and is written again.
    pub fn put_lazy(&self, bytes: &[u8]) -> io::Result<(Hash, u64)> {
        self.put_with(bytes, false)
    }

    /// Compresses `bytes` on the calling thread's lazy compressor. Copies larger
    /// than `PACK_MAX` are written immediately as loose files so callers never
    /// accumulate large blobs in RAM; small copies are returned for batched insert.
    pub fn prepare_lazy(&self, bytes: &[u8]) -> io::Result<PreparedLazy> {
        let h = rnote_core::hash(bytes);
        if self.path(&h).exists() {
            return Ok(PreparedLazy::Stored(0));
        }
        LAZY.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                *slot = Some(Packer {
                    zstd: zstd::bulk::Compressor::new(LEVEL)?,
                    out: Vec::new(),
                });
            }
            let Packer { zstd, out } = slot.as_mut().expect("set above");
            out.clear();
            out.reserve(zstd::zstd_safe::compress_bound(bytes.len()));
            zstd.compress_to_buffer(bytes, out)?;
            if out.len() <= PACK_MAX {
                Ok(PreparedLazy::Pack(h, out.clone()))
            } else {
                let path = self.path(&h);
                fs::create_dir_all(parent_of(&path))?;
                let (_, n) = self.write_loose(&h, &path, out, false)?;
                Ok(PreparedLazy::Stored(n))
            }
        })
    }

    /// Stores a batch of pre-compressed small copies without fsync, skipping any
    /// that already exist as loose files.
    pub fn put_packed_batch(&self, items: Vec<(Hash, Vec<u8>)>) -> io::Result<u64> {
        let small: Vec<(Hash, Vec<u8>)> = items
            .into_iter()
            .filter(|(h, _)| !self.path(h).exists())
            .collect();
        if small.is_empty() {
            return Ok(0);
        }
        self.pack
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert_lazy_batch(&small)
    }

    /// Frees this thread's `put_lazy` compressor. Run it on each pool thread after
    /// a pass, so idle threads hold no zstd context.
    pub fn drop_lazy_packer() {
        LAZY.with(|c| c.borrow_mut().take());
    }

    /// Releases SQLite's page cache in `pack.db` when idle.
    pub fn shrink_memory(&self) {
        self.pack.lock().unwrap_or_else(|e| e.into_inner()).shrink();
    }

    /// Reclaims deleted space from `pack.db` back to the filesystem in bounded
    /// steps so concurrent store calls are not blocked for the whole vacuum.
    pub fn compact(&self) -> io::Result<()> {
        let mut prev_free = i64::MAX;
        loop {
            let mut pack = self.pack.lock().unwrap_or_else(|e| e.into_inner());
            let more = pack.vacuum_step()?;
            if !more {
                break;
            }
            let free: i64 = pack
                .conn
                .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
                .map_err(db_err)?;
            if free >= prev_free {
                break;
            }
            prev_free = free;
        }
        let mut pack = self.pack.lock().unwrap_or_else(|e| e.into_inner());
        let ok = pack.checkpoint("TRUNCATE")?;
        pack.shrink();
        if !ok {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "store pack.db checkpoint was busy",
            ));
        }
        Ok(())
    }

    /// Checks and syncs the copy of `h` when there is one. Returns false when it is
    /// missing or was damaged (and is now removed).
    pub fn make_durable(&self, h: &Hash) -> io::Result<bool> {
        let packed = self.pack.lock().unwrap_or_else(|e| e.into_inner()).get(h)?;
        if let Some(packed) = packed {
            return match self.decompress_checked(&packed, h) {
                Ok(_) => {
                    self.pack
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .flush_lazy()?;
                    Ok(true)
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    self.pack
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(h)?;
                    Ok(false)
                }
                Err(e) => Err(e),
            };
        }
        let path = self.path(h);
        match self.read_loose_checked(&path, h) {
            Ok(_) => {
                fs::File::open(&path)?.sync_all()?;
                sync_dir(parent_of(&path))?;
                sync_dir(&self.dir)?;
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(re) if re.kind() == io::ErrorKind::NotFound => {}
                    Err(re) => return Err(re),
                }
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    fn put_with(&self, bytes: &[u8], sync: bool) -> io::Result<(Hash, u64)> {
        let h = rnote_core::hash(bytes);
        if self.has(&h) && (!sync || self.make_durable(&h)?) {
            return Ok((h, 0));
        }
        if sync {
            let mut packer = self.packer.lock().unwrap_or_else(|e| e.into_inner());
            let Packer { zstd, out } = &mut *packer;
            out.clear();
            out.reserve(zstd::zstd_safe::compress_bound(bytes.len()));
            zstd.compress_to_buffer(bytes, out)?;
            self.store_packed(&h, out, true)
        } else {
            LAZY.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.is_none() {
                    *slot = Some(Packer {
                        zstd: zstd::bulk::Compressor::new(LEVEL)?,
                        out: Vec::new(),
                    });
                }
                let Packer { zstd, out } = slot.as_mut().expect("set above");
                out.clear();
                out.reserve(zstd::zstd_safe::compress_bound(bytes.len()));
                zstd.compress_to_buffer(bytes, out)?;
                self.store_packed(&h, out, false)
            })
        }
    }

    fn store_packed(&self, h: &Hash, packed: &[u8], sync: bool) -> io::Result<(Hash, u64)> {
        if packed.len() <= PACK_MAX {
            let n = self
                .pack
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(h, packed, sync)?;
            return Ok((*h, n));
        }
        let path = self.path(h);
        fs::create_dir_all(parent_of(&path))?;
        self.write_loose(h, &path, packed, sync)
    }

    fn write_loose(
        &self,
        h: &Hash,
        path: &Path,
        packed: &[u8],
        sync: bool,
    ) -> io::Result<(Hash, u64)> {
        let h = *h;
        let dir = parent_of(path);
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".tmp-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_file(&tmp);
        let renamed = if sync {
            write_new(&tmp, packed).and_then(|()| rename_synced(&tmp, path, true))
        } else {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .and_then(|mut f| std::io::Write::write_all(&mut f, packed))
                .and_then(|()| rename_noreplace(&tmp, path))
        };
        match renamed {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                fs::remove_file(&tmp)?;
                // A lazy writer may have placed this loose file without fsync.
                if sync && !self.make_durable(&h)? {
                    return self.write_loose(&h, path, packed, true);
                }
                return Ok((h, 0));
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
        if sync {
            sync_dir(&self.dir)?;
        }
        Ok((h, packed.len() as u64))
    }

    /// The text with hash `h`, checked against `h`. A damaged copy is removed, so
    /// the next `put` of the same text writes it again.
    pub fn get(&self, h: &Hash) -> io::Result<Vec<u8>> {
        let packed = self.pack.lock().unwrap_or_else(|e| e.into_inner()).get(h)?;
        if let Some(packed) = packed {
            let r = self.decompress_checked(&packed, h);
            if r.as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
            {
                self.pack
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(h)?;
            }
            return r;
        }
        let path = self.path(h);
        let r = self.read_loose_checked(&path, h);
        if r.as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
        {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(re) if re.kind() == io::ErrorKind::NotFound => {}
                Err(re) => return Err(re),
            }
        }
        r
    }

    fn read_loose_checked(&self, path: &Path, h: &Hash) -> io::Result<Vec<u8>> {
        let packed = fs::read(path)?;
        self.decompress_checked(&packed, h)
    }

    fn decompress_checked(&self, packed: &[u8], h: &Hash) -> io::Result<Vec<u8>> {
        let size = zstd::zstd_safe::get_frame_content_size(packed)
            .ok()
            .flatten()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("store text {h} has no size"),
                )
            })?;
        let mut bytes = Vec::with_capacity(size as usize);
        self.unpacker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .decompress_to_buffer(packed, &mut bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if rnote_core::hash(&bytes) != *h {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("store text {h} is damaged"),
            ));
        }
        Ok(bytes)
    }

    /// The stored size of `h` and its age, when present.
    pub fn stat(&self, h: &Hash) -> Option<(u64, SystemTime)> {
        if let Ok(Some(s)) = self.pack.lock().unwrap_or_else(|e| e.into_inner()).stat(h) {
            return Some(s);
        }
        let m = fs::metadata(self.path(h)).ok()?;
        Some((m.len(), m.modified().ok()?))
    }

    pub(crate) fn scrub(&self) -> crate::Result<()> {
        let mut pack = self.pack.lock().unwrap_or_else(|e| e.into_inner());
        pack.set_sync(true)?;
        crate::history::scrub_db(&pack.conn)?;
        for file in fs::read_dir(&self.dir)? {
            let file = file?;
            if file
                .file_name()
                .to_string_lossy()
                .starts_with("pack.db.bad-")
                && file.file_type()?.is_file()
            {
                fs::remove_file(file.path())?;
            }
        }
        crate::fsutil::sync_dir(&self.dir)?;
        Ok(())
    }

    /// Deletes a text and returns the bytes freed.
    pub fn remove(&self, h: &Hash) -> io::Result<u64> {
        let mut freed = self
            .pack
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(h)?;
        let p = self.path(h);
        let n = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        match fs::remove_file(&p) {
            Ok(()) => {
                crate::fsutil::sync_dir(parent_of(&p))?;
                freed += n
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(freed)
    }

    /// Every stored hash, for the prune.
    pub fn hashes(&self) -> io::Result<Vec<Hash>> {
        let mut out = self
            .pack
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .hashes()?;
        for d in fs::read_dir(&self.dir)? {
            let d = d?;
            let prefix = d.file_name().to_string_lossy().into_owned();
            if prefix.len() != 2 || !d.file_type()?.is_dir() {
                continue;
            }
            for f in fs::read_dir(d.path())? {
                let name = f?.file_name().to_string_lossy().into_owned();
                if let Ok(h) = format!("{prefix}{name}").parse() {
                    out.push(h);
                }
            }
        }
        out.sort_by_key(|h| h.0);
        out.dedup();
        Ok(out)
    }
}

/// Result of `Store::prepare_lazy`.
pub enum PreparedLazy {
    /// Small compressed copy ready for `put_packed_batch`.
    Pack(Hash, Vec<u8>),
    /// Already stored (loose file written or already existed); holds bytes added.
    Stored(u64),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_dedup_remove() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let (h, n) = s.put(b"hello hello hello").unwrap();
        assert!(n > 0);
        assert_eq!(s.put(b"hello hello hello").unwrap(), (h, 0));
        assert_eq!(s.get(&h).unwrap(), b"hello hello hello");
        assert_eq!(s.hashes().unwrap(), [h]);
        assert_eq!(s.remove(&h).unwrap(), n);
        assert!(!s.has(&h));
    }

    #[test]
    fn large_copy_goes_loose_and_small_copy_packs() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let (small_h, _) = s.put(b"small note text").unwrap();
        assert!(!s.path(&small_h).exists(), "small copy should be packed");
        assert!(s.has(&small_h));
        assert_eq!(s.get(&small_h).unwrap(), b"small note text");

        // Incompressible payload larger than PACK_MAX goes to a loose file.
        let mut big = vec![0u8; PACK_MAX + 16 * 1024];
        let mut state = 0x1234_5678_9abc_def0u64;
        for b in &mut big {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            *b = (state >> 56) as u8;
        }
        let (big_h, big_n) = s.put(&big).unwrap();
        assert!(big_n as usize > PACK_MAX);
        assert!(s.path(&big_h).exists(), "large copy should be loose");
        assert_eq!(s.get(&big_h).unwrap(), big);
        assert_eq!(s.hashes().unwrap().len(), 2);
        assert_eq!(s.remove(&big_h).unwrap(), big_n);
        assert!(!s.has(&big_h));
    }

    #[test]
    fn compact_reclaims_freelist_and_shrinks_file() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let mut batch = Vec::new();
        for i in 0..400u64 {
            let mut buf = vec![0u8; 1500];
            let mut st = i.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 1;
            for b in &mut buf {
                st = st.wrapping_mul(6364136223846793005).wrapping_add(1);
                *b = (st >> 56) as u8;
            }
            if let PreparedLazy::Pack(h, data) = s.prepare_lazy(&buf).unwrap() {
                batch.push((h, data));
            }
        }
        assert!(s.put_packed_batch(batch).unwrap() > 0);
        // Checkpoint first so pack.db holds the full data on disk.
        s.compact().unwrap();
        let size_full = fs::metadata(d.path().join("pack.db")).unwrap().len();
        assert!(size_full > 200_000);

        for h in s.hashes().unwrap() {
            s.remove(&h).unwrap();
        }
        s.compact().unwrap();
        let free: i64 = s
            .pack
            .lock()
            .unwrap()
            .conn
            .query_row("PRAGMA freelist_count;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(free, 0);
        let size_after = fs::metadata(d.path().join("pack.db")).unwrap().len();
        assert!(
            size_after < size_full / 4,
            "pack.db did not shrink: {size_full} -> {size_after}"
        );
    }

    #[test]
    fn corrupt_pack_db_is_moved_aside_and_recreated() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("pack.db"), b"not a sqlite database").unwrap();
        let s = Store::open(d.path()).unwrap();
        let (h, n) = s.put(b"fresh note").unwrap();
        assert!(n > 0);
        assert_eq!(s.get(&h).unwrap(), b"fresh note");
        let moved = fs::read_dir(d.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with("pack.db.bad-"));
        assert!(moved, "corrupt pack.db should be moved aside");
    }

    #[test]
    fn upgrade_from_loose_files_and_no_duplicate_on_batch() {
        let d = tempfile::tempdir().unwrap();
        let text = b"legacy loose note";
        let h = rnote_core::hash(text);
        let packed = zstd::bulk::compress(text, LEVEL).unwrap();
        let hex = h.hex();
        let hex = std::str::from_utf8(&hex).unwrap();
        let loose_dir = d.path().join(&hex[..2]);
        fs::create_dir_all(&loose_dir).unwrap();
        fs::write(loose_dir.join(&hex[2..]), &packed).unwrap();

        let s = Store::open(d.path()).unwrap();
        assert!(s.has(&h));
        assert_eq!(s.get(&h).unwrap(), text);
        assert!(s.stat(&h).is_some());
        assert_eq!(s.hashes().unwrap(), [h]);
        // Batch insert skips existing loose copy.
        assert_eq!(s.put_packed_batch(vec![(h, packed)]).unwrap(), 0);
        assert!(!s.pack.lock().unwrap().has(&h).unwrap());
        assert!(s.remove(&h).unwrap() > 0);
        assert!(!s.has(&h));
    }

    #[test]
    fn damaged_packed_blob_is_removed_and_replaced() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let text = b"original note body";
        let (h, _) = s.put(text).unwrap();
        s.pack
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE blobs SET data = ?1 WHERE hash = ?2",
                params![b"corrupt".as_slice(), h.0.as_slice()],
            )
            .unwrap();
        let err = s.get(&h).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!s.has(&h));
        let (h2, n) = s.put(text).unwrap();
        assert_eq!(h2, h);
        assert!(n > 0);
        assert_eq!(s.get(&h).unwrap(), text);
    }

    #[test]
    fn busy_checkpoint_keeps_lazy_dirty_and_errors() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let (h, _) = s.put_lazy(b"lazy note").unwrap();
        // Hold an open read transaction on a second connection to block FULL checkpoint.
        let reader = Connection::open(d.path().join("pack.db")).unwrap();
        reader.execute_batch("BEGIN DEFERRED;").unwrap();
        let _: i64 = reader
            .query_row("SELECT count(*) FROM blobs;", [], |r| r.get(0))
            .unwrap();
        // Write another lazy row while the reader holds the older snapshot.
        let (h2, _) = s.put_lazy(b"lazy note 2").unwrap();
        let res = s.make_durable(&h2);
        assert!(res.is_err(), "busy checkpoint should fail make_durable");
        assert!(s.pack.lock().unwrap().lazy_dirty);
        reader.execute_batch("COMMIT;").unwrap();
        drop(reader);
        assert!(s.make_durable(&h).unwrap());
        assert!(!s.pack.lock().unwrap().lazy_dirty);
    }

    #[test]
    fn lazy_put_survives_reopen_and_make_durable() {
        let d = tempfile::tempdir().unwrap();
        let h = {
            let s = Store::open(d.path()).unwrap();
            s.put_lazy(b"reopen me").unwrap().0
        };
        let s2 = Store::open(d.path()).unwrap();
        assert!(s2.make_durable(&h).unwrap());
        assert_eq!(s2.get(&h).unwrap(), b"reopen me");
    }
}
