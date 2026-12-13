//! The engine's socket protocol and a client for it. Kept apart from the engine,
//! so `rnote-mcp` links no SQLite, parser or file watch (on macOS the watch
//! alone loads hundreds of system libraries into each process).

pub mod client;
pub mod paths;
pub mod proto;

pub use client::{CallError, Client};
