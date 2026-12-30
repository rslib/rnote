//! Puts `rnote` and `rnote-mcp` where a terminal and an agent find them.

use std::io;
use std::path::{Path, PathBuf};

/// The programs that a person or an agent starts by name.
const PROGRAMS: [&str; 2] = ["rnote", "rnote-mcp"];

/// The line that puts the folder of the links on the `PATH`.
pub const PATH_LINE: &str = r#"export PATH="$HOME/.local/bin:$PATH""#;

#[derive(Debug, PartialEq)]
pub enum State {
    /// The programs lie in this folder of the `PATH`.
    OnPath(PathBuf),
    /// Each link is there. `is_on_path` is if the `PATH` of this app has the folder.
    Linked {
        is_on_path: bool,
    },
    Missing,
    /// Another file has the name.
    Taken(PathBuf),
    /// rnote runs from a disk that goes away, such as an open dmg.
    Away,
}

pub struct Tools {
    /// The folder of the programs, or the AppImage, which holds all of them.
    from: PathBuf,
    is_image: bool,
    /// The folder of the links.
    to: PathBuf,
    path: Vec<PathBuf>,
}

impl Tools {
    pub fn here() -> Option<Self> {
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        // A terminal that is an AppImage gives its own two to all programs in it.
        let folder = PathBuf::from(std::env::var_os("APPDIR").unwrap_or_default());
        let is_own = folder.canonicalize().is_ok_and(|dir| exe.starts_with(dir));
        let image = std::env::var_os("APPIMAGE").filter(|_| is_own);
        let image = image.map(PathBuf::from);
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let path = std::env::var_os("PATH").unwrap_or_default();
        Some(Self {
            is_image: image.is_some(),
            from: image.map_or_else(|| exe.parent().map(Path::to_path_buf), Some)?,
            to: home.join(".local/bin"),
            path: std::env::split_paths(&path).collect(),
        })
    }

    fn target(&self, program: &str) -> PathBuf {
        match self.is_image {
            true => self.from.clone(),
            false => self.from.join(program),
        }
    }

    fn has_path(&self, folder: &Path) -> bool {
        let real = folder.canonicalize().ok();
        self.path
            .iter()
            .any(|p| p == folder || real.is_some() && p.canonicalize().ok() == real)
    }

    pub fn state(&self) -> State {
        if !self.is_image && self.has_path(&self.from) {
            return State::OnPath(self.from.clone());
        }
        let mut missing = false;
        for program in PROGRAMS {
            let link = self.to.join(program);
            if self.is_ours(&link, program) {
                continue;
            }
            if !is_old_link(&link) && link.symlink_metadata().is_ok() {
                return State::Taken(link);
            }
            missing = true;
        }
        if !missing {
            return State::Linked {
                is_on_path: self.has_path(&self.to),
            };
        }
        match is_read_only(&self.from) {
            true => State::Away,
            false => State::Missing,
        }
    }

    fn is_ours(&self, link: &Path, program: &str) -> bool {
        let real = link.canonicalize().ok();
        real.is_some() && real == self.target(program).canonicalize().ok()
    }

    /// Makes the links that are missing.
    pub fn install(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.to)?;
        for program in PROGRAMS {
            let link = self.to.join(program);
            if self.is_ours(&link, program) {
                continue;
            }
            let target = self.target(program);
            if !target.is_file() {
                let why = format!("{} is not there", target.display());
                return Err(io::Error::new(io::ErrorKind::NotFound, why));
            }
            if is_old_link(&link) {
                std::fs::remove_file(&link)?;
            }
            std::os::unix::fs::symlink(target, &link)?;
        }
        Ok(())
    }
}

/// True for a link that a package of rnote made, such as an AppImage of an older version.
fn is_old_link(link: &Path) -> bool {
    let Ok(target) = std::fs::read_link(link) else {
        return false;
    };
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let is_image = name.starts_with("rnote") && name.ends_with(".AppImage");
    let folder = target.parent().unwrap_or(&target);
    is_image || folder.ends_with("rnote.app/Contents/MacOS")
}

