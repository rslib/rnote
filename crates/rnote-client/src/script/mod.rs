//! The scripts of a vault run in a process of their own, `rnote-engine script`. This is what the app
//! needs to talk to it.

mod client;
pub mod complete;
pub mod config_edit;
mod config_file;
mod draft;
mod keys;
pub mod lex;
pub mod settings;
pub mod skins;
pub mod theme;
mod types;
mod wire;

pub use client::{Script, ScriptEvent, read_line, write_line, write_lines};
pub use config_file::*;
pub use draft::{Draft, Preview, Show};
pub use keys::{CommandKeys, is_command_name, is_key, key_problems, shared_keys};
pub use rnote_core::{CustomBlockOutput, VaultConfig};
pub use types::*;
pub use wire::*;
