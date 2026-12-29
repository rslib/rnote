//! Scripts that an agent tries before it saves them.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::config_file::{MAX_DRAFT_BYTES, ask_program, last_line};
use super::skins::is_picture;
use crate::safe_fs::{RNOTE_DIR, open_in_vault};

const MAX_CANVASES: usize = 20;
const MAX_FILES: usize = 500;
const MAX_DEPTH: usize = 10;
/// The most entries of the folder of the pictures, and the most bytes that are copied from it.
const MAX_ENTRIES: usize = 5000;
const MAX_PICTURES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Draft {
    /// The text of each file by its path in `.rnote`.
    pub files: BTreeMap<String, String>,
    /// The sources of canvas blocks.
    pub canvas: Vec<String>,
    /// A `.rnote` folder on the disk. The draft has its pictures too.
    pub pictures: Option<PathBuf>,
}

impl Draft {
    /// Writes the files in the `.rnote` folder of `dir`, which has none of them yet.
    pub fn write_in(&self, dir: &Path) -> Result<(), String> {
        if self.canvas.len() > MAX_CANVASES {
            return Err(format!("the most is {MAX_CANVASES} canvas blocks"));
        }
        if self.files.len() > MAX_FILES {
            return Err(format!("the most is {MAX_FILES} files"));
        }
        for (name, text) in &self.files {
            let rel = Path::new(name);
            let rel = rel.strip_prefix(RNOTE_DIR).unwrap_or(rel);
            let is_plain = |c: Component| matches!(c, Component::Normal(_));
            if rel.as_os_str().is_empty() || !rel.components().all(is_plain) {
                return Err(format!("{name:?} is not a path in the {RNOTE_DIR} folder"));
            }
            if rel.components().count() > MAX_DEPTH {
                return Err(format!("{name:?} is in {MAX_DEPTH} folders or more"));
            }
            let path = dir.join(RNOTE_DIR).join(rel);
            let made = fs::create_dir_all(path.parent().expect("it is in a folder"));
            let file = made.and_then(|()| fs::File::create_new(&path));
            file.and_then(|mut file| file.write_all(text.as_bytes()))
                .map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => format!("{name:?} is there two times"),
                    _ => format!("{name}: {e}"),
                })?;
        }
        match &self.pictures {
            Some(from) => copy_pictures(from, &dir.join(RNOTE_DIR))
                .map_err(|e| format!("the pictures in {}: {e}", from.display())),
            None => Ok(()),
        }
    }
}

/// Copies the pictures in `from` to the same places in `to`. One that has bytes there stays.
fn copy_pictures(from: &Path, to: &Path) -> io::Result<()> {
    let (mut entries, mut left) = (0, MAX_PICTURES);
    let mut folders = vec![(String::new(), 1)];
    while let Some((folder, depth)) = folders.pop() {
        for entry in fs::read_dir(from.join(&folder))? {
            let entry = entry?;
            entries += 1;
            if entries > MAX_ENTRIES {
                return Err(io::Error::other(format!("over {MAX_ENTRIES} files")));
            }
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else {
                continue;
            };
            let rel = match folder.as_str() {
                "" => name.to_string(),
                folder => format!("{folder}/{name}"),
            };
            // A link has neither kind, so nothing outside the folder is read.
            let kind = entry.file_type()?;
            if kind.is_dir() && depth < MAX_DEPTH && name != "node_modules" {
                folders.push((rel, depth + 1));
                continue;
            }
            let path = to.join(&rel);
            let has_bytes = || fs::metadata(&path).is_ok_and(|meta| meta.len() > 0);
            if !kind.is_file() || !is_picture(Path::new(name)) || has_bytes() {
                continue;
            }
            fs::create_dir_all(path.parent().expect("it is in a folder"))?;
            let mut file = open_in_vault(from, &rel)?.take(left + 1);
            let copied = io::copy(&mut file, &mut fs::File::create(&path)?)?;
            left = left.checked_sub(copied).ok_or_else(|| {
                let mb = MAX_PICTURES / (1024 * 1024);
                io::Error::other(format!("over {mb} MB"))
            })?;
        }
    }
    Ok(())
}

/// What a preview has in its window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    #[default]
    Note,
    Settings,
    Search,
}

/// A draft to draw, with the window that it is drawn in.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preview {
    pub draft: Draft,
    /// The text of the note that shows, in place of a sample.
    pub note: Option<String>,
    pub dark: bool,
    pub show: Show,
}

impl Preview {
    /// The PNG of a window with the draft in a vault of samples. It takes some seconds.
    pub fn draw(&self) -> Result<Vec<u8>, String> {
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        if text.len() > MAX_DRAFT_BYTES {
            return Err(format!("the draft is larger than {MAX_DRAFT_BYTES} bytes"));
        }
        let app = crate::client::program("RNOTE_APP", "rnote");
        let output = ask_program(&app, "preview", &text)
            .map_err(|e| format!("rnote cannot draw this: {e}"))?;
        match output.status.success() {
            true => Ok(output.stdout),
            false => Err(last_line(&output.stderr)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_has_the_pictures_of_a_folder_and_nothing_else() {
        let all = tempfile::tempdir().unwrap();
        let (from, vault) = (all.path().join("from"), all.path().join("vault"));
        for (name, text) in [
            ("skins/a/paper.png", "paper"),
            ("skins/a/Fox.JPG", "fox"),
            ("skins/a/own.png", "old"),
            ("skins/a/a.ts", "script"),
            ("state/keep.json", "{}"),
            (".hidden/x.png", "x"),
            ("node_modules/x.png", "x"),
        ] {
            fs::create_dir_all(from.join(name).parent().unwrap()).unwrap();
            fs::write(from.join(name), text).unwrap();
        }
        fs::write(all.path().join("private.png"), "private").unwrap();
        for (target, link) in [("private.png", "from/link.png"), (".", "from/linked")] {
            std::os::unix::fs::symlink(all.path().join(target), all.path().join(link)).unwrap();
        }
        let files = [("skins/a/paper.png", ""), ("skins/a/own.png", "new")];
        let mut draft = Draft {
            files: files.map(|(n, t)| (n.into(), t.into())).into(),
            pictures: Some(from),
            ..Draft::default()
        };
        draft.write_in(&vault).unwrap();
        let has = |name: &str| fs::read_to_string(vault.join(RNOTE_DIR).join(name)).ok();
        assert_eq!(has("skins/a/paper.png").as_deref(), Some("paper"));
        assert_eq!(has("skins/a/Fox.JPG").as_deref(), Some("fox"));
        assert_eq!(has("skins/a/own.png").as_deref(), Some("new"));
        assert_eq!(fs::read_dir(vault.join(RNOTE_DIR)).unwrap().count(), 1);
        assert_eq!(has("skins/a/a.ts"), None);

        draft.pictures = Some(all.path().join("nope"));
        let why = draft.write_in(&all.path().join("other")).unwrap_err();
        assert!(
            why.starts_with("the pictures in /") && why.contains("nope: "),
            "{why}"
        );
    }
}
