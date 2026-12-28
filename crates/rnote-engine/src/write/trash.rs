use super::*;
use std::io::Seek;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Item {
    root: PathBuf,
    rel: String,
    file: (u64, u64),
    hash: [u8; 32],
}

impl Item {
    pub(crate) fn path(&self) -> PathBuf {
        self.root.join(&self.rel)
    }

    pub(crate) fn check(&self) -> io::Result<()> {
        let f = open_in_vault(&self.root, &self.rel)?;
        let m = f.metadata()?;
        let path = self.path();
        let name = path.file_name().unwrap();
        if (m.dev(), m.ino()) != self.file
            || (!fsutil::has_name(&f, name)
                && !fs::read_dir(parent(&path))?
                    .flatten()
                    .any(|e| e.file_name() == name))
            || rnote_core::hash_reader(f, &mut [0; 8192])?.0 != self.hash
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Moved {
    pub(crate) path: PathBuf,
    file: Option<(u64, u64)>,
    #[cfg(target_os = "linux")]
    #[serde(skip)]
    info: Option<(PathBuf, fs::Metadata)>,
}

impl Moved {
    fn at(path: PathBuf) -> Self {
        let file = fs::symlink_metadata(&path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| (m.dev(), m.ino()));
        Self {
            path,
            file,
            #[cfg(target_os = "linux")]
            info: None,
        }
    }
}

// An error means refusal. A missing result means the move may have landed.
pub(crate) type Mover = Arc<dyn Fn(&Item) -> io::Result<Option<Moved>> + Send + Sync>;

pub(crate) fn temporary(data: &Path) -> io::Result<Mover> {
    let dir = data.join("test-trash");
    fs::create_dir_all(&dir)?;
    Ok(Arc::new(move |item| {
        let path = item.path();
        let name = name_of(&item.rel);
        for n in 0.. {
            let to = if n == 0 {
                dir.join(name)
            } else {
                dir.join(format!("{name}.{n}"))
            };
            match fsutil::rename_noreplace(&path, &to) {
                Ok(()) => return Ok(Some(Moved::at(to))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }))
}

#[cfg(all(target_os = "macos", not(test)))]
pub(crate) fn native(item: &Item) -> io::Result<Option<Moved>> {
    // Finder can omit Put Back data for the second move from a single process.
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.arg("trash");
    run_helper(item, command, std::time::Duration::from_secs(10))
}

#[cfg(target_os = "macos")]
pub(crate) fn run_helper(
    item: &Item,
    mut command: std::process::Command,
    limit: std::time::Duration,
) -> io::Result<Option<Moved>> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let request = serde_json::to_vec(item)?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    // A broken pipe can mean the helper already exited. Always reap it.
    let _ = child.stdin.take().unwrap().write_all(&request);
    let error = loop {
        match child.try_wait() {
            Ok(None) if start.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => break "macOS did not answer in time.",
            Ok(Some(status)) => {
                if status.success()
                    && let Ok(reply) = serde_json::from_reader::<
                        _,
                        std::result::Result<Option<Moved>, String>,
                    >(child.stdout.take().unwrap())
                {
                    return reply.map_err(io::Error::other);
                }
                break "macOS did not return a result.";
            }
            Err(_) => break "Could not wait for macOS.",
        }
    };
    let _ = child.kill();
    child.wait()?;
    if item.check().is_ok() {
        Err(io::Error::other(error))
    } else {
        Ok(None)
    }
}

/// Coordinates a single move and returns only the URL supplied by Foundation.
#[cfg(all(target_os = "macos", not(test)))]
pub(crate) fn trash_helper() {
    use objc2::AnyThread;
    use objc2_foundation::{
        NSFileCoordinator, NSFileCoordinatorWritingOptions, NSFileManager, NSURL,
    };
    use std::cell::Cell;
    use std::ptr::NonNull;

    let Ok(item) = serde_json::from_reader::<_, Item>(io::stdin()) else {
        return;
    };
    let path = item.path();
    let reply = objc2::rc::autoreleasepool(|_| {
        let url = NSURL::from_file_path(&path).ok_or_else(|| "Invalid file URL.".to_owned())?;
        let result = Cell::new(None);
        let mut error = None;
        let accessor = block2::StackBlock::new(|coordinated: NonNull<NSURL>| {
            // Foundation lends this URL for the synchronous accessor.
            let coordinated = unsafe { coordinated.as_ref() };
            let move_file = || {
                if coordinated.to_file_path().as_ref() != Some(&path) {
                    return Err("The file moved during coordination.".to_owned());
                }
                item.check().map_err(|e| e.to_string())?;
                let mut to = None;
                NSFileManager::defaultManager()
                    .trashItemAtURL_resultingItemURL_error(coordinated, Some(&mut to))
                    .map_err(|e| format!("macOS error {}.", e.code()))?;
                Ok(to.and_then(|url| url.to_file_path()).map(Moved::at))
            };
            result.set(Some(move_file()));
        });
        let coordinator =
            NSFileCoordinator::initWithFilePresenter(NSFileCoordinator::alloc(), None);
        coordinator.coordinateWritingItemAtURL_options_error_byAccessor(
            &url,
            NSFileCoordinatorWritingOptions::ForDeleting,
            Some(&mut error),
            &accessor,
        );
        result.take().unwrap_or_else(|| {
            Err(error.map_or_else(
                || "File coordination failed.".into(),
                |e| format!("macOS error {}.", e.code()),
            ))
        })
    });
    let _ = serde_json::to_writer(io::stdout(), &reply);
}

#[cfg(all(target_os = "linux", not(test)))]
pub(crate) fn native(item: &Item) -> io::Result<Option<Moved>> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/share"))
        })
        .ok_or(io::ErrorKind::NotFound)?;
    let path = item.path();
    let mut existing = data.as_path();
    while !existing.try_exists()? {
        existing = existing.parent().ok_or(io::ErrorKind::NotFound)?;
    }
    if fs::metadata(existing)?.dev() == item.file.0 {
        fs::create_dir_all(&data)?;
        return linux(item, &data.join("Trash"), &path);
    }
    let mut top = parent(&path);
    while let Some(up) = top.parent() {
        if fs::metadata(up)?.dev() != item.file.0 {
            break;
        }
        top = up;
    }
    let uid = unsafe { libc::geteuid() };
    linux(
        item,
        &top.join(format!(".Trash-{uid}")),
        path.strip_prefix(top).unwrap(),
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn linux(item: &Item, dir: &Path, original: &Path) -> io::Result<Option<Moved>> {
    use std::fmt::Write;
    use std::os::unix::{ffi::OsStrExt, fs::DirBuilderExt};

    let volume = original.is_relative();
    if volume {
        let top = fs::symlink_metadata(parent(dir))?;
        if !top.is_dir() || (top.mode() & 0o022 != 0 && top.mode() & libc::S_ISVTX == 0) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let files = dir.join("files");
    let info = dir.join("info");
    for folder in [dir, &files, &info] {
        match fs::DirBuilder::new().mode(0o700).create(folder) {
            Ok(()) => sync_dir(parent(folder))?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let m = fs::symlink_metadata(folder)?;
        if !m.is_dir()
            || m.uid() != unsafe { libc::geteuid() }
            || (volume && m.mode() & 0o022 != 0)
            || m.dev() != item.file.0
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }

    let mut text = String::from("[Trash Info]\nPath=");
    for &b in original.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/.-_~".contains(&b) {
            text.push(b as char);
        } else {
            write!(text, "%{b:02X}").unwrap();
        }
    }
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    writeln!(
        text,
        "\nDeletionDate={:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
    .unwrap();

    let path = item.path();
    for n in 0.. {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!(".{n}")
        };
        let mut name = name_of(&item.rel);
        while name.len() + suffix.len() + ".trashinfo".len() > 255 {
            name = &name[..name.char_indices().next_back().unwrap().0];
        }
        let to = files.join(format!("{name}{suffix}"));
        let record = info.join(format!("{name}{suffix}.trashinfo"));
        match fsutil::write_new(&record, text.as_bytes()) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&record)?;
        let result = sync_dir(&info)
            .and_then(|_| item.check())
            .and_then(|_| fsutil::exclusive(&path, &to));
        if matches!(result, Ok(true)) {
            let mut moved = Moved::at(to);
            moved.info = Some((record, meta));
            return Ok(sync_dir(&files).ok().map(|_| moved));
        }
        if fsutil::same_file(&meta, &record) {
            fsutil::remove_synced(&record)?;
        }
        match result {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
            Ok(_) => return Err(io::ErrorKind::Unsupported.into()),
        }
    }
    unreachable!()
}

impl Vault {
    pub(super) fn trash_file(
        &self,
        rel: &str,
        expect: Hash,
        id: i64,
        sidecar: Option<&str>,
    ) -> Result<()> {
        let why = "the file changed during the move to Trash";
        let prepare = || {
            step!();
            let (open, meta) = self.checked_meta(rel, expect, why)?;
            let item = Item {
                root: self.root.clone(),
                rel: rel.into(),
                file: (meta.dev(), meta.ino()),
                hash: expect.0,
            };
            step!(AFTER_CHECK, &item.path());
            let result = (self.trash)(&item)
                .and_then(|result| {
                    if result.is_none() && item.check().is_ok() {
                        return Err(io::Error::other("No result was returned."));
                    }
                    Ok(result)
                })
                .map_err(|e| {
                    if item.check().is_ok() {
                        Error::Io(io::Error::other(format!(
                            "Cannot move {} to Trash. The file is still in the vault. {e}",
                            name_of(rel)
                        )))
                    } else if e.raw_os_error() == Some(libc::EIO) {
                        Error::Io(e)
                    } else {
                        conflict(rel, why)
                    }
                })?;
            Ok::<_, Error>((open, meta, result))
        };
        let restore = |cancelled| -> Result<()> {
            if sidecar.is_some()
                && let Some(pdf) = self.history.get(id)?
            {
                self.restore_highlights(&pdf, cancelled)?;
            }
            Ok(())
        };
        let (mut open, meta, moved) = match prepare() {
            Ok(moved) => moved,
            Err(e) => {
                restore(true)?;
                self.history.drop_record(id)?;
                if matches!(e, Error::Conflict(_)) {
                    self.observe_locked(rel)?;
                }
                return Err(e);
            }
        };
        let uncertain = || {
            restore(false)?;
            self.finish(id, State::Kept, || self.reindex(rel))?;
            Err(Error::Io(io::Error::other(
                "Could not verify the move. Check the vault and Trash.",
            )))
        };
        let full = self.root.join(rel);
        let Some(moved) = moved.filter(|m| m.path.is_absolute() && m.path != full) else {
            return uncertain();
        };
        let correct = fsutil::same_file(&meta, &moved.path);
        #[cfg(target_os = "macos")]
        let correct = correct || fsutil::with_path(&open, |p| p == moved.path);
        let hash = open
            .rewind()
            .and_then(|_| rnote_core::hash_reader(&open, &mut [0; 8192]));
        if !correct || hash.ok() != Some(expect) {
            let Ok(actual) = fs::symlink_metadata(&moved.path) else {
                return uncertain();
            };
            if !actual.is_file() || moved.file != Some((actual.dev(), actual.ino())) {
                return uncertain();
            }
            let to = match self.restore_staged(&moved.path, rel) {
                Ok(to) if fsutil::same_file(&actual, &self.root.join(&to)) => to,
                Err(e) if fsutil::same_file(&actual, &full) => {
                    restore(true)?;
                    self.history.drop_record(id)?;
                    self.observe_locked(rel)?;
                    return Err(e);
                }
                _ => return uncertain(),
            };
            #[cfg(target_os = "linux")]
            if let Some((record, meta)) = moved.info
                && fsutil::same_file(&meta, &record)
            {
                let _ = fsutil::remove_synced(&record);
            }
            restore(true)?;
            self.history.drop_record(id)?;
            self.observe_locked(rel)?;
            if to != rel {
                self.observe_locked(&to)?;
            }
            step!(AFTER_STAGE, &full);
            return Err(conflict(rel, why));
        }
        step!(AFTER_STAGE, &full);
        if sync_dir(parent(&full)).is_err() {
            return uncertain();
        }
        self.stamps.forget(rel);
        let done = self.finish(id, State::Done, || {
            self.clear_suggestions_for(&[rel]);
            self.forget_presence(rel);
            if let Some(side) = sidecar {
                self.clear_suggestions_for(&[side]);
            }
            self.index.remove(&[rel.to_string()])
        });
        if fs::symlink_metadata(&full).is_ok() {
            self.observe_locked(rel)?;
        }
        done
    }
}
