//! Custom fenced blocks: renderers for `mermaid`, `query`/`base` and `typst` fences, a cache
//! keyed by the hash of what a block renders from, and the flat elements that draw them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, CursorStyle, Hsla, MouseButton, PathBuilder,
    Pixels, Point, SharedString, Window, canvas, div, img, point, px, quad, transparent_black,
};
use rnote_core::{
    DiagramEdge, DiagramNode, EdgeStyle, MermaidLayout, NodeShape, QueryNote, QueryRow, ShapeKind,
    evaluate_query_counted, layout_mermaid, parse_query_spec,
};

use super::blocks;
use crate::board_view::{arrow_head, shape_polylines};
use crate::style::SMALL_PX;
use crate::theme::{Palette, fill, tint};

/// The most blocks the cache keeps; the least recently used one goes first.
const CACHE_CAP: usize = 128;
const MERMAID_MIN_H: f32 = 80.0;
const MERMAID_MAX_H: f32 = 360.0;
const MERMAID_PAD: f32 = 12.0;
const HEAD_H: f32 = 26.0;
const ROW_H: f32 = 24.0;
const FOOT_H: f32 = 24.0;
/// The most table rows a block draws.
const TABLE_ROWS: usize = 10;
const TYPST_LINE_H: f32 = 18.0;
const TYPST_PAD: f32 = 12.0;
const TYPST_HINT_H: f32 = 18.0;
const TYPST_MAX_LINES: usize = 24;
const ERROR_H: f32 = 36.0;
const DASH_ON: f32 = 4.0;
const DASH_OFF: f32 = 3.0;
const EDGE_LABEL_W: f32 = 96.0;
const ARROW_LEN: f32 = 8.0;
const NODE_RADIUS: f32 = 6.0;
const CELL_PAD: f32 = 8.0;

const TYPST_HINT: &str = "Install typst CLI for full SVG rendering";
const TYPST_TEXT_HINT: &str = "Text preview";

/// What a renderer reads besides the block's source: the vault's notes and a number that
/// changes whenever they do.
pub struct BlockContext<'a> {
    pub notes: &'a [QueryNote],
    pub rev: u64,
    /// The vault's note count when the notes above are only the part that was read.
    pub truncated: Option<usize>,
}

/// A block after rendering, ready to draw.
#[derive(Debug, Clone)]
pub enum RenderedBlock {
    Mermaid(Rc<MermaidLayout>),
    Table {
        columns: Vec<String>,
        rows: Vec<QueryRow>,
        /// The notes that matched, before the block's limit cut them.
        total: usize,
        /// The vault's note count when it is too big to have been read whole.
        truncated_vault: Option<usize>,
    },
    Typst {
        preview_lines: Vec<String>,
        hint: Option<String>,
        svg_path: Option<PathBuf>,
    },
    Error(String),
}

/// Turns the source of one fenced block into a [`RenderedBlock`].
pub trait BlockRenderer: Send + Sync {
    fn lang_matches(&self, lang: &str) -> bool;

    /// Must not block: it runs on the render thread.
    fn render(&self, lang: &str, source: &str, ctx: &BlockContext) -> RenderedBlock;

    /// True when the result depends on the vault's notes, so `BlockContext::rev` is part
    /// of the cache key.
    fn uses_vault(&self, _lang: &str) -> bool {
        false
    }
}

pub struct MermaidRenderer;

impl BlockRenderer for MermaidRenderer {
    fn lang_matches(&self, lang: &str) -> bool {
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
    fn lang_matches(&self, lang: &str) -> bool {
        lang.eq_ignore_ascii_case("query") || lang.eq_ignore_ascii_case("base")
    }

    fn render(&self, _: &str, source: &str, ctx: &BlockContext) -> RenderedBlock {
        let spec = parse_query_spec(source);
        let (rows, total) = evaluate_query_counted(&spec, ctx.notes);
        RenderedBlock::Table {
            total,
            truncated_vault: ctx.truncated,
            columns: spec.columns,
            rows,
        }
    }

    fn uses_vault(&self, _: &str) -> bool {
        true
    }
}

pub struct TypstRenderer;

impl BlockRenderer for TypstRenderer {
    fn lang_matches(&self, lang: &str) -> bool {
        lang.eq_ignore_ascii_case("typst")
    }

