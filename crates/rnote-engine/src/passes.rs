//! The start passes: a quick pass by size and mtime, then a hash pass over the
//! text files the quick pass did not touch. Both send each change through
//! `Vault::observe`, the same path the file watch uses.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::Result;
use crate::fsutil::open_in_vault;
use crate::index::{FileRow, Update};
use crate::vault::{self, Entry, LARGE_FILE};
use crate::write::Vault;

/// The read buffer of each hash pass worker, reused for every file it hashes.
const HASH_BUF: usize = 64 * 1024;

pub(crate) fn hash_file(file: impl std::io::Read) -> std::io::Result<rnote_core::Hash> {
    rnote_core::hash_reader(file, &mut [0; HASH_BUF])
}

/// Files parsed per index transaction on a first open.
const COLD_CHUNK: usize = 2048;

/// Index rows the hash pass reads and hashes at a time.
const HASH_CHUNK: usize = 2048;

impl Vault {
    /// Walks the vault and takes in each file whose size or mtime changed, and
    /// each indexed file that is gone. After it, each row matches its file by
    /// size and mtime, and the hash pass checks the content.
    ///
    /// A vault with an empty index is indexed in bulk with no change records:
    /// its history starts at its first open. All its texts go to the hash pass,
    /// which saves the first copies that the bulk index could not.
    pub fn pass_quick(&self) -> Result<()> {
        if self.index.is_empty()? {
            self.index_cold(vault::walk(&self.root))?;
        }
        for p in self.changed_files()? {
            self.observe(&p)?;
        }
        Ok(())
    }

    /// The files whose size or mtime differs from the index, the new and the gone ones too.
    pub(crate) fn changed_files(&self) -> Result<Vec<String>> {
        // Both sides are in byte order of the path, so one merge finds every
        // change with no map of the whole vault in memory.
        let mut entries = vault::walk(&self.root).peekable();
        let mut changed = Vec::new();
        self.index.each_file_by_path(|row: FileRow| {
            while let Some(e) = entries.next_if(|e| e.path < row.path) {
                changed.push(e.path);
            }
            match entries.next_if(|e| e.path == row.path) {
                Some(e)
                    if e.meta.size == row.size
                        && e.meta.mtime_ns == row.mtime_ns
                        && (row.hash == rnote_core::Hash([0; 32])
                            || vault::reads_bytes(&row.path, row.size)) => {}
                Some(e) => changed.push(e.path),
                None => changed.push(row.path),
            }
        })?;
        changed.extend(entries.map(|e| e.path));
        self.index.shrink_memory();
        Ok(changed)
    }

    /// Hashes each indexed text file and takes in each one whose hash differs
    /// from the index. A text that matches but has no copy in the store gets one,
    /// so the first outside edit of a note can be rolled back.
    /// It reads the index a chunk at a time, so its memory does not grow with
    /// the vault. Runs on `pool`, which the daemon keeps small so requests stay
    /// fast. It stops at the next file once `stop` is set.
    pub fn pass_hash(&self, pool: &rayon::ThreadPool, stop: &AtomicBool) -> Result<usize> {
        let r = self.hash_chunks(pool, stop);
        // Each worker's compressor goes on every exit, errors included.
        pool.broadcast(|_| crate::store::Store::drop_lazy_packer());
        self.store.shrink_memory();
        self.index.shrink_memory();
        r
    }

    fn hash_chunks(&self, pool: &rayon::ThreadPool, stop: &AtomicBool) -> Result<usize> {
        let mut after = String::new();
        let mut taken = 0;
        while !stop.load(Ordering::Relaxed) {
            let rows = self.index.files_after(&after, HASH_CHUNK)?;
            let Some(last) = rows.last() else { break };
            after.clone_from(&last.path);
            let changed: Vec<&str> = pool.install(|| {
                rows.par_iter()
                    .filter(|r| vault::reads_bytes(&r.path, r.size))
                    .map_init(
                        || vec![0u8; HASH_BUF],
                        |buf, r| {
                            if stop.load(Ordering::Relaxed) {
                                return None;
                            }
                            let h = open_in_vault(&self.root, &r.path)
                                .and_then(|f| rnote_core::hash_reader(f, buf));
                            if h.as_ref().ok() != Some(&r.hash) {
                                return Some(r.path.as_str());
                            }
                            if r.size <= LARGE_FILE && !self.store.has(&r.hash) {
                                self.save_first_copy(&r.path, &r.hash);
                            }
                            None
                        },
                    )
                    .flatten()
                    .collect()
            });
            for p in &changed {
                self.observe(p)?;
            }
            taken += changed.len();
        }
        Ok(taken)
    }

