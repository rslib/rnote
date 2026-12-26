use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Write};
#[cfg(target_os = "macos")]
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub use rnote_client::safe_fs::open_in_vault;

/// Makes a rename or unlink inside `dir` durable.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    if crate::write_tests::FAIL_SYNC.replace(false) {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    File::open(dir)?.sync_all()
}

fn parent(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("."))
}

/// Writes `bytes` to a new file at `path` and fsyncs it. Fails when `path` exists.
pub fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let result = (|| {
        #[cfg(test)]
        if bytes.starts_with(b"-----BEGIN AGE") && crate::write_tests::SHORT_WRITE.replace(false) {
            f.write_all(&bytes[..bytes.len() / 2])?;
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        f.write_all(bytes)?;
        #[cfg(test)]
        crate::write_tests::step()?;
        f.sync_all()
    })();
    if result.is_err()
        && let Ok(m) = f.metadata()
        && same_file(&m, path)
    {
        let _ = fs::remove_file(path);
    }
    result
}

pub fn same_file(m: &fs::Metadata, path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|other| (other.dev(), other.ino()) == (m.dev(), m.ino()))
}

/// Gives `to` the mode and extended attributes of `from`.
pub fn copy_attrs(from: &Path, to: &Path) -> io::Result<()> {
    fs::set_permissions(to, fs::metadata(from)?.permissions())?;
    if let Ok(names) = xattr::list(from) {
        for name in names {
            if let Ok(Some(v)) = xattr::get(from, &name) {
                // An attribute the target refuses (such as a protected system one) is not worth a failed write.
                let _ = xattr::set(to, &name, &v);
            }
        }
    }
    Ok(())
}

fn unsupported(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    ) || e.raw_os_error() == Some(libc::ENOTSUP)
}

/// Returns false on disks that cannot create a hard link.
pub fn try_link(from: &Path, to: &Path) -> io::Result<bool> {
    #[cfg(test)]
    if crate::write_tests::NO_LINKS.get() {
        return Ok(false);
    }
    match fs::hard_link(from, to) {
        Ok(()) => Ok(true),
        Err(e) if unsupported(&e) || e.raw_os_error() == Some(libc::EPERM) => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn exclusive(from: &Path, to: &Path) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    let flags = libc::RENAME_EXCL;
    #[cfg(target_os = "linux")]
    let flags = libc::RENAME_NOREPLACE;
    rename_with_flags(from, to, flags)
}

/// Without exclusive rename or links, a concurrent create can win the last check.
pub fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    if exclusive(from, to)? {
        return Ok(());
    }
    fallback(from, to)
}

pub fn fallback(from: &Path, to: &Path) -> io::Result<()> {
    let private = to.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.starts_with(crate::vault::MOVE_PREFIX) || n.starts_with(crate::vault::TMP_PREFIX)
    });
    if !private && try_link(from, to)? {
        #[cfg(test)]
        if let Some(action) = crate::write_tests::AFTER_LINK.take() {
            action();
        }
        #[cfg(test)]
        crate::write_tests::step()?;
        sync_dir(parent(to))?;
        #[cfg(test)]
        crate::write_tests::step()?;
        return fs::remove_file(from);
    }
    match fs::symlink_metadata(to) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(e) => Err(e),
    }
}

/// Returns false when the disk or kernel cannot exchange two names.
pub fn exchange(from: &Path, to: &Path) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    let flags = libc::RENAME_SWAP;
    #[cfg(target_os = "linux")]
    let flags = libc::RENAME_EXCHANGE;
    rename_with_flags(from, to, flags)
}

fn rename_with_flags(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<bool> {
    #[cfg(test)]
    if crate::write_tests::NO_EXCHANGE.get() {
        return Ok(false);
    }
    let f = CString::new(from.as_os_str().as_bytes())?;
    let t = CString::new(to.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), flags) };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            flags,
        )
    };
    if rc == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    if unsupported(&e) { Ok(false) } else { Err(e) }
}

/// Removes a file and makes the change durable.
pub fn remove_synced(path: &Path) -> io::Result<()> {
    fs::remove_file(path)?;
    #[cfg(test)]
    crate::write_tests::step()?;
    sync_dir(parent(path))
}

/// Renames and makes both folders durable.
pub fn rename_synced(from: &Path, to: &Path, noreplace: bool) -> io::Result<()> {
    if noreplace {
        rename_noreplace(from, to)?;
    } else {
        fs::rename(from, to)?;
    }
    #[cfg(test)]
    crate::write_tests::step()?;
    sync_dir(parent(to))?;
    if parent(from) != parent(to) {
        sync_dir(parent(from))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn with_path(f: &File, check: impl FnOnce(&Path) -> bool) -> bool {
    let mut buf = [0u8; libc::PATH_MAX as usize];
    let rc = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    rc != -1 && check(Path::new(std::ffi::OsStr::from_bytes(&buf[..end])))
}

/// True when the kernel names the open file `name`. On a case-insensitive disk an
/// open of `note.md` finds `Note.md`. `false` can also mean a hard link under
/// another name, so callers fall back to the folder listing.
pub fn has_name(f: &File, name: &std::ffi::OsStr) -> bool {
    #[cfg(test)]
    if crate::write_tests::CHECK_NAME.replace(false) {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        with_path(f, |path| path.file_name() == Some(name))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (f, name);
        true
    }
}

/// False when the disk has the folder `rel` of `root` under another spelling, as a disk that
/// ignores case does. The part of `rel` that is not there yet has no other spelling.
pub fn is_spelled(root: &Path, rel: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut rel = rel;
        loop {
            if let Ok(dir) = File::open(root.join(rel)) {
                let mut buf = [0u8; libc::PATH_MAX as usize];
                let rc = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                return rc != -1 && buf[..end].ends_with(format!("/{rel}").as_bytes());
            }
            match rel.rsplit_once('/') {
                Some((up, _)) => rel = up,
                None => return true,
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (root, rel);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noreplace_refuses_existing_target() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let e = rename_noreplace(&a, &b).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        fs::remove_file(&b).unwrap();
        rename_synced(&a, &b, true).unwrap();
        assert_eq!(fs::read_to_string(&b).unwrap(), "a");
    }
}
