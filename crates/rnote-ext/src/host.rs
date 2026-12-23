use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ExtError>> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq)]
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
pub struct RuleInput {
    pub action: String,
    pub path: String,
    #[serde(default)]
    pub agent: Option<String>,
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
        #[serde(default)]
        rgba: Option<Vec<u8>>,
    },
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
    pub has_keymap: bool,
    #[serde(default)]
    pub has_daily_note: bool,
    #[serde(default)]
    pub has_attachments_dir: bool,
    #[serde(default)]
    pub has_rule: bool,
    #[serde(default)]
    pub extensions: Vec<String>,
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

/// Host capabilities exposed to `rnote` SDK services inside QuickJS.
pub trait ExtHost: Send + Sync {
    fn vault_read(&self, path: String) -> HostFuture<'_, String>;
    fn vault_write(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn vault_create(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn vault_query(&self, filter: Option<Value>) -> HostFuture<'_, Value>;
    fn vault_list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>>;
    fn editor_open(&self, path: String) -> HostFuture<'_, ()>;
    fn editor_insert(&self, text: String) -> HostFuture<'_, ()>;
    fn editor_active_note(&self) -> HostFuture<'_, Option<String>>;
    fn http_request(&self, req: HttpRequest) -> HostFuture<'_, HttpResponse>;
    fn ui_notice(&self, message: String) -> HostFuture<'_, ()>;
    fn storage_get(&self, key: String) -> HostFuture<'_, Option<Value>>;
    fn storage_set(&self, key: String, value: Value) -> HostFuture<'_, ()>;
    fn storage_delete(&self, key: String) -> HostFuture<'_, ()>;
    fn workspace_state(&self) -> HostFuture<'_, Value> {
        Box::pin(async {
            Ok(serde_json::json!({
                "panes": [],
                "sidebarOpen": false,
                "rightPanelOpen": false,
            }))
        })
    }
    fn workspace_dispatch(&self, _action: WorkspaceAction) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Safe default host that denies network and write operations.
#[derive(Debug, Default)]
pub struct NoopHost;

impl ExtHost for NoopHost {
    fn vault_read(&self, path: String) -> HostFuture<'_, String> {
        Box::pin(async move { Err(ExtError::NotFound(format!("note not found: {path}"))) })
    }

    fn vault_write(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Err(ExtError::Host("denied: vault write disabled".into())) })
    }

    fn vault_create(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Err(ExtError::Host("denied: vault write disabled".into())) })
    }

    fn vault_query(&self, _filter: Option<Value>) -> HostFuture<'_, Value> {
        Box::pin(async { Ok(Value::Array(Vec::new())) })
    }

    fn vault_list(&self, _folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn editor_open(&self, _path: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn editor_insert(&self, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn editor_active_note(&self) -> HostFuture<'_, Option<String>> {
        Box::pin(async { Ok(None) })
    }

    fn http_request(&self, _req: HttpRequest) -> HostFuture<'_, HttpResponse> {
        Box::pin(async {
            Err(ExtError::Host(
                "denied: network access disabled for this vault".into(),
            ))
        })
    }

    fn ui_notice(&self, _message: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn storage_get(&self, _key: String) -> HostFuture<'_, Option<Value>> {
        Box::pin(async { Ok(None) })
    }

    fn storage_set(&self, _key: String, _value: Value) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn storage_delete(&self, _key: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn workspace_state(&self) -> HostFuture<'_, Value> {
        Box::pin(async {
            Ok(serde_json::json!({
                "panes": [],
                "sidebarOpen": false,
                "rightPanelOpen": false,
            }))
        })
    }

    fn workspace_dispatch(&self, _action: WorkspaceAction) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}