/// True for a file of an open dmg. macOS also runs a fresh download from such a disk.
fn is_read_only(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut disk = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    let done = unsafe { libc::statvfs(path.as_ptr(), disk.as_mut_ptr()) };
    done == 0 && unsafe { disk.assume_init() }.f_flag & libc::ST_RDONLY != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(home: &Path) -> Tools {
        let from = home.join("rnote.app/Contents/MacOS");
        std::fs::create_dir_all(&from).unwrap();
        for program in PROGRAMS {
            std::fs::write(from.join(program), "").unwrap();
        }
        Tools {
            from,
            is_image: false,
            to: home.join(".local/bin"),
            path: vec!["/usr/bin".into()],
        }
    }

    #[test]
    fn it_links_the_programs_one_time() {
        let home = tempfile::tempdir().unwrap();
        let mut tools = tools(home.path());
        assert_eq!(tools.state(), State::Missing);
        tools.install().unwrap();
        assert_eq!(tools.state(), State::Linked { is_on_path: false });
        tools.install().unwrap();
        let link = home.path().join(".local/bin/rnote-mcp");
        assert_eq!(
            link.canonicalize().unwrap(),
            tools.from.join("rnote-mcp").canonicalize().unwrap()
        );
        tools.path.push(tools.to.clone());
        assert_eq!(tools.state(), State::Linked { is_on_path: true });
        tools.path.push(tools.from.clone());
        assert_eq!(tools.state(), State::OnPath(tools.from.clone()));
    }

    #[test]
    fn a_file_of_somebody_else_stays() {
        let home = tempfile::tempdir().unwrap();
        let tools = tools(home.path());
        std::fs::create_dir_all(&tools.to).unwrap();
        let other = tools.to.join("rnote-mcp");
        std::fs::write(&other, "mine").unwrap();
        assert_eq!(tools.state(), State::Taken(other.clone()));
        assert!(tools.install().is_err());
        assert_eq!(std::fs::read(&other).unwrap(), b"mine");

        // The disk of this one can come back.
        std::fs::remove_file(&other).unwrap();
        std::os::unix::fs::symlink("/Volumes/away/rnote-mcp", &other).unwrap();
        assert_eq!(tools.state(), State::Taken(other.clone()));
        assert!(tools.install().is_err());
        assert!(other.is_symlink());
    }

    #[test]
    fn a_program_that_is_not_there_gets_no_link() {
        let home = tempfile::tempdir().unwrap();
        let mut tools = tools(home.path());
        std::fs::remove_file(tools.from.join("rnote-mcp")).unwrap();
        assert!(tools.install().is_err());
        let link = tools.to.join("rnote-mcp");
        assert!(!link.is_symlink());
        // The programs lie in the folder of the links, and one is gone.
        tools.from = tools.to.clone();
        assert!(tools.install().is_err());
        assert!(!link.is_symlink());
    }

    #[test]
    fn a_link_to_an_older_rnote_is_made_again() {
        let home = tempfile::tempdir().unwrap();
        let tools = tools(home.path());
        std::fs::create_dir_all(&tools.to).unwrap();
        let image = home.path().join("rnote-0.1.0-linux-x86_64.AppImage");
        std::fs::write(&image, "old").unwrap();
        let gone = PathBuf::from("/gone/rnote.app/Contents/MacOS/rnote");
        for old in [&image, &gone] {
            let link = tools.to.join("rnote");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(old, &link).unwrap();
            assert_eq!(tools.state(), State::Missing);
            tools.install().unwrap();
            assert_eq!(tools.state(), State::Linked { is_on_path: false });
        }
        assert_eq!(std::fs::read(&image).unwrap(), b"old");
    }

    #[test]
    fn each_name_links_to_the_one_file_of_an_image() {
        let home = tempfile::tempdir().unwrap();
        let mut tools = tools(home.path());
        std::fs::create_dir_all(&tools.to).unwrap();
        // The user gave the file itself the name of the program.
        tools.from = tools.to.join("rnote");
        tools.is_image = true;
        std::fs::write(&tools.from, "image").unwrap();
        assert_eq!(tools.state(), State::Missing);
        tools.install().unwrap();
        assert_eq!(tools.state(), State::Linked { is_on_path: false });
        assert_eq!(std::fs::read(tools.to.join("rnote-mcp")).unwrap(), b"image");
        assert!(!tools.from.is_symlink());
    }
}
