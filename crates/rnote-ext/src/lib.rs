//! Async QuickJS extension runtime with embedded Effect-TS and the `rnote` SDK.

mod canvas;
mod host;
mod runtime;
mod ts;

pub use canvas::{CanvasEvent, CanvasRuntime, DrawAsk, PlotSpot};
pub use host::{
    CanvasShape, DailyNoteSpec, ExtError, ExtHost, ExtManifest, HostFuture, HttpRequest,
    HttpResponse, KeyBindingSpec, LogEntry, LogLevel, NoopHost, PaneSpec, PanelSide, PanelSpec,
    PointerEvent, RuleInput, StatusAlign, StatusSpec, SurfaceKind, ThemeInput, ThemePatch, UiNode,
    WorkspaceAction,
};
pub use rnote_core::{CustomBlockOutput, RuleDecision};
pub use runtime::{EFFECT_BUNDLE, ExtRuntime, ModuleFiles, ModuleSource, RNOTE_DTS, RNOTE_SDK};
pub use ts::strip_typescript_module;
