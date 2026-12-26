//! The `.rboard` pane: a pan and zoom canvas of nodes, edges and pen strokes on flat
//! paper, and the miniature that `![[name.rboard]]` shows in a note.

mod edit;
mod geometry;
mod paint;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::component::input::{
    Input, InputEvent, InputState, Paste, Redo, Textarea, TextareaState, Undo,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ContentMask, Context, CursorStyle, ElementId, Entity, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point, RenderImage, ScrollEvent, Stateful,
    Subscription, Task, Window, canvas, div, img, point, px, transparent_black,
};
use rnote_core::{
    Board, BoardNode, BoardNodeKind, BoardStyle, EdgeRoute, FillStyle, ShapeKind, StrokeStyle,
    board_bounds, import_excalidraw, import_json_canvas, parse_board,
};
use rnote_pdf::{PdfService, PdfTarget, TintMode, parse_pdf_subpath};

use crate::board_markdown;
use crate::board_rough::{parse_color, seed_of};
use crate::editor::blocks::resolve_vault_image;
use crate::editor::custom_blocks::{
    self, BlockCache, BlockConfig, BlockContext, BlockRegistry, BlockStyle, EditSource, OpenRow,
};
use crate::editor::{PeekNote, QueryData, QueryProvider, canvas, image_ext};
use crate::paths::Paths;
use crate::pdf_view::render_image;
use crate::style::{MEDIUM, SCROLL_LINE};
use crate::theme::{Color, Fonts, Look, Skin, fill, tint, window_font};
use crate::workspace::{find_highlight, resolve_vault_pdf};
use edit::{
    add_block_node, add_edge, add_shape, add_stroke, add_text_node, delete_item, duplicate_item,
    edit_text, fillable, group_members, handle_anchor, handle_point, item_origin, move_layer,
    move_node, next_route, node_of, push_node, resize_item, roundable, sel_exists, set_edit_text,
    set_item_origin, set_style, style_of,
};
#[cfg(test)]
use geometry::hit_test;
pub use geometry::{arrow_head, clamp_zoom, screen_to_world, shape_polylines, world_to_screen};
use geometry::{
    edge_geometry, fit_view, hit_test_slop, is_group, is_line, node_at, node_center, norm, shape_of,
};
pub use paint::paint_miniature;
use paint::{
    Pen, box_outline, card_pen, color_of, edge_pen, faded, fill_color, hatch_el, hatch_lines,
    node_outline, over, paint_filled, paint_polyline, paint_styled, paint_world_polylines,
    shape_pen, to_px,
};

pub const ZOOM_MIN: f32 = 0.25;
pub const ZOOM_MAX: f32 = 3.0;
const ZOOM_STEP: f32 = 1.25;
const TOOLBAR_H: f32 = 36.0;
const TOOLBAR_GAP: f32 = 16.0;
/// How long after the last change the board saves, and the wait after a failed save.
const SAVE_PAUSE: Duration = Duration::from_millis(400);
const SAVE_RETRY: Duration = Duration::from_secs(2);
/// A new pen point must be this far (in px) from the last one.
const PEN_GAP: f32 = 2.0;
/// A drag shorter than this (in px) is a click that makes the default size.
const CLICK_SLOP: f32 = 4.0;
/// How far from a line or edge (in px) a click still hits it.
const HIT_SLOP_PX: f32 = 6.0;
const NODE_SIZE: (f32, f32) = (180.0, 90.0);
const SHAPE_SIZE: (f32, f32) = (140.0, 90.0);
const BLOCK_SIZE: (f32, f32) = (360.0, 220.0);
const NODE_PAD: f32 = 8.0;
const NODE_TEXT_PX: f32 = 14.0;
const NODE_BORDER: f32 = 1.0;
const SELECT_BORDER: f32 = 1.5;
const ARROW_HEAD: f32 = 12.0;
/// The points a curved edge is sampled into, besides its first.
const CURVE_STEPS: usize = 20;
const STROKE_MIN_PX: f32 = 1.0;
/// Text smaller than this (in px) is not drawn.
pub(crate) const TEXT_MIN_PX: f32 = 5.0;
/// A block draws its content from this zoom up.
const BLOCK_MIN_ZOOM: f32 = 0.5;
/// The side (in px) of the corner handle that resizes the selected node.
const HANDLE_PX: f32 = 8.0;
const NODE_MIN: (f32, f32) = (40.0, 24.0);
const SHAPE_MIN: (f32, f32) = (16.0, 16.0);
/// The lines of a note a Note node reads.
const NOTE_LINES: usize = 12;
/// The lines of source an unknown block language previews.
const CODE_LINES: usize = 40;
/// Two presses this close in time and place on a block make a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardTool {
    Select,
    Text,
    Block,
    Rect,
    Ellipse,
    Diamond,
    Edge,
    Pen,
}

impl BoardTool {
    const ALL: [BoardTool; 8] = [
        BoardTool::Select,
        BoardTool::Text,
        BoardTool::Block,
        BoardTool::Rect,
        BoardTool::Ellipse,
        BoardTool::Diamond,
        BoardTool::Edge,
        BoardTool::Pen,
    ];

    fn label(self) -> &'static str {
        match self {
            BoardTool::Select => "Select",
            BoardTool::Text => "Text",
            BoardTool::Block => "Block",
            BoardTool::Rect => "Rect",
            BoardTool::Ellipse => "Ellipse",
            BoardTool::Diamond => "Diamond",
            BoardTool::Edge => "Edge",
            BoardTool::Pen => "Pen",
        }
    }

    fn id(self) -> &'static str {
        match self {
            BoardTool::Select => "tool-select",
            BoardTool::Text => "tool-text",
            BoardTool::Block => "tool-block",
            BoardTool::Rect => "tool-rect",
            BoardTool::Ellipse => "tool-ellipse",
            BoardTool::Diamond => "tool-diamond",
            BoardTool::Edge => "tool-edge",
            BoardTool::Pen => "tool-pen",
        }
    }

    fn shape(self) -> Option<ShapeKind> {
        match self {
            BoardTool::Rect => Some(ShapeKind::Rect),
            BoardTool::Ellipse => Some(ShapeKind::Ellipse),
            BoardTool::Diamond => Some(ShapeKind::Diamond),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardSel {
    Node(String),
    Edge(String),
    Stroke(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BoardViewEvent {
    /// The serialized board to write.
    Save(String),
    /// A note, a nested board, a PDF or a table row was opened: a vault path, with
    /// `#subpath` when the node names a heading, block, page or highlight.
    OpenNote(String),
    /// The board could not be saved, and why.
    Error(String),
    /// An image was pasted: store it, then add a file node at `world`.
    PasteImage {
        world: [f32; 2],
        bytes: Vec<u8>,
        ext: String,
    },
    /// Files were dropped or pasted: store them, then add a file node for each at `world`.
    DropFiles {
        world: [f32; 2],
        paths: Vec<PathBuf>,
    },
}

/// What a board reads besides its own file: the vault, to draw the notes, boards, images
/// and `query` blocks its nodes show.
#[derive(Clone, Default)]
pub struct BoardContext {
    pub vault_root: Option<PathBuf>,
    /// The vault path of the board, which images resolve against.
    pub path: String,
    /// Gives the text of the note or board that a vault path names, when it is loaded.
    pub peek: Option<PeekNote>,
    pub query: Option<QueryProvider>,
    /// Changes whenever the vault's files or loaded notes change: the views redraw the
    /// notes and boards they show only when it moves.
    pub vault_rev: u64,
    /// Draws the thumbnails of the PDF cards; with none they show the file name.
    pub pdf: Option<PdfService>,
    /// The blocks of the vault's config that block nodes can name.
    pub blocks: BlockConfig,
}

enum Drag {
    Pan {
        mouse: [f32; 2],
        pan: [f32; 2],
    },
    Move {
        sel: BoardSel,
        start: [f32; 2],
        origin: [f32; 2],
        moved: bool,
        /// The nodes that move with a group, fixed when the drag starts.
        with: HashSet<String>,
    },
    Draw {
        tool: BoardTool,
        start: [f32; 2],
        cur: [f32; 2],
    },
    Connect {
        from: String,
        cur: [f32; 2],
    },
    Pen {
        points: Vec<[f32; 2]>,
    },
    Resize {
        sel: BoardSel,
        moved: bool,
    },
}

/// The one inline field over a node: the text of a Text node, the label of a Shape or the
/// source of a Block.
struct Edit {
    node: String,
    state: Entity<TextareaState>,
    /// A Shape label has one line: Enter keeps it.
    single_line: bool,
    /// The field changed since it opened.
    dirty: bool,
    /// The board as it was when the field opened: the undo step of what is typed.
    before: Board,
    _blur: Subscription,
}

/// The radius of a rounded card or rectangle, in board units.
const CORNER_RADIUS: f32 = 10.0;
/// The share of its color that a solid fill shows.
const SOLID_FILL_ALPHA: f32 = 0.18;
const HATCH_FILL_ALPHA: f32 = 0.35;
const HATCH_PX: f32 = 1.0;
/// The colors of the Stroke and Fill swatches in the style panel.
const SWATCHES: [&str; 6] = [
    "#e03131", "#e8590c", "#2f9e44", "#1971c2", "#7048e8", "#868e96",
];
const WIDTHS: [(&str, f32); 3] = [("S", 1.0), ("M", 2.0), ("L", 4.0)];
const OPACITIES: [(&str, Option<f32>); 4] = [
    ("25%", Some(0.25)),
    ("50%", Some(0.5)),
    ("75%", Some(0.75)),
    ("100%", None),
];
const SWATCH_PX: f32 = 18.0;
const PANEL_W: f32 = 216.0;
const PANEL_MARGIN: f32 = 12.0;
const PANEL_PAD: f32 = 12.0;
const PANEL_GAP: f32 = 10.0;
const COLOR_HINT: &str = "#hex, rgb(), hsl()";
/// The most snapshots that undo keeps.
const UNDO_DEPTH: usize = 64;
/// The default size of a file node that a paste or drop makes.
const FILE_SIZE: (f32, f32) = (280.0, 200.0);

const PDF_THUMBS: usize = 32;
const PDF_PAGE_SCALE: f32 = 1.5;
pub(crate) const PDF_CROP_SCALE: f32 = 2.0;
/// The room kept around a highlight on its card, as a fraction of the page.
const PDF_CROP_MARGIN: f32 = 0.04;
/// How far each of several dropped files sits from the one before, in board units.
pub const DROP_STEP: f32 = 32.0;

/// One change that the style panel makes to the picked item.
#[derive(Debug, Clone, PartialEq)]
enum StyleEdit {
    Stroke(Option<String>),
    Fill(Option<String>),
    FillStyle(FillStyle),
    Width(Option<f32>),
    Line(StrokeStyle),
    Roughness(u8),
    Rounded(bool),
    Opacity(Option<f32>),
    Route(EdgeRoute),
}

/// The two color fields of the style panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorSlot {
    Stroke,
    Fill,
}

impl ColorSlot {
    fn value(self, style: &BoardStyle) -> Option<&String> {
        match self {
            ColorSlot::Stroke => style.stroke.as_ref(),
            ColorSlot::Fill => style.fill.as_ref(),
        }
    }

    fn edit(self, color: Option<String>) -> StyleEdit {
        match self {
            ColorSlot::Stroke => StyleEdit::Stroke(color),
            ColorSlot::Fill => StyleEdit::Fill(color),
        }
    }
}

/// A color field of the style panel. `typed` is set while the text came from the user
/// and has not been applied yet; `sel` is the item the field showed before, which the
/// typed color goes to even when a press has moved the pick since.
struct ColorInput {
    state: Entity<InputState>,
    typed: bool,
    sel: Option<BoardSel>,
    _events: Subscription,
}

struct ColorInputs {
    stroke: ColorInput,
    fill: ColorInput,
}

impl ColorInputs {
    fn slot(&self, slot: ColorSlot) -> &ColorInput {
        match slot {
            ColorSlot::Stroke => &self.stroke,
            ColorSlot::Fill => &self.fill,
        }
    }

    fn slot_mut(&mut self, slot: ColorSlot) -> &mut ColorInput {
        match slot {
            ColorSlot::Stroke => &mut self.stroke,
            ColorSlot::Fill => &mut self.fill,
        }
    }
}

/// Where a node goes in the paint order, which is its order in the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Back,
    Backward,
    Forward,
    Front,
}

fn preset_color(c: &str) -> Option<Color> {
    let hex = match c {
        "1" => 0xD64545,
        "2" => 0xD9822B,
        "3" => 0xB8962E,
        "4" => 0x1F7A63,
        "5" => 0x2F5BB7,
        "6" => 0x6943C9,
        _ => return Color::parse(c),
    };
    Some(Color(hex))
}

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// A heading's level and text, when `line` is one.
fn heading_of(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    let rest = line[hashes..].strip_prefix(' ')?;
    (1..=6)
        .contains(&hashes)
        .then(|| (hashes, rest.trim().trim_end_matches('#').trim()))
}

fn block_lines(body: &str, lines: &[&str], id: &str) -> Option<Vec<String>> {
    let marker = format!("^{id}");
    let marked = |l: &str| {
        let t = l.trim_end();
        t.strip_suffix(marker.as_str())
            .is_some_and(|head| head.is_empty() || head.ends_with(' '))
    };
    let at = lines.iter().position(|l| marked(l))?;
    let mut start = at;
    while start > 0 && !lines[start - 1].trim().is_empty() {
        start -= 1;
    }
    if start == at && lines[at].trim() == marker {
        let note = rnote_core::parse(body);
        let (_, index) = note.block_ids.iter().find(|(name, _)| name == id)?;
        let block = &body[note.blocks.get(*index)?.range.clone()];
        return Some(
            block
                .lines()
                .map(str::trim_end)
                .filter(|line| !line.is_empty())
                .take(NOTE_LINES)
                .map(String::from)
                .collect(),
        );
    }
    let out = lines[start..=at]
        .iter()
        .map(|l| {
            let t = l.trim_end();
            t.strip_suffix(marker.as_str()).unwrap_or(t).trim_end()
        })
        .filter(|l| !l.trim().is_empty())
        .map(String::from)
        .collect();
    Some(out)
}

fn heading_lines(lines: &[&str], heading: &str) -> Option<Vec<String>> {
    let key = crate::editor::subpath_key(heading);
    let (at, level) = lines.iter().enumerate().find_map(|(i, l)| {
        let (level, text) = heading_of(l)?;
        (crate::editor::subpath_key(text) == key).then_some((i, level))
    })?;
    let out = lines[at + 1..]
        .iter()
        .take_while(|l| heading_of(l).is_none_or(|(lv, _)| lv > level))
        .filter(|l| !l.trim().is_empty())
        .take(NOTE_LINES)
        .map(|l| l.trim_end().to_string())
        .collect();
    Some(out)
}

/// The lines a Note node shows from `text`: the block with a `#^id` subpath, the lines under
/// a `#Heading`, else the first lines.
fn note_excerpt(text: &str, subpath: Option<&str>) -> Vec<String> {
    let filtered = rnote_core::without_secret_parts(text);
    let text = filtered.as_ref();
    let body = rnote_core::strip_front_matter(text);
    let lines: Vec<&str> = body.lines().collect();
    let picked = subpath.and_then(|s| match s.strip_prefix("#^") {
        Some(id) => block_lines(body, &lines, id),
        None => heading_lines(&lines, s.strip_prefix('#')?),
    });
    let mut out = picked.unwrap_or_else(|| {
        lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.trim_end().to_string())
            .collect()
    });
    out.truncate(NOTE_LINES);
    out
}

/// True when `line` is a `# Title` heading that repeats the card's `title`.
fn is_title_line(line: &str, title: &str) -> bool {
    heading_of(line).is_some_and(|(level, text)| level == 1 && text.eq_ignore_ascii_case(title))
}

/// The target a double click on a Note node opens: its path and `#subpath`.
fn note_target(path: &str, subpath: Option<&str>) -> String {
    match subpath {
        Some(s) if s.starts_with('#') => format!("{path}{s}"),
        Some(s) if !s.is_empty() => format!("{path}#{s}"),
        _ => path.to_string(),
    }
}

/// The PDF path and the `#` subpath of a File node's path, when it names a PDF.
fn pdf_card(path: &str) -> Option<(&str, Option<&str>)> {
    let (base, sub) = match path.split_once('#') {
        Some((base, sub)) => (base, Some(sub)),
        None => (path, None),
    };
    rnote_pdf::is_pdf_path(base).then_some((base, sub))
}

fn pdf_caption(base: &str, sub: Option<&str>, missing: bool) -> String {
    let name = base.rsplit('/').next().unwrap_or(base);
    let at = match sub.and_then(parse_pdf_subpath) {
        Some(PdfTarget::Highlight(id)) if missing => format!("#{id} not found"),
        Some(PdfTarget::Highlight(id)) => format!("#{id}"),
        Some(PdfTarget::Page(page)) => format!("p. {page}"),
        None => "p. 1".to_string(),
    };
    format!("{name} \u{b7} {at}")
}

pub(crate) fn card_tint(cx: &App) -> TintMode {
    if cx.try_global::<Look>().is_some_and(Look::is_dark) {
        TintMode::Tint
    } else {
        TintMode::Paper
    }
}

/// The `[x, y, w, h]` that holds all of `rects` and the margin, inside the page.
pub(crate) fn crop_around(rects: &[[f32; 4]]) -> Option<[f32; 4]> {
    let [x0, y0, x1, y1] = rects
        .iter()
        .map(|&[x, y, w, h]| [x, y, x + w, y + h])
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })?;
    let (x0, y0) = (
        (x0 - PDF_CROP_MARGIN).clamp(0.0, 1.0),
        (y0 - PDF_CROP_MARGIN).clamp(0.0, 1.0),
    );
    let (x1, y1) = (
        (x1 + PDF_CROP_MARGIN).clamp(0.0, 1.0),
        (y1 + PDF_CROP_MARGIN).clamp(0.0, 1.0),
    );
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

