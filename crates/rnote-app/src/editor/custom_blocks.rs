//! Custom fenced blocks: renderers for `mermaid`, `query`/`base`, `typst` and the
//! `highlights` and `block` fences, a cache keyed by the hash of what a block renders from, and the flat
//! elements that draw them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::component::input::{Enter, Escape, IndentInline, Input, InputState, OutdentInline};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, CursorStyle, Entity, EntityId, Hsla,
    MouseButton, MouseDownEvent, PathBuilder, Pixels, Point, SharedString, Window, canvas, div,
    img, point, px, quad, transparent_black,
};
use rnote_core::{
    CustomBlockOutput, DiagramEdge, DiagramNode, EdgeStyle, MermaidLayout, NewRow, NodeShape,
    PREVIEW_COLUMN, QueryFilter, QueryNote, QueryRow, ShapeKind, evaluate_query,
    evaluate_query_counted, is_property_column, layout_mermaid, new_row, parse_query_spec,
};
use rnote_pdf::{HighlightColor, HighlightKind};
use tokio::sync::mpsc::UnboundedSender;

use super::blocks;
use super::canvas::{self, CanvasBlock, Canvases};
use super::highlights::{Highlights, HighlightsData};
use super::lanes::LaneBoard;
use super::previews::Preview;
use crate::board_view::{arrow_head, shape_polylines};
use crate::pdf_view::swatch;
use crate::theme::{Skin, fill, tint};

/// The most blocks the cache keeps; the least recently used one goes first.
const CACHE_CAP: usize = 128;
const MERMAID_MIN_H: f32 = 80.0;
const MERMAID_MAX_H: f32 = 360.0;
const MERMAID_PAD: f32 = 12.0;
pub(super) const HEAD_H: f32 = 26.0;
pub(super) const ROW_H: f32 = 24.0;
pub(super) const FOOT_H: f32 = 24.0;
/// A row of a table with a `preview` column, and the gap around its picture.
const PREVIEW_ROW_H: f32 = 56.0;
const PREVIEW_PAD: f32 = 4.0;
/// The hairline over a table's head.
const TABLE_LINE: f32 = 1.0;
/// The most table rows a block draws.
pub(super) const TABLE_ROWS: usize = 10;
const TYPST_LINE_H: f32 = 18.0;
const TYPST_PAD: f32 = 12.0;
const TYPST_HINT_H: f32 = 18.0;
const TYPST_MAX_LINES: usize = 24;
/// The most lines, list items or pairs a config block draws.
const SCRIPT_MAX_ROWS: usize = 24;
/// The most chars of a line of text in a block, and the fewest in a thin column.
const WRAP_COLS: usize = 88;
const WRAP_COLS_MIN: usize = 20;
pub(super) const ERROR_H: f32 = 36.0;
/// The most lines of a quote or a comment in one highlight row.
const HIGHLIGHT_LINES: usize = 6;
const HIGHLIGHT_PAD: f32 = 4.0;
const HIGHLIGHT_BAR: f32 = 3.0;
/// The width of one char for each px of the text size, a little over the average of the UI font.
const CHAR_W: f32 = 7.0 / 11.0;
const DASH_ON: f32 = 4.0;
const DASH_OFF: f32 = 3.0;
const EDGE_LABEL_W: f32 = 96.0;
const ARROW_LEN: f32 = 8.0;
const NODE_RADIUS: f32 = 6.0;
pub(super) const CELL_PAD: f32 = 8.0;

const TYPST_HINT: &str = "Install typst CLI for full SVG rendering";
const TYPST_TEXT_HINT: &str = "Text preview";
pub(super) const LOADING: &str = "Loading...";

/// A block of `block` that waits to be evaluated.
#[derive(Debug, Clone)]
pub struct ScriptRequest {
    pub key: rnote_core::Hash,
    pub lang: String,
    pub source: String,
    pub note_path: String,
}

/// The `block` results of one config load, shared by the editors and boards. A miss
/// shows as loading and asks for its evaluation once.
#[derive(Debug, Clone)]
pub struct Scripts {
    cache: Rc<RefCell<BlockCache>>,
    send: UnboundedSender<ScriptRequest>,
}

impl Scripts {
    pub fn new(send: UnboundedSender<ScriptRequest>) -> Self {
        Self {
            cache: Rc::default(),
            send,
        }
    }

    fn get(&self, rev: u64, lang: &str, source: &str, note_path: &str) -> RenderedBlock {
        let key = cache_key(lang, source, Some(rev), Some(note_path));
        let mut cache = self.cache.borrow_mut();
        if let Some(block) = cache.hit(&key) {
            return block;
        }
        let request = ScriptRequest {
            key,
            lang: lang.to_string(),
            source: source.to_string(),
            note_path: note_path.to_string(),
        };
        let block = match self.send.send(request) {
            Ok(()) => RenderedBlock::Loading,
            Err(_) => RenderedBlock::Error("extensions stopped".into()),
        };
        cache.insert(key, block.clone());
        block
    }

    /// Keeps the outcome of the request `key`.
    pub fn finish(&self, key: rnote_core::Hash, result: Result<CustomBlockOutput, String>) {
        let block = match result {
            Ok(output) => RenderedBlock::Script(Rc::new(output)),
            Err(e) => RenderedBlock::Error(e),
        };
        self.cache.borrow_mut().insert(key, block);
    }
}

/// The blocks of the vault's extensions.
#[derive(Debug, Clone, Default)]
pub struct BlockConfig {
    /// `None` when no extension gives a block.
    pub config_ts: Option<Scripts>,
    /// The lowercase names of the blocks.
    pub config_blocks: Arc<[String]>,
    /// Changes with each load of the extensions.
    pub config_rev: u64,
    /// `None` where canvas blocks show as code.
    pub canvases: Option<Canvases>,
}

/// How many notes and other files the vault has, when only a part of them was read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unread {
    pub notes: Option<usize>,
    pub files: Option<usize>,
}

/// What a renderer reads besides the block's source: the vault's notes, the note that holds
/// the block and the vault's extension blocks.
#[derive(Default)]
pub struct BlockContext<'a> {
    pub notes: &'a [Arc<QueryNote>],
    /// Changes whenever `notes` do.
    pub rev: u64,
    /// What the notes above leave out.
    pub truncated: Unread,
    /// The vault path of the note or board that holds the block; empty when unknown.
    pub note_path: String,
    /// The fields of [`BlockConfig`].
    pub config_ts: Option<Scripts>,
    pub config_blocks: Arc<[String]>,
    pub config_rev: u64,
    pub canvases: Option<Canvases>,
    /// The `highlights` blocks and the vault revision they read at.
    pub highlights: Option<(Highlights, u64)>,
    /// What [`line_cols`] gives for the column, for the lines of a `highlights` block.
    pub cols: usize,
    /// True where a query table can make notes.
    pub adds_notes: bool,
}

/// The rows of a `highlights` block.
#[derive(Debug)]
pub struct HighlightRows {
    pub pdf: String,
    pub rows: Vec<HighlightRow>,
    /// The highlights past the cap.
    pub more: usize,
}

#[derive(Debug)]
pub struct HighlightRow {
    pub id: String,
    pub page: usize,
    pub color: HighlightColor,
    pub quote: Vec<String>,
    pub comment: Vec<String>,
}

/// A block after rendering, ready to draw.
#[derive(Debug, Clone)]
pub enum RenderedBlock {
    Mermaid(Rc<MermaidLayout>),
    Table {
        columns: Vec<String>,
        rows: Rc<[QueryRow]>,
        /// The column the rows go by, and `true` for ascending.
        sort: (String, bool),
        /// Shows all the rows and not only the first ten.
        expanded: bool,
        /// The notes that matched, before the block's limit cut them.
        total: usize,
        /// The vault's note count when it is too big to have been read whole.
        truncated_vault: Unread,
        /// What the "New note" line makes; `None` draws no such line.
        new_row: Option<Rc<NewRow>>,
    },
    /// A query as cards in lanes.
    Lanes {
        board: Rc<LaneBoard>,
        /// Shows all the cards and not only the first ten of a lane.
        expanded: bool,
    },
    Typst {
        preview_lines: Vec<String>,
        hint: Option<String>,
        svg_path: Option<PathBuf>,
    },
    Highlights(Rc<HighlightRows>),
    Canvas(CanvasBlock),
    /// One muted line with no frame.
    Quiet(&'static str),
    /// What a `block` gave.
    Script(Rc<CustomBlockOutput>),
    /// An `block` that is still running.
    Loading,
    Error(String),
}

/// Turns the source of one fenced block into a [`RenderedBlock`].
pub trait BlockRenderer: Send + Sync {
    /// `config_blocks` are the names in [`BlockContext::config_blocks`].
    fn lang_matches(&self, lang: &str, config_blocks: &[String]) -> bool;

    /// Runs on the render thread: it must not do I/O and must end soon.
    fn render(&self, lang: &str, source: &str, ctx: &BlockContext) -> RenderedBlock;

    /// True when the result depends on the vault's notes, so `BlockContext::rev` is part
    /// of the cache key.
    fn uses_vault(&self, _lang: &str) -> bool {
        false
    }

    /// True when the renderer holds its own results, so [`BlockCache`] must not.
    fn keeps_own_cache(&self) -> bool {
        false
    }
}

pub struct MermaidRenderer;

impl BlockRenderer for MermaidRenderer {
    fn lang_matches(&self, lang: &str, _: &[String]) -> bool {
        lang.eq_ignore_ascii_case("mermaid")
    }

