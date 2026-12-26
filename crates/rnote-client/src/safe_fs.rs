//! Limited reads and operations that follow no link in the vault and config folder.

use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::script::ExtError;

/// The largest sealed file that is read. A bigger `.enc` file is not a note.
pub const MAX_SEALED: u64 = 24 << 20;

pub const MAX_TEXT: u64 = 64 << 20;

pub fn read_limit(rel: &str) -> u64 {
    if rnote_core::is_sealed_path(rel) {
        MAX_SEALED
    } else {
        MAX_TEXT
    }
}

pub fn read_limited(file: &fs::File, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let size = file.metadata()?.len();
    if size > limit {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(size as usize + 1);
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

pub const RNOTE_DIR: &str = ".rnote";
/// The folder for the saved values of scripts.
pub const STATE_DIR: &str = "state";
/// The ignore file shared by the config and vault scripts.
pub const GITIGNORE_FILE: &str = ".gitignore";
/// It names itself, so git shows nothing new.
pub const GITIGNORE: &str = "# Files that rnote makes on each computer.
/.gitignore
/effect.d.ts
/rnote.d.ts
/tsconfig.json
/.json.*.tmp
/state/.json.*.tmp
/state/*.json
/state/*.json.lock
/bots.json
/bots.json.lock
/trusted-code.json
/trusted-code.json.lock
/trusted-commands.json
/trusted-commands.json.lock
/remembered.json
/remembered.json.lock
/remembered.writer.*.lock
/trusted-vaults.json
/trusted-vaults.json.lock
";

const LOCK_TRIES: usize = 20;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn tmp_name(prefix: &str) -> String {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(".{prefix}.{}.{seq}.tmp", std::process::id())
}

/// Opens the entry `name` of `dir`, which must not be a link. `mode` is for `O_CREAT`.
#[cfg(unix)]
pub fn openat_nofollow(
    dir: &std::os::fd::OwnedFd,
    name: impl AsRef<[u8]>,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    // NAME_MAX is 255 bytes on Linux and 255 letters on macOS, so any name fits this buffer.
    let (name, mut buf) = (name.as_ref(), [0u8; 1024]);
    if name.len() >= buf.len() || name.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad file name"));
    }
    buf[..name.len()].copy_from_slice(name);
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            buf.as_ptr().cast(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Opens the regular file `rel` inside `root` for reading without following a
/// symlink at any step, so a link swapped in after the walk cannot lead outside the vault.
#[cfg(unix)]
pub fn open_in_vault(root: &Path, rel: &str) -> io::Result<File> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "bad vault path");
    if rel.is_empty() {
        return Err(bad());
    }
    let mut dir = std::os::fd::OwnedFd::from(File::open(root)?);
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if part.is_empty() || part == "." || part == ".." {
            return Err(bad());
        }
        if parts.peek().is_some() {
            dir = openat_nofollow(&dir, part, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
            continue;
        }
        let file = File::from(openat_nofollow(
            &dir,
            part,
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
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

#[cfg(unix)]
pub fn is_symlink_in_dir(dir: &std::os::fd::OwnedFd, name: &str) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    let c_name = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name contains NUL"))?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c_name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::NotFound {
            return Ok(false);
        }
        return Err(err);
    }
    let st = unsafe { stat.assume_init() };
    Ok((st.st_mode & libc::S_IFMT) == libc::S_IFLNK)
}

/// Keeps the files that rnote makes in `dir` out of git, unless the user has a file for it.
#[cfg(unix)]
pub fn ensure_gitignore(dir: &std::os::fd::OwnedFd) -> Result<(), ExtError> {
    write_missing(dir, GITIGNORE_FILE, GITIGNORE)
}

/// Creates a file without replacing any existing entry.
#[cfg(unix)]
pub fn write_missing(dir: &std::os::fd::OwnedFd, name: &str, text: &str) -> Result<(), ExtError> {
    use std::os::fd::AsRawFd;

    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
    let mut file = match openat_nofollow(dir, name, flags, 0o600) {
        Ok(fd) => File::from(fd),
        // Whatever is there is the user's, also a link or a file that cannot be read.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(ExtError::Io(e.to_string())),
    };
    let done = (file.write_all(text.as_bytes())).and_then(|()| file.sync_all());
    done.map_err(|e| {
        // A part of the file would look like the user's own the next time.
        if let Ok(name) = CString::new(name) {
            unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) };
        }
        ExtError::Io(e.to_string())
    })
}

#[cfg(unix)]
pub fn write_file_atomic_in_dir(
    dir: &std::os::fd::OwnedFd,
    target: &str,
    tmp_prefix: &str,
    bytes: &[u8],
) -> Result<(), ExtError> {
    replace_file_in_dir(dir, target, tmp_prefix, bytes, None, || Ok(()))
}

/// Writes like [`write_file_atomic_in_dir`], with the permissions `mode`. `check` runs when the
/// new file is complete, and its error keeps the old one.
#[cfg(unix)]
pub fn replace_file_in_dir(
    dir: &std::os::fd::OwnedFd,
    target: &str,
    tmp_prefix: &str,
    bytes: &[u8],
    mode: Option<u32>,
    check: impl FnOnce() -> Result<(), ExtError>,
) -> Result<(), ExtError> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;

    if is_symlink_in_dir(dir, target).map_err(|e| ExtError::Io(e.to_string()))? {
        return Err(ExtError::Security(format!("refusing symlink at {target}")));
    }
    let tmp = tmp_name(tmp_prefix);
    let fd = openat_nofollow(
        dir,
        &tmp,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )
    .map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            ExtError::Security(format!("refusing symlink temp file {tmp}"))
        } else {
            ExtError::Io(e.to_string())
        }
    })?;
    let mut file = File::from(fd);
    let c_tmp = CString::new(tmp.as_str()).map_err(|e| ExtError::Io(e.to_string()))?;
    let c_target = CString::new(target).map_err(|e| ExtError::Io(e.to_string()))?;

    let res = file
        .write_all(bytes)
        .and_then(|()| match mode {
            Some(mode) => file.set_permissions(fs::Permissions::from_mode(mode)),
            None => Ok(()),
        })
        .and_then(|()| file.sync_all())
        .map_err(|e| ExtError::Io(e.to_string()))
        .and_then(|()| check());
    drop(file);
    if let Err(err) = res {
        unsafe { libc::unlinkat(dir.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(err);
    }
    let rc = unsafe {
        libc::renameat(
            dir.as_raw_fd(),
            c_tmp.as_ptr(),
            dir.as_raw_fd(),
            c_target.as_ptr(),
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::unlinkat(dir.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(ExtError::Io(err.to_string()));
    }
    let _ = unsafe { libc::fsync(dir.as_raw_fd()) };
    Ok(())
}

#[cfg(unix)]
pub fn open_rnote_dir_nofollow(
    vault_root: &Path,
    create: bool,
) -> Result<Option<std::os::fd::OwnedFd>, ExtError> {
    use std::os::fd::OwnedFd;

    let root_file = match File::open(vault_root) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
    let root_fd = OwnedFd::from(root_file);
    if create {
        let rnote_path = vault_root.join(RNOTE_DIR);
        if let Err(err) = fs::create_dir(&rnote_path)
            && err.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(ExtError::Io(err.to_string()));
        }
    }
    match openat_nofollow(&root_fd, RNOTE_DIR, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
        Ok(fd) => Ok(Some(fd)),
        Err(err) if err.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => Err(
            ExtError::Security(format!("refusing non-directory or symlink {RNOTE_DIR}")),
        ),
        Err(err) => Err(ExtError::Io(err.to_string())),
    }
}

#[cfg(unix)]
/// Opens a regular lock file without following links. The caller takes the lock.
pub fn open_lock_file_in_dir(dir: &std::os::fd::OwnedFd, name: &str) -> Result<File, ExtError> {
    let open = || {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_NONBLOCK;
        openat_nofollow(dir, name, flags, 0o600)
    };
    // macOS can answer ENOENT while another thread creates the same file.
    let mut fd = open();
    for _ in 0..LOCK_TRIES {
        match &fd {
            Err(e) if e.kind() == io::ErrorKind::NotFound => fd = open(),
            _ => break,
        }
    }
    let fd = fd.map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            ExtError::Security(format!("refusing symlink lock file {name}"))
        } else if e.raw_os_error() == Some(libc::ENXIO) {
            ExtError::Security(format!("refusing non-regular lock file {name}"))
        } else {
            ExtError::Io(e.to_string())
        }
    })?;
    let file = File::from(fd);
    if !file
        .metadata()
        .map_err(|e| ExtError::Io(e.to_string()))?
        .is_file()
    {
        return Err(ExtError::Security(format!(
            "refusing non-regular lock file {name}"
        )));
    }
    Ok(file)
}

#[cfg(unix)]
pub fn lock_file_in_dir(dir: &std::os::fd::OwnedFd, name: &str) -> Result<File, ExtError> {
    let file = open_lock_file_in_dir(dir, name)?;
    wait_for_lock(&file, None).map_err(|e| ExtError::Io(e.to_string()))?;
    Ok(file)
}

/// The lock of the folder itself, which needs no lock file. A drop frees it.
#[cfg(unix)]
pub fn lock_dir(dir: &std::os::fd::OwnedFd) -> io::Result<std::os::fd::OwnedFd> {
    let own = openat_nofollow(dir, ".", libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
    wait_for_lock(&own, Some(std::time::Duration::from_secs(1)))?;
    Ok(own)
}

#[cfg(unix)]
fn wait_for_lock(
    file: &impl std::os::fd::AsRawFd,
    limit: Option<std::time::Duration>,
) -> io::Result<()> {
    use std::time::{Duration, Instant};
    let deadline = limit.map(|wait| Instant::now() + wait);
    let flags = libc::LOCK_EX | if limit.is_some() { libc::LOCK_NB } else { 0 };
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), flags) } == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if let Some(end) = deadline
            && matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            )
        {
            if Instant::now() >= end {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if err.kind() == io::ErrorKind::WouldBlock {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
        }
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(unix)]
pub fn read_file_capped_in_dir(
    dir: &std::os::fd::OwnedFd,
    name: &str,
    display_name: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ExtError> {
    let fd = match openat_nofollow(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
        Ok(fd) => fd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            return Err(ExtError::Security(format!(
                "refusing symlink {display_name}"
            )));
        }
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
    let file = File::from(fd);
    let meta = file.metadata().map_err(|e| ExtError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(ExtError::Security(format!(
            "{display_name} is not a regular file"
        )));
    }
    if meta.len() > max_bytes as u64 {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    let mut buf = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ExtError::Io(e.to_string()))?;
    if buf.len() > max_bytes {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    Ok(Some(buf))
}

#[cfg(unix)]
pub fn read_nested_file_capped_in_dir(
    dir: &std::os::fd::OwnedFd,
    rel_path: &str,
    display_name: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ExtError> {
    let parts: Vec<&str> = rel_path.split('/').collect();
    let Some((last, parents)) = parts.split_last() else {
        return Err(ExtError::Security(format!("invalid path: {rel_path}")));
    };
    let mut current: Option<std::os::fd::OwnedFd> = None;
    for part in parents {
        let base = current.as_ref().unwrap_or(dir);
        let next = match openat_nofollow(base, part, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
            Ok(fd) => fd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
                return Err(ExtError::Security(format!(
                    "refusing symlink or non-directory in {display_name}"
                )));
            }
            Err(err) => return Err(ExtError::Io(err.to_string())),
        };
        current = Some(next);
    }
    let base = current.as_ref().unwrap_or(dir);
    read_file_capped_in_dir(base, last, display_name, max_bytes)
}

pub fn read_regular_file_capped(
    path: &Path,
    display_name: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ExtError> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
    let meta = file.metadata().map_err(|e| ExtError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(ExtError::Security(format!(
            "{display_name} is not a regular file"
        )));
    }
    if meta.len() > max_bytes as u64 {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    let mut buf = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ExtError::Io(e.to_string()))?;
    if buf.len() > max_bytes {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    Ok(Some(buf))
}

pub fn default_config_dir() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let base = match xdg {
        Some(p) => p,
        None => {
            let home = std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())?;
            home.join(".config")
        }
    };
    Some(base.join("rnote"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn open_in_vault_takes_a_name_of_255_letters() {
        let d = tempfile::tempdir().unwrap();
        let name = "\u{6f22}".repeat(255);
        fs::write(d.path().join(&name), "a").unwrap();
        assert!(open_in_vault(d.path(), &name).is_ok());
    }

    #[test]
    fn a_lock_error_survives_an_expired_deadline() {
        let error = wait_for_lock(&-1, Some(std::time::Duration::ZERO)).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EBADF));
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

    #[test]
    fn a_failed_check_keeps_the_old_file_and_leaves_no_other() {
        use std::os::unix::fs::PermissionsExt;

        let d = tempfile::tempdir().unwrap();
        let dir = std::os::fd::OwnedFd::from(File::open(d.path()).unwrap());
        fs::write(d.path().join("a"), "old").unwrap();
        let stop = || Err(ExtError::Host("stop".into()));
        assert!(replace_file_in_dir(&dir, "a", "t", b"new", None, stop).is_err());
        assert_eq!(fs::read_to_string(d.path().join("a")).unwrap(), "old");
        replace_file_in_dir(&dir, "a", "t", b"new", Some(0o640), || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(d.path().join("a")).unwrap(), "new");
        let mode = fs::metadata(d.path().join("a")).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o640);
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