    fn render(&self, _: &str, source: &str, _: &BlockContext) -> RenderedBlock {
        typst_block(source, typst_on_path())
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

    /// The `mermaid`, `query`/`base` and `typst` renderers.
    pub fn builtin() -> Self {
        Self::new(vec![
            Box::new(MermaidRenderer),
            Box::new(QueryRenderer),
            Box::new(TypstRenderer),
        ])
    }

    fn find(&self, lang: &str) -> Option<&dyn BlockRenderer> {
        self.renderers
            .iter()
            .find(|r| r.lang_matches(lang))
            .map(|r| &**r)
    }

    pub fn matches(&self, lang: &str) -> bool {
        self.find(lang).is_some()
    }

    pub fn uses_vault(&self, lang: &str) -> bool {
        self.find(lang).is_some_and(|r| r.uses_vault(lang))
    }
}

/// Rendered blocks by the hash of their language, source and, for a block that reads the
/// vault, the vault revision.
#[derive(Default)]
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
        let renderer = registry.find(lang)?;
        let rev = renderer.uses_vault(lang).then_some(ctx.rev);
        let key = cache_key(lang, source, rev);
        self.tick += 1;
        if let Some((block, used)) = self.map.get_mut(&key) {
            *used = self.tick;
            return Some(block.clone());
        }
        let block = renderer.render(lang, source, ctx);
        if self.map.len() >= CACHE_CAP
            && let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| *k)
        {
            self.map.remove(&oldest);
        }
        self.map.insert(key, (block.clone(), self.tick));
        Some(block)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

fn cache_key(lang: &str, source: &str, rev: Option<u64>) -> rnote_core::Hash {
    let mut buf = Vec::with_capacity(lang.len() + source.len() + 10);
    buf.extend_from_slice(lang.to_ascii_lowercase().as_bytes());
    buf.push(0);
    buf.extend_from_slice(source.as_bytes());
    if let Some(rev) = rev {
        buf.push(0);
        buf.extend_from_slice(&rev.to_le_bytes());
    }
    rnote_core::hash(&buf)
}

/// The px a block takes: a diagram between 80 and 360, a table of at most ten rows and
/// the rest by line count.
pub fn rendered_height(block: &RenderedBlock) -> f32 {
    match block {
        RenderedBlock::Mermaid(l) => {
            (l.height + 2.0 * MERMAID_PAD).clamp(MERMAID_MIN_H, MERMAID_MAX_H)
        }
        RenderedBlock::Table {
            rows,
            total,
            truncated_vault,
            ..
        } => {
            let shown = rows.len().clamp(1, TABLE_ROWS);
            let foot = if table_foot(rows.len(), *total, *truncated_vault).is_some() {
                FOOT_H
            } else {
                0.0
            };
            HEAD_H + shown as f32 * ROW_H + foot
        }
        RenderedBlock::Typst {
            preview_lines,
            hint,
            ..
        } => {
            let hint_h = if hint.is_some() { TYPST_HINT_H } else { 0.0 };
            preview_lines.len().max(1) as f32 * TYPST_LINE_H + 2.0 * TYPST_PAD + hint_h
        }
        RenderedBlock::Error(_) => ERROR_H,
    }
}

/// The fonts and colors a block draws with, and the size of its element.
pub struct BlockStyle {
    pub id: usize,
    pub width: Pixels,
    pub ui: SharedString,
    pub mono: SharedString,
    pub p: Palette,
}

/// Called with a row's note path and whether the click asked for a split.
pub type OpenRow = Rc<dyn Fn(String, bool, &mut App)>;
/// Called when a click on a diagram, a preview or an error asks to edit the source.
pub type EditSource = Rc<dyn Fn(&mut Window, &mut App)>;

/// The element of `block`: flat, with hairline borders.
pub fn element(
    block: &RenderedBlock,
    st: &BlockStyle,
    open: OpenRow,
    edit: EditSource,
) -> AnyElement {
    let h = px(rendered_height(block));
    let frame = div().id(("rnote-custom-block", st.id)).w(st.width).h(h);
    let frame = match block {
        RenderedBlock::Table { .. } => frame,
        _ => {
            let edit = edit.clone();
            frame.cursor(CursorStyle::IBeam).on_mouse_down(
                MouseButton::Left,
                move |_, window, cx| {
                    edit(window, cx);
                    cx.stop_propagation();
                },
            )
        }
    };
    match block {
        RenderedBlock::Mermaid(l) => mermaid_el(frame, l.clone(), st, h),
        RenderedBlock::Table {
            columns,
            rows,
            total,
            truncated_vault,
        } => {
            let foot = table_foot(rows.len(), *total, *truncated_vault);
            table_el(frame, columns, rows, foot, st, open)
        }
        RenderedBlock::Typst {
            preview_lines,
            hint,
            svg_path,
        } => typst_el(frame, preview_lines, hint.as_deref(), svg_path.as_ref(), st),
        RenderedBlock::Error(msg) => error_el(frame, msg, st),
    }
}

fn small(st: &BlockStyle) -> gpui_kit::Div {
    div()
        .font_family(st.ui.clone())
        .text_size(px(SMALL_PX))
        .text_color(fill(st.p.muted))
}

fn error_el(frame: gpui_kit::Stateful<gpui_kit::Div>, msg: &str, st: &BlockStyle) -> AnyElement {
    let first = msg.lines().next().unwrap_or("");
    frame
        .border_1()
        .border_color(fill(st.p.hairline))
        .px(px(CELL_PAD))
        .flex()
        .items_center()
        .font_family(st.ui.clone())
        .text_size(px(SMALL_PX))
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
            .border_color(fill(st.p.hairline))
            .child(img(path.clone()).max_w(st.width).h_full())
            .into_any_element();
    }
    let body = lines.iter().map(|l| {
        div()
            .h(px(TYPST_LINE_H))
            .whitespace_nowrap()
            .truncate()
            .child(l.clone())
    });
    frame
        .border_l_1()
        .border_color(fill(st.p.hairline))
        .pl(px(CELL_PAD + 2.0))
        .py(px(TYPST_PAD))
        .font_family(st.mono.clone())
        .text_size(px(SMALL_PX))
        .text_color(fill(st.p.ink))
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

fn table_el(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    columns: &[String],
    rows: &[QueryRow],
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
                .child(c.to_uppercase())
        }));
    let body = if rows.is_empty() {
        vec![
            small(st)
                .h(px(ROW_H))
                .flex()
                .items_center()
                .px(px(CELL_PAD))
                .child("No matching notes")
                .into_any_element(),
        ]
    } else {
        rows.iter()
            .take(TABLE_ROWS)
            .enumerate()
            .map(|(i, row)| {
                let (open, path) = (open.clone(), row.path.clone());
                div()
                    .id(("rnote-query-row", st.id * TABLE_ROWS + i))
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .px(px(CELL_PAD))
                    .font_family(st.ui.clone())
                    .text_size(px(SMALL_PX))
                    .text_color(fill(p.ink))
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |d| d.bg(tint(p.ink, 0.04)))
                    .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                        open(path.clone(), e.modifiers.platform, cx);
                        cx.stop_propagation();
                    })
                    .children(
                        row.cells
                            .iter()
                            .map(|c| div().flex_1().min_w(px(0.0)).truncate().child(c.clone())),
                    )
                    .into_any_element()
            })
            .collect()
    };
    let foot = foot.map(|text| {
        small(st)
            .h(px(FOOT_H))
            .flex()
            .items_center()
            .px(px(CELL_PAD))
            .truncate()
            .child(text)
    });
    frame
        .border_t_1()
        .border_b_1()
        .border_color(fill(p.hairline))
        .child(head)
        .children(body)
        .children(foot)
        .into_any_element()
}

