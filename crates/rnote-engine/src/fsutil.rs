use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Makes a rename or unlink inside `dir` durable.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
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
    f.write_all(bytes)?;
    f.sync_all()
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

/// Renames `from` to `to`, failing with `AlreadyExists` when `to` exists.
pub fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    let f = CString::new(from.as_os_str().as_bytes())?;
    let t = CString::new(to.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Renames and makes both folders durable.
pub fn rename_synced(from: &Path, to: &Path, noreplace: bool) -> io::Result<()> {
    if noreplace {
        rename_noreplace(from, to)?;
    } else {
        fs::rename(from, to)?;
    }
    sync_dir(parent(to))?;
    if parent(from) != parent(to) {
        sync_dir(parent(from))?;
    }
    Ok(())
}

fn openat(dir: &OwnedFd, name: &[u8], flags: libc::c_int) -> io::Result<OwnedFd> {
    // A name segment fits NAME_MAX (255), so it goes in a stack buffer, not a CString.
    let mut buf = [0u8; 256];
    if name.len() >= buf.len() || name.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad file name"));
    }
    buf[..name.len()].copy_from_slice(name);
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            buf.as_ptr().cast(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Opens the regular file `rel` inside `root` for reading without following a
/// symlink at any step, so a link swapped in after the walk cannot lead outside the vault.
pub fn open_in_vault(root: &Path, rel: &str) -> io::Result<File> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "bad vault path");
    if rel.is_empty() {
        return Err(bad());
    }
    let mut dir = OwnedFd::from(File::open(root)?);
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if part.is_empty() || part == "." || part == ".." {
            return Err(bad());
        }
        if parts.peek().is_some() {
            dir = openat(&dir, part.as_bytes(), libc::O_RDONLY | libc::O_DIRECTORY)?;
            continue;
        }
        let file = File::from(openat(
            &dir,
            part.as_bytes(),
            libc::O_RDONLY | libc::O_NONBLOCK,
        )?);
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        return Ok(file);
    }
    Err(bad())
}

/// True when the kernel names the open file `name`. On a case-insensitive disk an
/// open of `note.md` finds `Note.md`. `false` can also mean a hard link under
/// another name, so callers fall back to the folder listing.
pub fn has_name(f: &File, name: &std::ffi::OsStr) -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; libc::PATH_MAX as usize];
        let rc = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
        if rc == -1 {
            return false;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Path::new(std::ffi::OsStr::from_bytes(&buf[..end])).file_name() == Some(name)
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

/// The bytes of a file and its hard link count, from one open file.
pub fn read_with_links(path: &Path) -> io::Result<(Vec<u8>, u64)> {
    let f = File::open(path)?;
    let nlink = f.metadata()?.nlink();
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut &f, &mut bytes)?;
    Ok((bytes, nlink))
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

    #[test]
    fn open_in_vault_refuses_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        fs::write(out.path().join("secret.md"), "s").unwrap();
        fs::create_dir(d.path().join("f")).unwrap();
        fs::write(d.path().join("f/a.md"), "a").unwrap();
        std::os::unix::fs::symlink(out.path().join("secret.md"), d.path().join("l.md")).unwrap();
        std::os::unix::fs::symlink(out.path(), d.path().join("ld")).unwrap();
        let mut s = String::new();
        io::Read::read_to_string(&mut open_in_vault(d.path(), "f/a.md").unwrap(), &mut s).unwrap();
        assert_eq!(s, "a");
        assert!(open_in_vault(d.path(), "l.md").is_err());
        assert!(open_in_vault(d.path(), "ld/secret.md").is_err());
        assert!(open_in_vault(d.path(), "f").is_err());
        assert!(open_in_vault(d.path(), "../x").is_err());
    }
}
