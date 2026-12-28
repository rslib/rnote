//! The skins that come with rnote, and those in the folder of a user.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use super::MAX_MODULE_BYTES;
use super::config_edit::{BUILT_IN, FOLDER, Made, skins_in};

include!(concat!(env!("OUT_DIR"), "/skin_pictures.rs"));

/// The files of the skins that come with rnote, in the order of the settings.
pub const SCRIPTS: [(&str, &str); 5] = [
    (
        "scroll/scroll.ts",
        include_str!("../../../../examples/skins/scroll/scroll.ts"),
    ),
    (
        "xp/xp.ts",
        include_str!("../../../../examples/skins/xp/xp.ts"),
    ),
    (
        "game/game.ts",
        include_str!("../../../../examples/skins/game/game.ts"),
    ),
    (
        "piggy/piggy.ts",
        include_str!("../../../../examples/skins/piggy/piggy.ts"),
    ),
    ("plain.ts", include_str!("skins/plain.ts")),
];
/// The skin that has the look of rnote.
pub const PLAIN: &str = "plain";
/// Starts the path of a picture that is in the program and not on the disk.
pub const INSIDE: &str = "rnote:skins";
const MOST_FILES: usize = 200;

/// A skin that a config can use.
#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    pub made: Made,
    /// The module that a config imports it from.
    pub from: String,
    /// How it looks. The picture has the name of its file.
    pub picture: Option<PathBuf>,
}

/// True when rnote comes with the picture `name`, such as `xp/gear.png`.
pub fn has_picture(name: &str) -> bool {
    NAMES.binary_search(&name).is_ok()
}

/// The bytes of a picture whose path starts with [`INSIDE`].
pub fn picture(path: &Path) -> Option<&'static [u8]> {
    let name = path.strip_prefix(INSIDE).ok()?.to_str()?;
    let at = PICTURES.binary_search_by_key(&name, |(name, _)| name);
    at.ok().map(|at| PICTURES[at].1)
}

/// The skins that come with rnote, without the plain one.
pub fn built_in() -> &'static [Skin] {
    static ALL: LazyLock<Vec<Skin>> = LazyLock::new(|| {
        let scripts = SCRIPTS.iter().filter(|(path, _)| path.contains('/'));
        let skins = scripts.flat_map(|(path, text)| {
            let picture = Path::new(path).with_extension("jpg");
            let has_one = picture.to_str().is_some_and(has_picture);
            let picture = has_one.then(|| Path::new(INSIDE).join(picture));
            skins_in(text).into_iter().map(move |made| Skin {
                made,
                from: BUILT_IN.into(),
                picture: picture.clone(),
            })
        });
        skins.collect()
    });
    &ALL
}

/// The skins in the folder `skins` beside the config in `dir`, by the path of their files.
pub fn in_folder(dir: &Path) -> Vec<Skin> {
    let mut files = scripts_in(&dir.join("skins"), true);
    files.sort();
    files.truncate(MOST_FILES);
    files.iter().flat_map(|file| read(dir, file)).collect()
}

/// The scripts in `folder`. No link counts, as a config cannot import one.
fn scripts_in(folder: &Path, and_below: bool) -> Vec<PathBuf> {
    if !fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let found = entries.flat_map(|entry| {
        let path = entry.path();
        let end = path.extension().and_then(|end| end.to_str());
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && and_below => scripts_in(&path, false),
            Ok(kind) if kind.is_file() && matches!(end, Some("ts" | "mts" | "js" | "mjs")) => {
                vec![path]
            }
            _ => Vec::new(),
        }
    });
    found.collect()
}

fn read(dir: &Path, file: &Path) -> Vec<Skin> {
    let small = |meta: fs::Metadata| meta.len() <= MAX_MODULE_BYTES as u64;
    let text = fs::metadata(file).ok().filter(|meta| small(meta.clone()));
    let text = text.and_then(|_| fs::read_to_string(file).ok());
    let below = file.with_extension("");
    let below = below.strip_prefix(dir.join("skins")).ok();
    let (Some(text), Some(below)) = (text, below.and_then(Path::to_str)) else {
        return Vec::new();
    };
    let ends = ["png", "jpg", "webp"].map(|end| file.with_extension(end));
    let is_file = |path: &PathBuf| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
    let picture = ends.into_iter().find(is_file);
    let skins = skins_in(&text).into_iter().map(|made| Skin {
        made,
        from: format!("{FOLDER}{below}"),
        picture: picture.clone(),
    });
    skins.collect()
}

#[cfg(test)]
mod tests;
