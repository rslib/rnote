//! Vault model shared by the engine, the MCP server and the app: content
//! hashes, the note parser and link resolution.

pub mod board;
mod cite;
pub mod config;
mod hash;
pub mod math;
pub mod mermaid;
mod parse;
pub mod plot;
mod props;
pub mod query_block;
mod resolve;
mod scan;
pub mod svg;
mod task;
pub mod template;

pub use board::{
    BOARD_VERSION, Board, BoardEdge, BoardLayoutMode, BoardNode, BoardNodeKind, BoardStroke,
    BoardStyle, EdgeRoute, EdgeSide, FillStyle, ShapeKind, StrokeStyle, board_bounds,
    import_excalidraw, import_json_canvas, is_board_path, layout_board, parse_board,
    serialize_board,
};

pub use cite::{
    Citation, Paper, add_pdf_link, cite_ref, is_bib_path, is_plain_cite_key, is_style_path,
    paper_file_stem, paper_note, refresh_paper_note,
};
pub use config::{CustomBlockOutput, VaultConfig, format_date};
pub use hash::{Hash, hash, hash_reader};
pub use math::{
    AccentKind, MathExpr, MathNode, MathStyle, MatrixKind, format_inline_math, parse_math,
};
pub use mermaid::{
    DiagramEdge, DiagramNode, EdgeStyle, Lifeline, MAX_DIAGRAM_EDGES, MAX_DIAGRAM_NODES,
    MermaidLayout, NodeShape, layout_mermaid,
};
pub use parse::{
    Block, BlockKind, Heading, Link, Note, PropValue, Property, SecretPart, Subpath, carry_parts,
    markdown_options, parse, parse_front_matter, secret_parts, strip_front_matter,
    without_secret_parts,
};
pub use props::{
    PropNode, PropScalar, PropStep, add_map_entry, emit_yaml_map, parse_front_matter_tree,
    push_list_item, remove_prop_at, scalar_from_input, set_prop_at, set_props,
    try_front_matter_tree,
};
pub use query_block::{
    CellEdit, CellRefusal, FileKind, Lane, LaneSpec, NewRow, PREVIEW_COLUMN, QueryFile,
    QueryFilter, QueryNote, QueryRow, QuerySpec, cell_edit, evaluate_query, file_note,
    file_note_targets, is_property_column, lanes, new_row, parse_query_spec, query_matches,
    set_query_sort,
};
pub use resolve::{
    Resolution, fold, is_at_or_in, is_sealed_path, link_key, link_matches, name_key, note_key,
    pick, strip_enc, strip_md,
};
pub use scan::split_alias;
pub use task::{
    RepeatKind, RepeatUnit, Repeater, TaskItem, TaskPriority, TaskStatus, count_checkboxes,
    date_from_unix_days, format_ymd, front_matter_status, normalize_ymd, parse_task_items,
    parse_ymd, set_front_matter_status, toggle_checkbox_line, toggle_checkbox_line_matching,
};
pub use template::{
    RenderedTemplate, TemplateContext, TemplatePrompt, find_prompts, render_template,
};
