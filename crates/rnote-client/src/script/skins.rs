//! The skins that come with rnote, and those in the folder of a user.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use super::MAX_MODULE_BYTES;
use super::config_edit::{BUILT_IN, Choice, FOLDER, Made, skins_in};
use crate::safe_fs::{RNOTE_DIR, read_limited};

include!(concat!(env!("OUT_DIR"), "/skin_pictures.rs"));

/// The files of the skins that come with rnote, in the order of the settings.
pub const SCRIPTS: [(&str, &str); 6] = [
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
    (
        "piggy/lab.ts",
        include_str!("../../../../examples/skins/piggy/lab.ts"),
    ),
    ("plain.ts", include_str!("skins/plain.ts")),
];
/// The skin that has the look of rnote.
pub const PLAIN: &str = "plain";
/// Starts the path of a picture that is in the program and not on the disk.
pub const INSIDE: &str = "rnote:skins";
/// The largest file of a picture that rnote reads.
pub const MAX_PICTURE_BYTES: u64 = 16 * 1024 * 1024;
/// The ends of a picture that a skin can show.
const PICTURE_ENDS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];
/// The ends of a script, in the order that an import tries them.
const ENDS: [&str; 4] = ["ts", "mts", "mjs", "js"];
/// A folder can come from someone else, so what the settings read of it has an end.
const MOST_ENTRIES: usize = 2000;
const MOST_FILES: usize = 200;
const MOST_SKINS: usize = 200;
const MOST_BYTES: usize = 8 * MAX_MODULE_BYTES;
const MOST_OPTIONS: usize = 12;
const MOST_TEXTS: usize = 12;
const LONGEST_WORDS: usize = 40;

/// A skin that a config can use.
#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    pub made: Made,
    /// The module that a config imports it from.
    pub from: String,
    /// How it looks. The picture has the name of its file.
    pub picture: Option<Picture>,
}

/// A picture on the disk, or in the program when it has no stamp.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Picture {
    pub path: PathBuf,
    /// When it changed, and its size.
    stamp: Option<(SystemTime, u64)>,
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
            let picture = has_one.then(|| Picture {
                path: Path::new(INSIDE).join(picture),
                stamp: None,
            });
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

/// The skins of the vault at `root`. A `.rnote` that is a link has none, as no config is read
/// through it.
pub fn in_vault(root: &Path) -> Vec<Skin> {
    let dir = root.join(RNOTE_DIR);
    match fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
        true => in_folder(&dir),
        false => Vec::new(),
    }
}

/// The skins in the folder `skins` beside the config in `dir`, by the path of their files.
pub fn in_folder(dir: &Path) -> Vec<Skin> {
    let folder = dir.join("skins");
    let mut files = scripts_in(&folder, true, &mut { MOST_ENTRIES });
    let rank = |file: &PathBuf| {
        ENDS.iter()
            .position(|end| file.extension() == Some(end.as_ref()))
    };
    files.sort_by_key(|file| (file.with_extension(""), rank(file)));
    // An import has no end, so it takes the first of these files.
    files.dedup_by_key(|file| file.with_extension(""));
    files.truncate(MOST_FILES);
    let mut left = MOST_BYTES;
    let skins = files.iter().flat_map(|file| read(&folder, file, &mut left));
    skins.take(MOST_SKINS).collect()
}

/// The scripts in `folder`. No link counts, as a config cannot import one.
fn scripts_in(folder: &Path, and_below: bool, left: &mut usize) -> Vec<PathBuf> {
    if !fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if *left == 0 {
            break;
        }
        *left -= 1;
        let path = entry.path();
        let end = path.extension().and_then(|end| end.to_str());
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && and_below => found.extend(scripts_in(&path, false, left)),
            Ok(kind) if kind.is_file() && end.is_some_and(|end| ENDS.contains(&end)) => {
                found.push(path);
            }
            _ => {}
        }
    }
    found
}

/// True when the name of `path` is that of a picture that a skin can show.
pub fn is_picture(path: &Path) -> bool {
    let end = path.extension().and_then(|end| end.to_str());
    end.is_some_and(|end| PICTURE_ENDS.iter().any(|e| end.eq_ignore_ascii_case(e)))
}

fn read(folder: &Path, file: &Path, left: &mut usize) -> Vec<Skin> {
    let most = (*left).min(MAX_MODULE_BYTES) as u64;
    let text = File::open(file).and_then(|file| read_limited(&file, most));
    let text = text.ok().flatten().and_then(|b| String::from_utf8(b).ok());
    let below = file.with_extension("");
    let below = below.strip_prefix(folder).ok();
    let (Some(text), Some(below)) = (text, below.and_then(Path::to_str)) else {
        return Vec::new();
    };
    *left -= text.len();
    let picture = ["png", "jpg", "webp"]
        .iter()
        .find_map(|end| picture_at(file.with_extension(end)));
    let skins = skins_in(&text).into_iter().filter_map(fit);
    let skins = skins.map(|made| Skin {
        made,
        from: format!("{FOLDER}{below}"),
        picture: picture.clone(),
    });
    skins.collect()
}

fn picture_at(path: PathBuf) -> Option<Picture> {
    let meta = fs::symlink_metadata(&path).ok()?;
    let is_good = meta.is_file() && meta.len() <= MAX_PICTURE_BYTES;
    is_good.then(|| Picture {
        path,
        stamp: Some((
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        )),
    })
}

/// `made` with what the page of the settings has room for. The config can still set the rest.
fn fit(mut made: Made) -> Option<Made> {
    let is_short = |text: &str| text.chars().count() <= LONGEST_WORDS;
    if !is_short(&made.name) {
        return None;
    }
    made.title = made.title.chars().take(LONGEST_WORDS).collect();
    made.options.retain(|(name, choice)| {
        is_short(name)
            && match choice {
                Choice::Texts(all) => all.len() <= MOST_TEXTS && all.iter().all(|t| is_short(t)),
                Choice::Switch(_) => true,
            }
    });
    made.options.truncate(MOST_OPTIONS);
    Some(made)
}

#[cfg(test)]
mod tests;
