//! Reads the `config.ts` of a vault or of the user, and writes a changed one.

use std::fs::{self, File};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::types::ExtError;
use super::wire::ConfigChange;
use crate::safe_fs::{
    lock_dir, open_rnote_dir_nofollow, openat_nofollow, read_file_capped_in_dir,
    replace_file_in_dir,
};

pub const EXT_CONFIG_FILE: &str = "config.ts";
/// The most text of a draft that `check_draft` takes.
pub const MAX_DRAFT_BYTES: usize = 4 * 1024 * 1024;
/// The largest script that loads.
pub const MAX_MODULE_BYTES: usize = 1024 * 1024;
/// Why a write is refused when the file is not what the change starts from.
pub const CONFIG_CHANGED: &str =
    "config.ts changed since rnote read it, so nothing was written. Try it again.";

/// The text of the config of the vault at `root`. `None` when there is no file.
pub fn read_vault_config(root: &Path) -> Result<Option<String>, String> {
    match open_rnote_dir_nofollow(root, false).map_err(no_read)? {
        Some(dir) => read(&dir, EXT_CONFIG_FILE),
        None => Ok(None),
    }
}

/// The text of the user's own config in `folder`, which can be a link.
pub fn read_global_config(folder: &Path) -> Result<Option<String>, String> {
    match global_target(folder)? {
        Some((dir, name)) => read(&dir, &name),
        None => Ok(None),
    }
}

fn read(dir: &OwnedFd, name: &str) -> Result<Option<String>, String> {
    let bytes = read_file_capped_in_dir(dir, name, EXT_CONFIG_FILE, MAX_MODULE_BYTES);
    let text = bytes.map_err(no_read)?.map(String::from_utf8);
    text.transpose()
        .map_err(|_| "config.ts is not plain text.".into())
}

/// Refuses a text that is too large to load.
pub fn check_config_size(text: &str) -> Result<(), String> {
    if text.len() > MAX_MODULE_BYTES {
        return Err(format!(
            "config.ts is larger than {MAX_MODULE_BYTES} bytes."
        ));
    }
    Ok(())
}

/// Fails with the place and the reason when the user's own config does not compile. The check runs
/// in a process that has no script socket, because the text can hold a password.
pub fn check_own_config(text: &str) -> Result<(), String> {
    check_config_size(text)?;
    match ask_engine("check-config", text).map_err(io)? {
        Some(why) if why.is_empty() => Ok(()),
        Some(why) => Err(why),
        None => Err("rnote cannot check config.ts.".into()),
    }
}

/// Tries a draft of scripts in a process with no vault, network or commands. `draft` is JSON with
/// `files` and `canvas`, and so is the answer.
pub fn check_draft(draft: &str) -> Result<String, String> {
    if draft.len() > MAX_DRAFT_BYTES {
        return Err(format!("the files are larger than {MAX_DRAFT_BYTES} bytes"));
    }
    match ask_engine("check-scripts", draft) {
        Ok(Some(answer)) => Ok(answer),
        Ok(None) => Err("rnote cannot check these scripts".into()),
        Err(e) => Err(format!("rnote cannot check these scripts: {e}")),
    }
}

/// What the engine program prints in `role` for `text` on its stdin, or `None` when it fails.
fn ask_engine(role: &str, text: &str) -> io::Result<Option<String>> {
    let output = ask_program(&crate::client::engine_exe(), role, text)?;
    let answer = || String::from_utf8_lossy(&output.stdout).into_owned();
    Ok(output.status.success().then(answer))
}

/// Runs `program` in `role` with `text` on its stdin, which it reads before it prints.
pub(super) fn ask_program(
    program: &Path,
    role: &str,
    text: &str,
) -> io::Result<std::process::Output> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .arg(role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(text.as_bytes());
    let output = child.wait_with_output()?;
    match written {
        // One that ends before it read all has a reason of its own.
        Err(e) if output.status.success() => Err(e),
        _ => Ok(output),
    }
}

/// The last line that a program wrote on its stderr, which says why it failed.
pub(super) fn last_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rfind(|line| !line.trim().is_empty());
    let line = line.unwrap_or("it stopped and gave no reason");
    line.strip_prefix("rnote: ").unwrap_or(line).into()
}

/// Writes the user's own config in `folder`. The target of a link gets the text. It does not
/// check that the text compiles.
pub fn write_global_config(folder: &Path, change: &ConfigChange) -> Result<(), String> {
    check_config_size(&change.text)?;
    match global_target(folder)? {
        Some((dir, name)) => write_config(&dir, &name, change),
        None => {
            let dir = fs::create_dir_all(folder).and_then(|()| File::open(folder));
            write_config(&dir.map_err(io)?.into(), EXT_CONFIG_FILE, change)
        }
    }
}

/// The folder and the name of the file that the user's own config is. `None` when there is none.
fn global_target(folder: &Path) -> Result<Option<(OwnedFd, String)>, String> {
    let path = folder.join(EXT_CONFIG_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(e)),
    }
    let path = fs::canonicalize(&path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => {
            "Your config.ts is a link to a file that is not there.".to_string()
        }
        _ => io(e),
    })?;
    let name = path.file_name().and_then(|n| n.to_str());
    let (Some(name), Some(dir)) = (name, path.parent()) else {
        return Err("The name of your config.ts is not plain text.".into());
    };
    Ok(Some((File::open(dir).map_err(io)?.into(), name.into())))
}

