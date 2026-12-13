//! Content-addressed snapshot store: one zstd file per text, named by the blake3 hash of the text.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rnote_core::Hash;

use crate::fsutil::{rename_synced, sync_dir, write_new};

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn open(dir: &Path) -> io::Result<Store> {
        fs::create_dir_all(dir)?;
        Ok(Store {
            dir: dir.to_path_buf(),
        })
    }

    fn path(&self, h: &Hash) -> PathBuf {
        let hex = h.to_string();
        self.dir.join(&hex[..2]).join(&hex[2..])
    }

    pub fn has(&self, h: &Hash) -> bool {
        self.path(h).exists()
    }

    /// Saves `bytes` durably and returns its hash and the stored size, 0 when it was there already.
    pub fn put(&self, bytes: &[u8]) -> io::Result<(Hash, u64)> {
        let h = rnote_core::hash(bytes);
        let path = self.path(&h);
        if path.exists() {
            return Ok((h, 0));
        }
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let packed = zstd::encode_all(bytes, 3)?;
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".tmp-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_file(&tmp);
        write_new(&tmp, &packed)?;
        match rename_synced(&tmp, &path, true) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                fs::remove_file(&tmp)?;
                return Ok((h, 0));
            }
            Err(e) => return Err(e),
        }
        sync_dir(&self.dir)?;
        Ok((h, packed.len() as u64))
    }

    /// The text with hash `h`, checked against `h`.
    pub fn get(&self, h: &Hash) -> io::Result<Vec<u8>> {
        let bytes = zstd::decode_all(fs::File::open(self.path(h))?)?;
        if rnote_core::hash(&bytes) != *h {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("store text {h} is damaged"),
            ));
        }
        Ok(bytes)
    }

    /// The stored size of `h` and its age, when present.
    pub fn stat(&self, h: &Hash) -> Option<(u64, std::time::SystemTime)> {
        let m = fs::metadata(self.path(h)).ok()?;
        Some((m.len(), m.modified().ok()?))
    }

    /// Deletes a text and returns the bytes freed.
    pub fn remove(&self, h: &Hash) -> io::Result<u64> {
        let p = self.path(h);
        let n = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        match fs::remove_file(p) {
            Ok(()) => Ok(n),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// Every stored hash, for the prune.
    pub fn hashes(&self) -> io::Result<Vec<Hash>> {
        let mut out = Vec::new();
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
        Ok(out)
    }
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
}
