//! Async QuickJS extension runtime with embedded Effect-TS and the `rnote` SDK.

mod host;
mod runtime;
mod ts;

pub use host::{
    DailyNoteSpec, ExtError, ExtHost, ExtManifest, HostFuture, HttpRequest, HttpResponse,
    KeyBindingSpec, LogEntry, LogLevel, NoopHost, RuleInput, ThemeInput, ThemePatch,
    WorkspaceAction,
};
pub use rnote_core::{CustomBlockOutput, RuleDecision};
pub use runtime::{EFFECT_BUNDLE, ExtRuntime, ModuleSource, RNOTE_DTS, RNOTE_SDK};
pub use ts::strip_typescript_module;