    fn render(&self, _: &str, source: &str, _: &BlockContext) -> RenderedBlock {
        match layout_mermaid(source) {
            Ok(layout) => RenderedBlock::Mermaid(Rc::new(layout)),
            Err(msg) => RenderedBlock::Error(msg),
        }
    }
}

pub struct QueryRenderer;

impl BlockRenderer for QueryRenderer {
    fn lang_matches(&self, lang: &str, _: &[String]) -> bool {
        lang.eq_ignore_ascii_case("query") || lang.eq_ignore_ascii_case("base")
    }

    fn render(&self, _: &str, source: &str, ctx: &BlockContext) -> RenderedBlock {
        let spec = parse_query_spec(source);
        if let Some(view) = &spec.view {
            let rows = evaluate_query(&spec, ctx.notes);
            return match (
                &ctx.canvases,
                canvas::view_script(view, &spec.columns, &rows),
            ) {
                (_, Err(e)) => RenderedBlock::Error(e),
                (None, _) => RenderedBlock::Quiet(LOADING),
                (Some(all), Ok(script)) => {
                    RenderedBlock::Canvas(all.get_view(&ctx.note_path, source, script))
                }
            };
        }
        let lists_files = |_: &usize| {
            let mut filters = spec.filters.iter();
            filters.any(|f| matches!(f, QueryFilter::Kind(..)))
        };
        let truncated_vault = Unread {
            files: ctx.truncated.files.filter(lists_files),
            ..ctx.truncated
        };
        if let Some(by) = &spec.board {
            let board = LaneBoard::new(&spec, by, ctx.notes, truncated_vault, ctx.adds_notes);
            return match board {
                Ok(board) => RenderedBlock::Lanes {
                    board: Rc::new(board),
                    expanded: false,
                },
                Err(why) => RenderedBlock::Error(why),
            };
        }
        let (rows, total) = evaluate_query_counted(&spec, ctx.notes);
        let new_row = if ctx.adds_notes {
            new_row(&spec, ctx.notes).map(Rc::new)
        } else {
            None
        };
        RenderedBlock::Table {
            total,
            truncated_vault,
            new_row,
            columns: spec.columns,
            rows: rows.into(),
            sort: spec.sort_by.unwrap_or_else(|| ("title".into(), true)),
            expanded: false,
        }
    }

    fn uses_vault(&self, _: &str) -> bool {
        true
    }
}

pub struct TypstRenderer;

impl BlockRenderer for TypstRenderer {
    fn lang_matches(&self, lang: &str, _: &[String]) -> bool {
        lang.eq_ignore_ascii_case("typst")
    }

    fn render(&self, _: &str, source: &str, _: &BlockContext) -> RenderedBlock {
        typst_block(source, typst_on_path())
    }
}

/// Shows the highlights of a PDF that the note links or the fence names.
pub struct HighlightsRenderer;

impl BlockRenderer for HighlightsRenderer {
    fn lang_matches(&self, lang: &str, _: &[String]) -> bool {
        lang.eq_ignore_ascii_case("highlights")
    }

    fn render(&self, _: &str, source: &str, ctx: &BlockContext) -> RenderedBlock {
        let Some((highlights, rev)) = &ctx.highlights else {
            return RenderedBlock::Quiet(LOADING);
        };
        let data = highlights.get(*rev, &ctx.note_path, source);
        highlights_block(&data, ctx.cols)
    }

    fn keeps_own_cache(&self) -> bool {
        true
    }
}

fn highlights_block(data: &HighlightsData, cols: usize) -> RenderedBlock {
    let (pdf, list) = match data {
        HighlightsData::Loading => return RenderedBlock::Quiet(LOADING),
        HighlightsData::NoPdf => return RenderedBlock::Quiet("No PDF linked"),
        HighlightsData::NotFound => return RenderedBlock::Quiet("PDF not found"),
        HighlightsData::Found { list, .. } if list.is_empty() => {
            return RenderedBlock::Quiet("No highlights yet");
        }
        HighlightsData::Found { pdf, list } => (pdf, list),
    };
    let lines = |text: &str| -> Vec<String> {
        let (rows, cut) = wrap(text, cols, HIGHLIGHT_LINES);
        let mut rows: Vec<String> = rows.into_iter().map(String::from).collect();
        if let Some(last) = rows.last_mut().filter(|_| cut) {
            last.push('\u{2026}');
        }
        rows
    };
    let rows = list.iter().take(SCRIPT_MAX_ROWS).map(|h| {
        // A quote keeps the line breaks of the PDF's columns, which say nothing.
        let quote = h.quote.split_whitespace().collect::<Vec<_>>().join(" ");
        let quote = match h.kind {
            HighlightKind::Area if quote.is_empty() => "Area highlight".into(),
            _ => quote,
        };
        HighlightRow {
            id: h.id.clone(),
            page: h.page,
            color: h.color,
            quote: lines(&quote),
            comment: h.comment.as_deref().map_or(Vec::new(), lines),
        }
    });
    RenderedBlock::Highlights(Rc::new(HighlightRows {
        pdf: pdf.clone(),
        rows: rows.collect(),
        more: list.len().saturating_sub(SCRIPT_MAX_ROWS),
    }))
}

fn highlight_row_height(row: &HighlightRow) -> f32 {
    // One more line for the page number.
    (row.quote.len() + row.comment.len() + 1) as f32 * TYPST_LINE_H + 2.0 * HIGHLIGHT_PAD
}

/// Shows the `block` that a fence names.
pub struct ScriptRenderer;

impl BlockRenderer for ScriptRenderer {
    fn lang_matches(&self, lang: &str, config_blocks: &[String]) -> bool {
        let lang = lang.to_lowercase();
        config_blocks.contains(&lang)
    }

    fn render(&self, lang: &str, source: &str, ctx: &BlockContext) -> RenderedBlock {
        match &ctx.config_ts {
            Some(scripts) => scripts.get(ctx.config_rev, lang, source, &ctx.note_path),
            None => RenderedBlock::Error("extensions are not loaded".into()),
        }
    }

    fn keeps_own_cache(&self) -> bool {
        true
    }
}

/// Runs the script of a `canvas` fence and shows its plot.
pub struct CanvasRenderer;

impl BlockRenderer for CanvasRenderer {
    fn lang_matches(&self, lang: &str, _: &[String]) -> bool {
        canvas::is_canvas(lang)
    }

    fn render(&self, _: &str, source: &str, ctx: &BlockContext) -> RenderedBlock {
        // Match MAX_SOURCE_BYTES in the script runtime before asking about the source.
        if source.len() > 256 * 1024 {
            return RenderedBlock::Error("This script is over 256 KB.".into());
        }
        match &ctx.canvases {
            Some(all) => RenderedBlock::Canvas(all.get(&ctx.note_path, source)),
            None => RenderedBlock::Quiet(LOADING),
        }
    }

    fn keeps_own_cache(&self) -> bool {
        true
    }
}

/// Whether a `typst` binary sits in a `PATH` folder; looked up once, never run.
fn typst_on_path() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let Some(path) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path)
            .any(|dir| dir.join("typst").is_file() || dir.join("typst.exe").is_file())
    })
}

fn typst_block(source: &str, cli_found: bool) -> RenderedBlock {
    let hint = if cli_found {
        TYPST_TEXT_HINT
    } else {
        TYPST_HINT
    };
    RenderedBlock::Typst {
        preview_lines: typst_preview(source),
        hint: Some(hint.to_string()),
        svg_path: None,
    }
}

/// The source as plain lines: styling rules gone, `= ` heading marks gone and the `$...$`
/// math shown with symbols, for at most `TYPST_MAX_LINES` lines.
fn typst_preview(source: &str) -> Vec<String> {
    let mut lines: Vec<String> = source
        .lines()
        .map(str::trim_end)
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("#set ") || t.starts_with("#show ") || t.starts_with("#import "))
        })
        .map(|l| {
            let body = l.trim_start();
            let marks = body.bytes().take_while(|&b| b == b'=').count();
            let plain = match body[marks..].strip_prefix(' ') {
                Some(rest) if marks > 0 => rest,
                _ => l,
            };
            prettify_inline_math(plain)
        })
        .collect();
    let start = lines
        .iter()
        .position(|l| !l.trim().is_empty())
        .unwrap_or(lines.len());
    lines.drain(..start);
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines.truncate(TYPST_MAX_LINES);
    lines
}

fn prettify_inline_math(line: &str) -> String {
    let spans = blocks::inline_math_spans(line, &[]);
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for s in spans {
        out.push_str(&line[at..s.start]);
        out.push_str(&blocks::pretty_math(&line[s.start + 1..s.end - 1]));
        at = s.end;
    }
    out.push_str(&line[at..]);
    out
}

/// The renderers that handle fenced blocks, in the order they are asked.
pub struct BlockRegistry {
    renderers: Vec<Box<dyn BlockRenderer>>,
}

impl BlockRegistry {
    pub fn new(renderers: Vec<Box<dyn BlockRenderer>>) -> Self {
        Self { renderers }
    }

    /// The `mermaid`, `query`/`base`, `typst` and `canvas` renderers, then the extension blocks.
    pub fn builtin() -> Self {
        Self::new(vec![
            Box::new(MermaidRenderer),
            Box::new(QueryRenderer),
            Box::new(TypstRenderer),
            Box::new(CanvasRenderer),
            Box::new(ScriptRenderer),
        ])
    }

    /// `builtin` and `highlights`, which need the note that holds the block. A board
    /// shows that fence as code.
    pub fn editor() -> Self {
        let mut registry = Self::builtin();
        registry.renderers.insert(0, Box::new(HighlightsRenderer));
        registry
    }

