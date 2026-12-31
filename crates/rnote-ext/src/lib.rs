//! The scripts of a vault: an async QuickJS runtime with Effect and the `rnote` SDK, and the
//! script program that runs them for the windows of the app.

mod canvas;
mod change;
mod check;
mod command;
mod discover;
mod download;
mod host;
mod http;
mod latest;
pub mod program;
mod runtime;
mod server;
mod skin;
mod storage;
mod ts;
mod tsc;
mod types;
mod update;
mod vault;
mod watch;

pub use canvas::CanvasRuntime;
pub use discover::may_have_scripts;
pub use host::{ExtHost, HostFuture, NoopHost};
pub use rnote_client::script::*;
pub use runtime::{EFFECT_BUNDLE, ExtRuntime, ModuleFiles, ModuleSource, RNOTE_DTS, RNOTE_SDK};
pub use server::{Server, ServerConfig};
pub use ts::strip_typescript_module;
pub use vault::{EngineVault, VaultBackend};
