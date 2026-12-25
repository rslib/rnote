//! The scripts of a vault run in a process of their own, `rnote-engine script`. This is what the app
//! needs to talk to it.

mod client;
pub mod config_edit;
pub mod lex;
pub mod theme;
mod types;
mod wire;

pub use client::{Script, ScriptEvent, read_line, write_lines};
pub use rnote_core::{CustomBlockOutput, VaultConfig};
pub use types::*;
pub use wire::*;