    fn find(&self, lang: &str, config_blocks: &[String]) -> Option<&dyn BlockRenderer> {
        if lang.eq_ignore_ascii_case("secret") {
            return None;
        }
        self.renderers
            .iter()
            .find(|r| r.lang_matches(lang, config_blocks))
            .map(|r| &**r)
    }

    pub fn matches(&self, lang: &str, config_blocks: &[String]) -> bool {
        self.find(lang, config_blocks).is_some()
    }

    pub fn uses_vault(&self, lang: &str, config_blocks: &[String]) -> bool {
        self.find(lang, config_blocks)
            .is_some_and(|r| r.uses_vault(lang))
    }
}

/// Rendered blocks by the hash of their language, source and, as far as the block reads
/// them, the vault revision, the config revision and the note's path.
#[derive(Debug, Default)]
pub struct BlockCache {
    map: HashMap<rnote_core::Hash, (RenderedBlock, u64)>,
    tick: u64,
}

impl BlockCache {
    /// The block for `source`, rendered by the first renderer that matches `lang` unless
    /// the cache holds it; `None` when no renderer matches.
    pub fn get(
        &mut self,
        registry: &BlockRegistry,
        lang: &str,
        source: &str,
        ctx: &BlockContext,
    ) -> Option<RenderedBlock> {
        let renderer = registry.find(lang, &ctx.config_blocks)?;
        if renderer.keeps_own_cache() {
            return Some(renderer.render(lang, source, ctx));
        }
        let rev = renderer.uses_vault(lang).then_some(ctx.rev);
        let key = cache_key(lang, source, rev, None);
        let is_gone = |b: &RenderedBlock| matches!(b, RenderedBlock::Canvas(c) if c.is_gone());
        if let Some(block) = self.hit(&key).filter(|b| !is_gone(b)) {
            return Some(block);
        }
        let block = renderer.render(lang, source, ctx);
        self.insert(key, block.clone());
        Some(block)
    }

    fn hit(&mut self, key: &rnote_core::Hash) -> Option<RenderedBlock> {
        self.tick += 1;
        let (block, used) = self.map.get_mut(key)?;
        *used = self.tick;
        Some(block.clone())
    }

    fn insert(&mut self, key: rnote_core::Hash, block: RenderedBlock) {
        if self.map.len() >= CACHE_CAP
            && !self.map.contains_key(&key)
            && let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| *k)
        {
            self.map.remove(&oldest);
        }
        self.tick += 1;
        self.map.insert(key, (block, self.tick));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

fn cache_key(
    lang: &str,
    source: &str,
    rev: Option<u64>,
    note_path: Option<&str>,
) -> rnote_core::Hash {
    let mut buf = Vec::with_capacity(lang.len() + source.len() + 10);
    buf.extend_from_slice(lang.to_ascii_lowercase().as_bytes());
    buf.push(0);
    buf.extend_from_slice(source.as_bytes());
    if let Some(rev) = rev {
        buf.push(0);
        buf.extend_from_slice(&rev.to_le_bytes());
    }
    if let Some(note_path) = note_path {
        buf.push(0);
        buf.extend_from_slice(note_path.as_bytes());
    }
    rnote_core::hash(&buf)
}

/// How many of `rows` rows a table draws.
pub fn shown_rows(rows: usize, expanded: bool) -> usize {
    if expanded { rows } else { rows.min(TABLE_ROWS) }
}

/// The height of a row of a table with these columns.
fn row_height(columns: &[String]) -> f32 {
    let mut columns = columns.iter();
    if columns.any(|c| c.eq_ignore_ascii_case(PREVIEW_COLUMN)) {
        PREVIEW_ROW_H
    } else {
        ROW_H
    }
}

/// Where row `row` of a table is, in px from the top of its block.
pub fn row_span(columns: &[String], row: usize) -> Range<f32> {
    let row_h = row_height(columns);
    let top = TABLE_LINE + HEAD_H + row as f32 * row_h;
    top..top + row_h
}

/// Where the "New note" line of a table that draws `shown` rows is.
pub fn new_row_span(columns: &[String], shown: usize) -> Range<f32> {
    let top = match shown {
        // The line that says there are no rows is one row high.
        0 => TABLE_LINE + HEAD_H + ROW_H,
        shown => row_span(columns, shown - 1).end,
    };
    top..top + ROW_H
}

/// The rows of a table that `view` shows, in px from the top of its block.
fn rows_in_view(columns: &[String], rows: usize, view: &Range<f32>) -> Range<usize> {
    let row_h = row_height(columns);
    let row_at = |y: f32| ((y - TABLE_LINE - HEAD_H) / row_h).max(0.0) as usize;
    if view.end <= 0.0 {
        return 0..0;
    }
    let last = (row_at(view.end) + 1).min(rows);
    row_at(view.start).min(last)..last
}

/// The rows of `block` in `view` when it is a table that draws pictures.
pub fn rows_with_previews<'a>(block: &'a RenderedBlock, view: &Range<f32>) -> &'a [QueryRow] {
    match block {
        RenderedBlock::Table {
            columns,
            rows,
            expanded,
            ..
        } if row_height(columns) > ROW_H => {
            &rows[rows_in_view(columns, shown_rows(rows.len(), *expanded), view)]
        }
        _ => &[],
    }
}

/// The px a block takes: a diagram between 80 and 360, a table of ten rows or all and
/// the rest by line, item or pair count. A line of text holds `cols` chars.
pub fn rendered_height(block: &RenderedBlock, cols: usize) -> f32 {
    match block {
        RenderedBlock::Mermaid(l) => {
            (l.height + 2.0 * MERMAID_PAD).clamp(MERMAID_MIN_H, MERMAID_MAX_H)
        }
        RenderedBlock::Table {
            columns,
            rows,
            total,
            truncated_vault,
            expanded,
            new_row,
            ..
        } => {
            let shown = shown_rows(rows.len(), *expanded);
            let above = new_row_span(columns, shown).start;
            let new = if new_row.is_some() { ROW_H } else { 0.0 };
            let foot = if table_foot(rows.len(), *total, *truncated_vault, *expanded).is_some() {
                FOOT_H
            } else {
                0.0
            };
            above + new + foot + TABLE_LINE
        }
        RenderedBlock::Typst {
            preview_lines,
            hint,
            ..
        } => {
            let hint_h = if hint.is_some() { TYPST_HINT_H } else { 0.0 };
            preview_lines.len().max(1) as f32 * TYPST_LINE_H + 2.0 * TYPST_PAD + hint_h
        }
        RenderedBlock::Lanes { board, expanded } => board.height(*expanded),
        RenderedBlock::Script(output) => script_height(output, cols),
        RenderedBlock::Highlights(h) => {
            let foot = if h.more > 0 { FOOT_H } else { 0.0 };
            h.rows.iter().map(highlight_row_height).sum::<f32>() + foot
        }
        RenderedBlock::Canvas(c) => c.height(cols),
        RenderedBlock::Quiet(_) => ROW_H,
        RenderedBlock::Loading | RenderedBlock::Error(_) => ERROR_H,
    }
}

fn script_height(output: &CustomBlockOutput, cols: usize) -> f32 {
    let foot_h = |cut: bool| if cut { FOOT_H } else { 0.0 };
    let rows_h =
        |n: usize| n.clamp(1, SCRIPT_MAX_ROWS) as f32 * ROW_H + foot_h(n > SCRIPT_MAX_ROWS);
    match output {
        CustomBlockOutput::Text(text) => {
            let (rows, cut) = wrap(text, cols, SCRIPT_MAX_ROWS);
            rows.len().max(1) as f32 * TYPST_LINE_H + 2.0 * TYPST_PAD + foot_h(cut)
        }
        CustomBlockOutput::List(items) => rows_h(items.len()),
        CustomBlockOutput::Kv(pairs) => rows_h(pairs.len()),
        CustomBlockOutput::Table { rows, .. } => {
            let shown = rows.len().clamp(1, TABLE_ROWS);
            HEAD_H + shown as f32 * ROW_H + foot_h(rows.len() > TABLE_ROWS)
        }
    }
}

/// The chars that a line of text of `size` holds in a block of `width`.
pub fn line_cols(width: f32, size: f32) -> usize {
    let inside = width - 2.0 * CELL_PAD - HIGHLIGHT_BAR;
    ((inside / (size * CHAR_W)) as usize).clamp(WRAP_COLS_MIN, WRAP_COLS)
}

/// The lines of `text`, each of at most `cols` chars and cut at a space where there is
/// one. True when lines past `max` are left out.
pub(super) fn wrap(text: &str, cols: usize, max: usize) -> (Vec<&str>, bool) {
    let mut rows = Vec::new();
    for mut line in text.trim_end().lines() {
        loop {
            if rows.len() == max {
                return (rows, true);
            }
            let Some((end, _)) = line.char_indices().nth(cols) else {
                rows.push(line);
                break;
            };
            let cut = line[..end].rfind(' ').filter(|&i| i > 0).unwrap_or(end);
            rows.push(&line[..cut]);
            line = line[cut..].trim_start_matches(' ');
        }
    }
    (rows, false)
}

/// The fonts and colors a block draws with, and the size of its element.
pub struct BlockStyle {
    pub id: usize,
    pub width: Pixels,
    /// The height that a plot fills when it sets none, such as that of a board's card.
    pub height: Option<f32>,
    /// The scale of the board that holds the block.
    pub zoom: f32,
    pub ui: SharedString,
    pub mono: SharedString,
    pub p: Skin,
}

impl BlockStyle {
    pub(super) fn cols(&self) -> usize {
        line_cols(self.width.into(), self.p.sizes.small())
    }
}

