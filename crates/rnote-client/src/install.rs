//! Where a package of rnote lies on the disk, and how a newer one takes its place.

use std::ffi::CString;
use std::fs::{self, File, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::release::Release;

/// The folder beside the package that holds the next one.
const FOLDER: &str = ".rnote-update";
/// The text of the release that is complete in the folder.
const READY: &str = "release.json";
const APP: &str = "rnote.app";
const LICENSE: &str = "share/licenses/rnote/LICENSE";
const PROGRAMS: [&str; 4] = ["rnote", "rnote-engine", "rnote-mcp", "rnote-pages"];

/// A copy of rnote that its user can replace.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// `rnote.app` on a Mac.
    App(PathBuf),
    /// The folder with the `bin` and the `share` of the `.tar.gz`, such as `~/.local`.
    Tree(PathBuf),
    /// The one file of an AppImage.
    Image(PathBuf),
}

impl Place {
    /// The copy that this program is from. `None` when no other can take its place, such as on
    /// an open disk image or in a folder of the system.
    pub fn here() -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        match own_image(&exe) {
            Some(image) => Self::Image(image).if_free(),
            None => Self::of(&exe),
        }
    }

    fn of(exe: &Path) -> Option<Self> {
        let exe = exe.canonicalize().ok()?;
        let folder = folder_of(&exe)?;
        if let Some(app) = folder.ancestors().nth(2)
            && folder.ends_with("Contents/MacOS")
            && app.file_name().is_some_and(|name| name == APP)
        {
            return Self::App(app.into()).if_free();
        }
        let root = folder.parent().filter(|_| folder.ends_with("bin"))?;
        let is_whole = root.join(LICENSE).is_file()
            && PROGRAMS.iter().all(|name| {
                let file = folder.join(name).symlink_metadata();
                file.is_ok_and(|file| file.is_file())
            });
        Self::Tree(root.into()).if_free().filter(|_| is_whole)
    }

    fn if_free(self) -> Option<Self> {
        let is_free = match &self {
            // macOS lets no other user move the folder of an app.
            Self::App(app) => can_write(app) && can_write(app.parent()?),
            Self::Tree(root) => can_write(root) && can_write(&root.join("bin")),
            Self::Image(image) => can_write(image) && can_write(image.parent()?),
        };
        is_free.then_some(self)
    }

    /// How the name of its package ends.
    pub fn package(&self) -> String {
        let arch = std::env::consts::ARCH;
        match self {
            Self::App(_) => "-macos-arm64.dmg".into(),
            Self::Tree(_) => format!("-linux-{arch}.tar.gz"),
            Self::Image(_) => format!("-linux-{arch}.AppImage"),
        }
    }

    /// What starts it.
    pub fn program(&self) -> PathBuf {
        match self {
            Self::App(path) | Self::Image(path) => path.clone(),
            Self::Tree(root) => root.join("bin/rnote"),
        }
    }

    /// On the same disk, so a rename is all that the change needs.
    fn folder(&self) -> PathBuf {
        match self {
            Self::App(path) | Self::Image(path) => path.with_file_name(FOLDER),
            Self::Tree(root) => root.join(FOLDER),
        }
    }

    /// Where the files of the next package go: the app, the image or the tree.
    pub fn next(&self) -> PathBuf {
        self.folder().join("next")
    }

    /// Removes what an update left and makes an empty folder for the next one.
    pub fn begin(&self, lock: &Lock) -> io::Result<()> {
        self.clear(lock)?;
        fs::create_dir(self.folder())
    }

    /// Says that the files in [`Self::next`] are complete.
    pub fn finish(&self, release: &Release, _: &Lock) -> io::Result<()> {
        sync(&self.folder())?;
        let text = serde_json::to_string(release)?;
        let new = self.folder().join("release.new");
        fs::write(&new, text)?;
        File::open(&new)?.sync_all()?;
        fs::rename(new, self.folder().join(READY))
    }

    /// The release that waits to take the place of this one.
    pub fn ready(&self) -> Option<Release> {
        // In a folder that all users share, another one can make it.
        let folder = self.folder().symlink_metadata().ok()?;
        if !folder.is_dir() || folder.uid() != unsafe { libc::geteuid() } {
            return None;
        }
        Release::read(&fs::read_to_string(self.folder().join(READY)).ok()?)
    }

    /// Removes the files of an update, such as the old programs after a restart.
    pub fn clear(&self, _: &Lock) -> io::Result<()> {
        match fs::remove_dir_all(self.folder()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Puts `release` in the place of this copy. After an error the old one is there as before.
    /// A program that still runs keeps its old file.
    pub fn change_to(&self, release: &Release, _: &Lock) -> io::Result<()> {
        if self.ready().as_ref() != Some(release) {
            return Err(io::Error::other("the new version is not there any more"));
        }
        // The folder holds the old programs from here on, and those are not an update.
        fs::remove_file(self.folder().join(READY))?;
        let next = self.next();
        let pairs = match self {
            Self::App(path) | Self::Image(path) => vec![(next, path.clone())],
            Self::Tree(root) => {
                let to = |from: &PathBuf| Some(root.join(from.strip_prefix(&next).ok()?));
                let files = files(&next)?.into_iter();
                files
                    .filter_map(|from| Some((from.clone(), to(&from)?)))
                    .collect()
            }
        };
        for (done, (from, to)) in pairs.iter().enumerate() {
            if let Err(e) = put(from, to) {
                // One that fails must not stop the rest.
                for (from, to) in pairs[..done].iter().rev() {
                    let _ = match from.exists() {
                        true => put(from, to),
                        // The old version had no such file.
                        false => fs::rename(to, from),
                    };
                }
                return Err(e);
            }
        }
        Ok(())
    }
}

/// Only one program changes the files of an update at a time.
pub struct Lock(#[allow(dead_code)] File);

impl Lock {
    /// `data` is the data folder of rnote. `None` when another program has the lock.
    pub fn take(data: &Path) -> io::Result<Option<Self>> {
        match Self::open(data, libc::LOCK_NB) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            done => done.map(Some),
        }
    }

    /// Waits until the other program is done.
    pub fn wait(data: &Path) -> io::Result<Self> {
        Self::open(data, 0)
    }

    fn open(data: &Path, how: i32) -> io::Result<Self> {
        fs::create_dir_all(data)?;
        let file = File::create(data.join("update.lock"))?;
        match unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | how) } {
            0 => Ok(Self(file)),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

/// The AppImage that `exe` runs from. A terminal that is an AppImage gives its own names to all
/// programs in it.
pub fn own_image(exe: &Path) -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("APPDIR")?).canonicalize();
    let is_own = exe.canonicalize().ok()?.starts_with(folder.ok()?);
    is_own.then(|| std::env::var_os("APPIMAGE").map(PathBuf::from))?
}