/// Finds the file, page and crop that `card` names in the vault `root`. A highlight that
/// is not in the sidecar shows page 1.
fn plan_shot(root: &Path, card: &str) -> Result<PdfShot, String> {
    let (base, sub) = pdf_card(card).ok_or_else(|| format!("not a PDF: {card}"))?;
    let file = resolve_vault_pdf(root, base)?;
    let modified = file.metadata().and_then(|m| m.modified()).ok();
    let (mut page, mut crop, mut missing) = (1, None, false);
    match sub.and_then(parse_pdf_subpath) {
        Some(PdfTarget::Page(n)) => page = n,
        Some(PdfTarget::Highlight(id)) => {
            let found = find_highlight(root, base, &id)
                .and_then(|h| Some((h.page, crop_around(&h.rects)?)));
            match found {
                Some((n, rect)) => (page, crop) = (n, Some(rect)),
                None => missing = true,
            }
        }
        None => {}
    }
    Ok(PdfShot {
        file,
        modified,
        page,
        crop,
        missing,
    })
}

/// Renders what `card` names, or nothing when that is still `seen`. Blocks on the PDF
/// workers.
fn draw_card(
    service: &PdfService,
    root: &Path,
    card: &str,
    tint: TintMode,
    seen: Option<PdfShot>,
) -> Drawn {
    let Ok(shot) = plan_shot(root, card) else {
        return Some((None, None));
    };
    if seen.as_ref() == Some(&shot) {
        return None;
    }
    let image = match shot.crop {
        Some(rect) => service
            .render_crop(&shot.file, shot.page, rect, PDF_CROP_SCALE, tint)
            .and_then(|page| render_image(&page)),
        None => service
            .render_page(&shot.file, shot.page, PDF_PAGE_SCALE, tint)
            .and_then(|page| render_image(&page)),
    };
    Some((Some(shot), image.ok()))
}

/// The first free `Untitled.rboard`, `Untitled 2.rboard`, ... in the vault root.
pub fn untitled_board(paths: &Paths) -> String {
    free_board_name(paths, "Untitled")
}

