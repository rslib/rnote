//! The rnote engine: one process that owns the vaults, their index and their history.

pub mod client;
pub mod daemon;
pub mod fsutil;
pub mod history;
pub mod index;
pub mod passes;
pub mod proto;
pub mod recover;
pub mod registry;
pub mod rename;
pub mod rules;
pub mod store;
pub mod vault;
pub mod write;

pub use write::{Change, Vault, Who};

#[cfg(test)]
mod write_tests;

/// Errors that reach a client, so each kind maps to one reply the client can act on.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found: {0}")]
    NotFound(String),
    /// The file changed since the hash the writer read. The writer reads it again.
    #[error("conflict: {0}")]
    Conflict(String),
    /// A folder rule says "ask" and nobody has allowed it yet.
    #[error("needs approval: {0}")]
    NeedsApproval(String),
    #[error("denied: {0}")]
    Denied(String),
    #[error("bad request: {0}")]
    Bad(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("sqlite: {0}")]
    Sql(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