/// The folder of the program `exe`. On Linux a change moves the files of a program that runs, so
/// its own name is then the one in the folder of the update.
pub fn folder_of(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent()?;
    let moved = folder.ancestors().nth(2);
    let root = moved.filter(|moved| moved.ends_with(FOLDER) && folder.ends_with("next/bin"));
    Some(root.map_or(folder.into(), |moved| moved.with_file_name("bin")))
}

fn can_write(path: &Path) -> bool {
    CString::new(path.as_os_str().as_bytes())
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

/// Puts `from` at `to`, and what was there at `from`.
fn put(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_err() {
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        return fs::rename(from, to);
    }
    match exchange(from, to) {
        // Not each kind of disk can do it in one step.
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::ENOTSUP | libc::ENOSYS)
            ) =>
        {
            let mut old = from.as_os_str().to_owned();
            old.push(".old");
            fs::rename(to, &old)?;
            if let Err(e) = fs::rename(from, to) {
                fs::rename(&old, to)?;
                return Err(e);
            }
            if let Err(e) = fs::rename(&old, from) {
                fs::rename(to, from)?;
                fs::rename(&old, to)?;
                return Err(e);
            }
            Ok(())
        }
        done => done,
    }
}

fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    let (a, b) = (
        CString::new(a.as_os_str().as_bytes())?,
        CString::new(b.as_os_str().as_bytes())?,
    );
    #[cfg(target_os = "macos")]
    let done = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    #[cfg(target_os = "linux")]
    let done = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    match done {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Each file under `folder`, and not the folders.
fn files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            match entry.file_type()?.is_dir() {
                true => folders.push(entry.path()),
                false => found.push(entry.path()),
            }
        }
    }
    // The app is the last one. After a power cut in the middle, the old app updates again.
    found.sort_by_key(|file| (file.ends_with("bin/rnote"), file.clone()));
    Ok(found)
}

/// After a power cut a program with no bytes would not start.
fn sync(folder: &Path) -> io::Result<()> {
    for file in files(folder)? {
        if file.is_file() {
            File::open(file)?.sync_all()?;
        }
    }
    File::open(folder)?.sync_all()
}

