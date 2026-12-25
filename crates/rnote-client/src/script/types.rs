//! What scripts and the app tell each other.

use std::fmt;

use rnote_core::VaultConfig;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::proto::Ask;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
pub enum ExtError {
    Io(String),
    Security(String),
    Js(String),
    Timeout(String),
    Host(String),
    NotFound(String),
    Output(String),
}

impl fmt::Display for ExtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg)
            | Self::Security(msg)
            | Self::Js(msg)
            | Self::Timeout(msg)
            | Self::Host(msg)
            | Self::NotFound(msg)
            | Self::Output(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ExtError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub url: String,
    #[serde(default = "default_http_method")]
    pub method: String,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

fn default_http_method() -> String {
    "GET".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBindingSpec {
    pub key: String,
    pub command: String,
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyNoteSpec {
    pub path: String,
    #[serde(default)]
    pub template: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeInput {
    pub mode: String,
    pub palette: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemePatch {
    #[serde(flatten)]
    pub values: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkspaceAction {
    OpenTab {
        path: String,
        #[serde(default)]
        split: Option<String>,
    },
    CloseTab {
        #[serde(default)]
        path: Option<String>,
    },
    Split {
        direction: String,
    },
    FocusPane {
        direction: String,
    },
    ToggleSidebar {
        #[serde(default)]
        open: Option<bool>,
    },
    ToggleRightPanel {
        #[serde(default)]
        open: Option<bool>,
    },
    ToggleBottomPanel {
        #[serde(default)]
        open: Option<bool>,
    },
    OpenPane {
        id: String,
        #[serde(default)]
        split: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceKind {
    Panel,
    Pane,
    Status,
}

impl SurfaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Pane => "pane",
            Self::Status => "status",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelSide {
    Left,
    Right,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatusAlign {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelSpec {
    pub id: String,
    pub title: String,
    pub side: PanelSide,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PointerEvent {
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub button: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub has_key: bool,
    #[serde(default)]
    pub has_pointer: bool,
    #[serde(default)]
    pub tick_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSpec {
    pub id: String,
    pub align: StatusAlign,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CanvasShape {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        #[serde(default)]
        fill: Option<String>,
        #[serde(default)]
        stroke: Option<String>,
        #[serde(default, rename = "strokeWidth")]
        stroke_width: Option<f32>,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        #[serde(default)]
        stroke: Option<String>,
        #[serde(default, rename = "strokeWidth")]
        stroke_width: Option<f32>,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        #[serde(default)]
        fill: Option<String>,
        #[serde(default)]
        stroke: Option<String>,
        #[serde(default, rename = "strokeWidth")]
        stroke_width: Option<f32>,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        size: Option<f32>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UiNode {
    Text {
        text: String,
        #[serde(default)]
        muted: bool,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        mono: bool,
    },
    Badge {
        text: String,
        #[serde(default)]
        tone: Option<String>,
    },
    Divider,
    Button {
        label: String,
        action: String,
        #[serde(default)]
        payload: Option<Value>,
    },
    Input {
        id: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(rename = "submitAction")]
        submit_action: String,
    },
    Link {
        label: String,
        path: String,
    },
    Kv {
        entries: Vec<(String, String)>,
    },
    List {
        items: Vec<String>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        #[serde(default)]
        links: Vec<Option<String>>,
    },
    Row {
        #[serde(default)]
        gap: f32,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Col {
        #[serde(default)]
        gap: f32,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Canvas {
        width: u32,
        height: u32,
        #[serde(default)]
        shapes: Vec<CanvasShape>,
        #[serde(default, with = "pixels")]
        rgba: Option<Vec<u8>>,
    },
}

/// Pixels as base64, because a JSON array of a pane that moves is slow.
mod pixels {
    use base64::prelude::{BASE64_STANDARD, Engine};
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    pub fn serialize<S: Serializer>(rgba: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        let text = rgba.as_ref().map(|bytes| BASE64_STANDARD.encode(bytes));
        text.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        let text = Option::<String>::deserialize(d)?;
        let bytes = text.map(|text| BASE64_STANDARD.decode(text));
        bytes.transpose().map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtManifest {
    #[serde(default)]
    pub blocks: Vec<String>,
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default)]
    pub slashes: Vec<String>,
    #[serde(default)]
    pub vars: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub panels: Vec<PanelSpec>,
    #[serde(default)]
    pub panes: Vec<PaneSpec>,
    #[serde(default)]
    pub statuses: Vec<StatusSpec>,
    #[serde(default)]
    pub has_theme: bool,
    #[serde(default)]
    pub has_daily_note: bool,
    #[serde(default)]
    pub has_attachments_dir: bool,
    #[serde(default)]
    pub keys: Vec<KeyBindingSpec>,
    /// The folders and names that need no script to run.
    #[serde(default)]
    pub settings: VaultConfig,
    #[serde(default)]
    pub rules: RuleList,
    #[serde(default)]
    pub every: Vec<EverySpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EverySpec {
    pub ms: u64,
    /// The line of the config that made it.
    pub at: String,
}

/// The rules of the config for agents. A `query` has the form of a query block.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleList {
    /// Folders and files that agents cannot see, with no `/` at the ends.
    pub hide: Vec<String>,
    pub allows: Vec<AllowRule>,
    pub checks: Vec<String>,
    pub guards: Vec<String>,
    pub stamps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowRule {
    pub query: String,
    pub actions: Vec<ChangeAction>,
}

/// What a change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeAction {
    Create,
    Edit,
    Rename,
    Delete,
}

/// A change that an agent wants to make, for the rules to judge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub action: ChangeAction,
    pub agent: String,
    pub reason: Option<String>,
    /// `None` for a create.
    pub before: Option<ProposedFile>,
    /// `None` for a delete.
    pub after: Option<ProposedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedFile {
    pub path: String,
    /// `None` for a file that is not text.
    pub text: Option<String>,
}

/// A save of a note, for the stamps of the config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub path: String,
    /// `None` for a new note.
    pub before: Option<String>,
    pub text: String,
    /// `None` for a save of the owner.
    pub agent: Option<String>,
}

/// What the rules say about a [`Proposal`]. One `deny` stops it, else one `ask` needs the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Verdict {
    pub ask: Vec<Ask>,
    pub deny: Vec<String>,
    /// An `allow` covers it.
    pub allowed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Log,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", content = "with", rename_all = "camelCase")]
pub enum ExtUiCommand {
    OpenNote(String),
    InsertText(String),
    Notice(String),
    Workspace(WorkspaceAction),
    /// The state of the scripts changed, so the window asks for its panels again.
    Refresh,
}

pub const MAX_PANE_ID_BYTES: usize = 128;

fn validate_split_direction(dir: &str) -> Result<(), ExtError> {
    if matches!(dir, "right" | "down") {
        Ok(())
    } else {
        Err(ExtError::Host(format!(
            "invalid split direction \"{dir}\": expected \"right\" or \"down\""
        )))
    }
}

fn validate_focus_direction(dir: &str) -> Result<(), ExtError> {
    if matches!(dir, "left" | "right" | "up" | "down") {
        Ok(())
    } else {
        Err(ExtError::Host(format!(
            "invalid focus direction \"{dir}\": expected \"left\", \"right\", \"up\", or \"down\""
        )))
    }
}

fn validate_pane_id(id: &str) -> Result<(), ExtError> {
    if id.is_empty()
        || id.len() > MAX_PANE_ID_BYTES
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(ExtError::Host(format!(
            "invalid pane id \"{id}\": expected 1..={MAX_PANE_ID_BYTES} ASCII alphanumeric, '-', or '_' bytes"
        )));
    }
    Ok(())
}

pub fn validate_workspace_action(action: &WorkspaceAction) -> Result<(), ExtError> {
    match action {
        WorkspaceAction::OpenTab { path, split } => {
            validate_vault_path(path)?;
            if let Some(dir) = split.as_deref() {
                validate_split_direction(dir)?;
            }
            Ok(())
        }
        WorkspaceAction::CloseTab { path } => {
            if let Some(path) = path.as_deref() {
                validate_vault_path(path)?;
            }
            Ok(())
        }
        WorkspaceAction::Split { direction } => validate_split_direction(direction),
        WorkspaceAction::FocusPane { direction } => validate_focus_direction(direction),
        WorkspaceAction::ToggleSidebar { .. }
        | WorkspaceAction::ToggleRightPanel { .. }
        | WorkspaceAction::ToggleBottomPanel { .. } => Ok(()),
        WorkspaceAction::OpenPane { id, split } => {
            validate_pane_id(id)?;
            if let Some(dir) = split.as_deref() {
                validate_split_direction(dir)?;
            }
            Ok(())
        }
    }
}

pub fn validate_vault_path(path: &str) -> Result<(), ExtError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(ExtError::Security(format!("invalid vault path: {path}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_vault_path_rejects_invalid_and_allows_valid() {
        for bad in [
            "", "a\\b", "a//b", ".", "..", "/a", "a/", "a/./b", "a/../b", "a\0b",
        ] {
            assert!(
                matches!(validate_vault_path(bad), Err(ExtError::Security(_))),
                "expected Security error for {bad:?}"
            );
        }
        assert!(validate_vault_path("a.md").is_ok());
        assert!(validate_vault_path("folder/note.md").is_ok());
    }
}