/// Called with a row's note path and whether the click asked for a split.
pub type OpenRow = Rc<dyn Fn(String, bool, &mut App)>;
/// Called when a click on a block, other than on a linked row, asks to edit the source.
pub type EditSource = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the user does in a query table. A `column` counts from 0 in the table's columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableAction {
    /// A click on a column head.
    Sort { column: usize },
    /// A click on the footer.
    ToggleRows,
    /// A click on a property cell of the note at `path`.
    Edit { path: String, column: usize },
    /// Writes the open cell and closes it, then opens another one for a `step`.
    Commit { step: CellStep },
    /// A click on the "New note" line of a lane; a table has only lane 0.
    NewRow { lane: usize },
    /// A card went to the lane of `typed`.
    Move {
        path: String,
        column: String,
        was: String,
        typed: String,
    },
    /// Closes the open cell and writes nothing.
    Cancel,
}

/// Which cell opens after one is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellStep {
    None,
    Next,
    Previous,
}

pub type TableAct = Rc<dyn Fn(TableAction, &mut Window, &mut App)>;

/// What makes a query table editable.
pub struct TableUi {
    pub act: TableAct,
    /// The editor and the line of the fence.
    pub id: (EntityId, usize),
    /// The note path and column of the open cell, with its field.
    pub editing: Option<(String, usize, Entity<InputState>)>,
    /// The lane and the field for the name of a new note.
    pub naming: Option<(usize, Entity<InputState>)>,
    /// The part of the block in view, in px from its top. Rows outside it are not drawn.
    pub view: Range<f32>,
    /// The pictures of the rows in view, by path.
    pub previews: HashMap<String, Preview>,
}

/// The element of `block`: flat, with hairline borders. A query table without a `table`
/// is read-only, and a click on its row opens the note.
pub fn element(
    block: &RenderedBlock,
    st: &BlockStyle,
    table: Option<TableUi>,
    open: OpenRow,
    edit: EditSource,
) -> AnyElement {
    let h = px(rendered_height(block, st.cols()));
    let frame = div().id(("rnote-custom-block", st.id)).w(st.width).h(h);
    if let RenderedBlock::Canvas(c) = block {
        return c.element(frame, st, edit);
    }
    let frame =
        frame
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                edit(window, cx);
                cx.stop_propagation();
            });
    match block {
        RenderedBlock::Mermaid(l) => mermaid_el(frame, l.clone(), st, h),
        RenderedBlock::Table {
            columns,
            rows,
            total,
            truncated_vault,
            sort,
            expanded,
            new_row,
        } => {
            let foot = table_foot(rows.len(), *total, *truncated_vault, *expanded);
            if let Some(ui) = table {
                let shown = &rows[..shown_rows(rows.len(), *expanded)];
                let foot = foot.map(|text| (text, rows.len() > TABLE_ROWS, *expanded));
                let adds = new_row.is_some();
                return query_table_el(frame, columns, shown, sort, adds, foot, st, ui, open);
            }
            let row_h = row_height(columns);
            let rows = rows
                .iter()
                .map(|r| (Some(r.path.as_str()), r.cells.as_slice()));
            table_el(
                frame,
                columns,
                (rows, row_h),
                "No matching notes",
                foot,
                st,
                open,
            )
        }
        RenderedBlock::Typst {
            preview_lines,
            hint,
            svg_path,
        } => typst_el(frame, preview_lines, hint.as_deref(), svg_path.as_ref(), st),
        RenderedBlock::Lanes { board, expanded } => {
            board.element(frame, *expanded, st, table, open)
        }
        RenderedBlock::Script(output) => script_el(frame, output, st, open),
        RenderedBlock::Highlights(h) => highlights_el(frame, h, st, open),
        // Drawn above, because a click on a plot can mean something else than an edit.
        RenderedBlock::Canvas(_) => frame.into_any_element(),
        RenderedBlock::Quiet(line) => frame.child(empty_row(st, line)).into_any_element(),
        RenderedBlock::Loading => error_el(frame, LOADING, st),
        RenderedBlock::Error(msg) => error_el(frame, msg, st),
    }
}

fn highlights_el(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    h: &HighlightRows,
    st: &BlockStyle,
    open: OpenRow,
) -> AnyElement {
    let p = st.p;
    let line = |text: &str, color| {
        div()
            .h(px(TYPST_LINE_H))
            .line_height(px(TYPST_LINE_H))
            .truncate()
            .text_color(fill(color))
            .child(text.to_string())
    };
    let rows = h.rows.iter().enumerate().map(|(i, row)| {
        let (open, target) = (open.clone(), format!("{}#{}", h.pdf, row.id));
        div()
            .id(("rnote-highlight-row", st.id * SCRIPT_MAX_ROWS + i))
            .debug_selector(move || format!("highlight-row-{i}"))
            .h(px(highlight_row_height(row)))
            .py(px(HIGHLIGHT_PAD))
            .flex()
            .gap(px(CELL_PAD))
            .cursor(CursorStyle::PointingHand)
            .hover(move |d| d.bg(tint(p.text, 0.04)))
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                open(target.clone(), e.modifiers.platform, cx);
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(HIGHLIGHT_BAR))
                    .h_full()
                    .flex_none()
                    .bg(fill(swatch(row.color))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .children(row.quote.iter().map(|l| line(l, p.text)))
                    .children(row.comment.iter().map(|l| line(l, p.muted)))
                    .child(line(&format!("p. {}", row.page), p.muted)),
            )
    });
    let more = (h.more > 0).then(|| foot_row(st, format!("{} more highlights", h.more)));
    frame
        .font_family(st.ui.clone())
        .text_size(px(p.sizes.small()))
        .children(rows)
        .children(more)
        .into_any_element()
}

fn script_el(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    output: &CustomBlockOutput,
    st: &BlockStyle,
    open: OpenRow,
) -> AnyElement {
    match output {
        CustomBlockOutput::Text(text) => text_el(frame, text, st),
        CustomBlockOutput::List(items) => {
            let rows = items.iter().take(SCRIPT_MAX_ROWS).map(|item| {
                cell_row()
                    .gap(px(CELL_PAD))
                    .child(small(st).child("\u{2022}"))
                    .child(value_cell(st, item))
                    .into_any_element()
            });
            rows_el(frame, rows.collect(), items.len(), "No items", st)
        }
        CustomBlockOutput::Kv(pairs) => {
            let rows = pairs.iter().take(SCRIPT_MAX_ROWS).enumerate();
            let rows = rows.map(|(i, (key, value))| {
                cell_row()
                    .gap(px(CELL_PAD))
                    .when(i > 0, |d| d.border_t_1().border_color(fill(st.p.line)))
                    .child(
                        small(st)
                            .w(st.width / 3.0)
                            .flex_none()
                            .truncate()
                            .child(one_line(key)),
                    )
                    .child(value_cell(st, value))
                    .into_any_element()
            });
            rows_el(frame, rows.collect(), pairs.len(), "No entries", st)
        }
        CustomBlockOutput::Table {
            columns,
            rows,
            links,
        } => {
            let foot = table_foot(rows.len(), rows.len(), Unread::default(), false);
            let rows = rows.iter().enumerate().map(|(i, cells)| {
                let link = links.get(i).and_then(|l| l.as_deref());
                (link, cells.as_slice())
            });
            table_el(frame, columns, (rows, ROW_H), "No rows", foot, st, open)
        }
    }
}

fn cell_row() -> gpui_kit::Div {
    div().h(px(ROW_H)).flex().items_center().px(px(CELL_PAD))
}

fn value_cell(st: &BlockStyle, text: &str) -> gpui_kit::Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .truncate()
        .font_family(st.ui.clone())
        .text_size(px(st.p.sizes.small()))
        .text_color(fill(st.p.text))
        .child(one_line(text))
}

/// `text` without line breaks, which would grow a row past its height.
pub(super) fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// A list or key-value block of `total` entries, of which `rows` are drawn.
fn rows_el(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    rows: Vec<AnyElement>,
    total: usize,
    empty: &'static str,
    st: &BlockStyle,
) -> AnyElement {
    let shown = rows.len();
    frame
        .border_t_1()
        .border_b_1()
        .border_color(fill(st.p.line))
        .children(rows)
        .when(total == 0, |d| d.child(empty_row(st, empty)))
        .children((shown < total).then(|| foot_row(st, format!("Showing {shown} of {total}"))))
        .into_any_element()
}

fn text_el(frame: gpui_kit::Stateful<gpui_kit::Div>, text: &str, st: &BlockStyle) -> AnyElement {
    let (rows, cut) = wrap(text, st.cols(), SCRIPT_MAX_ROWS);
    let body = rows.iter().map(|l| {
        div()
            .h(px(TYPST_LINE_H))
            .line_height(px(TYPST_LINE_H))
            .whitespace_nowrap()
            .truncate()
            .child(l.to_string())
    });
    frame
        .border_l_2()
        .border_color(fill(st.p.line))
        .pl(px(CELL_PAD + 2.0))
        .py(px(TYPST_PAD))
        .font_family(st.ui.clone())
        .text_size(px(st.p.sizes.small()))
        .text_color(fill(st.p.text))
        .children(body)
        .when(rows.is_empty(), |d| d.child(div().h(px(TYPST_LINE_H))))
        .children(cut.then(|| foot_row(st, format!("Showing {SCRIPT_MAX_ROWS} lines"))))
        .into_any_element()
}

pub(super) fn empty_row(st: &BlockStyle, text: &'static str) -> gpui_kit::Div {
    small(st)
        .h(px(ROW_H))
        .flex()
        .items_center()
        .px(px(CELL_PAD))
        .child(text)
}

