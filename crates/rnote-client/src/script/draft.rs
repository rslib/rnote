//! Scripts that an agent tries before it saves them.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use super::config_file::{MAX_DRAFT_BYTES, ask_program, last_line};
use crate::safe_fs::RNOTE_DIR;

const MAX_CANVASES: usize = 20;
const MAX_FILES: usize = 500;
const MAX_DEPTH: usize = 10;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Draft {
    /// The text of each file by its path in `.rnote`.
    pub files: BTreeMap<String, String>,
    /// The sources of canvas blocks.
    pub canvas: Vec<String>,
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
        Ok(())
    }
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