fn free_board_name(paths: &Paths, base: &str) -> String {
    let taken = |name: &str| {
        paths
            .iter()
            .any(|p| !p.contains('/') && p.eq_ignore_ascii_case(name))
    };
    let first = format!("{base}.rboard");
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|n| format!("{base} {n}.rboard"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

/// The vault path of the board an import of `file_name` makes, in the vault root.
pub fn import_board_path(paths: &Paths, file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    let stem = [".excalidraw.md", ".excalidraw", ".canvas"]
        .iter()
        .find(|ext| lower.ends_with(*ext))
        .map_or_else(
            || file_name.rsplit_once('.').map_or(file_name, |(s, _)| s),
            |ext| &file_name[..file_name.len() - ext.len()],
        );
    let stem = stem.replace('/', "-");
    let stem = if stem.trim().is_empty() || stem.starts_with('.') {
        "Imported".to_string()
    } else {
        stem
    };
    free_board_name(paths, &stem)
}

/// Converts the text of a `.canvas`, `.excalidraw` or `.excalidraw.md` file into a board.
pub fn import_board(file_name: &str, src: &str) -> Result<Board, String> {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".canvas") {
        import_json_canvas(src)
    } else if lower.ends_with(".excalidraw") || lower.ends_with(".excalidraw.md") {
        import_excalidraw(src)
    } else {
        Err(format!("{file_name} is not a canvas or Excalidraw file"))
    }
}

/// Counts presses that arrive close together, for a press that a block's element takes
/// and forwards without a click count.
#[derive(Default)]
struct Presses {
    last: Option<(Instant, Point<Pixels>, usize)>,
}

impl Presses {
    fn next(&mut self, at: Point<Pixels>) -> usize {
        let now = Instant::now();
        let count = match self.last {
            Some((t, p, n))
                if now.duration_since(t) <= DOUBLE_CLICK
                    && (p.x - at.x).abs().as_f32() + (p.y - at.y).abs().as_f32() <= CLICK_SLOP =>
            {
                n + 1
            }
            _ => 1,
        };
        self.last = Some((now, at, count));
        count
    }
}

/// A Note node's path and subpath.
type ExcerptKey = (String, Option<String>);

/// A File node's path as written, and the tint it is drawn with.
type ThumbKey = (String, TintMode);

/// What a PDF card draws: compared to tell when its thumbnail is out of date.
#[derive(Clone, PartialEq)]
struct PdfShot {
    file: PathBuf,
    modified: Option<SystemTime>,
    page: usize,
    /// `[x, y, w, h]` of the highlight, as fractions of the page.
    crop: Option<[f32; 4]>,
    /// The card names a highlight that the sidecar does not have.
    missing: bool,
}

#[derive(Clone)]
enum PdfFace {
    Loading,
    Shown(Arc<RenderImage>),
    Failed,
}

struct PdfThumb {
    face: PdfFace,
    /// What `face` was drawn from; `None` before the first answer and after a bad path.
    shot: Option<PdfShot>,
    busy: bool,
    /// The number of the last render asked for, so an older answer is dropped.
    ask: u64,
    /// The `vault_rev` it was last asked at.
    rev: u64,
    /// The last frame with a card of it on screen.
    used: u64,
}

impl PdfThumb {
    /// The face to show, and whether the card's highlight is missing.
    fn answer(&self) -> (PdfFace, bool) {
        let missing = self.shot.as_ref().is_some_and(|s| s.missing);
        (self.face.clone(), missing)
    }
}

/// What a render found and drew; `None` when nothing changed since the last one.
type Drawn = Option<(Option<PdfShot>, Option<Arc<RenderImage>>)>;

pub struct BoardView {
    board: Board,
    /// Why the file cannot be shown; the file is never written while this is set.
    error: Option<String>,
    pan: [f32; 2],
    zoom: f32,
    tool: BoardTool,
    selected: Option<BoardSel>,
    drag: Option<Drag>,
    /// The inline field over a node.
    edit: Option<Edit>,
    focus: FocusHandle,
    origin: Point<Pixels>,
    viewport: [f32; 2],
    fitted: bool,
    /// Edits not yet sent to save.
    pending: bool,
    /// A save was sent and has not answered.
    inflight: bool,
    /// The hash of the board on disk, as far as this view knows.
    base: String,
    /// The text last sent to save or read from disk.
    last_text: String,
    save_task: Option<Task<()>>,
    /// The disk text and hash of a file that changed under unsaved edits. Autosave
    /// waits until the user picks a side.
    conflict: Option<(String, String)>,
    /// A save cannot go on its own: the board failed to serialize or the file is gone.
    stopped: bool,
    ctx: BoardContext,
    registry: BlockRegistry,
    block_cache: BlockCache,
    /// The lines each Note node shows, by path and subpath; `None` when the note is not
    /// loaded. Cleared when the context is set.
    excerpts: HashMap<ExcerptKey, Option<Rc<Vec<String>>>>,
    /// The boards that Board nodes show, one level deep: they do not nest further.
    nested: HashMap<String, Option<Rc<Board>>>,
    images: HashMap<String, Option<PathBuf>>,
    /// The thumbnails of the PDF cards, at most `PDF_THUMBS`.
    thumbs: HashMap<ThumbKey, PdfThumb>,
    thumb_asks: u64,
    frame: u64,
    fonts: Fonts,
    presses: Presses,
    /// The boards before each edit, newest last, and the boards that undo took off.
    undo: Vec<Board>,
    redo: Vec<Board>,
    /// The color fields of the style panel, made on the first frame that shows it.
    colors: Option<ColorInputs>,
}

impl EventEmitter<BoardViewEvent> for BoardView {}

impl Focusable for BoardView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BoardView {
    pub fn new(text: &str, hash: &str, cx: &mut Context<Self>) -> Self {
        let (board, error) = match parse_board(text) {
            Ok(b) => (b, None),
            Err(e) => (Board::default(), Some(e)),
        };
        // A window that changes vaults drops its boards without a call to `release_images`.
        cx.on_release(Self::drop_thumbs).detach();
        BoardView {
            board,
            error,
            pan: [0.0, 0.0],
            zoom: 1.0,
            tool: BoardTool::Select,
            selected: None,
            drag: None,
            edit: None,
            focus: cx.focus_handle(),
            origin: point(px(0.0), px(0.0)),
            viewport: [0.0, 0.0],
            fitted: false,
            pending: false,
            inflight: false,
            base: hash.to_string(),
            last_text: text.to_string(),
            save_task: None,
            conflict: None,
            stopped: false,
            ctx: BoardContext::default(),
            registry: BlockRegistry::builtin(),
            block_cache: BlockCache::default(),
            excerpts: HashMap::new(),
            nested: HashMap::new(),
            images: HashMap::new(),
            thumbs: HashMap::new(),
            thumb_asks: 0,
            frame: 0,
            fonts: Look::default().fonts,
            presses: Presses::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            colors: None,
        }
    }

    /// Tells the view where its vault is and how to read the notes, boards, images and
    /// `query` blocks of its nodes. The next frame draws them.
    pub fn set_context(&mut self, ctx: BoardContext, cx: &mut Context<Self>) {
        let vault_changed = self.ctx.vault_root != ctx.vault_root;
        let moved = vault_changed || self.ctx.path != ctx.path;
        if moved {
            self.images.clear();
        }
        if vault_changed {
            self.drop_thumbs(cx);
        }
        if moved || self.ctx.vault_rev != ctx.vault_rev {
            self.excerpts.clear();
            self.nested.clear();
        }
        self.ctx = ctx;
    }

    /// Drops snapshots even when a hidden board will not draw again after sealing.
    pub(crate) fn forget_previews(&mut self) {
        self.ctx.peek = None;
        self.ctx.query = None;
        self.excerpts.clear();
        self.block_cache = BlockCache::default();
    }

    /// Drops every PDF thumbnail from the GPU, before the view goes away.
    pub fn release_images(&mut self, cx: &mut Context<Self>) {
        self.drop_thumbs(cx);
    }

    fn drop_thumbs(&mut self, cx: &mut App) {
        for (_, thumb) in self.thumbs.drain() {
            if let PdfFace::Shown(image) = thumb.face {
                cx.drop_image(image, None);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn thumb_count(&self) -> usize {
        self.thumbs.len()
    }

    /// The vault paths of the notes and boards that this board's nodes show, once each.
    pub fn referenced_paths(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.board
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                BoardNodeKind::Note { path, .. } | BoardNodeKind::Board { path } => {
                    Some(path.clone())
                }
                _ => None,
            })
            .filter(|p| seen.insert(p.clone()))
            .collect()
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    #[cfg(test)]
    pub fn node_count(&self) -> usize {
        self.board.nodes.len()
    }

    /// True when the workspace gave the view its vault root, note reader and query source.
    #[cfg(test)]
    pub fn context_is_wired(&self) -> bool {
        self.ctx.vault_root.is_some() && self.ctx.peek.is_some() && self.ctx.query.is_some()
    }

    /// The lines that a Note node of `path` and `subpath` drew in the last frame.
    #[cfg(test)]
    pub fn drawn_note_lines(&self, path: &str, subpath: Option<&str>) -> Option<Vec<String>> {
        let key = (path.to_string(), subpath.map(String::from));
        self.excerpts.get(&key)?.as_deref().cloned()
    }

    /// Draws a rect, as a user's edit does.
    #[cfg(test)]
    pub fn edit_for_test(&mut self, cx: &mut Context<Self>) {
        self.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx);
    }

    /// True while an edit is unsaved, or an inline/color field holds text not yet in the board.
    pub fn is_dirty(&self) -> bool {
        self.pending
            || self.inflight
            || match &self.drag {
                Some(Drag::Move { moved, .. } | Drag::Resize { moved, .. }) => *moved,
                Some(Drag::Pen { points }) => points.len() >= 2,
                Some(Drag::Draw { .. } | Drag::Connect { .. }) => true,
                _ => false,
            }
            || self.edit.as_ref().is_some_and(|e| e.dirty)
            || self
                .colors
                .as_ref()
                .is_some_and(|c| c.stroke.typed || c.fill.typed)
    }

    /// True while an edit can still reach the disk without the user.
    pub fn is_saving(&self) -> bool {
        self.is_dirty() && !self.has_conflict() && !self.stopped && self.error.is_none()
    }

    pub fn has_conflict(&self) -> bool {
        self.conflict.is_some()
    }

    /// The board as it would be saved.
    pub fn text(&self) -> String {
        rnote_core::serialize_board(&self.board).unwrap_or_default()
    }

    /// The text of the board file changed on disk.
    pub fn disk_changed(&mut self, text: &str, hash: &str, cx: &mut Context<Self>) {
        if hash == self.base {
            if self.has_conflict() {
                self.resume(cx);
            }
            return;
        }
        if !self.has_conflict() && text == self.last_text {
            self.base = hash.to_string();
            return;
        }
        if self.is_dirty() || self.has_conflict() {
            self.hold(text, hash, cx);
            return;
        }
        self.base = hash.to_string();
        self.adopt(text);
        cx.notify();
    }

    /// Shows the board of `text`, which is now on disk.
    fn adopt(&mut self, text: &str) {
        match parse_board(text) {
            Ok(b) => {
                self.board = b;
                self.error = None;
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|s| !sel_exists(&self.board, s))
                {
                    self.selected = None;
                }
                self.edit = None;
                self.drag = None;
                if let Some(c) = self.colors.as_mut() {
                    c.stroke.typed = false;
                    c.fill.typed = false;
                }
                self.undo.clear();
                self.redo.clear();
            }
            Err(e) => self.error = Some(e),
        }
        self.last_text = text.to_string();
    }

    /// Keeps `before`, the board as it was ahead of an edit, as one undo step.
    fn remember(&mut self, before: Board) {
        if self.undo.len() == UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
    }

    /// Runs an edit of the board and keeps one undo step when it changed something.
    fn record(&mut self, edit: impl FnOnce(&mut Board) -> bool) -> bool {
        let before = self.board.clone();
        let changed = edit(&mut self.board);
        if changed {
            self.remember(before);
        }
        changed
    }

    fn step_history(&mut self, back: bool, cx: &mut Context<Self>) {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(board) = from.pop() else {
            return;
        };
        to.push(std::mem::replace(&mut self.board, board));
        if self
            .selected
            .as_ref()
            .is_some_and(|s| !sel_exists(&self.board, s))
        {
            self.selected = None;
        }
        self.mark_dirty(cx);
    }

    /// Puts the board back as it was before the last edit.
    fn undo(&mut self, cx: &mut Context<Self>) {
        self.step_history(true, cx);
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        self.step_history(false, cx);
    }

    /// Keeps the edits here and the disk text apart, and stops autosave until the user picks.
    fn hold(&mut self, text: &str, hash: &str, cx: &mut Context<Self>) {
        self.conflict = Some((text.to_string(), hash.to_string()));
        self.save_task = None;
        cx.notify();
    }

    pub fn saved(&mut self, hash: String, cx: &mut Context<Self>) {
        self.base = hash.clone();
        self.inflight = false;
        if self.conflict.as_ref().is_some_and(|(_, h)| *h == hash) {
            self.conflict = None;
        }
        if self.pending && self.conflict.is_none() {
            self.schedule_save(SAVE_PAUSE, cx);
        }
        cx.notify();
    }

    /// The board moved or its conflict went away.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if self.stopped || self.has_conflict() {
            self.stopped = false;
            self.conflict = None;
            if self.pending && !self.inflight {
                self.schedule_save(SAVE_PAUSE, cx);
            }
            cx.notify();
        }
    }

    /// The file changed under the save: its text and hash on disk now. The edits here
    /// stay until the user picks a side.
    pub fn conflict(&mut self, text: &str, hash: &str, cx: &mut Context<Self>) {
        self.inflight = false;
        self.pending = true;
        if !self.has_conflict() && text == self.last_text {
            self.base = hash.to_string();
            self.schedule_save(SAVE_PAUSE, cx);
            return;
        }
        self.hold(text, hash, cx);
    }

    pub fn save_failed(&mut self, retry: bool, cx: &mut Context<Self>) {
        self.inflight = false;
        self.pending = true;
        if !retry {
            self.stopped = true;
            self.save_task = None;
        } else if self.conflict.is_none() {
            self.schedule_save(SAVE_RETRY, cx);
        }
    }

    /// Saves the edits here over the file on disk.
    fn keep_yours(&mut self, cx: &mut Context<Self>) {
        let Some((_, hash)) = self.conflict.take() else {
            return;
        };
        self.base = hash;
        self.pending = true;
        self.flush(cx);
        cx.notify();
    }

    /// Drops the edits here for the file on disk.
    fn reload_disk(&mut self, cx: &mut Context<Self>) {
        let Some((text, hash)) = self.conflict.take() else {
            return;
        };
        if let Err(e) = rnote_core::parse_board(&text) {
            self.conflict = Some((text, hash));
            cx.emit(BoardViewEvent::Error(format!("Cannot reload board: {e}")));
            cx.notify();
            return;
        }
        self.base = hash;
        self.pending = false;
        self.stopped = false;
        self.save_task = None;
        self.adopt(&text);
        cx.notify();
    }

    fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        if self.error.is_some() {
            return;
        }
        self.pending = true;
        self.stopped = false;
        if self.conflict.is_none() {
            self.schedule_save(SAVE_PAUSE, cx);
        }
        cx.notify();
    }

    fn schedule_save(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| this.write(cx));
        }));
    }

    /// Closes the inline field and pending color fields into the board, then saves at once.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        self.finish_drag(None, cx);
        self.commit_edit(cx);
        self.commit_color(ColorSlot::Stroke, cx);
        self.commit_color(ColorSlot::Fill, cx);
        self.write(cx);
    }

    /// Sends the board to save, unless a save waits for its answer or the user must
    /// pick between the edits and the disk first. An open field stays open.
    fn write(&mut self, cx: &mut Context<Self>) {
        if !self.pending || self.inflight || self.error.is_some() || self.conflict.is_some() {
            return;
        }
        // A board that cannot serialize (a bad number) is not written, and stays pending.
        let text = match rnote_core::serialize_board(&self.board) {
            Ok(t) => t,
            Err(e) => {
                self.stopped = true;
                cx.emit(BoardViewEvent::Error(format!("Cannot save the board: {e}")));
                return;
            }
        };
        self.pending = false;
        self.stopped = false;
        self.inflight = true;
        self.last_text = text.clone();
        cx.emit(BoardViewEvent::Save(text));
    }

    fn local(&self, p: Point<Pixels>) -> [f32; 2] {
        [
            (p.x - self.origin.x).as_f32(),
            (p.y - self.origin.y).as_f32(),
        ]
    }

    fn world_at(&self, p: Point<Pixels>) -> [f32; 2] {
        screen_to_world(self.pan, self.zoom, self.local(p))
    }

    /// The resize handle of the selected node, in canvas px.
    fn handle_corner(&self) -> Option<[f32; 2]> {
        let c = handle_point(&self.board, self.selected.as_ref()?)?;
        Some(world_to_screen(self.pan, self.zoom, c))
    }

    /// The selected node when the canvas point `local` is on its resize handle.
    fn handle_hit(&self, local: [f32; 2]) -> Option<BoardSel> {
        let c = self.handle_corner()?;
        let reach = HANDLE_PX / 2.0 + 2.0;
        ((local[0] - c[0]).abs() <= reach && (local[1] - c[1]).abs() <= reach)
            .then(|| self.selected.clone())
            .flatten()
    }

    fn zoom_at(&mut self, at: [f32; 2], zoom: f32) {
        let zoom = clamp_zoom(zoom);
        let world = screen_to_world(self.pan, self.zoom, at);
        self.pan = [at[0] - world[0] * zoom, at[1] - world[1] * zoom];
        self.zoom = zoom;
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let center = [self.viewport[0] / 2.0, self.viewport[1] / 2.0];
        self.zoom_at(center, self.zoom * factor);
        cx.notify();
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        let (pan, zoom) = fit_view(&self.board, self.viewport[0], self.viewport[1]);
        self.pan = pan;
        self.zoom = zoom;
        cx.notify();
    }

    fn set_viewport(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.origin = bounds.origin;
        let size = [bounds.size.width.as_f32(), bounds.size.height.as_f32()];
        let resized =
            (size[0] - self.viewport[0]).abs() > 0.5 || (size[1] - self.viewport[1]).abs() > 0.5;
        self.viewport = size;
        if !self.fitted && size[0] > 0.0 && size[1] > 0.0 {
            self.fitted = true;
            if board_bounds(&self.board).is_some() {
                self.fit(cx);
                return;
            }
        }
        if resized {
            cx.notify();
        }
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(sel) = self.selected.take()
            && self.record(|b| delete_item(b, &sel))
        {
            self.edit = None;
            self.mark_dirty(cx);
        }
        cx.notify();
    }

    /// Changes the style of the picked item.
    fn apply_style(&mut self, edit: StyleEdit, cx: &mut Context<Self>) {
        let sel = self.selected.clone();
        self.apply_style_to(sel, edit, cx);
    }

    fn apply_style_to(&mut self, sel: Option<BoardSel>, edit: StyleEdit, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        let Some(sel) = sel else {
            return;
        };
        if self.record(|b| set_style(b, &sel, edit)) {
            self.mark_dirty(cx);
        }
    }

    /// A style change from a press on the panel. The board takes the keyboard back, so
    /// the color fields show the new value.
    fn apply_panel_style(&mut self, edit: StyleEdit, window: &mut Window, cx: &mut Context<Self>) {
        let slot = match edit {
            StyleEdit::Stroke(_) => Some(ColorSlot::Stroke),
            StyleEdit::Fill(_) => Some(ColorSlot::Fill),
            _ => None,
        };
        if let (Some(slot), Some(colors)) = (slot, self.colors.as_mut()) {
            colors.slot_mut(slot).typed = false;
        }
        window.focus(&self.focus, cx);
        self.apply_style(edit, cx);
    }

    fn color_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.colors.as_ref().is_some_and(|c| {
            [&c.stroke, &c.fill]
                .iter()
                .any(|i| i.state.focus_handle(cx).is_focused(window))
        })
    }

    fn ensure_color_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.colors.is_some() {
            return;
        }
        let make = |slot: ColorSlot, window: &mut Window, cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(COLOR_HINT));
            let events = cx.subscribe_in(
                &state,
                window,
                move |this, _, ev: &InputEvent, window, cx| {
                    this.on_color_event(slot, ev, window, cx)
                },
            );
            ColorInput {
                state,
                typed: false,
                sel: None,
                _events: events,
            }
        };
        self.colors = Some(ColorInputs {
            stroke: make(ColorSlot::Stroke, window, cx),
            fill: make(ColorSlot::Fill, window, cx),
        });
    }

    /// Shows the picked item's colors in the fields. A field with text that waits to be
    /// applied, and a field the user is in, keep their text.
    fn sync_colors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(colors) = self.colors.as_mut() else {
            return;
        };
        let style = self
            .selected
            .as_ref()
            .and_then(|s| style_of(&self.board, s));
        for slot in [ColorSlot::Stroke, ColorSlot::Fill] {
            let input = colors.slot_mut(slot);
            if input.typed {
                continue;
            }
            input.sel = self.selected.clone();
            let want = style
                .and_then(|s| slot.value(s))
                .cloned()
                .unwrap_or_default();
            let state = &input.state;
            if state.focus_handle(cx).is_focused(window) || state.read(cx).value().as_ref() == want
            {
                continue;
            }
            state.update(cx, |s, cx| s.set_value(want, window, cx));
        }
    }

    fn on_color_event(
        &mut self,
        slot: ColorSlot,
        ev: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            InputEvent::Change => {
                if let Some(colors) = self.colors.as_mut() {
                    let input = colors.slot_mut(slot);
                    if input.state.focus_handle(cx).is_focused(window) {
                        input.typed = true;
                    }
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                self.commit_color(slot, cx);
                window.focus(&self.focus, cx);
            }
            InputEvent::Blur => self.commit_color(slot, cx),
            InputEvent::Focus => {}
        }
    }

    /// Applies the text that the user typed in a color field: nothing clears the color,
    /// a color applies and anything else is dropped, which the next frame replaces with
    /// the current value.
    fn commit_color(&mut self, slot: ColorSlot, cx: &mut Context<Self>) {
        let Some(colors) = self.colors.as_mut() else {
            return;
        };
        let input = colors.slot_mut(slot);
        if !std::mem::take(&mut input.typed) {
            return;
        }
        let text = input.state.read(cx).value().trim().to_string();
        let sel = input.sel.clone();
        if text.is_empty() {
            self.apply_style_to(sel, slot.edit(None), cx);
        } else if parse_color(&text).is_some() {
            self.apply_style_to(sel, slot.edit(Some(text)), cx);
        }
        cx.notify();
    }

    /// Moves the picked node in the paint order.
    fn set_layer(&mut self, to: Layer, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        let Some(BoardSel::Node(id)) = self.selected.clone() else {
            return;
        };
        if self.record(|b| move_layer(b, &id, to)) {
            self.mark_dirty(cx);
        }
    }

    /// Copies the picked node or stroke, shifted, and picks the copy.
    fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        let Some(sel) = self.selected.clone() else {
            return;
        };
        let mut copy = None;
        if self.record(|b| {
            copy = duplicate_item(b, &sel);
            copy.is_some()
        }) {
            self.selected = copy;
            self.mark_dirty(cx);
        }
    }

    /// Adds a file node for the vault file `path`, centered on `world`, and picks it.
    /// Gives its id, or nothing when the board cannot be edited.
    pub fn add_file_node(
        &mut self,
        path: String,
        world: [f32; 2],
        cx: &mut Context<Self>,
    ) -> String {
        if self.error.is_some() {
            return String::new();
        }
        self.commit_edit(cx);
        let (w, h) = FILE_SIZE;
        let rect = [world[0] - w / 2.0, world[1] - h / 2.0, w, h];
        self.images.remove(&path);
        let mut id = String::new();
        self.record(|b| {
            id = push_node(b, "file", rect, BoardNodeKind::File { path });
            true
        });
        self.selected = Some(BoardSel::Node(id.clone()));
        self.mark_dirty(cx);
        id
    }

    /// The middle of the visible board, in board coordinates.
    fn view_center(&self) -> [f32; 2] {
        screen_to_world(
            self.pan,
            self.zoom,
            [self.viewport[0] / 2.0, self.viewport[1] / 2.0],
        )
    }

    /// Sends an image or the files on the clipboard to the workspace, which stores them.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let world = self.view_center();
        let files = item.entries().iter().find_map(|e| match e {
            gpui_kit::ClipboardEntry::ExternalPaths(p) if !p.paths().is_empty() => {
                Some(p.paths().to_vec())
            }
            _ => None,
        });
        if let Some(paths) = files {
            cx.emit(BoardViewEvent::DropFiles { world, paths });
            return;
        }
        let image = item.entries().iter().find_map(|e| match e {
            gpui_kit::ClipboardEntry::Image(img) => Some(img),
            _ => None,
        });
        if let Some(img) = image {
            cx.emit(BoardViewEvent::PasteImage {
                world,
                bytes: img.bytes().to_vec(),
                ext: image_ext(img.format()).into(),
            });
        }
    }

    fn set_tool(&mut self, tool: BoardTool, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        self.tool = tool;
        cx.notify();
    }

    /// Cycles the route of the selected edge: straight, elbow, curved.
    fn cycle_edge_route(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(BoardSel::Edge(id)) = &self.selected else {
            return false;
        };
        let id = id.clone();
        let turned = self.record(|b| {
            let Some(e) = b.edges.iter_mut().find(|e| e.id == id) else {
                return false;
            };
            e.route = next_route(e.route);
            true
        });
        if turned {
            self.mark_dirty(cx);
        }
        turned
    }

    /// Opens the inline field over a node that has text to edit.
    fn begin_edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(n) = self.board.nodes.iter().find(|n| n.id == id) else {
            return false;
        };
        let Some(text) = edit_text(n) else {
            return false;
        };
        let single_line = matches!(n.kind, BoardNodeKind::Shape { .. });
        self.commit_edit(cx);
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(text)
                .submit_on_enter(single_line)
        });
        state.update(cx, |s, cx| s.focus(window, cx));
        // The press that opened the field still focuses the board after this: focus the
        // field again once the press is done.
        let later = state.clone();
        window.defer(cx, move |window, cx| {
            later.update(cx, |s, cx| s.focus(window, cx));
        });
        let blur = cx.subscribe_in(
            &state,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let sync = this.edit.as_mut().map(|e| {
                        e.dirty = true;
                        (e.node.clone(), e.state.read(cx).value().to_string())
                    });
                    if let Some((node_id, value)) = sync {
                        let changed = this
                            .board
                            .nodes
                            .iter_mut()
                            .find(|n| n.id == node_id)
                            .is_some_and(|n| set_edit_text(n, &value));
                        if changed {
                            this.mark_dirty(cx);
                        } else {
                            cx.notify();
                        }
                    }
                }
                InputEvent::Blur => {
                    this.commit_edit(cx);
                }
                InputEvent::PressEnter { shift: false, .. }
                    if this.edit.as_ref().is_some_and(|e| e.single_line) =>
                {
                    this.commit_edit(cx);
                    window.focus(&this.focus, cx);
                }
                _ => {}
            },
        );
        self.selected = Some(BoardSel::Node(id.to_string()));
        self.edit = Some(Edit {
            node: id.to_string(),
            state,
            single_line,
            dirty: false,
            before: self.board.clone(),
            _blur: blur,
        });
        cx.notify();
        true
    }

    /// Writes the inline field into its node and closes it.
    fn commit_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.edit.take() else {
            return false;
        };
        let value = edit.state.read(cx).value().to_string();
        let changed = self
            .board
            .nodes
            .iter_mut()
            .find(|n| n.id == edit.node)
            .is_some_and(|n| set_edit_text(n, &value));
        if let Some(all) = &self.ctx.blocks.canvases {
            let source = |board: &Board| {
                let node = board.nodes.iter().find(|n| n.id == edit.node)?;
                match &node.kind {
                    BoardNodeKind::Block { lang, source } if canvas::is_canvas(lang) => {
                        Some(source.clone())
                    }
                    _ => None,
                }
            };
            if let (Some(old), Some(new)) = (source(&edit.before), source(&self.board)) {
                all.user_edited(&old, &new);
            }
        }
        if self.board != edit.before {
            self.remember(edit.before);
        }
        if changed {
            self.mark_dirty(cx);
        }
        cx.notify();
        true
    }

    /// A press on a block's element, which takes the press from the canvas: the board
    /// handles it as if the canvas had.
    fn press_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let position = window.mouse_position();
        let ev = MouseDownEvent {
            position,
            modifiers: window.modifiers(),
            button: MouseButton::Left,
            click_count: self.presses.next(position),
            first_mouse: false,
        };
        self.on_mouse_down(&ev, window, cx);
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.error.is_some() {
            return;
        }
        self.commit_edit(cx);
        let at = self.world_at(e.position);
        let slop = HIT_SLOP_PX / self.zoom;
        if self.tool == BoardTool::Select
            && let Some(sel) = self.handle_hit(self.local(e.position))
        {
            self.drag = Some(Drag::Resize { sel, moved: false });
            cx.notify();
            return;
        }
        let hit = hit_test_slop(&self.board, at[0], at[1], slop);
        match self.tool {
            BoardTool::Select => {
                self.selected = hit.clone();
                match hit {
                    Some(sel) => {
                        let double = e.click_count >= 2;
                        let open = e.modifiers.platform || double;
                        if let BoardSel::Node(id) = &sel
                            && let Some(kind) = self
                                .board
                                .nodes
                                .iter()
                                .find(|n| n.id == *id)
                                .map(|n| n.kind.clone())
                        {
                            let target = match &kind {
                                BoardNodeKind::Note { path, subpath } if open => {
                                    Some(note_target(path, subpath.as_deref()))
                                }
                                BoardNodeKind::Board { path } if open => Some(path.clone()),
                                BoardNodeKind::File { path }
                                    if open && pdf_card(path).is_some() =>
                                {
                                    Some(path.clone())
                                }
                                _ => None,
                            };
                            if let Some(target) = target {
                                cx.emit(BoardViewEvent::OpenNote(target));
                                self.drag = None;
                                cx.notify();
                                return;
                            }
                            if double && self.begin_edit(id, window, cx) {
                                self.drag = None;
                                return;
                            }
                        }
                        self.drag = item_origin(&self.board, &sel).map(|origin| {
                            let with = match &sel {
                                BoardSel::Node(id)
                                    if self
                                        .board
                                        .nodes
                                        .iter()
                                        .any(|n| n.id == *id && is_group(n)) =>
                                {
                                    group_members(&self.board, id)
                                }
                                _ => HashSet::new(),
                            };
                            Drag::Move {
                                sel,
                                start: at,
                                origin,
                                moved: false,
                                with,
                            }
                        });
                    }
                    None => {
                        self.drag = Some(Drag::Pan {
                            mouse: self.local(e.position),
                            pan: self.pan,
                        });
                    }
                }
            }
            BoardTool::Pen => self.drag = Some(Drag::Pen { points: vec![at] }),
            BoardTool::Edge => {
                self.selected = None;
                self.drag = node_at(&self.board, at, slop).map(|n| Drag::Connect {
                    from: n.id.clone(),
                    cur: at,
                });
            }
            tool => {
                self.selected = None;
                self.drag = Some(Drag::Draw {
                    tool,
                    start: at,
                    cur: at,
                });
            }
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            self.finish_drag(None, cx);
            return;
        }
        let at = self.world_at(e.position);
        let local = self.local(e.position);
        let zoom = self.zoom;
        let unmoved = matches!(
            self.drag,
            Some(Drag::Move { moved: false, .. } | Drag::Resize { moved: false, .. })
        );
        let before = unmoved.then(|| self.board.clone());
        match self.drag.as_mut() {
            Some(Drag::Pan { mouse, pan }) => {
                self.pan = [pan[0] + local[0] - mouse[0], pan[1] + local[1] - mouse[1]];
            }
            Some(Drag::Move {
                sel,
                start,
                origin,
                moved,
                with,
            }) => {
                let to = [origin[0] + at[0] - start[0], origin[1] + at[1] - start[1]];
                let crossed =
                    (at[0] - start[0]).abs() * zoom + (at[1] - start[1]).abs() * zoom > 1.0;
                if *moved || crossed {
                    let done = match sel {
                        BoardSel::Node(id) => move_node(&mut self.board, id, to, with),
                        _ => set_item_origin(&mut self.board, sel, to),
                    };
                    *moved |= done;
                }
            }
            Some(Drag::Resize { sel, moved }) => {
                if let Some([x0, y0]) = handle_anchor(&self.board, sel) {
                    *moved |= resize_item(&mut self.board, sel, at[0] - x0, at[1] - y0);
                }
            }
            Some(Drag::Draw { cur, .. } | Drag::Connect { cur, .. }) => *cur = at,
            Some(Drag::Pen { points }) => {
                let far = points.last().is_none_or(|l| {
                    ((at[0] - l[0]).powi(2) + (at[1] - l[1]).powi(2)).sqrt() * zoom >= PEN_GAP
                });
                if far {
                    points.push(at);
                }
            }
            None => return,
        }
        let moved = matches!(
            self.drag,
            Some(Drag::Move { moved: true, .. } | Drag::Resize { moved: true, .. })
        );
        if let Some(before) = before
            && moved
        {
            self.remember(before);
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_drag(Some((self.world_at(e.position), window)), cx);
    }

    fn finish_drag(&mut self, release: Option<([f32; 2], &mut Window)>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        match drag {
            Drag::Pan { .. } => {}
            Drag::Move { moved, .. } | Drag::Resize { moved, .. } => {
                if moved {
                    self.mark_dirty(cx);
                }
            }
            Drag::Pen { points } => {
                let mut made = None;
                if self.record(|b| {
                    made = add_stroke(b, points);
                    made.is_some()
                }) {
                    self.selected = made.map(BoardSel::Stroke);
                    self.mark_dirty(cx);
                }
            }
            Drag::Draw { tool, start, cur } => {
                if let Some(BoardSel::Node(id)) = self.finish_draw(tool, start, cur, cx)
                    && tool == BoardTool::Text
                    && let Some((_, window)) = release
                {
                    self.begin_edit(&id, window, cx);
                }
            }
            Drag::Connect { from, cur } => {
                let to = node_at(
                    &self.board,
                    release.map_or(cur, |(at, _)| at),
                    HIT_SLOP_PX / self.zoom,
                )
                .map(|n| n.id.clone());
                let mut made = None;
                if let Some(to) = to
                    && self.record(|b| {
                        made = add_edge(b, &from, &to);
                        made.is_some()
                    })
                {
                    self.selected = made.map(BoardSel::Edge);
                    self.tool = BoardTool::Select;
                    self.mark_dirty(cx);
                }
            }
        }
        cx.notify();
    }

    /// Adds what a drag of `tool` from `start` to `cur` draws, and selects it.
    fn finish_draw(
        &mut self,
        tool: BoardTool,
        start: [f32; 2],
        cur: [f32; 2],
        cx: &mut Context<Self>,
    ) -> Option<BoardSel> {
        let (dx, dy) = (cur[0] - start[0], cur[1] - start[1]);
        let click = (dx.abs() + dy.abs()) * self.zoom < CLICK_SLOP;
        let (x, y, w, h) = if click {
            let (w, h) = match tool {
                BoardTool::Text => NODE_SIZE,
                BoardTool::Block => BLOCK_SIZE,
                _ => SHAPE_SIZE,
            };
            (start[0], start[1], w, h)
        } else {
            let (x0, y0, x1, y1) = norm(start[0], start[1], dx, dy);
            (x0, y0, x1 - x0, y1 - y0)
        };
        let mut id = String::new();
        let added = self.record(|b| {
            id = match (tool, tool.shape()) {
                (BoardTool::Text, _) => add_text_node(b, x, y, w, h),
                (BoardTool::Block, _) => add_block_node(b, x, y, w, h),
                (_, Some(kind)) => add_shape(b, kind, x, y, w, h),
                _ => return false,
            };
            true
        });
        if !added {
            return None;
        }
        let sel = BoardSel::Node(id);
        self.selected = Some(sel.clone());
        self.tool = BoardTool::Select;
        self.mark_dirty(cx);
        Some(sel)
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(SCROLL_LINE));
        if e.modifiers.platform {
            let at = self.local(e.position);
            let factor = (-d.y.as_f32() / 200.0).exp();
            self.zoom_at(at, self.zoom * factor);
        } else {
            self.pan = [self.pan[0] + d.x.as_f32(), self.pan[1] + d.y.as_f32()];
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = &k.modifiers;
        if self.color_input_focused(window, cx) {
            if k.key == "escape" {
                if let Some(colors) = self.colors.as_mut() {
                    colors.stroke.typed = false;
                    colors.fill.typed = false;
                }
                window.focus(&self.focus, cx);
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        if let Some(edit) = &self.edit {
            let done = match k.key.as_str() {
                "escape" => true,
                "enter" => edit.single_line && !m.shift,
                _ => false,
            };
            if done {
                self.commit_edit(cx);
                window.focus(&self.focus, cx);
                cx.stop_propagation();
            }
            return;
        }
        if (m.platform || m.control) && !m.alt {
            if self.error.is_some() {
                return;
            }
            match k.key.as_str() {
                "z" if m.shift => self.redo(cx),
                "z" => self.undo(cx),
                "d" if !m.shift => self.duplicate_selected(cx),
                "v" if !m.shift => self.paste(cx),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        if m.platform || m.control || m.alt {
            return;
        }
        let shifted = m.shift || matches!(k.key_char.as_deref(), Some("{" | "}"));
        match (k.key.as_str(), k.key_char.as_deref()) {
            ("[" | "]", _) | (_, Some("{" | "}")) => {
                let down = k.key == "[" || k.key_char.as_deref() == Some("{");
                self.set_layer(
                    match (down, shifted) {
                        (true, true) => Layer::Back,
                        (true, false) => Layer::Backward,
                        (false, true) => Layer::Front,
                        (false, false) => Layer::Forward,
                    },
                    cx,
                );
            }
            ("backspace" | "delete", _) => self.delete_selected(cx),
            ("escape", _) => {
                self.selected = None;
                self.tool = BoardTool::Select;
                cx.notify();
            }
            ("r", _) if self.cycle_edge_route(cx) => {}
            (_, Some("+" | "=")) => self.zoom_by(ZOOM_STEP, cx),
            (_, Some("-")) => self.zoom_by(1.0 / ZOOM_STEP, cx),
            (_, Some("0")) => self.fit(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Handles the items of the Edit menu. The keys come in `on_key`.
    fn with_commands(
        &self,
        root: Stateful<gpui_kit::Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        root.when(!self.undo.is_empty(), |d| {
            d.on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
        })
        .when(!self.redo.is_empty(), |d| {
            d.on_action(cx.listener(|this, _: &Redo, _, cx| this.redo(cx)))
        })
        .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
    }

    fn skin(cx: &App) -> Skin {
        cx.try_global::<Look>()
            .map_or_else(Skin::default, Look::skin)
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: String,
        active: bool,
        p: Skin,
    ) -> Stateful<gpui_kit::Div> {
        let (color, line) = if active {
            (fill(p.text), fill(p.text))
        } else {
            (fill(p.muted), transparent_black())
        };
        div()
            .id(id)
            .h_full()
            .flex()
            .items_center()
            .cursor(CursorStyle::PointingHand)
            .text_color(color)
            .border_b(px(1.5))
            .border_color(line)
            .hover(move |s| s.text_color(fill(p.text)))
            .child(label)
    }

    fn toolbar(&self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let mut row = h_flex()
            .h(px(TOOLBAR_H))
            .flex_none()
            .px(px(TOOLBAR_GAP))
            .gap(px(TOOLBAR_GAP))
            .items_center()
            .border_b_1()
            .border_color(fill(p.line))
            .text_size(px(p.sizes.ui_size));
        for tool in BoardTool::ALL {
            row = row.child(
                self.button(tool.id(), tool.label().to_string(), self.tool == tool, p)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.set_tool(tool, cx);
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        let pct = format!("{}%", (self.zoom * 100.0).round() as i32);
        row = row
            .child(div().w(px(1.0)).h(px(14.0)).bg(fill(p.line)))
            .child(self.button("fit", "Fit".into(), false, p).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.fit(cx);
                    cx.stop_propagation();
                }),
            ))
            .child(self.button("zoom-out", "-".into(), false, p).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.zoom_by(1.0 / ZOOM_STEP, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(div().text_color(fill(p.muted)).child(pct))
            .child(self.button("zoom-in", "+".into(), false, p).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.zoom_by(ZOOM_STEP, cx);
                    cx.stop_propagation();
                }),
            ));
        if let Some(BoardSel::Edge(id)) = &self.selected
            && let Some(e) = self.board.edges.iter().find(|e| e.id == *id)
        {
            let label = match e.route {
                EdgeRoute::Straight => "Straight",
                EdgeRoute::Elbow => "Elbow",
                EdgeRoute::Curved => "Curved",
            };
            row = row.child(self.button("route", label.into(), false, p).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.cycle_edge_route(cx);
                    cx.stop_propagation();
                }),
            ));
        }
        if self.selected.is_some() {
            row = row.child(div().flex_1()).child(
                self.button("delete", "Delete".into(), false, p)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.delete_selected(cx);
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        row.into_any_element()
    }

    /// A small bordered control of the style panel.
    fn chip(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        active: bool,
        p: Skin,
    ) -> Stateful<gpui_kit::Div> {
        let (line, text) = if active {
            (fill(p.text), fill(p.text))
        } else {
            (fill(p.line), fill(p.muted))
        };
        div()
            .id(id)
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(p.sizes.corner(3.0)))
            .border_1()
            .border_color(line)
            .text_color(text)
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.text_color(fill(p.text)))
            .child(label.to_string())
    }

    /// A control of the style panel that applies `edit` when pressed.
    fn style_button(
        &self,
        id: (&'static str, usize),
        label: &str,
        active: bool,
        edit: StyleEdit,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        self.chip(id, label, active, p).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.apply_panel_style(edit.clone(), window, cx);
                cx.stop_propagation();
            }),
        )
    }

    /// A color square of the style panel that applies `edit` when pressed.
    fn swatch(
        &self,
        id: (&'static str, usize),
        color: Option<Hsla>,
        active: bool,
        edit: StyleEdit,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        let mut el = div()
            .id(id)
            .w(px(SWATCH_PX))
            .h(px(SWATCH_PX))
            .cursor(CursorStyle::PointingHand)
            .border(px(if active { SELECT_BORDER } else { NODE_BORDER }))
            .border_color(if active { fill(p.text) } else { fill(p.line) });
        if let Some(c) = color {
            el = el.bg(c);
        }
        el.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.apply_panel_style(edit.clone(), window, cx);
                cx.stop_propagation();
            }),
        )
    }

    fn panel_row() -> gpui_kit::Div {
        h_flex().flex_wrap().gap(px(6.0)).items_center()
    }

    fn panel_section(name: &str, body: impl IntoElement, p: Skin) -> gpui_kit::Div {
        v_flex()
            .gap(px(6.0))
            .child(div().text_color(fill(p.muted)).child(name.to_string()))
            .child(body)
    }

    /// The Stroke or Fill section: preset swatches, then a field that takes any CSS color.
    fn color_section(
        &self,
        slot: ColorSlot,
        current: Option<&String>,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Div> {
        let colors = self.colors.as_ref()?;
        let (name, id, default) = match slot {
            ColorSlot::Stroke => ("Stroke", "stroke", Some(fill(p.text))),
            ColorSlot::Fill => ("Fill", "fill", None),
        };
        let is = |hex: &str| current.is_some_and(|c| c.eq_ignore_ascii_case(hex));
        let mut swatches = Self::panel_row().child(self.swatch(
            (id, 0),
            default,
            current.is_none(),
            slot.edit(None),
            p,
            cx,
        ));
        for (i, hex) in SWATCHES.iter().enumerate() {
            swatches = swatches.child(self.swatch(
                (id, i + 1),
                color_of(hex),
                is(hex),
                slot.edit(Some((*hex).into())),
                p,
                cx,
            ));
        }
        let state = &colors.slot(slot).state;
        let value = state.read(cx).value();
        let text = value.trim();
        let valid = text.is_empty() || parse_color(text).is_some();
        let mut preview = div()
            .flex_none()
            .w(px(SWATCH_PX))
            .h(px(SWATCH_PX))
            .border_1()
            .border_color(fill(p.line));
        if let Some(c) = parse_color(text).or(default) {
            preview = preview.bg(c);
        }
        let field = div()
            .flex_1()
            .min_w_0()
            .px(px(6.0))
            .rounded(px(p.sizes.corner(3.0)))
            .border_1()
            .border_color(if valid { fill(p.line) } else { fill(p.error) })
            .child(Styled::h(
                Input::new(state)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .p_0()
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.text))
                    .w_full(),
                px(p.sizes.small() * 1.6),
            ));
        let input_row = h_flex()
            .gap(px(6.0))
            .items_center()
            .child(preview)
            .child(field);
        Some(Self::panel_section(
            name,
            v_flex().gap(px(8.0)).child(swatches).child(input_row),
            p,
        ))
    }

    /// The floating panel at the left of the board that styles the picked item.
    fn style_panel(&self, p: Skin, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.error.is_some() {
            return None;
        }
        let sel = self.selected.clone()?;
        let style = style_of(&self.board, &sel)?.clone();
        let node = node_of(&self.board, &sel);
        let max_h = (self.viewport[1] - 2.0 * PANEL_MARGIN).max(40.0);
        let mut panel = v_flex()
            .id("board-style-panel")
            .absolute()
            .top(px(PANEL_MARGIN))
            .left(px(PANEL_MARGIN))
            .w(px(PANEL_W))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .gap(px(PANEL_GAP))
            .p(px(PANEL_PAD))
            .bg(fill(p.page))
            .border_1()
            .border_color(fill(p.line))
            .rounded(px(p.sizes.radius))
            .text_size(px(p.sizes.small()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation());
        panel = panel.child(self.color_section(ColorSlot::Stroke, style.stroke.as_ref(), p, cx)?);
        if node.is_some_and(fillable) {
            panel = panel.child(self.color_section(ColorSlot::Fill, style.fill.as_ref(), p, cx)?);
            if style.fill.is_some() {
                let mut kinds = Self::panel_row();
                for (i, (label, kind)) in [
                    ("Solid", FillStyle::Solid),
                    ("Hatch", FillStyle::Hachure),
                    ("Cross", FillStyle::CrossHatch),
                ]
                .into_iter()
                .enumerate()
                {
                    kinds = kinds.child(self.style_button(
                        ("pattern", i),
                        label,
                        style.fill_style == kind,
                        StyleEdit::FillStyle(kind),
                        p,
                        cx,
                    ));
                }
                panel = panel.child(Self::panel_section("Pattern", kinds, p));
            }
        }
        let mut width = Self::panel_row();
        for (i, (label, w)) in WIDTHS.into_iter().enumerate() {
            width = width.child(self.style_button(
                ("width", i),
                label,
                style.stroke_width == Some(w),
                StyleEdit::Width(Some(w)),
                p,
                cx,
            ));
        }
        panel = panel.child(Self::panel_section("Width", width, p));
        let mut line = Self::panel_row();
        for (i, (label, kind)) in [
            ("Solid", StrokeStyle::Solid),
            ("Dash", StrokeStyle::Dashed),
            ("Dot", StrokeStyle::Dotted),
        ]
        .into_iter()
        .enumerate()
        {
            line = line.child(self.style_button(
                ("line", i),
                label,
                style.stroke_style == kind,
                StyleEdit::Line(kind),
                p,
                cx,
            ));
        }
        panel = panel.child(Self::panel_section("Line", line, p));
        let mut sketch = Self::panel_row();
        for (i, label) in ["Clean", "Sketch", "Rough"].into_iter().enumerate() {
            let level = i as u8;
            sketch = sketch.child(self.style_button(
                ("sketch", i),
                label,
                style.roughness == level,
                StyleEdit::Roughness(level),
                p,
                cx,
            ));
        }
        panel = panel.child(Self::panel_section("Sketch", sketch, p));
        if node.is_some_and(roundable) {
            let mut corner = Self::panel_row();
            for (i, (label, round)) in [("Sharp", false), ("Round", true)].into_iter().enumerate() {
                corner = corner.child(self.style_button(
                    ("corner", i),
                    label,
                    style.rounded == round,
                    StyleEdit::Rounded(round),
                    p,
                    cx,
                ));
            }
            panel = panel.child(Self::panel_section("Corners", corner, p));
        }
        let shown = style.opacity.unwrap_or(1.0);
        let mut opacity = Self::panel_row();
        for (i, (label, value)) in OPACITIES.into_iter().enumerate() {
            let active = (shown - value.unwrap_or(1.0)).abs() < 0.005;
            opacity = opacity.child(self.style_button(
                ("opacity", i),
                label,
                active,
                StyleEdit::Opacity(value),
                p,
                cx,
            ));
        }
        panel = panel.child(Self::panel_section("Opacity", opacity, p));
        if let BoardSel::Edge(id) = &sel
            && let Some(e) = self.board.edges.iter().find(|e| e.id == *id)
        {
            let mut route = Self::panel_row();
            for (i, (label, kind)) in [
                ("Straight", EdgeRoute::Straight),
                ("Elbow", EdgeRoute::Elbow),
                ("Curved", EdgeRoute::Curved),
            ]
            .into_iter()
            .enumerate()
            {
                route = route.child(self.style_button(
                    ("route", i),
                    label,
                    e.route == kind,
                    StyleEdit::Route(kind),
                    p,
                    cx,
                ));
            }
            panel = panel.child(Self::panel_section("Route", route, p));
        }
        if node.is_some() {
            let mut layer = Self::panel_row();
            for (i, (label, to)) in [
                ("Back", Layer::Back),
                ("Down", Layer::Backward),
                ("Up", Layer::Forward),
                ("Front", Layer::Front),
            ]
            .into_iter()
            .enumerate()
            {
                layer = layer.child(self.chip(("layer", i), label, false, p).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.set_layer(to, cx);
                        cx.stop_propagation();
                    }),
                ));
            }
            panel = panel.child(Self::panel_section("Layers", layer, p));
        }
        Some(panel.into_any_element())
    }

    fn visible(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let (x0, y0, x1, y1) = norm(x, y, w, h);
        let a = world_to_screen(self.pan, self.zoom, [x0, y0]);
        let b = world_to_screen(self.pan, self.zoom, [x1, y1]);
        self.viewport[0] <= 0.0
            || (b[0] >= 0.0 && a[0] <= self.viewport[0] && b[1] >= 0.0 && a[1] <= self.viewport[1])
    }

    /// The notes' lines for a Note node, read once per context.
    fn excerpt(&mut self, path: &str, subpath: Option<&str>) -> Option<Rc<Vec<String>>> {
        let key = (path.to_string(), subpath.map(String::from));
        if let Some(hit) = self.excerpts.get(&key) {
            return hit.clone();
        }
        let lines = self
            .ctx
            .peek
            .as_ref()
            .and_then(|peek| peek(path))
            .map(|text| Rc::new(note_excerpt(&text, subpath)));
        self.excerpts.insert(key, lines.clone());
        lines
    }

    /// The board a Board node shows. It reads one level: its own Board nodes stay boxes.
    fn nested_board(&mut self, path: &str) -> Option<Rc<Board>> {
        if let Some(hit) = self.nested.get(path) {
            return hit.clone();
        }
        let board = self
            .ctx
            .peek
            .as_ref()
            .and_then(|peek| peek(path))
            .and_then(|text| parse_board(&text).ok())
            .map(Rc::new);
        self.nested.insert(path.to_string(), board.clone());
        board
    }

    /// The image file a File node shows, when it is an image in the vault.
    fn image_path(&mut self, path: &str) -> Option<PathBuf> {
        if let Some(hit) = self.images.get(path) {
            return hit.clone();
        }
        let abs = self
            .ctx
            .vault_root
            .as_deref()
            .and_then(|root| resolve_vault_image(root, &self.ctx.path, path));
        self.images.insert(path.to_string(), abs.clone());
        abs
    }

    /// The thumbnail of the PDF card `card`, asking for it when it is new or the vault
    /// changed. `None` with no vault or PDF service, or with the cache full of cards on screen.
    fn pdf_face(&mut self, card: &str, cx: &mut Context<Self>) -> Option<(PdfFace, bool)> {
        let root = self.ctx.vault_root.clone()?;
        let service = self.ctx.pdf.clone()?;
        let key = (card.to_string(), card_tint(cx));
        let rev = self.ctx.vault_rev;
        let seen = match self.thumbs.get_mut(&key) {
            Some(t) => {
                t.used = self.frame;
                if t.busy || t.rev == rev {
                    return Some(t.answer());
                }
                t.shot.clone()
            }
            None => {
                if !self.make_thumb_room(cx) {
                    return None;
                }
                None
            }
        };
        self.thumb_asks += 1;
        let ask = self.thumb_asks;
        let thumb = self.thumbs.entry(key.clone()).or_insert(PdfThumb {
            face: PdfFace::Loading,
            shot: None,
            busy: false,
            ask,
            rev,
            used: self.frame,
        });
        (thumb.busy, thumb.ask, thumb.rev) = (true, ask, rev);
        let answer = thumb.answer();
        cx.spawn(async move |this, cx| {
            let tint = key.1;
            let card = key.0.clone();
            let drawn = cx
                .background_executor()
                .spawn(async move { draw_card(&service, &root, &card, tint, seen) })
                .await;
            this.update(cx, |this, cx| this.thumb_ready(key, ask, drawn, cx))
                .ok();
        })
        .detach();
        Some(answer)
    }

    /// Drops the thumbnail that was on screen longest ago when the cache is full. False
    /// when each one is on screen now, so that cards past the cap do not evict each other.
    fn make_thumb_room(&mut self, cx: &mut Context<Self>) -> bool {
        if self.thumbs.len() < PDF_THUMBS {
            return true;
        }
        let oldest = self
            .thumbs
            .iter()
            .filter(|(_, t)| t.used < self.frame)
            .min_by_key(|(_, t)| t.used)
            .map(|(k, _)| k.clone());
        let Some(thumb) = oldest.and_then(|k| self.thumbs.remove(&k)) else {
            return false;
        };
        if let PdfFace::Shown(image) = thumb.face {
            cx.drop_image(image, None);
        }
        true
    }

    /// Keeps the answer to ask number `ask`; `drawn` is `None` when nothing changed.
    fn thumb_ready(&mut self, key: ThumbKey, ask: u64, drawn: Drawn, cx: &mut Context<Self>) {
        let Some(thumb) = self.thumbs.get_mut(&key).filter(|t| t.ask == ask) else {
            return;
        };
        thumb.busy = false;
        if let Some((shot, image)) = drawn {
            thumb.shot = shot;
            let face = image.map_or(PdfFace::Failed, PdfFace::Shown);
            if let PdfFace::Shown(old) = std::mem::replace(&mut thumb.face, face) {
                cx.drop_image(old, None);
            }
        }
        cx.notify();
    }

    /// Marks the thumbnails of the cards among `shown` as on screen in this frame.
    fn touch_thumbs(&mut self, shown: &[usize], cx: &App) {
        self.frame += 1;
        let tint = card_tint(cx);
        for &i in shown {
            if let BoardNodeKind::File { path } = &self.board.nodes[i].kind
                && let Some(thumb) = self.thumbs.get_mut(&(path.clone(), tint))
            {
                thumb.used = self.frame;
            }
        }
    }

    fn query_data(&self, lang: &str) -> QueryData {
        let config_blocks = &self.ctx.blocks.config_blocks;
        match (
            &self.ctx.query,
            self.registry.uses_vault(lang, config_blocks),
        ) {
            (Some(q), true) => q(),
            _ => QueryData {
                rev: 0,
                notes: Rc::default(),
                truncated: Default::default(),
            },
        }
    }

    fn muted_small(&self, p: Skin, z: f32) -> gpui_kit::Div {
        div()
            .text_size(px(p.sizes.small() * z))
            .text_color(fill(p.muted))
            .truncate()
    }

    fn note_el(&mut self, path: &str, subpath: Option<&str>, z: f32, p: Skin) -> gpui_kit::Div {
        let mut col = v_flex().gap(px(2.0 * z)).child(
            div()
                .font_weight(MEDIUM)
                .truncate()
                .child(stem(path).to_string()),
        );
        if let Some(sub) = subpath.filter(|s| !s.is_empty()) {
            col = col.child(self.muted_small(p, z).child(sub.to_string()));
        }
        let found = self.excerpt(path, subpath);
        let missing = self.ctx.peek.is_some() && found.is_none();
        if missing {
            return col.child(self.muted_small(p, z).child("Note not found"));
        }
        if let Some(lines) = found {
            let skip = usize::from(lines.first().is_some_and(|l| is_title_line(l, stem(path))));
            col = col.child(board_markdown::render_markdown(
                &lines[skip..].join("\n"),
                p.sizes.small() * z,
                z,
                p,
                &self.fonts,
            ));
        }
        col
    }

    fn board_el(&mut self, path: &str, z: f32, p: Skin) -> gpui_kit::Div {
        let head = div()
            .font_weight(MEDIUM)
            .truncate()
            .child(stem(path).to_string());
        let body = match self.nested_board(path) {
            Some(board) => div().flex_1().relative().child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| paint_miniature(&board, bounds, p, window),
                )
                .absolute()
                .size_full(),
            ),
            None if self.ctx.peek.is_some() => div()
                .flex_1()
                .child(self.muted_small(p, z).child("Board not found")),
            None => div().flex_1(),
        };
        v_flex()
            .size_full()
            .gap(px(2.0 * z))
            .child(head)
            .child(body)
    }

    fn file_el(&mut self, path: &str, z: f32, p: Skin, cx: &mut Context<Self>) -> gpui_kit::Div {
        if let Some((base, sub)) = pdf_card(path)
            && let Some((face, missing)) = self.pdf_face(path, cx)
        {
            return self.pdf_el(pdf_caption(base, sub, missing), face, z, p);
        }
        if let Some(abs) = self.image_path(path) {
            return div().size_full().child(img(abs).w_full().h_full());
        }
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        v_flex()
            .gap(px(2.0 * z))
            .child(div().font_weight(MEDIUM).truncate().child(name))
            .child(self.muted_small(p, z).child(path.to_string()))
    }

    /// The page or highlight of a PDF over its one-line caption.
    fn pdf_el(&self, caption: String, face: PdfFace, z: f32, p: Skin) -> gpui_kit::Div {
        let note = |text: &str, id: &'static str| {
            self.muted_small(p, z)
                .debug_selector(move || id.into())
                .child(text.to_string())
        };
        let body = match face {
            PdfFace::Shown(image) => div()
                .debug_selector(|| "board-pdf-page".into())
                .size_full()
                .child(img(image).size_full().object_fit(ObjectFit::Contain)),
            PdfFace::Loading => note("Loading PDF...", "board-pdf-loading"),
            PdfFace::Failed => note("PDF unavailable", "board-pdf-unavailable"),
        };
        v_flex()
            .size_full()
            .gap(px(2.0 * z))
            .child(div().flex_1().min_h_0().child(body))
            .child(self.muted_small(p, z).child(caption))
    }

    fn code_el(&self, lang: &str, source: &str, z: f32, p: Skin) -> gpui_kit::Div {
        v_flex()
            .size_full()
            .gap(px(2.0 * z))
            .child(self.muted_small(p, z).child(lang.to_string()))
            .child(
                v_flex()
                    .font_family(self.fonts.code.clone())
                    .text_size(px(p.sizes.small() * z))
                    .children(source.lines().take(CODE_LINES).map(|l| {
                        div().whitespace_nowrap().child(if l.is_empty() {
                            " ".to_string()
                        } else {
                            l.to_string()
                        })
                    })),
            )
    }

    fn block_el(
        &mut self,
        (index, w, h): (usize, f32, f32),
        lang: &str,
        source: &str,
        z: f32,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if z < BLOCK_MIN_ZOOM {
            return self
                .muted_small(p, z)
                .child(lang.to_string())
                .into_any_element();
        }
        let data = self.query_data(lang);
        let ctx = BlockContext {
            notes: &data.notes,
            rev: data.rev,
            truncated: data.truncated,
            note_path: self.ctx.path.clone(),
            config_ts: self.ctx.blocks.config_ts.clone(),
            config_blocks: self.ctx.blocks.config_blocks.clone(),
            config_rev: self.ctx.blocks.config_rev,
            canvases: self.ctx.blocks.canvases.clone(),
            ..BlockContext::default()
        };
        let Some(block) = self.block_cache.get(&self.registry, lang, source, &ctx) else {
            return self.code_el(lang, source, z, p).into_any_element();
        };
        let st = BlockStyle {
            id: index,
            width: px(w.max(1.0)),
            height: Some(h),
            zoom: z,
            ui: self.fonts.window.clone(),
            mono: self.fonts.code.clone(),
            p,
        };
        let (opener, editor) = (cx.entity(), cx.entity());
        let open: OpenRow = Rc::new(move |target, _, cx| {
            opener.update(cx, |_, cx| cx.emit(BoardViewEvent::OpenNote(target)));
        });
        let edit: EditSource = Rc::new(move |window, cx| {
            editor.update(cx, |this, cx| this.press_block(window, cx));
        });
        custom_blocks::element(&block, &st, None, open, edit)
    }

    fn node_el(
        &mut self,
        n: &BoardNode,
        index: usize,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = self.zoom;
        let s = world_to_screen(self.pan, z, [n.x.min(n.x + n.w), n.y.min(n.y + n.h)]);
        let (w, h) = (n.w.abs() * z, n.h.abs() * z);
        let selected = self.selected == Some(BoardSel::Node(n.id.clone()));
        let editing = self.edit.as_ref().is_some_and(|e| e.node == n.id);
        let font = NODE_TEXT_PX * z;
        let show_text = font >= TEXT_MIN_PX && !editing;
        let shape = shape_of(n);
        let mut el = div()
            .absolute()
            .left(px(s[0]))
            .top(px(s[1]))
            .w(px(w))
            .h(px(h))
            .overflow_hidden()
            .text_size(px(font))
            .text_color(fill(p.text));
        el = match shape {
            Some(_) => el
                .flex()
                .items_center()
                .justify_center()
                .px(px(NODE_PAD * z)),
            None => {
                let pen = card_pen(n, selected, p, z);
                let st = &n.style;
                let border = if pen.is_custom() { 0.0 } else { pen.px };
                let mut el = el
                    .p(px(NODE_PAD * z))
                    .border(px(border))
                    .border_color(pen.color);
                if st.rounded {
                    el = el.rounded(px(CORNER_RADIUS * z));
                }
                let color = fill_color(st);
                if fillable(n) && st.fill_style != FillStyle::Solid && color.is_some() {
                    el = el.child(hatch_el(n, color.unwrap_or(pen.color), z));
                }
                let tint = color
                    .filter(|_| st.fill_style == FillStyle::Solid)
                    .map(|c| faded(c, Some(SOLID_FILL_ALPHA)));
                match (is_group(n), tint) {
                    (true, Some(t)) => el.bg(t),
                    (true, None) => el,
                    (false, Some(t)) => el.bg(over(t, fill(p.page))),
                    (false, None) => el.bg(fill(p.page)),
                }
            }
        };
        if !show_text {
            return el.into_any_element();
        }
        match &n.kind {
            BoardNodeKind::Text { text } => {
                el = if text.is_empty() {
                    el.text_color(tint(p.text, 0.3)).child("Text".to_string())
                } else {
                    el.child(board_markdown::render_markdown(
                        text,
                        font,
                        z,
                        p,
                        &self.fonts,
                    ))
                };
            }
            BoardNodeKind::Note { path, subpath } => {
                el = el.child(self.note_el(path, subpath.as_deref(), z, p));
            }
            BoardNodeKind::Block { lang, source } => {
                let inner = |side: f32| (side - 2.0 * NODE_BORDER).max(1.0);
                el = el.p(px(0.0)).child(self.block_el(
                    (index, inner(w), inner(h)),
                    lang,
                    source,
                    z,
                    p,
                    cx,
                ));
            }
            BoardNodeKind::Board { path } => el = el.child(self.board_el(path, z, p)),
            BoardNodeKind::File { path } => {
                el = el.child(self.file_el(path, z, p, cx));
            }
            BoardNodeKind::Link { url } => {
                el = el
                    .truncate()
                    .underline()
                    .text_decoration_color(fill(p.link))
                    .child(url.clone());
            }
            BoardNodeKind::Group { label } => {
                el = el
                    .text_size(px(p.sizes.small() * z))
                    .text_color(fill(p.muted))
                    .child(label.clone());
            }
            BoardNodeKind::Shape { shape, label } => {
                let boxy = !is_line(*shape);
                match label {
                    Some(label) if boxy => {
                        let hatched =
                            n.style.fill.is_some() && n.style.fill_style != FillStyle::Solid;
                        if hatched {
                            el = el.child(
                                div()
                                    .px(px(6.0 * z))
                                    .py(px(2.0 * z))
                                    .rounded(px(3.0 * z))
                                    .bg(tint(p.page, 0.88))
                                    .child(label.clone()),
                            );
                        } else {
                            el = el.child(label.clone());
                        }
                    }
                    None if *shape == ShapeKind::Text => {
                        el = el.text_color(tint(p.text, 0.3)).child("Text".to_string());
                    }
                    _ => {}
                }
            }
            BoardNodeKind::Unknown { node_type, .. } => {
                el = el
                    .text_size(px(p.sizes.small() * z))
                    .text_color(fill(p.muted))
                    .truncate()
                    .child(format!("[{node_type}]"));
            }
        }
        el.into_any_element()
    }

    /// The field over the node being edited.
    fn edit_el(&self, p: Skin) -> Option<AnyElement> {
        let e = self.edit.as_ref()?;
        let n = self.board.nodes.iter().find(|n| n.id == e.node)?;
        let z = self.zoom;
        let s = world_to_screen(self.pan, z, [n.x.min(n.x + n.w), n.y.min(n.y + n.h)]);
        let code = matches!(n.kind, BoardNodeKind::Block { .. });
        let font = if code { p.sizes.small() } else { NODE_TEXT_PX } * z;
        let mut field = div()
            .absolute()
            .left(px(s[0]))
            .top(px(s[1]))
            .w(px(n.w.abs() * z))
            .h(px(n.h.abs() * z))
            .overflow_hidden()
            .bg(fill(p.page))
            .border(px(SELECT_BORDER))
            .border_color(fill(p.text))
            .p(px(NODE_PAD * z))
            .text_size(px(font))
            .text_color(fill(p.text))
            // A click in the field must not move the board.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if code {
            field = field.font_family(self.fonts.code.clone());
        }
        Some(
            field
                .child(
                    Textarea::new(&e.state)
                        .appearance(false)
                        .bordered(false)
                        .h_full(),
                )
                .into_any_element(),
        )
    }

    fn label_el(&self, text: &str, center: [f32; 2], p: Skin) -> AnyElement {
        let font = NODE_TEXT_PX * self.zoom;
        let s = world_to_screen(self.pan, self.zoom, center);
        div()
            .absolute()
            .left(px(s[0] - 100.0 * self.zoom))
            .top(px(s[1] - font))
            .w(px(200.0 * self.zoom))
            .flex()
            .justify_center()
            .text_size(px(font))
            .text_color(fill(p.text))
            .child(div().px(px(4.0)).bg(fill(p.page)).child(text.to_string()))
            .into_any_element()
    }

    fn labels(&self, p: Skin) -> Vec<AnyElement> {
        if NODE_TEXT_PX * self.zoom < TEXT_MIN_PX {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in &self.board.edges {
            if let (Some(label), Some(g)) = (&e.label, edge_geometry(&self.board, e, ARROW_HEAD)) {
                out.push(self.label_el(label, g.mid, p));
            }
        }
        out
    }

    /// The board-space box drawn around a selected shape or stroke.
    fn selection_box(&self) -> Option<[f32; 4]> {
        let (x0, y0, x1, y1) = match self.selected.as_ref()? {
            BoardSel::Node(id) => {
                let n = self.board.nodes.iter().find(|n| n.id == *id)?;
                shape_of(n)?;
                norm(n.x, n.y, n.w, n.h)
            }
            BoardSel::Edge(_) => return None,
            BoardSel::Stroke(id) => {
                let s = self.board.strokes.iter().find(|s| s.id == *id)?;
                let first = *s.points.first()?;
                s.points.iter().fold(
                    (first[0], first[1], first[0], first[1]),
                    |(a, b, c, d), q| (a.min(q[0]), b.min(q[1]), c.max(q[0]), d.max(q[1])),
                )
            }
        };
        Some([x0, y0, x1, y1])
    }

    fn action(&self, id: &'static str, label: &str, p: Skin) -> Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .cursor(CursorStyle::PointingHand)
            .text_color(fill(p.text))
            .underline()
            .text_decoration_color(fill(p.link))
            .child(label.to_string())
    }

    /// The line under the toolbar while the file on disk and the edits here differ.
    fn conflict_banner(&self, p: Skin, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.conflict.as_ref()?;
        Some(
            h_flex()
                .h(px(TOOLBAR_H))
                .flex_none()
                .px(px(TOOLBAR_GAP))
                .gap(px(TOOLBAR_GAP))
                .items_center()
                .border_b_1()
                .border_color(fill(p.line))
                .text_size(px(p.sizes.ui_size))
                .text_color(fill(p.muted))
                .child("Changed on disk.")
                .child(self.action("keep-yours", "Keep yours", p).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.keep_yours(cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(self.action("reload-disk", "Reload disk", p).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.reload_disk(cx);
                        cx.stop_propagation();
                    }),
                ))
                .into_any_element(),
        )
    }

    /// The square at the resize handle of the selected node.
    fn handle_el(&self, p: Skin) -> Option<AnyElement> {
        if self.edit.is_some() {
            return None;
        }
        let c = self.handle_corner()?;
        Some(
            div()
                .absolute()
                .left(px(c[0] - HANDLE_PX / 2.0))
                .top(px(c[1] - HANDLE_PX / 2.0))
                .w(px(HANDLE_PX))
                .h(px(HANDLE_PX))
                .bg(fill(p.text))
                .into_any_element(),
        )
    }

    fn error_page(&self, message: String, p: Skin) -> AnyElement {
        div()
            .flex_1()
            .p(px(TOOLBAR_GAP * 2.0))
            .text_size(px(p.sizes.ui_size))
            .text_color(fill(p.muted))
            .child(format!(
                "This board cannot be read, so rnote leaves the file as it is. {message}"
            ))
            .into_any_element()
    }
}

