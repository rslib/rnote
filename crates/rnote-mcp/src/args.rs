//! The arguments of each tool, as an agent sees them in the schema.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rmcp::schemars;
use rnote_client::safe_fs::{RNOTE_DIR, default_config_dir};
use rnote_client::script::{Draft, Preview, Show};
use serde::Deserialize;
use serde_json::{Map, Value};

/// The most papers of one `papers_search` reply, and the most problems.
pub(super) const PAPERS_MAX: usize = 100;

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct ListArgs {
    /// The vault name; may be left out when rnote-mcp runs with --vault.
    pub(super) vault: Option<String>,
    /// A folder inside the vault; empty for all notes.
    #[serde(default)]
    pub(super) folder: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PathArgs {
    pub(super) vault: Option<String>,
    /// The note path inside the vault, such as `projects/plan.md`.
    pub(super) path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct SearchArgs {
    pub(super) vault: Option<String>,
    /// Words match where a word starts. "Quotes" make a phrase, -word excludes,
    /// `line:(a b)` needs all words on one line.
    pub(super) query: String,
    pub(super) limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct CreateArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    pub(super) text: String,
    /// One line on why, kept in the history.
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct WriteArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    /// The hash that `read` returned. A stale hash is a conflict.
    pub(super) base: String,
    pub(super) text: String,
    pub(super) reason: Option<String>,
    /// Set to replace a note whose `read` said `lossy` (its bytes are not valid UTF-8).
    #[serde(default)]
    pub(super) lossy: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct EditArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    /// The hash that `read` returned. A stale hash still works when the changed text does not overlap.
    pub(super) base: String,
    /// Exact text that occurs once in the note.
    pub(super) old: String,
    pub(super) new: String,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct RenameArgs {
    pub(super) vault: Option<String>,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct DeleteArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    pub(super) base: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct NearbyArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    /// Link steps to follow, 1 to 5. Default 1.
    pub(super) depth: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct VaultArgs {
    pub(super) vault: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct ReviewsArgs {
    pub(super) vault: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct ReviewAnswerArgs {
    pub(super) vault: Option<String>,
    /// The `id` from `reviews_list`.
    pub(super) id: u64,
    pub(super) accept: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct HistoryArgs {
    pub(super) vault: Option<String>,
    /// A note path; leave out for the whole vault.
    pub(super) path: Option<String>,
    pub(super) limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct RollbackArgs {
    pub(super) vault: Option<String>,
    /// The change record ID from `history`.
    pub(super) change: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct WorkspaceControlArgs {
    pub(super) vault: Option<String>,
    /// open_tab, close_tab, split, focus_pane, toggle_sidebar, toggle_right_panel,
    /// toggle_bottom_panel, open_pane, reload_extensions or notice.
    pub(super) action: String,
    /// Vault-relative note path for `open_tab` or `close_tab`.
    pub(super) path: Option<String>,
    /// Split direction for `open_tab` or `open_pane`: right or down.
    pub(super) split: Option<String>,
    /// Direction for `split` (right, down) or `focus_pane` (left, right, up, down).
    pub(super) direction: Option<String>,
    /// Explicit open/closed state for panel toggle actions; omit to toggle.
    pub(super) open: Option<bool>,
    /// Pane ID for `open_pane`.
    pub(super) id: Option<String>,
    /// Notice text for `notice`.
    pub(super) message: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct TasksListArgs {
    pub(super) vault: Option<String>,
    /// Only notes with this status: backlog, todo, in-progress, done or canceled.
    pub(super) status: Option<String>,
    /// Only notes with this assignee.
    pub(super) assignee: Option<String>,
    /// Set to false to leave out done and canceled notes and checked items. Default true.
    pub(super) include_done: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PapersSearchArgs {
    pub(super) vault: Option<String>,
    /// Words that must all occur in the key, title, authors, year, venue or DOI, ignoring
    /// case. Leave out for every paper.
    pub(super) query: Option<String>,
    /// Default 20, at most 100.
    pub(super) limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PaperCitedByArgs {
    pub(super) vault: Option<String>,
    /// The citation key, such as `smith2024`, without `@`.
    pub(super) key: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct TaskSetStatusArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    /// backlog, todo, in-progress, done or canceled.
    pub(super) status: String,
    /// The date as YYYY-MM-DD for `closed` and for a repeat. Default: today, local time.
    pub(super) today: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct TaskToggleItemArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    /// The 1-based line of the checkbox, as `tasks_list` returns it.
    pub(super) line: usize,
    /// The item's text as `tasks_list` returns it. A different text on that line is an error.
    pub(super) expected_text: String,
    /// The item's `scheduled` date from `tasks_list`, when it has one.
    pub(super) scheduled: Option<String>,
    /// The item's `deadline` date from `tasks_list`, when it has one.
    pub(super) deadline: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct NoteSetPropertyArgs {
    pub(super) vault: Option<String>,
    pub(super) path: String,
    /// A top-level front matter key.
    pub(super) key: String,
    /// A string, number, bool, list or map. Leave out or send null to remove the key.
    pub(super) value: Option<Value>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PdfPathArgs {
    pub(super) vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    pub(super) path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PdfReadPagesArgs {
    pub(super) vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    pub(super) path: String,
    /// First 1-based page number to read.
    pub(super) from_page: usize,
    /// Last 1-based page number to read (inclusive). Defaults to `from_page`.
    pub(super) to_page: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PdfSearchArgs {
    pub(super) vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    pub(super) path: String,
    /// Non-empty text to search for inside the PDF.
    pub(super) query: String,
    /// Maximum hits to return (default 20, max 100).
    pub(super) limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PdfAddHighlightArgs {
    pub(super) vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    pub(super) path: String,
    /// 1-based page number.
    pub(super) page: usize,
    /// Highlight kind: `text` (default) or `area`.
    pub(super) kind: Option<String>,
    /// Highlight color: `yellow` (default), `green`, `blue` or `red`.
    pub(super) color: Option<String>,
    /// Normalized `[x, y, w, h]` rects in 0.0..=1.0 with positive width and height.
    pub(super) rects: Vec<[f32; 4]>,
    pub(super) quote: Option<String>,
    pub(super) comment: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct BoardReadArgs {
    pub(super) vault: Option<String>,
    /// A `.rboard` path inside the vault.
    pub(super) path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct BoardAddNodesArgs {
    pub(super) vault: Option<String>,
    /// A `.rboard` path inside the vault.
    pub(super) path: String,
    /// Node objects: `type` (text, note, block, board, file, link, group or shape) with its
    /// fields, such as `text`, `path`, `lang` and `source`, `url`, `label` or `shape`. Optional
    /// `id`, `x`, `y`, `w`, `h`, `color`, `parent` (a group's id) and `style`. A node without
    /// `id` gets one, a node without a size gets the default for its type, and a node
    /// without `x` or `y` goes to the right of the existing nodes. A used `id` is an error.
    pub(super) nodes: Vec<Value>,
    /// Set to true to start a new board when the file does not exist.
    pub(super) create: Option<bool>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    pub(super) base_hash: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct BoardAddEdgesArgs {
    pub(super) vault: Option<String>,
    /// A `.rboard` path inside the vault.
    pub(super) path: String,
    /// Edge objects: `from` and `to` (node ids that are on the board), optional `id`,
    /// `label`, `from_side` and `to_side` (top, right, bottom, left), `route` (straight,
    /// curved or elbow), `from_arrow`, `to_arrow`, `color` and `style`.
    pub(super) edges: Vec<Value>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    pub(super) base_hash: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct BoardRemoveArgs {
    pub(super) vault: Option<String>,
    /// A `.rboard` path inside the vault.
    pub(super) path: String,
    /// The ids of nodes, edges and strokes to remove. An id that matches nothing is an error.
    pub(super) ids: Vec<String>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    pub(super) base_hash: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct BoardLayoutArgs {
    pub(super) vault: Option<String>,
    /// A `.rboard` path inside the vault.
    pub(super) path: String,
    /// flow_lr (default), flow_td, grid, row or column.
    pub(super) mode: Option<String>,
    /// The space between nodes. Default 60.
    pub(super) gap: Option<f32>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    pub(super) base_hash: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct SettingsReadArgs {
    pub(super) vault: Option<String>,
    /// Names or groups, such as `theme.textSize`, `theme.light` or `daily`. Empty for all.
    #[serde(default)]
    pub(super) names: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct SettingsSuggestArgs {
    pub(super) vault: Option<String>,
    /// What to call it, one line of at most 60 letters, such as `Warm evening`.
    pub(super) name: String,
    /// A value by setting, such as `{"theme.light.page": "#fbf3e4", "theme.textSize": 18}`.
    /// Null goes back to the default. At most 64.
    pub(super) changes: Map<String, Value>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct GuideArgs {
    /// A topic of the list, such as `config`, `rules`, `canvas` or `skins`.
    pub(super) topic: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct CheckScriptsArgs {
    /// The text of each file by its path in `.rnote`, such as `config.ts` or `skins/paper.ts`.
    /// Give all files that the draft imports. Pictures come from `pictures`.
    #[serde(default)]
    pub(super) files: BTreeMap<String, String>,
    /// The sources of canvas blocks, without the fences. They can import `lib/` from files.
    #[serde(default)]
    pub(super) canvas: Vec<String>,
    /// The full path of a folder with the name `.rnote` that has the pictures of the draft in
    /// their places, such as `/tmp/try/.rnote` with `skins/paper.png`. The config folder of the
    /// owner is good too. Only pictures are read from it.
    pub(super) pictures: Option<PathBuf>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct PreviewArgs {
    /// The text of each file by its path in `.rnote`, with the `config.ts` that uses the skin or
    /// the theme. Pictures come from `pictures`.
    #[serde(default)]
    pub(super) files: BTreeMap<String, String>,
    /// The sources of canvas blocks, without the fences. The picture has the ones that fit in
    /// the window, so give one or two.
    #[serde(default)]
    pub(super) canvas: Vec<String>,
    /// The folder with the pictures of the draft, as in `check_scripts`.
    pub(super) pictures: Option<PathBuf>,
    /// The Markdown of the note that shows. Leave it out for a sample with each kind of text.
    pub(super) note: Option<String>,
    /// Draws the window as in the dark mode of the system.
    #[serde(default)]
    pub(super) dark: bool,
    /// What the window shows.
    #[serde(default)]
    pub(super) show: ShowArg,
}

#[derive(Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(super) enum ShowArg {
    #[default]
    Note,
    Settings,
    Search,
}

impl CheckScriptsArgs {
    pub(super) fn draft(self) -> Result<Draft, String> {
        Ok(Draft {
            files: self.files,
            canvas: self.canvas,
            pictures: pictures_folder(self.pictures)?,
        })
    }
}

/// The folder that an agent named, if it is one that holds scripts. An agent can have no other
/// way to the disk, so it must not see the pictures of the owner in any folder it names.
fn pictures_folder(path: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
    let Some(path) = path else { return Ok(None) };
    // A slash at the end would hide that it is a link.
    let path: PathBuf = path.components().collect();
    let is_config = default_config_dir().is_some_and(|config| config == path);
    let has_name = path.file_name().is_some_and(|name| name == RNOTE_DIR);
    let is_link = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_symlink());
    if !path.is_absolute() || !(is_config || has_name && !is_link) {
        return Err(format!(
            "pictures: {path:?} is not the full path of a folder with the name {RNOTE_DIR}, or it is a link"
        ));
    }
    Ok(Some(path))
}

impl PreviewArgs {
    pub(super) fn preview(self) -> Result<Preview, String> {
        Ok(Preview {
            draft: Draft {
                files: self.files,
                canvas: self.canvas,
                pictures: pictures_folder(self.pictures)?,
            },
            note: self.note,
            dark: self.dark,
            show: match self.show {
                ShowArg::Note => Show::Note,
                ShowArg::Settings => Show::Settings,
                ShowArg::Search => Show::Search,
            },
        })
    }
}