/// Makes the file `path` a program.
pub fn make_program(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(0o755))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::Channel;

    fn release(time: u64) -> Release {
        Release {
            channel: Channel::Nightly,
            version: "0.1.0".into(),
            commit: "abc1234".into(),
            date: "2026-12-31".into(),
            time,
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn tree(root: &Path, text: &str) {
        for name in PROGRAMS {
            write(&root.join("bin").join(name), text);
        }
        write(&root.join(LICENSE), text);
    }

    /// The canonical path of a new folder.
    fn home(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().canonicalize().unwrap()
    }

    #[test]
    fn a_package_knows_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let home = home(&dir);
        let app = home.join("rnote.app");
        let exe = app.join("Contents/MacOS/rnote");
        write(&exe, "");
        assert_eq!(Place::of(&exe), Some(Place::App(app.clone())));
        let link = home.join("rnote");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        assert_eq!(Place::of(&link), Some(Place::App(app)));

        let root = home.join("local");
        tree(&root, "old");
        let exe = root.join("bin/rnote");
        assert_eq!(Place::of(&exe), Some(Place::Tree(root.clone())));
        fs::set_permissions(root.join("bin"), Permissions::from_mode(0o555)).unwrap();
        assert_eq!(Place::of(&exe), None, "no right to write");
        fs::set_permissions(root.join("bin"), Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(root.join(LICENSE)).unwrap();
        assert_eq!(Place::of(&exe), None, "somebody built it");
    }

    #[test]
    fn the_new_app_takes_the_place_of_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let app = home(&dir).join("rnote.app");
        write(&app.join("Contents/MacOS/rnote"), "old");
        write(&app.join("Contents/gone"), "");
        let lock = Lock::take(dir.path()).unwrap().unwrap();
        let place = Place::App(app.clone());
        place.begin(&lock).unwrap();
        write(&place.next().join("Contents/MacOS/rnote"), "new");
        assert_eq!(place.ready(), None, "it is not complete");
        assert!(place.change_to(&release(2), &lock).is_err());
        assert_eq!(read(&app.join("Contents/MacOS/rnote")), "old");

        place.finish(&release(2), &lock).unwrap();
        assert_eq!(place.ready(), Some(release(2)));
        assert!(place.change_to(&release(3), &lock).is_err());
        place.change_to(&release(2), &lock).unwrap();
        assert_eq!(read(&app.join("Contents/MacOS/rnote")), "new");
        assert!(!app.join("Contents/gone").exists());
        assert_eq!(place.ready(), None, "the old one is not an update");
        place.clear(&lock).unwrap();
        place.clear(&lock).unwrap();
        assert!(!place.folder().exists());

        let other = home(&dir).join("other");
        write(
            &other.join(READY),
            &serde_json::to_string(&release(2)).unwrap(),
        );
        std::os::unix::fs::symlink(&other, place.folder()).unwrap();
        assert_eq!(place.ready(), None, "somebody else put it there");
    }

    #[test]
    fn a_tree_keeps_the_files_of_others() {
        let dir = tempfile::tempdir().unwrap();
        let root = home(&dir).join("local");
        tree(&root, "old");
        write(&root.join("bin/other"), "mine");
        let lock = Lock::take(dir.path()).unwrap().unwrap();
        let place = Place::Tree(root.clone());
        place.begin(&lock).unwrap();
        tree(&place.next(), "new");
        write(&place.next().join("share/icons/new.svg"), "new");
        place.finish(&release(2), &lock).unwrap();
        place.change_to(&release(2), &lock).unwrap();
        for file in [
            "bin/rnote",
            "bin/rnote-pages",
            "share/icons/new.svg",
            LICENSE,
        ] {
            assert_eq!(read(&root.join(file)), "new", "{file}");
        }
        assert_eq!(read(&root.join("bin/other")), "mine");
    }

    #[test]
    fn after_an_error_the_old_files_are_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = home(&dir).join("local");
        tree(&root, "old");
        // A file has the name of a folder that the new version needs.
        write(&root.join("share/zoo"), "mine");
        let lock = Lock::take(dir.path()).unwrap().unwrap();
        let place = Place::Tree(root.clone());
        place.begin(&lock).unwrap();
        tree(&place.next(), "new");
        write(&place.next().join("bin/a-new-one"), "new");
        write(&place.next().join("share/zoo/icon"), "new");
        place.finish(&release(2), &lock).unwrap();
        assert!(place.change_to(&release(2), &lock).is_err());
        for name in PROGRAMS {
            assert_eq!(read(&root.join("bin").join(name)), "old", "{name}");
        }
        assert!(!root.join("bin/a-new-one").exists());
        assert_eq!(read(&root.join("share/zoo")), "mine");
    }

    #[test]
    fn a_program_that_moved_finds_the_ones_of_now() {
        let folder = |exe: &str| folder_of(Path::new(exe)).unwrap();
        let bin = Path::new("/home/me/.local/bin");
        assert_eq!(folder("/home/me/.local/bin/rnote-mcp"), bin);
        for name in ["rnote-mcp", "rnote-mcp (deleted)"] {
            let exe = format!("/home/me/.local/.rnote-update/next/bin/{name}");
            assert_eq!(folder(&exe), bin);
        }
    }

    #[test]
    fn only_one_program_has_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let lock = Lock::take(dir.path()).unwrap();
        assert!(lock.is_some());
        assert!(Lock::take(dir.path()).unwrap().is_none());
        drop(lock);
        assert!(Lock::take(dir.path()).unwrap().is_some());
    }
}
