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
mod task;
pub mod template;

pub use board::{
    BOARD_VERSION, Board, BoardEdge, BoardLayoutMode, BoardNode, BoardNodeKind, BoardStroke,
    BoardStyle, EdgeRoute, EdgeSide, FillStyle, ShapeKind, StrokeStyle, board_bounds,
    import_excalidraw, import_json_canvas, is_board_path, layout_board, parse_board,
    serialize_board,
};

pub use cite::{
    Citation, Paper, add_pdf_link, cite_ref, is_bib_path, is_plain_cite_key, paper_file_stem,
    paper_note, refresh_paper_note,
};
pub use config::{
    ConfigError, CustomBlockCtx, CustomBlockOutput, RuleDecision, RuleSetConfig, VaultConfig,
    VaultRulesConfig, eval_custom_block, eval_template_var, eval_template_vars, format_date,
    load_vault_config, load_vault_config_with_source, load_vault_rules, strip_typescript,
};
pub use hash::{Hash, hash, hash_reader};
pub use math::{
    AccentKind, MathExpr, MathNode, MathStyle, MatrixKind, format_inline_math, parse_math,
};
pub use mermaid::{
    DiagramEdge, DiagramNode, EdgeStyle, Lifeline, MAX_DIAGRAM_EDGES, MAX_DIAGRAM_NODES,
    MermaidLayout, NodeShape, layout_mermaid,
};
pub use parse::{
    Block, BlockKind, Heading, Link, Note, PropValue, Property, Subpath, parse, parse_front_matter,
    strip_front_matter,
};
pub use props::{
    PropNode, PropScalar, PropStep, add_map_entry, emit_yaml_map, parse_front_matter_tree,
    push_list_item, remove_prop_at, scalar_from_input, set_prop_at,
};
pub use query_block::{
    CellEdit, CellRefusal, FileKind, Lane, LaneSpec, NewRow, PREVIEW_COLUMN, QueryFile,
    QueryFilter, QueryNote, QueryRow, QuerySpec, cell_edit, evaluate_query, evaluate_query_counted,
    file_note, file_note_targets, is_property_column, lanes, new_row, parse_query_spec,
    set_query_sort,
};
pub use resolve::{Resolution, link_key, link_matches, name_key, note_key, pick, strip_md};
pub use scan::split_alias;
pub use task::{
    RepeatKind, RepeatUnit, Repeater, TaskItem, TaskPriority, TaskStatus, date_from_unix_days,
    format_ymd, front_matter_status, normalize_ymd, parse_task_items, parse_ymd,
    set_front_matter_status, toggle_checkbox_line, toggle_checkbox_line_matching,
};
pub use template::{
    RenderedTemplate, TemplateContext, TemplatePrompt, find_prompts, render_template,
};