    /// Saves the text of `p` when it still has hash `h`. A failure only costs the
    /// rollback of this note's first outside edit, so it is logged and not raised.
    fn save_first_copy(&self, p: &str, h: &rnote_core::Hash) {
        let _guard = self.lock();
        let Ok(Some(bytes)) =
            open_in_vault(&self.root, p).and_then(|f| vault::read_limited(&f, LARGE_FILE))
        else {
            return;
        };
        if rnote_core::hash(&bytes) != *h {
            return;
        }
        match self.store.put_lazy(&bytes) {
            Ok((_, n)) => {
                if let Err(e) = self.history.add_store_bytes(n as i64) {
                    eprintln!("rnote-engine: store size: {e}");
                }
            }
            Err(e) => eprintln!("rnote-engine: first copy of {p}: {e}"),
        }
    }

    fn index_cold(&self, mut entries: impl Iterator<Item = Entry>) -> Result<()> {
        let mut stored = 0u64;
        loop {
            let chunk: Vec<Entry> = entries.by_ref().take(COLD_CHUNK).collect();
            if chunk.is_empty() {
                break;
            }
            let prepared: Vec<(Update, Option<crate::store::PreparedLazy>)> = chunk
                .par_iter()
                .filter_map(|e| {
                    let (meta, bytes) = self.read_for_index(&e.path).ok()??;
                    let Some(bytes) = bytes else {
                        return Some((Update::attachment(&e.path, meta), None));
                    };
                    // The first copy comes from the bytes the index sees, so an
                    // outside edit made before the hash pass ends still rolls back.
                    let packed = if meta.size <= LARGE_FILE {
                        match self.store.prepare_lazy(&bytes) {
                            Ok(p) => Some(p),
                            Err(err) => {
                                eprintln!("rnote-engine: first copy of {}: {err}", e.path);
                                None
                            }
                        }
                    } else {
                        None
                    };
                    Some((Update::prepare(&e.path, meta, &bytes), packed))
                })
                .collect();
            let mut ups = Vec::with_capacity(prepared.len());
            let mut batch = Vec::with_capacity(prepared.len());
            for (u, p) in prepared {
                ups.push(u);
                match p {
                    Some(crate::store::PreparedLazy::Pack(h, data)) => batch.push((h, data)),
                    Some(crate::store::PreparedLazy::Stored(n)) => stored += n,
                    None => {}
                }
            }
            if !batch.is_empty() {
                match self.store.put_packed_batch(batch) {
                    Ok(n) => stored += n,
                    Err(err) => eprintln!("rnote-engine: first copies batch: {err}"),
                }
            }
            self.index.apply(ups)?;
        }
        rayon::broadcast(|_| crate::store::Store::drop_lazy_packer());
        self.store.shrink_memory();
        self.history.add_store_bytes(stored as i64)?;
        // Only speed and memory depend on it, so a failure does not fail the open.
        if let Err(e) = self.index.optimize() {
            eprintln!("rnote-engine: optimize the search index: {e}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn passes_find_offline_changes_once() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("v");
        fs::create_dir(&root).unwrap();
        for (p, t) in [
            ("a.md", "aaaa [[b]]\n"),
            ("b.md", "bbbb\n"),
            ("c.md", "cccc\n"),
        ] {
            fs::write(root.join(p), t).unwrap();
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let v = Vault::open(&root, &d.path().join("data")).unwrap();
        v.pass_quick().unwrap();
        assert_eq!(v.index.files().unwrap().len(), 3);
        assert_eq!(v.pass_hash(&pool, &AtomicBool::new(false)).unwrap(), 0);
        let a = v.index.files().unwrap()["a.md"].hash;
        assert_eq!(v.store.get(&a).unwrap(), b"aaaa [[b]]\n");
        assert_eq!(v.index.backlinks("b.md").unwrap().len(), 1);
        assert!(v.history.list(None, 10).unwrap().is_empty());
        drop(v);

        fs::write(root.join("a.md"), "aaaa changed\n").unwrap();
        let mtime = fs::metadata(root.join("b.md")).unwrap().modified().unwrap();
        fs::write(root.join("b.md"), "BBBB\n").unwrap();
        fs::File::options()
            .write(true)
            .open(root.join("b.md"))
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        fs::remove_file(root.join("c.md")).unwrap();
        fs::write(root.join("d.md"), "new\n").unwrap();

        let v = Vault::open(&root, &d.path().join("data")).unwrap();
        v.pass_quick().unwrap();
        assert_eq!(v.history.list(None, 10).unwrap().len(), 3);
        assert_eq!(v.pass_hash(&pool, &AtomicBool::new(false)).unwrap(), 1);
        assert_eq!(v.pass_hash(&pool, &AtomicBool::new(false)).unwrap(), 0);
        let recs = v.history.list(None, 10).unwrap();
        assert_eq!(recs.len(), 4);
        assert!(recs.iter().all(|r| r.writer == "outside"));
        assert_eq!(v.index.search(&root, "BBBB", 5).unwrap().len(), 1);
    }
}