pub(super) fn foot_row(st: &BlockStyle, text: String) -> gpui_kit::Div {
    small(st)
        .h(px(FOOT_H))
        .flex()
        .items_center()
        .px(px(CELL_PAD))
        .truncate()
        .child(text)
}

pub(super) fn small(st: &BlockStyle) -> gpui_kit::Div {
    div()
        .font_family(st.ui.clone())
        .text_size(px(st.p.sizes.small()))
        .text_color(fill(st.p.muted))
}

fn error_el(frame: gpui_kit::Stateful<gpui_kit::Div>, msg: &str, st: &BlockStyle) -> AnyElement {
    let first = msg.lines().next().unwrap_or("");
    frame
        .border_1()
        .border_color(fill(st.p.line))
        .px(px(CELL_PAD))
        .flex()
        .items_center()
        .font_family(st.ui.clone())
        .text_size(px(st.p.sizes.small()))
        .text_color(fill(st.p.muted))
        .truncate()
        .child(first.to_string())
        .into_any_element()
}

fn typst_el(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    lines: &[String],
    hint: Option<&str>,
    svg: Option<&PathBuf>,
    st: &BlockStyle,
) -> AnyElement {
    if let Some(path) = svg {
        return frame
            .border_l_1()
            .border_color(fill(st.p.line))
            .child(
                super::previews::vault_image(path.clone())
                    .max_w(st.width)
                    .h_full(),
            )
            .into_any_element();
    }
    let body = lines.iter().map(|l| {
        div()
            .h(px(TYPST_LINE_H))
            .line_height(px(TYPST_LINE_H))
            .whitespace_nowrap()
            .truncate()
            .child(l.clone())
    });
    frame
        .border_l_1()
        .border_color(fill(st.p.line))
        .pl(px(CELL_PAD + 2.0))
        .py(px(TYPST_PAD))
        .font_family(st.mono.clone())
        .text_size(px(st.p.sizes.small()))
        .text_color(fill(st.p.text))
        .children(body)
        .children(hint.map(|h| {
            small(st)
                .h(px(TYPST_HINT_H))
                .flex()
                .items_center()
                .child(h.to_string())
        }))
        .into_any_element()
}

/// A hairline table; a click on a row with a note path opens that note.
fn table_el<'a>(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    columns: &[String],
    (rows, row_h): (impl Iterator<Item = (Option<&'a str>, &'a [String])>, f32),
    empty: &'static str,
    foot: Option<String>,
    st: &BlockStyle,
    open: OpenRow,
) -> AnyElement {
    let p = st.p;
    let head = small(st)
        .h(px(HEAD_H))
        .flex()
        .items_center()
        .px(px(CELL_PAD))
        .children(columns.iter().map(|c| {
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .child(one_line(&c.to_uppercase()))
        }));
    let mut body: Vec<AnyElement> = rows
        .take(TABLE_ROWS)
        .enumerate()
        .map(|(i, (path, cells))| {
            cell_row()
                .h(px(row_h))
                .id(("rnote-query-row", st.id * TABLE_ROWS + i))
                .debug_selector(move || format!("block-row-{i}"))
                .font_family(st.ui.clone())
                .text_size(px(p.sizes.small()))
                .text_color(fill(p.text))
                .when_some(path.map(str::to_string), |d, path| {
                    let open = open.clone();
                    d.cursor(CursorStyle::PointingHand)
                        .hover(move |d| d.bg(tint(p.text, 0.04)))
                        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                            open(path.clone(), e.modifiers.platform, cx);
                            cx.stop_propagation();
                        })
                })
                .children(
                    cells
                        .iter()
                        .map(|c| div().flex_1().min_w(px(0.0)).truncate().child(one_line(c))),
                )
                .into_any_element()
        })
        .collect();
    if body.is_empty() {
        body.push(empty_row(st, empty).into_any_element());
    }
    frame
        .border_t_1()
        .border_b_1()
        .border_color(fill(p.line))
        .child(head)
        .children(body)
        .children(foot.map(|text| foot_row(st, text)))
        .into_any_element()
}

/// A query table whose cells edit the properties of the notes. `foot` is its text, whether
/// it can show more or fewer rows, and whether it shows them all.
#[allow(clippy::too_many_arguments)]
fn query_table_el(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    columns: &[String],
    rows: &[QueryRow],
    sort: &(String, bool),
    adds: bool,
    foot: Option<(String, bool, bool)>,
    st: &BlockStyle,
    ui: TableUi,
    open: OpenRow,
) -> AnyElement {
    let p = st.p;
    let is_preview = |column: usize| columns[column].eq_ignore_ascii_case(PREVIEW_COLUMN);
    let slot = |column: usize| {
        let cell = match is_preview(column) {
            true => div().flex_none().w(px(PREVIEW_ROW_H + CELL_PAD)),
            false => div().flex_1(),
        };
        cell.min_w(px(0.0))
            .h_full()
            .flex()
            .items_center()
            .pr(px(CELL_PAD))
    };
    let run = |action: TableAction| {
        let act = ui.act.clone();
        move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            act(action.clone(), window, cx);
            cx.stop_propagation();
        }
    };
    let heads = columns.iter().enumerate().map(|(column, name)| {
        let arrow = match sort {
            (by, up) if by.eq_ignore_ascii_case(name) => {
                if *up {
                    " \u{2191}"
                } else {
                    " \u{2193}"
                }
            }
            _ => "",
        };
        slot(column)
            .debug_selector(move || format!("block-head-{column}"))
            .cursor(CursorStyle::PointingHand)
            .hover(move |d| d.text_color(fill(p.text)))
            .on_mouse_down(MouseButton::Left, run(TableAction::Sort { column }))
            .child(
                div()
                    .truncate()
                    .child(format!("{}{arrow}", one_line(&name.to_uppercase()))),
            )
    });
    let head = small(st)
        .h(px(HEAD_H))
        .flex()
        .items_center()
        .px(px(CELL_PAD))
        .children(heads);

    let row_h = row_height(columns);
    let Range {
        start: first,
        end: last,
    } = rows_in_view(columns, rows.len(), &ui.view);
    let body = rows[first..last].iter().enumerate().map(|(i, row)| {
        let i = first + i;
        let cells = row.cells.iter().enumerate().map(|(column, text)| {
            let cell = slot(column).debug_selector(move || format!("block-cell-{i}-{column}"));
            if let Some((path, at, input)) = &ui.editing
                && *at == column
                && *path == row.path
            {
                return cell_input(cell, input, ui.act.clone(), p);
            }
            let (open, path) = (open.clone(), row.path.clone());
            let act = ui.act.clone();
            let edits = is_property_column(&columns[column], row.file.is_some());
            cell.cursor(if edits {
                CursorStyle::IBeam
            } else {
                CursorStyle::PointingHand
            })
            .hover(move |d| d.bg(tint(p.text, 0.04)))
            .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                let path = path.clone();
                if edits && !e.modifiers.platform {
                    act(TableAction::Edit { path, column }, window, cx);
                } else {
                    open(path, e.modifiers.platform, cx);
                }
                cx.stop_propagation();
            })
            .child(match ui.previews.get(&row.path) {
                Some(preview) if is_preview(column) => preview_el(preview, i, p),
                _ => div().truncate().child(one_line(text)).into_any_element(),
            })
            .into_any_element()
        });
        cell_row()
            .h(px(row_h))
            .debug_selector(move || format!("block-row-{i}"))
            .children(cells)
    });
    let space = |rows: usize| div().flex_none().h(px(rows as f32 * row_h));
    let new_row = adds.then(|| {
        let line = empty_row(st, "").debug_selector(|| "block-new".into());
        match &ui.naming {
            Some((_, input)) => cell_input(line, input, ui.act.clone(), p),
            None => line
                .child("+ New note")
                .cursor(CursorStyle::PointingHand)
                .hover(move |d| d.text_color(fill(p.text)))
                .on_mouse_down(MouseButton::Left, run(TableAction::NewRow { lane: 0 }))
                .into_any_element(),
        }
    });
    let foot =
        foot.map(|(text, toggles, expanded)| foot_line(st, text, toggles, expanded, &ui.act));
    frame
        .border_t_1()
        .border_b_1()
        .border_color(fill(p.line))
        .font_family(st.ui.clone())
        .text_size(px(p.sizes.small()))
        .text_color(fill(p.text))
        .child(head)
        .child(space(first))
        .children(body)
        .child(space(rows.len() - last))
        .when(rows.is_empty(), |d| {
            d.child(empty_row(st, "No matching notes"))
        })
        .children(new_row)
        .children(foot)
        .into_any_element()
}

/// The footer; a click on it shows more or fewer rows when it `toggles`.
pub(super) fn foot_line(
    st: &BlockStyle,
    text: String,
    toggles: bool,
    expanded: bool,
    act: &TableAct,
) -> gpui_kit::Div {
    if !toggles {
        return foot_row(st, text);
    }
    let (p, act) = (st.p, act.clone());
    let more = if expanded { "Show less" } else { "Show all" };
    foot_row(st, format!("{text} \u{b7} {more}"))
        .debug_selector(|| "block-foot".into())
        .cursor(CursorStyle::PointingHand)
        .hover(move |d| d.text_color(fill(p.text)))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            act(TableAction::ToggleRows, window, cx);
            cx.stop_propagation();
        })
}

