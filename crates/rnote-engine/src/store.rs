//! Content-addressed snapshot store: one zstd file per text, named by the blake3 hash of the text.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use rnote_core::Hash;

use crate::fsutil::{rename_noreplace, rename_synced, sync_dir, write_new};

/// zstd level for snapshots: fast, and notes compress well at it.
const LEVEL: i32 = 3;

fn parent_of(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("."))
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

pub struct Store {
    dir: PathBuf,
    packer: Mutex<Packer>,
    unpacker: Mutex<zstd::bulk::Decompressor<'static>>,
}

impl Store {
    pub fn open(dir: &Path) -> io::Result<Store> {
        fs::create_dir_all(dir)?;
        Ok(Store {
            dir: dir.to_path_buf(),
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
        self.path(h).exists()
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

    /// Frees this thread's `put_lazy` compressor. Run it on each pool thread after
    /// a pass, so idle threads hold no zstd context.
    pub fn drop_lazy_packer() {
        LAZY.with(|c| c.borrow_mut().take());
    }

    /// Checks and syncs the copy of `h` when there is one. Returns false when it is
    /// missing or was damaged (and is now removed).
    pub fn make_durable(&self, h: &Hash) -> io::Result<bool> {
        let path = self.path(h);
        match self.read_checked(&path, h) {
            Ok(_) => {
                fs::File::open(&path)?.sync_all()?;
                sync_dir(parent_of(&path))?;
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let _ = fs::remove_file(&path);
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    fn put_with(&self, bytes: &[u8], sync: bool) -> io::Result<(Hash, u64)> {
        let h = rnote_core::hash(bytes);
        let path = self.path(&h);
        if path.exists() && (!sync || self.make_durable(&h)?) {
            return Ok((h, 0));
        }
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        if sync {
            let mut packer = self.packer.lock().unwrap_or_else(|e| e.into_inner());
            let Packer { zstd, out } = &mut *packer;
            self.write_packed(&h, &path, bytes, zstd, out, true)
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
                self.write_packed(&h, &path, bytes, zstd, out, false)
            })
        }
    }

    fn write_packed(
        &self,
        h: &Hash,
        path: &Path,
        bytes: &[u8],
        zstd: &mut zstd::bulk::Compressor<'static>,
        out: &mut Vec<u8>,
        sync: bool,
    ) -> io::Result<(Hash, u64)> {
        let h = *h;
        let dir = parent_of(path);
        out.clear();
        out.reserve(zstd::zstd_safe::compress_bound(bytes.len()));
        zstd.compress_to_buffer(bytes, out)?;
        let packed = &out[..];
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
        let path = self.path(h);
        let r = self.read_checked(&path, h);
        if r.as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
        {
            let _ = fs::remove_file(&path);
        }
        r
    }

    fn read_checked(&self, path: &Path, h: &Hash) -> io::Result<Vec<u8>> {
        let packed = fs::read(path)?;
        let size = zstd::zstd_safe::get_frame_content_size(&packed)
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
            .decompress_to_buffer(&packed, &mut bytes)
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
