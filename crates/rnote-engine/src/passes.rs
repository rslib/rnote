//! The start passes: a quick pass by size and mtime, then a hash pass over the
//! text files the quick pass did not touch. Both send each change through
//! `Vault::observe`, the same path the file watch uses.

use std::collections::HashSet;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::Result;
use crate::fsutil::open_in_vault;
use crate::index::Update;
use crate::vault::{self, Entry, FileMeta, LARGE_FILE};
use crate::write::Vault;

/// The read buffer of each hash pass worker, reused for every file it hashes.
const HASH_BUF: usize = 64 * 1024;

/// Files parsed per index transaction on a first open.
const COLD_CHUNK: usize = 2048;

impl Vault {
    /// Walks the vault and takes in each file whose size or mtime changed, and
    /// each indexed file that is gone. Returns the text files left for the hash pass.
    ///
    /// A vault with an empty index is indexed in bulk with no change records:
    /// its history starts at its first open. All its texts go to the hash pass,
    /// which saves their first copies.
    pub fn pass_quick(&self) -> Result<Vec<String>> {
        let rows = self.index.files()?;
        let entries = vault::walk(&self.root);
        if rows.is_empty() {
            self.index_cold(&entries)?;
            return Ok(entries
                .into_iter()
                .filter(|e| vault::is_text(&e.path))
                .map(|e| e.path)
                .collect());
        }
        let mut seen = HashSet::with_capacity(entries.len());
        let mut changed = Vec::new();
        let mut same = Vec::new();
        for e in entries {
            match rows.get(&e.path) {
                Some(r) if r.size == e.meta.size && r.mtime_ns == e.meta.mtime_ns => {
                    if vault::is_text(&e.path) {
                        same.push(e.path.clone());
                    }
                }
                _ => changed.push(e.path.clone()),
            }
            seen.insert(e.path);
        }
        changed.extend(rows.into_keys().filter(|p| !seen.contains(p)));
        for p in changed {
            self.observe(&p)?;
        }
        Ok(same)
    }

    /// Hashes `paths` and takes in each one whose hash differs from the index.
    /// A text that matches but has no copy in the store gets one, so the first
    /// outside edit of a note can be rolled back.
    /// Runs on `pool`, which the daemon keeps small so requests stay fast.
    /// It skips the files left once `stop` is set.
    pub fn pass_hash(
        &self,
        paths: &[String],
        pool: &rayon::ThreadPool,
        stop: &AtomicBool,
    ) -> Result<usize> {
        let rows = self.index.files()?;
        let changed: Vec<&String> = pool.install(|| {
            paths
                .par_iter()
                .map_init(
                    || vec![0u8; HASH_BUF],
                    |buf, p| {
                        if stop.load(Ordering::Relaxed) {
                            return None;
                        }
                        let Some(row) = rows.get(p) else {
                            return Some(p);
                        };
                        let h = open_in_vault(&self.root, p)
                            .and_then(|f| rnote_core::hash_reader(f, buf));
                        if h.as_ref().ok() != Some(&row.hash) {
                            return Some(p);
                        }
                        if row.size <= LARGE_FILE && !self.store.has(&row.hash) {
                            self.save_first_copy(p, &row.hash);
                        }
                        None
                    },
                )
                .flatten()
                .collect()
        });
        pool.broadcast(|_| crate::store::Store::drop_lazy_packer());
        for p in &changed {
            self.observe(p)?;
        }
        Ok(changed.len())
    }

    /// Saves the text of `p` when it still has hash `h`. A failure only costs the
    /// rollback of this note's first outside edit, so it is logged and not raised.
    fn save_first_copy(&self, p: &str, h: &rnote_core::Hash) {
        let mut bytes = Vec::new();
        let read = open_in_vault(&self.root, p).and_then(|mut f| f.read_to_end(&mut bytes));
        if read.is_err() || rnote_core::hash(&bytes) != *h {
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

    fn index_cold(&self, entries: &[Entry]) -> Result<()> {
        let stored = std::sync::atomic::AtomicU64::new(0);
        for chunk in entries.chunks(COLD_CHUNK) {
            let ups: Vec<Update> = chunk
                .par_iter()
                .filter_map(|e| {
                    let mut f = open_in_vault(&self.root, &e.path).ok()?;
                    let meta = FileMeta::of(&f.metadata().ok()?);
                    if !vault::is_text(&e.path) {
                        return Some(Update::attachment(&e.path, meta));
                    }
                    let mut bytes = Vec::new();
                    f.read_to_end(&mut bytes).ok()?;
                    // The first copy comes from the bytes the index sees, so an
                    // outside edit made before the hash pass ends still rolls back.
                    if meta.size <= LARGE_FILE {
                        match self.store.put_lazy(&bytes) {
                            Ok((_, n)) => {
                                stored.fetch_add(n, Ordering::Relaxed);
                            }
                            Err(err) => eprintln!("rnote-engine: first copy of {}: {err}", e.path),
                        }
                    }
                    Some(Update::prepare(&e.path, meta, &bytes))
                })
                .collect();
            self.index.apply(ups)?;
        }
        rayon::broadcast(|_| crate::store::Store::drop_lazy_packer());
        self.history
            .add_store_bytes(stored.load(Ordering::Relaxed) as i64)?;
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
        let all = v.pass_quick().unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(
            v.pass_hash(&all, &pool, &AtomicBool::new(false)).unwrap(),
            0
        );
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
        let same = v.pass_quick().unwrap();
        assert_eq!(same, ["b.md"]);
        assert_eq!(v.history.list(None, 10).unwrap().len(), 3);
        assert_eq!(
            v.pass_hash(&same, &pool, &AtomicBool::new(false)).unwrap(),
            1
        );
        assert_eq!(
            v.pass_hash(&same, &pool, &AtomicBool::new(false)).unwrap(),
            0
        );
        let recs = v.history.list(None, 10).unwrap();
        assert_eq!(recs.len(), 4);
        assert!(recs.iter().all(|r| r.writer == "outside"));
        assert_eq!(v.index.search(&root, "BBBB", 5).unwrap().len(), 1);
    }
}