impl Render for BoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Self::skin(cx);
        if let Some(look) = cx.try_global::<Look>() {
            self.fonts = look.fonts.clone();
        }
        let root = v_flex()
            .id("rnote-board")
            .size_full()
            .bg(fill(p.page))
            .track_focus(&self.focus)
            .key_context("Board")
            .on_key_down(cx.listener(Self::on_key))
            .when(self.focus.is_focused(window) && self.error.is_none(), |d| {
                self.with_commands(d, cx)
            })
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui_size))
            .text_color(fill(p.text))
            .child(self.toolbar(p, cx))
            .children(self.conflict_banner(p, cx));
        if let Some(e) = self.error.clone() {
            return root.child(self.error_page(e, p));
        }
        if self.selected.is_some() {
            self.ensure_color_inputs(window, cx);
            self.sync_colors(window, cx);
        }
        let (under, over, prep) = (cx.entity(), cx.entity(), cx.entity());
        let cursor = if self.tool == BoardTool::Select {
            CursorStyle::Arrow
        } else {
            CursorStyle::Crosshair
        };
        let shown: Vec<usize> = (0..self.board.nodes.len())
            .filter(|&i| {
                let n = &self.board.nodes[i];
                self.visible(n.x, n.y, n.w, n.h)
            })
            .collect();
        self.touch_thumbs(&shown, cx);
        let mut nodes: Vec<AnyElement> = Vec::with_capacity(shown.len());
        for i in shown {
            let n = self.board.nodes[i].clone();
            nodes.push(self.node_el(&n, i, p, cx));
        }
        let area = div()
            .id("board-canvas")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if !paths.paths().is_empty() && this.error.is_none() {
                    cx.emit(BoardViewEvent::DropFiles {
                        world: this.world_at(window.mouse_position()),
                        paths: paths.paths().to_vec(),
                    });
                }
            }))
            .child(
                canvas(
                    move |bounds, _, cx| prep.update(cx, |this, cx| this.set_viewport(bounds, cx)),
                    move |bounds, (), window, cx| {
                        let this = under.read(cx);
                        let p = Self::skin(cx);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            this.paint_under(bounds, p, window);
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(nodes)
            .children(self.labels(p))
            .children(self.handle_el(p))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let this = over.read(cx);
                        let p = Self::skin(cx);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            this.paint_over(bounds, p, window);
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(self.edit_el(p))
            .children(self.style_panel(p, cx));
        root.child(area)
    }
}

impl BoardView {
    fn paint_under(&self, bounds: Bounds<Pixels>, p: Skin, window: &mut Window) {
        let (o, pan, z) = (bounds.origin, self.pan, self.zoom);
        let hair = fill(p.line);
        let muted = fill(p.muted);
        for e in &self.board.edges {
            let Some(g) = edge_geometry(&self.board, e, ARROW_HEAD) else {
                continue;
            };
            let selected = self.selected == Some(BoardSel::Edge(e.id.clone()));
            let pen = edge_pen(e, selected, p, z);
            paint_styled(window, o, pan, z, &g.route, seed_of(&e.id), &pen);
            paint_world_polylines(window, o, pan, z, &g.heads, pen.px, pen.color);
        }
        for n in &self.board.nodes {
            let Some(shape) = shape_of(n) else {
                continue;
            };
            let selected = self.selected == Some(BoardSel::Node(n.id.clone()));
            let lines = node_outline(n);
            if fillable(n)
                && let Some(c) = fill_color(&n.style)
            {
                if n.style.fill_style == FillStyle::Solid {
                    let tint = faded(c, Some(SOLID_FILL_ALPHA));
                    paint_filled(window, o, pan, z, &lines[0], tint);
                } else {
                    let hatch = hatch_lines(n);
                    let hatch_color = faded(c, Some(HATCH_FILL_ALPHA));
                    paint_world_polylines(window, o, pan, z, &hatch, HATCH_PX, hatch_color);
                }
            }
            let unlabeled_text = matches!(&n.kind, BoardNodeKind::Shape { label: None, .. })
                && shape == ShapeKind::Text;
            if unlabeled_text {
                paint_world_polylines(window, o, pan, z, &lines, 1.0, hair);
            } else if shape != ShapeKind::Text {
                let pen = shape_pen(n, selected, p, z);
                paint_styled(window, o, pan, z, &lines[0], seed_of(&n.id), &pen);
                paint_world_polylines(window, o, pan, z, &lines[1..], pen.px, pen.color);
            }
        }
        match &self.drag {
            Some(Drag::Draw { tool, start, cur }) => {
                let kind = tool.shape().unwrap_or(ShapeKind::Rect);
                let (dx, dy) = (cur[0] - start[0], cur[1] - start[1]);
                let lines = shape_polylines(kind, start[0], start[1], dx, dy);
                paint_world_polylines(window, o, pan, z, &lines, 1.0, muted);
            }
            Some(Drag::Connect { from, cur }) => {
                if let Some(n) = self.board.nodes.iter().find(|n| n.id == *from) {
                    let a = node_center(n);
                    let lines = [vec![a, *cur], arrow_head(a, *cur, ARROW_HEAD)];
                    paint_world_polylines(window, o, pan, z, &lines, 1.0, muted);
                }
            }
            _ => {}
        }
    }

    fn paint_over(&self, bounds: Bounds<Pixels>, p: Skin, window: &mut Window) {
        let (o, pan, z) = (bounds.origin, self.pan, self.zoom);
        let ink = fill(p.text);
        for n in &self.board.nodes {
            if shape_of(n).is_some() {
                continue;
            }
            let pen = card_pen(n, self.selected == Some(BoardSel::Node(n.id.clone())), p, z);
            if pen.is_custom() {
                paint_styled(window, o, pan, z, &box_outline(n), seed_of(&n.id), &pen);
            }
        }
        for s in &self.board.strokes {
            let pen = Pen::of(&s.style, &s.color, ink, s.width, true, z);
            paint_styled(window, o, pan, z, &s.points, seed_of(&s.id), &pen);
        }
        if let Some(Drag::Pen { points }) = &self.drag {
            let pts: Vec<_> = points.iter().map(|&w| to_px(o, pan, z, w)).collect();
            paint_polyline(window, &pts, (2.0 * z).max(STROKE_MIN_PX), ink);
        }
        if let Some([x0, y0, x1, y1]) = self.selection_box() {
            let m = HIT_SLOP_PX / z.max(ZOOM_MIN);
            let lines = shape_polylines(
                ShapeKind::Rect,
                x0 - m,
                y0 - m,
                x1 - x0 + 2.0 * m,
                y1 - y0 + 2.0 * m,
            );
            paint_world_polylines(window, o, pan, z, &lines, 1.0, tint(p.text, 0.5));
        }
    }
}

#[cfg(test)]
mod tests;