/// The picture of row `row`, or an empty box until it is ready.
fn preview_el(preview: &Preview, row: usize, p: Skin) -> AnyElement {
    let side = px(PREVIEW_ROW_H - 2.0 * PREVIEW_PAD);
    match preview {
        Preview::Shown(image) => {
            let size = image.size(0);
            let (w, h) = (size.width.0 as f32, size.height.0 as f32);
            let scale = 1.0 / w.max(h).max(1.0);
            img(image.clone())
                .debug_selector(move || format!("block-preview-{row}"))
                .w(side * (w * scale))
                .h(side * (h * scale))
                .border_1()
                .border_color(fill(p.line))
                .into_any_element()
        }
        Preview::Loading => div().size(side).bg(tint(p.text, 0.04)).into_any_element(),
        Preview::Missing(name) => div().truncate().child(name.clone()).into_any_element(),
        Preview::None => div().into_any_element(),
    }
}

/// The open cell: a field that Return, Tab and Shift+Tab write and Escape drops.
pub(super) fn cell_input(
    cell: gpui_kit::Div,
    input: &Entity<InputState>,
    act: TableAct,
    p: Skin,
) -> AnyElement {
    let on = |action: TableAction| {
        let act = act.clone();
        move |window: &mut Window, cx: &mut App| {
            act(action.clone(), window, cx);
            cx.stop_propagation();
        }
    };
    let enter = on(TableAction::Commit {
        step: CellStep::None,
    });
    let next = on(TableAction::Commit {
        step: CellStep::Next,
    });
    let previous = on(TableAction::Commit {
        step: CellStep::Previous,
    });
    let cancel = on(TableAction::Cancel);
    cell.bg(tint(p.text, 0.08))
        .capture_action(move |_: &Enter, window, cx| enter(window, cx))
        .capture_action(move |_: &IndentInline, window, cx| next(window, cx))
        .capture_action(move |_: &OutdentInline, window, cx| previous(window, cx))
        .capture_action(move |_: &Escape, window, cx| cancel(window, cx))
        // A click in the field must not reach the block, which would show its source.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Input::new(input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .p_0()
                .text_size(px(p.sizes.small()))
                .text_color(fill(p.text)),
        )
        .into_any_element()
}

/// The footer line of a table that shows `rows_len` rows of `total` matches, or `None`
/// when it shows them all from a vault that was read whole.
fn table_foot(
    rows_len: usize,
    total: usize,
    truncated_vault: Unread,
    expanded: bool,
) -> Option<String> {
    let shown = shown_rows(rows_len, expanded);
    let counts = shown < total || shown > TABLE_ROWS;
    foot_text(shown, total, truncated_vault, counts)
}

/// The text of a footer, with how many of `total` show when it `counts`.
pub(super) fn foot_text(
    shown: usize,
    total: usize,
    truncated_vault: Unread,
    counts: bool,
) -> Option<String> {
    let mut parts = Vec::new();
    if counts {
        parts.push(format!("Showing {shown} of {total}"));
    }
    if let Some(n) = truncated_vault.notes {
        parts.push(format!("Only part of the vault's {n} notes was read"));
    }
    if let Some(n) = truncated_vault.files {
        parts.push(format!("Only part of its {n} other files was read"));
    }
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

/// Where a layout sits in its frame: the scale, and the offset of the layout's origin.
fn fit(layout: &MermaidLayout, width: f32, height: f32) -> (f32, f32, f32) {
    let aw = (width - 2.0 * MERMAID_PAD).max(1.0);
    let ah = (height - 2.0 * MERMAID_PAD).max(1.0);
    let scale = (aw / layout.width.max(1.0))
        .min(ah / layout.height.max(1.0))
        .min(1.0);
    let ox = MERMAID_PAD + (aw - layout.width * scale) / 2.0;
    let oy = MERMAID_PAD + (ah - layout.height * scale) / 2.0;
    (scale, ox, oy)
}

fn mermaid_el(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    layout: Rc<MermaidLayout>,
    st: &BlockStyle,
    h: Pixels,
) -> AnyElement {
    let (w, hh) = (st.width.as_f32(), h.as_f32());
    let (scale, ox, oy) = fit(&layout, w, hh);
    let at = move |x: f32, y: f32| (ox + x * scale, oy + y * scale);
    let p = st.p;

    let labels = layout.nodes.iter().map(|n| {
        let (x, y) = at(n.x, n.y);
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(n.width * scale))
            .h(px(n.height * scale))
            .flex()
            .items_center()
            .justify_center()
            .px(px(4.0))
            .truncate()
            .font_family(st.ui.clone())
            .text_size(px(p.sizes.small()))
            .text_color(fill(p.text))
            .child(n.label.clone())
    });
    let edge_labels = layout.edges.iter().filter_map(|e| {
        let text = e.label.clone()?;
        let (mx, my) = label_anchor(e)?;
        let (x, y) = at(mx, my);
        Some(
            div()
                .absolute()
                .left(px(x - EDGE_LABEL_W / 2.0))
                .top(px(y - 8.0))
                .w(px(EDGE_LABEL_W))
                .flex()
                .justify_center()
                .child(
                    small(st)
                        .px(px(3.0))
                        .bg(fill(p.page))
                        .truncate()
                        .child(text),
                ),
        )
    });
    let drawn = layout.clone();
    let paint = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                paint_mermaid(window, &drawn, bounds.origin, (scale, ox, oy), p);
            });
        },
    )
    .absolute()
    .size_full();
    frame
        .relative()
        .border_1()
        .border_color(fill(p.line))
        .child(paint)
        .children(labels)
        .children(edge_labels)
        .into_any_element()
}

/// The middle of an edge's route, where its label sits.
fn label_anchor(e: &DiagramEdge) -> Option<(f32, f32)> {
    let pts = &e.points;
    let n = pts.len();
    if n < 2 {
        return None;
    }
    let i = (n - 1) / 2;
    let (a, b) = (pts[i], pts[i + 1]);
    Some(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0))
}

fn paint_mermaid(
    window: &mut Window,
    layout: &MermaidLayout,
    origin: Point<Pixels>,
    (scale, ox, oy): (f32, f32, f32),
    p: Skin,
) {
    let to = |x: f32, y: f32| [ox + x * scale, oy + y * scale];
    let ink = tint(p.text, 0.7);
    let muted = fill(p.muted);
    for l in &layout.lifelines {
        let pts = [to(l.x, l.y_start), to(l.x, l.y_end)];
        for d in dashes(&pts, DASH_ON, DASH_OFF) {
            stroke(window, origin, &d, 1.0, tint(p.text, 0.25));
        }
    }
    for n in &layout.nodes {
        paint_node(window, origin, n, &to, scale, ink);
    }
    for e in &layout.edges {
        let pts: Vec<[f32; 2]> = e.points.iter().map(|&(x, y)| to(x, y)).collect();
        let width = if e.style == EdgeStyle::Thick {
            2.0
        } else {
            1.0
        };
        if e.style == EdgeStyle::Dashed {
            for d in dashes(&pts, DASH_ON, DASH_OFF) {
                stroke(window, origin, &d, width, muted);
            }
        } else {
            stroke(window, origin, &pts, width, muted);
        }
        if e.directed
            && let [.., from, tip] = pts.as_slice()
        {
            stroke(
                window,
                origin,
                &arrow_head(*from, *tip, ARROW_LEN),
                1.0,
                muted,
            );
        }
    }
}

fn paint_node(
    window: &mut Window,
    origin: Point<Pixels>,
    n: &DiagramNode,
    to: &dyn Fn(f32, f32) -> [f32; 2],
    scale: f32,
    color: Hsla,
) {
    let [x, y] = to(n.x, n.y);
    let (w, h) = (n.width * scale, n.height * scale);
    let kind = match n.shape {
        NodeShape::Rect | NodeShape::Rounded => {
            let radius = if n.shape == NodeShape::Rounded {
                NODE_RADIUS
            } else {
                0.0
            };
            let bounds = Bounds::new(
                point(origin.x + px(x), origin.y + px(y)),
                gpui_kit::size(px(w), px(h)),
            );
            window.paint_quad(quad(
                bounds,
                px(radius),
                transparent_black(),
                px(1.0),
                color,
                BorderStyle::Solid,
            ));
            return;
        }
        NodeShape::Diamond => ShapeKind::Diamond,
        NodeShape::Circle => ShapeKind::Ellipse,
    };
    for ring in shape_polylines(kind, x, y, w, h) {
        stroke(window, origin, &ring, 1.0, color);
    }
}

