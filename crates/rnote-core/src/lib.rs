//! Vault model shared by the engine, the MCP server and the app: content
//! hashes, the note parser and link resolution.

mod hash;
mod parse;
mod resolve;
mod scan;
mod task;

pub use hash::{Hash, hash, hash_reader};
pub use parse::{
    Block, BlockKind, Heading, Link, Note, PropValue, Property, Subpath, parse, parse_front_matter,
    strip_front_matter,
};
pub use resolve::{Resolution, link_key, link_matches, name_key, note_key, pick, strip_md};
pub use scan::split_alias;
pub use task::{
    RepeatKind, RepeatUnit, Repeater, TaskItem, TaskPriority, TaskStatus, date_from_unix_days,
    format_ymd, front_matter_status, normalize_ymd, parse_task_items, parse_ymd,
    set_front_matter_property, set_front_matter_status, toggle_checkbox_line,
    toggle_checkbox_line_matching,
};
