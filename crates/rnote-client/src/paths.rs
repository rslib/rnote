//! Where rnote keeps its data, and the engine's socket and lock.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The data folder: `RNOTE_DATA_DIR`, else the platform's app data folder.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RNOTE_DATA_DIR") {
        return PathBuf::from(d);
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/rnote")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("rnote")
    }
}

/// The runtime folder for the socket and the lock: `RNOTE_RUNTIME_DIR`, else a
/// per-user folder. Socket paths are short on macOS (104 bytes), so it stays near `/`.
pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RNOTE_RUNTIME_DIR") {
        return PathBuf::from(d);
    }
    let uid = unsafe { libc::geteuid() };
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !cfg!(target_os = "macos") => PathBuf::from(d).join("rnote"),
        _ => PathBuf::from(format!("/tmp/rnote-{uid}")),
    }
}

/// Creates the runtime folder if needed and checks that it is a real folder (not
/// a link) owned by this user, then sets mode 0700. Another user may create
/// `/tmp/rnote-<uid>` first, so the folder is never trusted as found.
pub fn ensure_runtime_dir() -> io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let rt = runtime_dir();
    match fs::DirBuilder::new().mode(0o700).create(&rt) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let m = fs::symlink_metadata(&rt)?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a folder owned by this user", rt.display()),
        ));
    }
    if m.mode() & 0o777 != 0o700 {
        fs::set_permissions(&rt, fs::Permissions::from_mode(0o700))?;
    }
    Ok(rt)
}

pub fn socket_path(runtime: &Path) -> PathBuf {
    runtime.join("engine.sock")
}
