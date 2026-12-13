//! Vault model shared by the engine, the MCP server and the app: content
//! hashes, the note parser and link resolution.

mod hash;
mod parse;
mod resolve;
mod scan;

pub use hash::{Hash, hash};
pub use parse::{Block, BlockKind, Heading, Link, Note, Subpath, parse};
pub use resolve::{Resolution, Resolver, link_key, note_key};