/// The footer line of a table that shows `rows_len` rows of `total` matches, or `None`
/// when it shows them all from a vault that was read whole.
fn table_foot(rows_len: usize, total: usize, truncated_vault: Option<usize>) -> Option<String> {
    let shown = rows_len.min(TABLE_ROWS);
    let mut parts = Vec::new();
    if shown < total {
        parts.push(format!("Showing {shown} of {total}"));
    }
    if let Some(n) = truncated_vault {
        parts.push(format!("Only part of the vault's {n} notes was read"));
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
            .text_size(px(SMALL_PX))
            .text_color(fill(p.ink))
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
                        .bg(fill(p.paper))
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
        .border_color(fill(p.hairline))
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
    p: Palette,
) {
    let to = |x: f32, y: f32| [ox + x * scale, oy + y * scale];
    let ink = tint(p.ink, 0.7);
    let muted = fill(p.muted);
    for l in &layout.lifelines {
        let pts = [to(l.x, l.y_start), to(l.x, l.y_end)];
        for d in dashes(&pts, DASH_ON, DASH_OFF) {
            stroke(window, origin, &d, 1.0, tint(p.ink, 0.25));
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

    fn ctx(notes: &[QueryNote], rev: u64) -> BlockContext<'_> {
        BlockContext {
            notes,
            rev,
            truncated: None,
        }
    }

    fn note(path: &str, status: &str) -> QueryNote {
        QueryNote {
            path: path.into(),
            title: path.trim_end_matches(".md").into(),
            props: vec![("status".into(), status.into())],
            tags: vec![],
        }
    }

    struct Counting(Arc<AtomicUsize>, bool);

    impl BlockRenderer for Counting {
        fn lang_matches(&self, lang: &str) -> bool {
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
            assert!(r.matches(lang), "{lang}");
        }
        assert!(!r.matches("rust"));
        assert!(!r.matches(""));
        assert!(r.uses_vault("query") && r.uses_vault("base"));
        assert!(!r.uses_vault("mermaid") && !r.uses_vault("typst"));
        let mut c = BlockCache::default();
        assert!(c.get(&r, "rust", "fn x() {}", &ctx(&[], 0)).is_none());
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
        } = c.get(&r, "query", src, &ctx(&notes, 1)).unwrap()
        else {
            panic!("a table");
        };
        assert_eq!(truncated_vault, None);
        assert_eq!(columns, ["title", "status"]);
        assert_eq!(total, 1);
        assert_eq!(rows[0].path, "A.md");
        assert_eq!(rows[0].cells, ["A", "open"]);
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
            notes: &notes,
            rev: 1,
            truncated: Some(9000),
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
        assert_eq!((rows.len(), total, truncated_vault), (2, 3, Some(9000)));
        assert_eq!(
            table_foot(rows.len(), total, truncated_vault).as_deref(),
            Some("Showing 2 of 3 \u{b7} Only part of the vault's 9000 notes was read")
        );
        assert_eq!(table_foot(3, 3, None), None);
        assert_eq!(
            table_foot(30, 30, None).as_deref(),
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
    fn heights_stay_in_their_bounds() {
        let r = BlockRegistry::builtin();
        let mut c = BlockCache::default();
        let tiny = c
            .get(&r, "mermaid", "flowchart TD\n  A --> B", &ctx(&[], 0))
            .unwrap();
        let h = rendered_height(&tiny);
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
        assert_eq!(rendered_height(&tall), MERMAID_MAX_H);

        let empty = RenderedBlock::Table {
            columns: vec!["title".into()],
            rows: vec![],
            total: 0,
            truncated_vault: None,
        };
        assert_eq!(rendered_height(&empty), HEAD_H + ROW_H);
        let row = |i: usize| QueryRow {
            path: format!("{i}.md"),
            cells: vec![i.to_string()],
        };
        let many = RenderedBlock::Table {
            columns: vec!["title".into()],
            rows: (0..30).map(row).collect(),
            total: 30,
            truncated_vault: None,
        };
        assert_eq!(
            rendered_height(&many),
            HEAD_H + TABLE_ROWS as f32 * ROW_H + FOOT_H
        );
        let typst = RenderedBlock::Typst {
            preview_lines: vec!["a".into(), "b".into()],
            hint: Some("h".into()),
            svg_path: None,
        };
        assert_eq!(
            rendered_height(&typst),
            2.0 * TYPST_LINE_H + 2.0 * TYPST_PAD + TYPST_HINT_H
        );
        assert_eq!(rendered_height(&RenderedBlock::Error("x".into())), ERROR_H);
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