pub(super) fn stroke(
    window: &mut Window,
    origin: Point<Pixels>,
    pts: &[[f32; 2]],
    width: f32,
    color: Hsla,
) {
    let Some((first, rest)) = pts.split_first() else {
        return;
    };
    if rest.is_empty() {
        return;
    }
    let at = |q: &[f32; 2]| point(origin.x + px(q[0]), origin.y + px(q[1]));
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(at(first));
    for q in rest {
        b.line_to(at(q));
    }
    // A path fails to build only for bad geometry; the rest of the diagram still paints.
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// The dashes of a polyline: runs `on` long with `off` gaps between, each as its own line.
fn dashes(pts: &[[f32; 2]], on: f32, off: f32) -> Vec<Vec<[f32; 2]>> {
    let mut out = Vec::new();
    let mut run: Vec<[f32; 2]> = Vec::new();
    let (mut drawing, mut left) = (true, on);
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        if len == 0.0 {
            continue;
        }
        if drawing && run.is_empty() {
            run.push(a);
        }
        let mut used = 0.0;
        while len - used > left {
            used += left;
            let t = used / len;
            let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            if drawing {
                run.push(q);
                out.push(std::mem::take(&mut run));
            } else {
                run.push(q);
            }
            drawing = !drawing;
            left = if drawing { on } else { off };
        }
        left -= len - used;
        if drawing {
            run.push(b);
        }
    }
    if drawing && run.len() > 1 {
        out.push(run);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn ctx(notes: &[Arc<QueryNote>], rev: u64) -> BlockContext<'_> {
        BlockContext {
            notes,
            rev,
            ..BlockContext::default()
        }
    }

    fn note(path: &str, status: &str) -> Arc<QueryNote> {
        Arc::new(QueryNote {
            path: path.into(),
            title: path.trim_end_matches(".md").into(),
            props: vec![("status".into(), status.into())],
            tags: vec![],
            ..Default::default()
        })
    }

    struct Counting(Arc<AtomicUsize>, bool);

    impl BlockRenderer for Counting {
        fn lang_matches(&self, lang: &str, _: &[String]) -> bool {
            lang == "count"
        }

        fn render(&self, _: &str, source: &str, _: &BlockContext) -> RenderedBlock {
            self.0.fetch_add(1, Ordering::SeqCst);
            RenderedBlock::Error(source.to_string())
        }

        fn uses_vault(&self, _: &str) -> bool {
            self.1
        }
    }

    #[test]
    fn the_registry_sends_each_language_to_its_renderer() {
        let r = BlockRegistry::builtin();
        for lang in ["mermaid", "Mermaid", "query", "base", "typst"] {
            assert!(r.matches(lang, &[]), "{lang}");
        }
        assert!(!r.matches("rust", &[]));
        assert!(!r.matches("", &[]));
        assert!(r.uses_vault("query", &[]) && r.uses_vault("base", &[]));
        assert!(!r.uses_vault("mermaid", &[]) && !r.uses_vault("typst", &[]));
        let names = ["mermaid".to_string(), "summary".to_string()];
        assert!(r.matches("Summary", &names) && !r.uses_vault("summary", &names));
        assert!(!r.matches("summary", &[]));
        assert!(!r.uses_vault("mermaid", &names), "a built-in wins");
        let mut c = BlockCache::default();
        assert!(c.get(&r, "rust", "fn x() {}", &ctx(&[], 0)).is_none());
    }

    #[test]
    fn a_canvas_larger_than_the_runtime_limit_never_asks_to_run() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = BlockContext {
            canvases: Some(canvas::Canvases::new(tx)),
            ..Default::default()
        };
        let mut source = "x".repeat(256 * 1024);
        assert!(matches!(
            CanvasRenderer.render("canvas", &source, &ctx),
            RenderedBlock::Canvas(_)
        ));
        assert!(rx.try_recv().is_ok());
        source.push('x');
        assert!(
            matches!(CanvasRenderer.render("canvas", &source, &ctx), RenderedBlock::Error(e) if e.contains("256"))
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_mermaid_block_renders_a_layout_and_a_bad_one_an_error() {
        let r = BlockRegistry::builtin();
        let mut c = BlockCache::default();
        let ok = c
            .get(
                &r,
                "mermaid",
                "flowchart TD\n  A[Start] --> B[End]",
                &ctx(&[], 0),
            )
            .unwrap();
        let RenderedBlock::Mermaid(l) = ok else {
            panic!("a layout");
        };
        assert_eq!(l.nodes.len(), 2);
        assert_eq!(l.edges.len(), 1);
        let bad = c.get(&r, "mermaid", "nonsense", &ctx(&[], 0)).unwrap();
        assert!(matches!(bad, RenderedBlock::Error(m) if !m.is_empty()));
    }

    #[test]
    fn a_query_block_lists_the_notes_that_match() {
        let notes = [note("A.md", "open"), note("B.md", "done")];
        let r = BlockRegistry::builtin();
        let mut c = BlockCache::default();
        let src = "columns: title, status\nprop:status=open";
        let RenderedBlock::Table {
            columns,
            rows,
            total,
            truncated_vault,
            ..
        } = c.get(&r, "query", src, &ctx(&notes, 1)).unwrap()
        else {
            panic!("a table");
        };
        assert_eq!(truncated_vault, Unread::default());
        assert_eq!(columns, ["title", "status"]);
        assert_eq!(total, 1);
        assert_eq!(rows[0].path, "A.md");
        assert_eq!(rows[0].cells, ["A", "open"]);
    }

    #[test]
    fn only_a_table_that_can_make_notes_has_room_for_the_new_note_line() {
        let notes = [note("A.md", "open")];
        let table = |adds_notes: bool| {
            let ctx = BlockContext {
                adds_notes,
                ..ctx(&notes, 1)
            };
            let height =
                |src| rendered_height(&QueryRenderer.render("query", src, &ctx), WRAP_COLS);
            [height("prop:status=open"), height("board: status")]
        };
        let (with, without) = (table(true), table(false));
        assert_eq!(with[0] - without[0], ROW_H);
        assert_eq!(with[1] - without[1], ROW_H);
    }

    #[test]
    fn a_query_table_counts_matches_before_its_limit_and_says_when_the_vault_was_cut() {
        let notes = [
            note("A.md", "open"),
            note("B.md", "open"),
            note("C.md", "open"),
        ];
        let r = BlockRegistry::builtin();
        let mut c = BlockCache::default();
        let src = "prop:status=open\nlimit: 2";
        let cut = BlockContext {
            truncated: Unread {
                notes: Some(9000),
                files: Some(7000),
            },
            ..ctx(&notes, 1)
        };
        let RenderedBlock::Table {
            rows,
            total,
            truncated_vault,
            ..
        } = c.get(&r, "query", src, &cut).unwrap()
        else {
            panic!("a table");
        };
        assert_eq!(
            (rows.len(), total, truncated_vault),
            (
                2,
                3,
                Unread {
                    notes: Some(9000),
                    files: None
                }
            )
        );
        assert_eq!(
            table_foot(rows.len(), total, truncated_vault, false).as_deref(),
            Some("Showing 2 of 3 \u{b7} Only part of the vault's 9000 notes was read")
        );
        assert_eq!(table_foot(3, 3, Unread::default(), false), None);
        assert_eq!(
            table_foot(30, 30, Unread::default(), false).as_deref(),
            Some("Showing 10 of 30")
        );
    }

    #[test]
    fn a_typst_block_shows_clean_lines_and_a_hint_without_running_anything() {
        let src = "#set page(width: 10cm)\n\n= Title\nSum $\\alpha + \\beta$ here\n";
        let RenderedBlock::Typst {
            preview_lines,
            hint,
            svg_path,
        } = typst_block(src, false)
        else {
            panic!("a preview");
        };
        assert_eq!(preview_lines, ["Title", "Sum \u{3b1} + \u{3b2} here"]);
        assert_eq!(hint.as_deref(), Some(TYPST_HINT));
        assert!(svg_path.is_none());
        let RenderedBlock::Typst { hint, .. } = typst_block(src, true) else {
            panic!("a preview");
        };
        assert_eq!(hint.as_deref(), Some(TYPST_TEXT_HINT));
    }

    #[test]
    fn a_typst_preview_stops_at_24_lines() {
        let src = (0..40).map(|i| format!("line {i}\n")).collect::<String>();
        let lines = typst_preview(&src);
        assert_eq!(lines.len(), TYPST_MAX_LINES);
        assert_eq!(lines[0], "line 0");
    }

    #[test]
    fn the_cache_renders_an_unchanged_block_once() {
        let n = Arc::new(AtomicUsize::new(0));
        let r = BlockRegistry::new(vec![Box::new(Counting(n.clone(), false))]);
        let mut c = BlockCache::default();
        for rev in [0, 0, 5] {
            c.get(&r, "count", "same", &ctx(&[], rev)).unwrap();
        }
        assert_eq!(n.load(Ordering::SeqCst), 1, "the vault rev does not matter");
        c.get(&r, "count", "other", &ctx(&[], 0)).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_vault_block_renders_again_when_the_vault_rev_changes() {
        let n = Arc::new(AtomicUsize::new(0));
        let r = BlockRegistry::new(vec![Box::new(Counting(n.clone(), true))]);
        let mut c = BlockCache::default();
        for rev in [1, 1, 2, 2, 1] {
            c.get(&r, "count", "same", &ctx(&[], rev)).unwrap();
        }
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_cache_holds_at_most_its_cap_and_drops_the_least_recently_used() {
        let n = Arc::new(AtomicUsize::new(0));
        let r = BlockRegistry::new(vec![Box::new(Counting(n.clone(), false))]);
        let mut c = BlockCache::default();
        c.get(&r, "count", "first", &ctx(&[], 0)).unwrap();
        for i in 0..CACHE_CAP {
            c.get(&r, "count", &format!("b{i}"), &ctx(&[], 0)).unwrap();
            c.get(&r, "count", "first", &ctx(&[], 0)).unwrap();
        }
        assert_eq!(c.len(), CACHE_CAP);
        let before = n.load(Ordering::SeqCst);
        c.get(&r, "count", "first", &ctx(&[], 0)).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), before, "the busy block stayed");
        c.get(&r, "count", "b0", &ctx(&[], 0)).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), before + 1, "the idle block went");
    }

    #[test]
    fn a_line_holds_fewer_chars_in_large_text_and_in_a_thin_column() {
        assert_eq!(line_cols(680.0, 11.0), WRAP_COLS);
        assert_eq!(line_cols(680.0, 16.0), 64);
        assert_eq!(line_cols(300.0, 11.0), 40);
        assert_eq!(line_cols(0.0, 11.0), WRAP_COLS_MIN);
        let text = RenderedBlock::Script(Rc::new(CustomBlockOutput::Text("word ".repeat(16))));
        let lines = |cols| (rendered_height(&text, cols) - 2.0 * TYPST_PAD) / TYPST_LINE_H;
        assert_eq!((lines(88), lines(40)), (1.0, 2.0));
    }

    #[test]
    fn heights_stay_in_their_bounds() {
        let r = BlockRegistry::builtin();
        let mut c = BlockCache::default();
        let tiny = c
            .get(&r, "mermaid", "flowchart TD\n  A --> B", &ctx(&[], 0))
            .unwrap();
        let h = rendered_height(&tiny, WRAP_COLS);
        assert!((MERMAID_MIN_H..=MERMAID_MAX_H).contains(&h));
        let long: String = (0..60)
            .map(|i| format!("  N{i} --> N{}\n", i + 1))
            .collect();
        let tall = c
            .get(
                &r,
                "mermaid",
                &format!("flowchart TD\n{long}"),
                &ctx(&[], 0),
            )
            .unwrap();
        assert_eq!(rendered_height(&tall, WRAP_COLS), MERMAID_MAX_H);

        let empty = RenderedBlock::Table {
            columns: vec!["title".into()],
            rows: Rc::from([]),
            total: 0,
            truncated_vault: Unread::default(),
            sort: ("title".into(), true),
            expanded: false,
            new_row: None,
        };
        assert_eq!(
            rendered_height(&empty, WRAP_COLS),
            2.0 * TABLE_LINE + HEAD_H + ROW_H
        );
        let row = |i: usize| QueryRow {
            path: format!("{i}.md"),
            file: None,
            cells: vec![i.to_string()],
        };
        let many = RenderedBlock::Table {
            columns: vec!["title".into()],
            rows: (0..30).map(row).collect(),
            total: 30,
            truncated_vault: Unread::default(),
            sort: ("title".into(), true),
            expanded: false,
            new_row: None,
        };
        assert_eq!(
            rendered_height(&many, WRAP_COLS),
            2.0 * TABLE_LINE + HEAD_H + TABLE_ROWS as f32 * ROW_H + FOOT_H
        );
        let typst = RenderedBlock::Typst {
            preview_lines: vec!["a".into(), "b".into()],
            hint: Some("h".into()),
            svg_path: None,
        };
        assert_eq!(
            rendered_height(&typst, WRAP_COLS),
            2.0 * TYPST_LINE_H + 2.0 * TYPST_PAD + TYPST_HINT_H
        );
        assert_eq!(
            rendered_height(&RenderedBlock::Error("x".into()), WRAP_COLS),
            ERROR_H
        );
    }

    #[test]
    fn a_script_block_loads_once_per_source_and_note_until_its_result_lands() {
        let (send, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let scripts = Scripts::new(send);
        let r = BlockRegistry::builtin();
        let mut cache = BlockCache::default();
        let mut get = |source: &str, note: &str| {
            let ctx = BlockContext {
                note_path: note.into(),
                config_ts: Some(scripts.clone()),
                config_blocks: ["summary".to_string()].into(),
                ..ctx(&[], 0)
            };
            cache.get(&r, "Summary", source, &ctx).unwrap()
        };
        assert!(matches!(get("a", "Day.md"), RenderedBlock::Loading));
        assert!(matches!(get("a", "Day.md"), RenderedBlock::Loading));
        let first = requests.try_recv().unwrap();
        assert_eq!(
            (first.lang.as_str(), first.note_path.as_str()),
            ("Summary", "Day.md")
        );
        assert!(requests.try_recv().is_err(), "one request");

        scripts.finish(first.key, Ok(CustomBlockOutput::Text("ok".into())));
        assert!(matches!(get("a", "Day.md"), RenderedBlock::Script(_)));
        assert!(matches!(get("a", "Other.md"), RenderedBlock::Loading));
        let other = requests.try_recv().unwrap();
        scripts.finish(other.key, Err("nope".into()));
        assert!(matches!(get("a", "Other.md"), RenderedBlock::Error(m) if m == "nope"));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn a_config_block_takes_one_row_per_line_item_or_pair_up_to_a_cap() {
        let height =
            |o: CustomBlockOutput| rendered_height(&RenderedBlock::Script(Rc::new(o)), WRAP_COLS);
        let text = |s: String| height(CustomBlockOutput::Text(s));
        let lines = |n: f32| n * TYPST_LINE_H + 2.0 * TYPST_PAD;
        assert_eq!(text(String::new()), lines(1.0));
        assert_eq!(text("a\nb\n".into()), lines(2.0));
        assert_eq!(text("word ".repeat(30)), lines(2.0), "a long line wraps");
        assert_eq!(text("a\n".repeat(40)), lines(24.0) + FOOT_H);
        let list = |n: usize| height(CustomBlockOutput::List(vec!["x".into(); n]));
        assert_eq!(list(0), ROW_H);
        assert_eq!(list(3), 3.0 * ROW_H);
        assert_eq!(list(30), 24.0 * ROW_H + FOOT_H);
        let kv = |n: usize| height(CustomBlockOutput::Kv(vec![("k".into(), "v".into()); n]));
        assert_eq!(kv(2), 2.0 * ROW_H);
        assert_eq!(kv(30), 24.0 * ROW_H + FOOT_H);
        let table = |n: usize| {
            height(CustomBlockOutput::Table {
                columns: vec!["c".into()],
                rows: vec![vec!["x".into()]; n],
                links: vec![None; n],
            })
        };
        assert_eq!(table(0), HEAD_H + ROW_H);
        assert_eq!(table(30), HEAD_H + TABLE_ROWS as f32 * ROW_H + FOOT_H);
    }

    #[test]
    fn a_long_word_wraps_by_chars() {
        let word = "\u{e9}".repeat(WRAP_COLS + 1);
        let (rows, cut) = wrap(&word, WRAP_COLS, SCRIPT_MAX_ROWS);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1], "\u{e9}");
        assert!(!cut);
    }

    #[test]
    fn dashes_split_a_line_into_runs_with_gaps() {
        let runs = dashes(&[[0.0, 0.0], [20.0, 0.0]], 4.0, 3.0);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0], vec![[0.0, 0.0], [4.0, 0.0]]);
        assert_eq!(runs[1].first(), Some(&[7.0, 0.0]));
        assert!(dashes(&[[0.0, 0.0]], 4.0, 3.0).is_empty());
    }
}

