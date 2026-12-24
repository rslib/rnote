//! The rnote engine: one process that owns the vaults, their index and their history.

pub mod bib;
pub mod collab;
pub mod daemon;
pub mod fsutil;
pub mod history;
pub mod index;
pub mod passes;
pub mod recover;
pub mod registry;
pub mod rename;
pub mod rules;
mod script;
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

pub use rnote_client::{client, proto};

impl From<&Error> for proto::ErrorBody {
    fn from(e: &Error) -> Self {
        let kind = match e {
            Error::NotFound(_) => proto::ErrorKind::NotFound,
            Error::Conflict(_) => proto::ErrorKind::Conflict,
            Error::NeedsApproval(_) => proto::ErrorKind::NeedsApproval,
            Error::Denied(_) => proto::ErrorKind::Denied,
            Error::Bad(_) => proto::ErrorKind::Bad,
            Error::Io(_) | Error::Sql(_) => proto::ErrorKind::Io,
        };
        proto::ErrorBody {
            kind,
            message: e.to_string(),
        }
    }
}