/// Replaces the file `name` of `dir`, when it still is what the change starts from.
pub fn write_config(dir: &OwnedFd, name: &str, change: &ConfigChange) -> Result<(), String> {
    // Some network disks have no locks, and there only the checks are left.
    let _one = match lock_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::TimedOut => {
            return Err("The config.ts folder is busy. Try again.".into());
        }
        lock => lock,
    };
    check_config_base(dir, name, change).map_err(no_config_write)?;
    // A rename does not look at the permissions of the file that it replaces.
    let flags = libc::O_WRONLY | libc::O_NONBLOCK;
    let mode = match openat_nofollow(dir, name, flags, 0).map(File::from) {
        Ok(file) => Some(file.metadata().map_err(io)?.permissions().mode() & 0o777),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) if is_read_only(&e) => {
            return Err("config.ts is read-only, so nothing was written.".into());
        }
        Err(e) => return Err(io(e)),
    };
    let bytes = change.text.as_bytes();
    replace_file_in_dir(dir, name, "config", bytes, mode, || {
        check_config_base(dir, name, change)
    })
    .map_err(no_config_write)
}

fn is_read_only(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
}

/// Fails when the file `name` of `dir` is not what the change starts from.
pub fn check_config_base(dir: &OwnedFd, name: &str, change: &ConfigChange) -> Result<(), ExtError> {
    let now = read_file_capped_in_dir(dir, name, EXT_CONFIG_FILE, MAX_MODULE_BYTES)?;
    if now.map(|bytes| rnote_core::hash(&bytes)) != change.base {
        return Err(ExtError::Host(CONFIG_CHANGED.into()));
    }
    Ok(())
}

/// The sentence for the user when a write failed.
pub fn no_config_write(e: ExtError) -> String {
    match e {
        ExtError::Host(why) if why == CONFIG_CHANGED => why,
        e => format!("rnote cannot write config.ts: {e}."),
    }
}

fn no_read(e: ExtError) -> String {
    format!("rnote cannot read config.ts: {e}.")
}

fn io(e: io::Error) -> String {
    no_config_write(ExtError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;
    use crate::script::ConfigScope;

    fn change(base: Option<&str>, text: &str) -> ConfigChange {
        ConfigChange {
            scope: ConfigScope::Global,
            base: base.map(|text| rnote_core::hash(text.as_bytes())),
            is_new: base.is_none(),
            text: text.into(),
        }
    }

    #[test]
    fn a_busy_config_folder_stops_the_write_and_keeps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        write_global_config(folder, &change(None, "old")).unwrap();
        let held = lock_dir(&File::open(folder).unwrap().into()).unwrap();
        let write = || write_global_config(folder, &change(Some("old"), "new"));
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            scope.spawn(move || {
                let _ = tx.send(write());
            });
            let result = rx.recv_timeout(std::time::Duration::from_secs(3));
            drop(held);
            assert_eq!(
                result.unwrap(),
                Err("The config.ts folder is busy. Try again.".into())
            );
        });
        assert_eq!(read_global_config(folder), Ok(Some("old".into())));
        write().unwrap();
    }

    #[test]
    fn only_one_of_many_writes_from_the_same_text_wins() {
        let dir = tempfile::tempdir().unwrap();
        let mut now = "start".to_string();
        write_global_config(dir.path(), &change(None, &now)).unwrap();
        for round in 0..30 {
            let won = std::sync::Mutex::new(Vec::new());
            std::thread::scope(|scope| {
                for n in 0..4 {
                    let (won, now, dir) = (&won, &now, dir.path());
                    scope.spawn(move || {
                        let text = format!("{round} {n}");
                        if write_global_config(dir, &change(Some(now), &text)).is_ok() {
                            won.lock().unwrap().push(text);
                        }
                    });
                }
            });
            let won = won.into_inner().unwrap();
            assert_eq!(won.len(), 1, "{won:?}");
            now = won[0].clone();
            assert_eq!(read_global_config(dir.path()), Ok(Some(now.clone())));
        }
    }

    #[test]
    fn the_own_config_is_read_and_written_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("mine");
        assert_eq!(read_global_config(&folder), Ok(None));
        write_global_config(&folder, &change(None, "one")).unwrap();
        assert_eq!(read_global_config(&folder), Ok(Some("one".into())));

        let target = dir.path().join("dotfiles.ts");
        fs::rename(folder.join(EXT_CONFIG_FILE), &target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink("../dotfiles.ts", folder.join(EXT_CONFIG_FILE)).unwrap();
        assert_eq!(read_global_config(&folder), Ok(Some("one".into())));
        write_global_config(&folder, &change(Some("one"), "two")).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "two");
        let link = fs::symlink_metadata(folder.join(EXT_CONFIG_FILE)).unwrap();
        assert!(link.is_symlink());
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
        let late = write_global_config(&folder, &change(Some("one"), "three"));
        assert_eq!(late, Err(CONFIG_CHANGED.into()));

        fs::remove_file(&target).unwrap();
        let why = "Your config.ts is a link to a file that is not there.";
        assert_eq!(read_global_config(&folder), Err(why.into()));
        let lost = write_global_config(&folder, &change(None, "three"));
        assert_eq!(lost, Err(why.into()));
    }

    #[test]
    fn the_config_of_a_vault_is_read_and_never_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        assert_eq!(read_vault_config(&root), Ok(None));
        fs::create_dir_all(root.join(".rnote")).unwrap();
        assert_eq!(read_vault_config(&root), Ok(None));
        let config = root.join(".rnote").join(EXT_CONFIG_FILE);
        fs::write(&config, "one").unwrap();
        assert_eq!(read_vault_config(&root), Ok(Some("one".into())));
        fs::write(&config, [0xff, 0xfe]).unwrap();
        assert!(read_vault_config(&root).is_err());
        fs::remove_file(&config).unwrap();
        fs::write(dir.path().join("out.ts"), "two").unwrap();
        symlink(dir.path().join("out.ts"), &config).unwrap();
        assert!(read_vault_config(&root).is_err());
    }
}