#[cfg(test)]
mod highlight_tests {
    use rnote_pdf::{HighlightColor, HighlightKind, PdfHighlight};
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    fn highlight(id: usize, quote: &str) -> PdfHighlight {
        PdfHighlight {
            id: format!("hl-{id}"),
            page: id + 1,
            kind: HighlightKind::Text,
            color: HighlightColor::Green,
            rects: Vec::new(),
            quote: quote.into(),
            comment: Some("why".into()),
        }
    }

    fn render(data: HighlightsData, cols: usize) -> RenderedBlock {
        highlights_block(&data, cols)
    }

    fn found(list: Vec<PdfHighlight>) -> HighlightsData {
        HighlightsData::Found {
            pdf: "p.pdf".into(),
            list,
        }
    }

    #[test]
    fn each_state_without_rows_is_one_line() {
        for (data, want) in [
            (HighlightsData::Loading, LOADING),
            (HighlightsData::NoPdf, "No PDF linked"),
            (HighlightsData::NotFound, "PDF not found"),
            (found(Vec::new()), "No highlights yet"),
        ] {
            let block = render(data, 80);
            let RenderedBlock::Quiet(line) = &block else {
                panic!("one line, got {block:?}");
            };
            assert_eq!(*line, want);
            assert_eq!(rendered_height(&block, WRAP_COLS), ROW_H);
        }
    }

    #[test]
    fn rows_wrap_and_a_long_quote_ends_with_a_sign() {
        let long = "word ".repeat(200);
        let block = render(found(vec![highlight(0, &long)]), 20);
        let RenderedBlock::Highlights(h) = &block else {
            panic!("rows, got {block:?}");
        };
        let row = &h.rows[0];
        assert_eq!(row.quote.len(), HIGHLIGHT_LINES);
        assert!(row.quote.iter().all(|l| l.chars().count() <= 21), "{row:?}");
        assert!(row.quote.last().unwrap().ends_with('\u{2026}'), "{row:?}");
        assert_eq!(row.comment, ["why"]);
        assert_eq!(row.page, 1);
    }

    #[test]
    fn the_rows_stop_at_their_cap_and_count_the_rest() {
        let list = (0..30).map(|i| highlight(i, "q")).collect();
        let block = render(found(list), 80);
        let RenderedBlock::Highlights(h) = &block else {
            panic!("rows, got {block:?}");
        };
        assert_eq!((h.rows.len(), h.more), (SCRIPT_MAX_ROWS, 6));
    }

    #[test]
    fn a_new_revision_reads_again_and_keeps_the_rows_until_then() {
        let (send, mut requests) = unbounded_channel();
        let handle = Highlights::new(send);
        assert_eq!(*handle.get(1, "A.md", ""), HighlightsData::Loading);
        let first = requests.try_recv().unwrap();
        handle.get(1, "A.md", "");
        assert!(requests.try_recv().is_err(), "one read per revision");
        assert!(handle.finish(&first, HighlightsData::NoPdf));
        assert_eq!(*handle.get(2, "A.md", ""), HighlightsData::NoPdf);
        let second = requests.try_recv().unwrap();
        assert!(!handle.finish(&first, HighlightsData::NotFound), "too old");
        assert!(handle.finish(&second, HighlightsData::NotFound));
        assert_eq!(*handle.get(2, "A.md", ""), HighlightsData::NotFound);
    }
}
