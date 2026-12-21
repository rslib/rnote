//! The `.rboard` pane: a pan and zoom canvas of cards, shapes and pen strokes on flat
//! paper, and the miniature that `![[name.rboard]]` shows in a note.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ContentMask, Context, CursorStyle, EventEmitter, FocusHandle,
    Focusable, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, ScrollEvent, Stateful, Task, Window, canvas, div, point, px,
    transparent_black,
};
use rnote_core::{
    Board, BoardEdge, BoardNode, BoardNodeKind, BoardShape, BoardStroke, ShapeKind, board_bounds,
    import_excalidraw, import_json_canvas, parse_board,
};

use crate::fonts::UI;
use crate::paths::Paths;
use crate::style::{MEDIUM, SMALL_PX, UI_PX};
use crate::theme::{Color, Look, Palette, fill, tint};

pub const ZOOM_MIN: f32 = 0.25;
pub const ZOOM_MAX: f32 = 3.0;
const ZOOM_STEP: f32 = 1.25;
const TOOLBAR_H: f32 = 36.0;
const TOOLBAR_GAP: f32 = 16.0;
const FIT_MARGIN: f32 = 40.0;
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
const ARROW_SIZE: (f32, f32) = (140.0, 0.0);
const NODE_PAD: f32 = 8.0;
const NODE_TEXT_PX: f32 = 14.0;
const NODE_BORDER: f32 = 1.0;
const SELECT_BORDER: f32 = 1.5;
const GROUP_HEADER: f32 = 24.0;
const ARROW_HEAD: f32 = 12.0;
const ARROW_SPREAD: f32 = 0.45;
const ELLIPSE_STEPS: usize = 48;
const STROKE_MIN_PX: f32 = 1.0;
const MINI_PAD: f32 = 12.0;
const MINI_SCALE_MAX: f32 = 1.5;
/// Text smaller than this (in px) is not drawn.
const TEXT_MIN_PX: f32 = 5.0;
/// The side (in px) of the corner handle that resizes the selected card or shape.
const HANDLE_PX: f32 = 8.0;
const NODE_MIN: (f32, f32) = (40.0, 24.0);
const SHAPE_MIN: (f32, f32) = (16.0, 16.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardTool {
    Select,
    Text,
    Rect,
    Ellipse,
    Arrow,
    Pen,
}

impl BoardTool {
    const ALL: [BoardTool; 6] = [
        BoardTool::Select,
        BoardTool::Text,
        BoardTool::Rect,
        BoardTool::Ellipse,
        BoardTool::Arrow,
        BoardTool::Pen,
    ];

    fn label(self) -> &'static str {
        match self {
            BoardTool::Select => "Select",
            BoardTool::Text => "Text",
            BoardTool::Rect => "Rect",
            BoardTool::Ellipse => "Ellipse",
            BoardTool::Arrow => "Arrow",
            BoardTool::Pen => "Pen",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardSel {
    Node(String),
    Shape(String),
    Stroke(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardViewEvent {
    /// The serialized board to write.
    Save(String),
    /// A note card was opened: its vault path.
    OpenNote(String),
    /// The board could not be saved, and why.
    Error(String),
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
    },
    Draw {
        tool: BoardTool,
        start: [f32; 2],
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

pub fn clamp_zoom(zoom: f32) -> f32 {
    zoom.clamp(ZOOM_MIN, ZOOM_MAX)
}

pub fn world_to_screen(pan: [f32; 2], zoom: f32, world: [f32; 2]) -> [f32; 2] {
    [world[0] * zoom + pan[0], world[1] * zoom + pan[1]]
}

pub fn screen_to_world(pan: [f32; 2], zoom: f32, screen: [f32; 2]) -> [f32; 2] {
    [(screen[0] - pan[0]) / zoom, (screen[1] - pan[1]) / zoom]
}

/// The pan and zoom that show the whole board, centered, in a viewport of this size.
pub fn fit_view(board: &Board, viewport_w: f32, viewport_h: f32) -> ([f32; 2], f32) {
    let Some((x0, y0, x1, y1)) = board_bounds(board) else {
        return ([0.0, 0.0], 1.0);
    };
    let (bw, bh) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let room_w = (viewport_w - 2.0 * FIT_MARGIN).max(1.0);
    let room_h = (viewport_h - 2.0 * FIT_MARGIN).max(1.0);
    let zoom = clamp_zoom((room_w / bw).min(room_h / bh).min(1.0));
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    (
        [viewport_w / 2.0 - cx * zoom, viewport_h / 2.0 - cy * zoom],
        zoom,
    )
}

fn norm(x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
    (x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h))
}

fn seg_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    };
    let (qx, qy) = (a[0] + t * dx, a[1] + t * dy);
    ((p[0] - qx).powi(2) + (p[1] - qy).powi(2)).sqrt()
}

/// The topmost item at a world point, with the slop of a line at zoom 1.
#[cfg(test)]
pub fn hit_test(board: &Board, x: f32, y: f32) -> Option<BoardSel> {
    hit_test_slop(board, x, y, HIT_SLOP_PX)
}

/// The topmost item at a world point; a line counts as hit within `slop` world units.
fn hit_test_slop(board: &Board, x: f32, y: f32, slop: f32) -> Option<BoardSel> {
    let p = [x, y];
    for s in board.strokes.iter().rev() {
        let reach = s.width / 2.0 + slop;
        let near = match s.points.as_slice() {
            [] => false,
            [only] => seg_dist(p, *only, *only) <= reach,
            pts => pts.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= reach),
        };
        if near {
            return Some(BoardSel::Stroke(s.id.clone()));
        }
    }
    let inside = |n: &BoardNode| {
        let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
        x >= x0 && x <= x1 && y >= y0 && y <= y1
    };
    for n in board
        .nodes
        .iter()
        .rev()
        .filter(|n| !matches!(n.kind, BoardNodeKind::Group { .. }))
    {
        if inside(n) {
            return Some(BoardSel::Node(n.id.clone()));
        }
    }
    for s in board.shapes.iter().rev() {
        if shape_hit(s, p, slop) {
            return Some(BoardSel::Shape(s.id.clone()));
        }
    }
    for n in board
        .nodes
        .iter()
        .rev()
        .filter(|n| matches!(n.kind, BoardNodeKind::Group { .. }))
    {
        let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
        let in_outer = x >= x0 - slop && x <= x1 + slop && y >= y0 - slop && y <= y1 + slop;
        let in_inner = x > x0 + slop && x < x1 - slop && y > y0 + GROUP_HEADER && y < y1 - slop;
        if in_outer && !in_inner {
            return Some(BoardSel::Node(n.id.clone()));
        }
    }
    None
}

fn shape_hit(s: &BoardShape, p: [f32; 2], slop: f32) -> bool {
    let (x0, y0, x1, y1) = norm(s.x, s.y, s.w, s.h);
    match s.kind {
        ShapeKind::Line | ShapeKind::Arrow => {
            seg_dist(p, [s.x, s.y], [s.x + s.w, s.y + s.h]) <= slop
        }
        ShapeKind::Ellipse => {
            let (rx, ry) = ((x1 - x0) / 2.0 + slop, (y1 - y0) / 2.0 + slop);
            let (dx, dy) = (p[0] - (x0 + x1) / 2.0, p[1] - (y0 + y1) / 2.0);
            (dx / rx).powi(2) + (dy / ry).powi(2) <= 1.0
        }
        ShapeKind::Diamond => {
            let (rx, ry) = ((x1 - x0) / 2.0 + slop, (y1 - y0) / 2.0 + slop);
            let (dx, dy) = (p[0] - (x0 + x1) / 2.0, p[1] - (y0 + y1) / 2.0);
            dx.abs() / rx + dy.abs() / ry <= 1.0
        }
        ShapeKind::Rect | ShapeKind::Text => {
            p[0] >= x0 - slop && p[0] <= x1 + slop && p[1] >= y0 - slop && p[1] <= y1 + slop
        }
    }
}

/// The outline of a shape as polylines in the shape's own coordinates.
pub fn shape_polylines(kind: ShapeKind, x: f32, y: f32, w: f32, h: f32) -> Vec<Vec<[f32; 2]>> {
    let (x0, y0, x1, y1) = norm(x, y, w, h);
    match kind {
        ShapeKind::Rect | ShapeKind::Text => {
            vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]]
        }
        ShapeKind::Diamond => {
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            vec![vec![[cx, y0], [x1, cy], [cx, y1], [x0, cy], [cx, y0]]]
        }
        ShapeKind::Ellipse => {
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let (rx, ry) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
            let ring = (0..=ELLIPSE_STEPS)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / ELLIPSE_STEPS as f32;
                    [cx + rx * a.cos(), cy + ry * a.sin()]
                })
                .collect();
            vec![ring]
        }
        ShapeKind::Line => vec![vec![[x, y], [x + w, y + h]]],
        ShapeKind::Arrow => {
            let (a, b) = ([x, y], [x + w, y + h]);
            let mut out = vec![vec![a, b]];
            let head = arrow_head(a, b, ARROW_HEAD);
            if !head.is_empty() {
                out.push(head);
            }
            out
        }
    }
}

/// The two barbs of an arrow head at `to`, as one polyline through the tip.
pub fn arrow_head(from: [f32; 2], to: [f32; 2], len: f32) -> Vec<[f32; 2]> {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    if dx == 0.0 && dy == 0.0 {
        return Vec::new();
    }
    let back = (dy).atan2(dx) + std::f32::consts::PI;
    let barb = |a: f32| {
        [
            to[0] + len * (back + a).cos(),
            to[1] + len * (back + a).sin(),
        ]
    };
    vec![barb(ARROW_SPREAD), to, barb(-ARROW_SPREAD)]
}

/// Where the line from the center of `n` toward `toward` leaves the card.
fn edge_point(n: &BoardNode, toward: [f32; 2]) -> [f32; 2] {
    let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (dx, dy) = (toward[0] - cx, toward[1] - cy);
    let (hw, hh) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
    if dx == 0.0 && dy == 0.0 {
        return [cx, cy];
    }
    let tx = if dx == 0.0 { f32::MAX } else { hw / dx.abs() };
    let ty = if dy == 0.0 { f32::MAX } else { hh / dy.abs() };
    let t = tx.min(ty).min(1.0);
    [cx + dx * t, cy + dy * t]
}

/// The segment of an edge, from card edge to card edge, when both cards exist.
fn edge_line(board: &Board, e: &BoardEdge) -> Option<([f32; 2], [f32; 2])> {
    let from = board.nodes.iter().find(|n| n.id == e.from)?;
    let to = board.nodes.iter().find(|n| n.id == e.to)?;
    let center = |n: &BoardNode| [n.x + n.w / 2.0, n.y + n.h / 2.0];
    Some((edge_point(from, center(to)), edge_point(to, center(from))))
}

fn used_ids(board: &Board) -> std::collections::HashSet<&str> {
    board
        .nodes
        .iter()
        .map(|n| n.id.as_str())
        .chain(board.edges.iter().map(|e| e.id.as_str()))
        .chain(board.shapes.iter().map(|s| s.id.as_str()))
        .chain(board.strokes.iter().map(|s| s.id.as_str()))
        .collect()
}

fn next_id(board: &Board, prefix: &str) -> String {
    let used = used_ids(board);
    (1..)
        .map(|n| format!("{prefix}-{n}"))
        .find(|id| !used.contains(id.as_str()))
        .unwrap_or_default()
}

pub fn add_text_node(board: &mut Board, x: f32, y: f32, w: f32, h: f32) -> String {
    let id = next_id(board, "node");
    board.nodes.push(BoardNode {
        id: id.clone(),
        x,
        y,
        w,
        h,
        color: None,
        kind: BoardNodeKind::Text {
            text: String::new(),
        },
    });
    id
}

pub fn add_shape(board: &mut Board, kind: ShapeKind, x: f32, y: f32, w: f32, h: f32) -> String {
    let id = next_id(board, "shape");
    board.shapes.push(BoardShape {
        id: id.clone(),
        kind,
        x,
        y,
        w,
        h,
        label: None,
        color: None,
    });
    id
}

/// Adds a pen stroke of at least two points.
pub fn add_stroke(board: &mut Board, points: Vec<[f32; 2]>) -> Option<String> {
    if points.len() < 2 {
        return None;
    }
    let id = next_id(board, "stroke");
    board.strokes.push(BoardStroke {
        id: id.clone(),
        points,
        width: 2.0,
        color: None,
    });
    Some(id)
}

pub fn item_origin(board: &Board, sel: &BoardSel) -> Option<[f32; 2]> {
    match sel {
        BoardSel::Node(id) => board.nodes.iter().find(|n| n.id == *id).map(|n| [n.x, n.y]),
        BoardSel::Shape(id) => board
            .shapes
            .iter()
            .find(|s| s.id == *id)
            .map(|s| [s.x, s.y]),
        BoardSel::Stroke(id) => board
            .strokes
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| s.points.first().copied()),
    }
}

/// Moves a card or shape so its corner is at `to`, a stroke by the shift of its first point.
pub fn set_item_origin(board: &mut Board, sel: &BoardSel, to: [f32; 2]) -> bool {
    match sel {
        BoardSel::Node(id) => board.nodes.iter_mut().find(|n| n.id == *id).map(|n| {
            n.x = to[0];
            n.y = to[1];
        }),
        BoardSel::Shape(id) => board.shapes.iter_mut().find(|s| s.id == *id).map(|s| {
            s.x = to[0];
            s.y = to[1];
        }),
        BoardSel::Stroke(id) => board.strokes.iter_mut().find(|s| s.id == *id).map(|s| {
            let Some(first) = s.points.first().copied() else {
                return;
            };
            let (dx, dy) = (to[0] - first[0], to[1] - first[1]);
            for p in &mut s.points {
                p[0] += dx;
                p[1] += dy;
            }
        }),
    }
    .is_some()
}

/// Removes an item; removing a card also removes the edges that touch it.
pub fn delete_item(board: &mut Board, sel: &BoardSel) -> bool {
    match sel {
        BoardSel::Node(id) => {
            let before = board.nodes.len();
            board.nodes.retain(|n| n.id != *id);
            board.edges.retain(|e| e.from != *id && e.to != *id);
            board.nodes.len() != before
        }
        BoardSel::Shape(id) => {
            let before = board.shapes.len();
            board.shapes.retain(|s| s.id != *id);
            board.shapes.len() != before
        }
        BoardSel::Stroke(id) => {
            let before = board.strokes.len();
            board.strokes.retain(|s| s.id != *id);
            board.strokes.len() != before
        }
    }
}

fn is_boxy(kind: ShapeKind) -> bool {
    matches!(
        kind,
        ShapeKind::Rect | ShapeKind::Ellipse | ShapeKind::Diamond
    )
}

/// The box of a card or of a rect, ellipse or diamond: the items with a resize handle.
fn resizable_box(board: &Board, sel: &BoardSel) -> Option<(f32, f32, f32, f32)> {
    match sel {
        BoardSel::Node(id) => board
            .nodes
            .iter()
            .find(|n| n.id == *id)
            .map(|n| norm(n.x, n.y, n.w, n.h)),
        BoardSel::Shape(id) => board
            .shapes
            .iter()
            .find(|s| s.id == *id && is_boxy(s.kind))
            .map(|s| norm(s.x, s.y, s.w, s.h)),
        BoardSel::Stroke(_) => None,
    }
}

/// Sets the size of a card or of a rect, ellipse or diamond, keeping its top-left corner.
/// A card is at least 40 x 24 and a shape at least 16 x 16.
pub fn resize_item(board: &mut Board, sel: &BoardSel, w: f32, h: f32) -> bool {
    let fit = |min: (f32, f32), x: &mut f32, y: &mut f32, bw: &mut f32, bh: &mut f32| {
        if *bw < 0.0 {
            *x += *bw;
        }
        if *bh < 0.0 {
            *y += *bh;
        }
        *bw = w.max(min.0);
        *bh = h.max(min.1);
    };
    match sel {
        BoardSel::Node(id) => board.nodes.iter_mut().find(|n| n.id == *id).map(|n| {
            fit(NODE_MIN, &mut n.x, &mut n.y, &mut n.w, &mut n.h);
        }),
        BoardSel::Shape(id) => board
            .shapes
            .iter_mut()
            .find(|s| s.id == *id && is_boxy(s.kind))
            .map(|s| {
                fit(SHAPE_MIN, &mut s.x, &mut s.y, &mut s.w, &mut s.h);
            }),
        BoardSel::Stroke(_) => None,
    }
    .is_some()
}

fn sel_exists(board: &Board, sel: &BoardSel) -> bool {
    match sel {
        BoardSel::Node(id) => board.nodes.iter().any(|n| n.id == *id),
        BoardSel::Shape(id) => board.shapes.iter().any(|s| s.id == *id),
        BoardSel::Stroke(id) => board.strokes.iter().any(|s| s.id == *id),
    }
}

fn node_text_mut<'a>(board: &'a mut Board, id: &str) -> Option<&'a mut String> {
    board
        .nodes
        .iter_mut()
        .find(|n| n.id == id)
        .and_then(|n| match &mut n.kind {
            BoardNodeKind::Text { text } => Some(text),
            _ => None,
        })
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

fn item_color(c: &Option<String>, default: Hsla) -> Hsla {
    c.as_deref().and_then(preset_color).map_or(default, fill)
}

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(s, _)| s)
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

fn to_px(origin: Point<Pixels>, pan: [f32; 2], zoom: f32, world: [f32; 2]) -> Point<Pixels> {
    let s = world_to_screen(pan, zoom, world);
    point(origin.x + px(s[0]), origin.y + px(s[1]))
}

fn paint_polyline(window: &mut Window, pts: &[Point<Pixels>], width: f32, color: Hsla) {
    let Some((first, rest)) = pts.split_first() else {
        return;
    };
    if rest.is_empty() {
        return;
    }
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(*first);
    for p in rest {
        b.line_to(*p);
    }
    // A path fails to build only for bad geometry; the rest of the board still paints.
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

fn paint_world_polylines(
    window: &mut Window,
    origin: Point<Pixels>,
    pan: [f32; 2],
    zoom: f32,
    lines: &[Vec<[f32; 2]>],
    width: f32,
    color: Hsla,
) {
    for line in lines {
        let pts: Vec<_> = line.iter().map(|&w| to_px(origin, pan, zoom, w)).collect();
        paint_polyline(window, &pts, width, color);
    }
}

/// Paints a crisp miniature of `board` that fits `bounds`: card outlines, edges, shapes
/// and strokes in hairlines, with no text.
pub fn paint_miniature(board: &Board, bounds: Bounds<Pixels>, p: Palette, window: &mut Window) {
    let Some((x0, y0, x1, y1)) = board_bounds(board) else {
        return;
    };
    let w = bounds.size.width.as_f32() - 2.0 * MINI_PAD;
    let h = bounds.size.height.as_f32() - 2.0 * MINI_PAD;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let (bw, bh) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let zoom = (w / bw).min(h / bh).min(MINI_SCALE_MAX);
    let pan = [
        MINI_PAD + (w - bw * zoom) / 2.0 - x0 * zoom,
        MINI_PAD + (h - bh * zoom) / 2.0 - y0 * zoom,
    ];
    let o = bounds.origin;
    let ink = tint(p.ink, 0.7);
    let muted = fill(p.muted);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for e in &board.edges {
            if let Some((a, b)) = edge_line(board, e) {
                let lines = [vec![a, b], arrow_head(a, b, ARROW_HEAD / zoom.max(0.5))];
                paint_world_polylines(window, o, pan, zoom, &lines, 1.0, muted);
            }
        }
        for n in &board.nodes {
            let lines = shape_polylines(ShapeKind::Rect, n.x, n.y, n.w, n.h);
            paint_world_polylines(window, o, pan, zoom, &lines, 1.0, ink);
        }
        for s in &board.shapes {
            let lines = shape_polylines(s.kind, s.x, s.y, s.w, s.h);
            paint_world_polylines(window, o, pan, zoom, &lines, 1.0, item_color(&s.color, ink));
        }
        for s in &board.strokes {
            let lines = [s.points.clone()];
            let color = item_color(&s.color, ink);
            paint_world_polylines(window, o, pan, zoom, &lines, 1.5, color);
        }
    });
}

pub struct BoardView {
    board: Board,
    /// Why the file cannot be shown; the file is never written while this is set.
    error: Option<String>,
    pan: [f32; 2],
    zoom: f32,
    tool: BoardTool,
    selected: Option<BoardSel>,
    drag: Option<Drag>,
    /// The text card that takes typing.
    editing: Option<String>,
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
        BoardView {
            board,
            error,
            pan: [0.0, 0.0],
            zoom: 1.0,
            tool: BoardTool::Select,
            selected: None,
            drag: None,
            editing: None,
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
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    #[cfg(test)]
    pub fn node_count(&self) -> usize {
        self.board.nodes.len()
    }

    /// Draws a rect, as a user's edit does.
    #[cfg(test)]
    pub fn edit_for_test(&mut self, cx: &mut Context<Self>) {
        self.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx);
    }

    #[cfg(test)]
    pub fn shape_count(&self) -> usize {
        self.board.shapes.len()
    }

    pub fn is_dirty(&self) -> bool {
        self.pending || self.inflight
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
        if text == self.last_text {
            self.base = hash.to_string();
            return;
        }
        if self.is_dirty() {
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
                self.editing = None;
            }
            Err(e) => self.error = Some(e),
        }
        self.last_text = text.to_string();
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

    /// Resumes a stopped save after the board moved to a new path.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if self.stopped {
            self.stopped = false;
            if self.pending && !self.inflight && self.conflict.is_none() {
                self.schedule_save(SAVE_PAUSE, cx);
            }
        }
    }

    /// The file changed under the save: its text and hash on disk now. The edits here
    /// stay until the user picks a side.
    pub fn conflict(&mut self, text: &str, hash: &str, cx: &mut Context<Self>) {
        self.inflight = false;
        self.pending = true;
        if text == self.last_text {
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
            let _ = this.update(cx, |this, cx| this.flush(cx));
        }));
    }

    /// Sends the board to save, unless a save waits for its answer or the user must
    /// pick between the edits and the disk first.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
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

    /// The bottom-right corner of the selected card or shape, in canvas px.
    fn handle_corner(&self) -> Option<[f32; 2]> {
        let (_, _, x1, y1) = resizable_box(&self.board, self.selected.as_ref()?)?;
        Some(world_to_screen(self.pan, self.zoom, [x1, y1]))
    }

    /// The selected item when the canvas point `local` is on its resize handle.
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
            && delete_item(&mut self.board, &sel)
        {
            self.editing = None;
            self.mark_dirty(cx);
        }
        cx.notify();
    }

    fn set_tool(&mut self, tool: BoardTool, cx: &mut Context<Self>) {
        self.tool = tool;
        self.editing = None;
        cx.notify();
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.error.is_some() {
            return;
        }
        if self.editing.take().is_some() {
            self.mark_dirty(cx);
        }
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
                        let open = e.modifiers.platform || e.click_count >= 2;
                        if let BoardSel::Node(id) = &sel
                            && let Some(n) = self.board.nodes.iter().find(|n| n.id == *id)
                        {
                            match &n.kind {
                                BoardNodeKind::Note { path } if open => {
                                    cx.emit(BoardViewEvent::OpenNote(path.clone()));
                                    self.drag = None;
                                    cx.notify();
                                    return;
                                }
                                BoardNodeKind::Text { .. } if e.click_count >= 2 => {
                                    self.editing = Some(id.clone());
                                    self.drag = None;
                                    cx.notify();
                                    return;
                                }
                                _ => {}
                            }
                        }
                        let origin = item_origin(&self.board, &sel).unwrap_or(at);
                        self.drag = Some(Drag::Move {
                            sel,
                            start: at,
                            origin,
                            moved: false,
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
            self.drag = None;
            return;
        }
        let at = self.world_at(e.position);
        let local = self.local(e.position);
        let zoom = self.zoom;
        match self.drag.as_mut() {
            Some(Drag::Pan { mouse, pan }) => {
                self.pan = [pan[0] + local[0] - mouse[0], pan[1] + local[1] - mouse[1]];
            }
            Some(Drag::Move {
                sel,
                start,
                origin,
                moved,
            }) => {
                let to = [origin[0] + at[0] - start[0], origin[1] + at[1] - start[1]];
                *moved |= (at[0] - start[0]).abs() * zoom + (at[1] - start[1]).abs() * zoom > 1.0;
                if *moved {
                    set_item_origin(&mut self.board, sel, to);
                }
            }
            Some(Drag::Resize { sel, moved }) => {
                if let Some((x0, y0, ..)) = resizable_box(&self.board, sel) {
                    *moved |= resize_item(&mut self.board, sel, at[0] - x0, at[1] - y0);
                }
            }
            Some(Drag::Draw { cur, .. }) => *cur = at,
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
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        match drag {
            Drag::Pan { .. } => {}
            Drag::Move { moved, .. } => {
                if moved {
                    self.mark_dirty(cx);
                }
            }
            Drag::Resize { moved, .. } => {
                if moved {
                    self.mark_dirty(cx);
                }
            }
            Drag::Pen { points } => {
                if let Some(id) = add_stroke(&mut self.board, points) {
                    self.selected = Some(BoardSel::Stroke(id));
                    self.mark_dirty(cx);
                }
            }
            Drag::Draw { tool, start, cur } => {
                self.finish_draw(tool, start, cur, cx);
            }
        }
        cx.notify();
    }

    fn finish_draw(
        &mut self,
        tool: BoardTool,
        start: [f32; 2],
        cur: [f32; 2],
        cx: &mut Context<Self>,
    ) {
        let (dx, dy) = (cur[0] - start[0], cur[1] - start[1]);
        let click = (dx.abs() + dy.abs()) * self.zoom < CLICK_SLOP;
        let arrow = tool == BoardTool::Arrow;
        let (x, y, w, h) = if click {
            let (w, h) = match tool {
                BoardTool::Text => NODE_SIZE,
                BoardTool::Arrow => ARROW_SIZE,
                _ => SHAPE_SIZE,
            };
            (start[0], start[1], w, h)
        } else if arrow {
            (start[0], start[1], dx, dy)
        } else {
            let (x0, y0, x1, y1) = norm(start[0], start[1], dx, dy);
            (x0, y0, x1 - x0, y1 - y0)
        };
        let sel = match tool {
            BoardTool::Text => {
                let id = add_text_node(&mut self.board, x, y, w, h);
                self.editing = Some(id.clone());
                BoardSel::Node(id)
            }
            BoardTool::Rect => {
                BoardSel::Shape(add_shape(&mut self.board, ShapeKind::Rect, x, y, w, h))
            }
            BoardTool::Ellipse => {
                BoardSel::Shape(add_shape(&mut self.board, ShapeKind::Ellipse, x, y, w, h))
            }
            BoardTool::Arrow => {
                BoardSel::Shape(add_shape(&mut self.board, ShapeKind::Arrow, x, y, w, h))
            }
            BoardTool::Select | BoardTool::Pen => return,
        };
        self.selected = Some(sel);
        self.tool = BoardTool::Select;
        self.mark_dirty(cx);
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(UI_PX * 1.5));
        if e.modifiers.platform {
            let at = self.local(e.position);
            let factor = (-d.y.as_f32() / 200.0).exp();
            self.zoom_at(at, self.zoom * factor);
        } else {
            self.pan = [self.pan[0] + d.x.as_f32(), self.pan[1] + d.y.as_f32()];
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = &k.modifiers;
        if let Some(id) = self.editing.clone() {
            let typed = !m.platform && !m.control;
            let done = match k.key.as_str() {
                "escape" => {
                    self.editing = None;
                    true
                }
                "backspace" if !m.platform && !m.control && !m.alt => {
                    node_text_mut(&mut self.board, &id).is_some_and(|t| t.pop().is_some())
                }
                "enter" => node_text_mut(&mut self.board, &id).is_some_and(|t| {
                    t.push('\n');
                    true
                }),
                _ if typed => match &k.key_char {
                    Some(c) => node_text_mut(&mut self.board, &id).is_some_and(|t| {
                        t.push_str(c);
                        true
                    }),
                    None => false,
                },
                _ => false,
            };
            if done {
                self.mark_dirty(cx);
                cx.stop_propagation();
            }
            return;
        }
        if m.platform || m.control || m.alt {
            return;
        }
        match (k.key.as_str(), k.key_char.as_deref()) {
            ("backspace" | "delete", _) => self.delete_selected(cx),
            ("escape", _) => {
                self.selected = None;
                self.tool = BoardTool::Select;
                cx.notify();
            }
            (_, Some("+" | "=")) => self.zoom_by(ZOOM_STEP, cx),
            (_, Some("-")) => self.zoom_by(1.0 / ZOOM_STEP, cx),
            (_, Some("0")) => self.fit(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn palette(cx: &App) -> Palette {
        cx.try_global::<Look>()
            .map_or(Palette::LIGHT, |l| l.palette)
    }

    fn button(
        &self,
        id: &'static str,
        label: String,
        active: bool,
        p: Palette,
    ) -> Stateful<gpui_kit::Div> {
        let (color, line) = if active {
            (fill(p.ink), fill(p.ink))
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
            .hover(move |s| s.text_color(fill(p.ink)))
            .child(label)
    }

    fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut row = h_flex()
            .h(px(TOOLBAR_H))
            .flex_none()
            .px(px(TOOLBAR_GAP))
            .gap(px(TOOLBAR_GAP))
            .items_center()
            .border_b_1()
            .border_color(fill(p.hairline))
            .text_size(px(UI_PX));
        for (i, tool) in BoardTool::ALL.into_iter().enumerate() {
            let id = [
                "tool-select",
                "tool-text",
                "tool-rect",
                "tool-ellipse",
                "tool-arrow",
                "tool-pen",
            ][i];
            row = row.child(
                self.button(id, tool.label().to_string(), self.tool == tool, p)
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
            .child(div().w(px(1.0)).h(px(14.0)).bg(fill(p.hairline)))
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

    fn visible(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let (x0, y0, x1, y1) = norm(x, y, w, h);
        let a = world_to_screen(self.pan, self.zoom, [x0, y0]);
        let b = world_to_screen(self.pan, self.zoom, [x1, y1]);
        self.viewport[0] <= 0.0
            || (b[0] >= 0.0 && a[0] <= self.viewport[0] && b[1] >= 0.0 && a[1] <= self.viewport[1])
    }

    fn node_el(&self, n: &BoardNode, p: Palette) -> AnyElement {
        let z = self.zoom;
        let s = world_to_screen(self.pan, z, [n.x.min(n.x + n.w), n.y.min(n.y + n.h)]);
        let selected = self.selected == Some(BoardSel::Node(n.id.clone()));
        let editing = self.editing.as_deref() == Some(n.id.as_str());
        let base = item_color(&n.color, fill(p.hairline));
        let font = NODE_TEXT_PX * z;
        let show_text = font >= TEXT_MIN_PX;
        let group = matches!(n.kind, BoardNodeKind::Group { .. });
        let mut el = div()
            .absolute()
            .left(px(s[0]))
            .top(px(s[1]))
            .w(px(n.w.abs() * z))
            .h(px(n.h.abs() * z))
            .overflow_hidden()
            .p(px(NODE_PAD * z))
            .border(px(if selected { SELECT_BORDER } else { NODE_BORDER }))
            .border_color(if selected { fill(p.ink) } else { base })
            .text_size(px(font))
            .text_color(fill(p.ink));
        if !group {
            el = el.bg(fill(p.paper));
        }
        if !show_text {
            return el.into_any_element();
        }
        match &n.kind {
            BoardNodeKind::Text { text } => {
                let empty = text.is_empty() && !editing;
                el = el.whitespace_normal().child(if empty {
                    "Text".to_string()
                } else {
                    text.clone()
                });
                if empty {
                    el = el.text_color(tint(p.ink, 0.3));
                }
                if editing {
                    el = el.child(div().w(px(1.0)).h(px(font)).bg(fill(p.rule)));
                }
            }
            BoardNodeKind::Note { path } => {
                el = el
                    .flex()
                    .flex_col()
                    .gap(px(2.0 * z))
                    .child(
                        div()
                            .font_weight(MEDIUM)
                            .truncate()
                            .child(stem(path).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(SMALL_PX * z))
                            .text_color(fill(p.muted))
                            .truncate()
                            .child(path.clone()),
                    );
            }
            BoardNodeKind::File { path } => {
                el = el.text_color(fill(p.muted)).truncate().child(path.clone());
            }
            BoardNodeKind::Link { url } => {
                el = el
                    .truncate()
                    .underline()
                    .text_decoration_color(fill(p.link_line))
                    .child(url.clone());
            }
            BoardNodeKind::Group { label } => {
                el = el
                    .p(px(NODE_PAD * z))
                    .text_size(px(SMALL_PX * z))
                    .text_color(fill(p.muted))
                    .child(label.clone());
            }
        }
        el.into_any_element()
    }

    fn label_el(&self, text: &str, center: [f32; 2], p: Palette) -> AnyElement {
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
            .text_color(fill(p.ink))
            .child(div().px(px(4.0)).bg(fill(p.paper)).child(text.to_string()))
            .into_any_element()
    }

    fn labels(&self, p: Palette) -> Vec<AnyElement> {
        if NODE_TEXT_PX * self.zoom < TEXT_MIN_PX {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in &self.board.edges {
            if let (Some(label), Some((a, b))) = (&e.label, edge_line(&self.board, e)) {
                out.push(self.label_el(label, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], p));
            }
        }
        for s in &self.board.shapes {
            if let Some(label) = &s.label {
                let c = [s.x + s.w / 2.0, s.y + s.h / 2.0];
                out.push(self.label_el(label, c, p));
            }
        }
        out
    }

    fn selection_box(&self) -> Option<[f32; 4]> {
        let (x0, y0, x1, y1) = match self.selected.as_ref()? {
            BoardSel::Node(_) => return None,
            BoardSel::Shape(id) => {
                let s = self.board.shapes.iter().find(|s| s.id == *id)?;
                norm(s.x, s.y, s.w, s.h)
            }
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

    fn action(&self, id: &'static str, label: &str, p: Palette) -> Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .cursor(CursorStyle::PointingHand)
            .text_color(fill(p.ink))
            .underline()
            .text_decoration_color(fill(p.link_line))
            .child(label.to_string())
    }

    /// The line under the toolbar while the file on disk and the edits here differ.
    fn conflict_banner(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.conflict.as_ref()?;
        Some(
            h_flex()
                .h(px(TOOLBAR_H))
                .flex_none()
                .px(px(TOOLBAR_GAP))
                .gap(px(TOOLBAR_GAP))
                .items_center()
                .border_b_1()
                .border_color(fill(p.hairline))
                .text_size(px(UI_PX))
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

    /// The square at the bottom-right corner of the selected card or shape.
    fn handle_el(&self, p: Palette) -> Option<AnyElement> {
        let c = self.handle_corner()?;
        Some(
            div()
                .absolute()
                .left(px(c[0] - HANDLE_PX / 2.0))
                .top(px(c[1] - HANDLE_PX / 2.0))
                .w(px(HANDLE_PX))
                .h(px(HANDLE_PX))
                .bg(fill(p.ink))
                .into_any_element(),
        )
    }

    fn error_page(&self, message: String, p: Palette) -> AnyElement {
        div()
            .flex_1()
            .p(px(TOOLBAR_GAP * 2.0))
            .text_size(px(UI_PX))
            .text_color(fill(p.muted))
            .child(format!(
                "This board cannot be read, so rnote leaves the file as it is. {message}"
            ))
            .into_any_element()
    }
}

impl Render for BoardView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Self::palette(cx);
        let root = v_flex()
            .id("rnote-board")
            .size_full()
            .bg(fill(p.paper))
            .track_focus(&self.focus)
            .key_context("Board")
            .on_key_down(cx.listener(Self::on_key))
            .font_family(UI)
            .text_size(px(UI_PX))
            .text_color(fill(p.ink))
            .child(self.toolbar(p, cx))
            .children(self.conflict_banner(p, cx));
        if let Some(e) = self.error.clone() {
            return root.child(self.error_page(e, p));
        }
        let (under, over, prep) = (cx.entity(), cx.entity(), cx.entity());
        let cursor = if self.tool == BoardTool::Select {
            CursorStyle::Arrow
        } else {
            CursorStyle::Crosshair
        };
        let nodes: Vec<AnyElement> = self
            .board
            .nodes
            .iter()
            .filter(|n| self.visible(n.x, n.y, n.w, n.h))
            .map(|n| self.node_el(n, p))
            .collect();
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
            .child(
                canvas(
                    move |bounds, _, cx| prep.update(cx, |this, cx| this.set_viewport(bounds, cx)),
                    move |bounds, (), window, cx| {
                        let this = under.read(cx);
                        let p = Self::palette(cx);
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
                        let p = Self::palette(cx);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            this.paint_over(bounds, p, window);
                        });
                    },
                )
                .absolute()
                .size_full(),
            );
        root.child(area)
    }
}

impl BoardView {
    fn paint_under(&self, bounds: Bounds<Pixels>, p: Palette, window: &mut Window) {
        let (o, pan, z) = (bounds.origin, self.pan, self.zoom);
        let hair = fill(p.hairline);
        let muted = fill(p.muted);
        for e in &self.board.edges {
            let Some((a, b)) = edge_line(&self.board, e) else {
                continue;
            };
            let color = item_color(&e.color, muted);
            let lines = [vec![a, b], arrow_head(a, b, ARROW_HEAD)];
            paint_world_polylines(window, o, pan, z, &lines, 1.5, color);
        }
        for s in &self.board.shapes {
            let selected = self.selected == Some(BoardSel::Shape(s.id.clone()));
            let color = if selected {
                fill(p.ink)
            } else {
                item_color(&s.color, fill(p.ink))
            };
            let lines = shape_polylines(s.kind, s.x, s.y, s.w, s.h);
            if s.kind == ShapeKind::Text && s.label.is_none() {
                paint_world_polylines(window, o, pan, z, &lines, 1.0, hair);
            } else if s.kind != ShapeKind::Text {
                paint_world_polylines(window, o, pan, z, &lines, 1.5, color);
            }
        }
        if let Some(Drag::Draw { tool, start, cur }) = &self.drag {
            let (dx, dy) = (cur[0] - start[0], cur[1] - start[1]);
            let kind = match tool {
                BoardTool::Ellipse => ShapeKind::Ellipse,
                BoardTool::Arrow => ShapeKind::Arrow,
                _ => ShapeKind::Rect,
            };
            let lines = shape_polylines(kind, start[0], start[1], dx, dy);
            paint_world_polylines(window, o, pan, z, &lines, 1.0, muted);
        }
    }

    fn paint_over(&self, bounds: Bounds<Pixels>, p: Palette, window: &mut Window) {
        let (o, pan, z) = (bounds.origin, self.pan, self.zoom);
        let ink = fill(p.ink);
        for s in &self.board.strokes {
            let pts: Vec<_> = s.points.iter().map(|&w| to_px(o, pan, z, w)).collect();
            let width = (s.width * z).max(STROKE_MIN_PX);
            paint_polyline(window, &pts, width, item_color(&s.color, ink));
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
            paint_world_polylines(window, o, pan, z, &lines, 1.0, tint(p.ink, 0.5));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use gpui_kit::{
        Entity, Modifiers, MouseButton, MouseDownEvent, ScrollDelta, VisualTestContext,
    };

    use super::*;

    fn view_of(
        text: &str,
        cx: &mut TestAppContext,
    ) -> (Entity<BoardView>, Rc<RefCell<Vec<BoardViewEvent>>>) {
        let view = cx.new(|cx| BoardView::new(text, "h0", cx));
        let log = Rc::new(RefCell::new(Vec::new()));
        let sink = log.clone();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, ev: &BoardViewEvent, _| {
                sink.borrow_mut().push(ev.clone())
            })
            .detach()
        });
        (view, log)
    }

    fn settle(cx: &mut TestAppContext) {
        cx.executor()
            .advance_clock(SAVE_PAUSE + Duration::from_millis(1));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_draw_adds_the_item_and_one_debounced_save_follows(cx: &mut TestAppContext) {
        let (view, log) = view_of("{}", cx);
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [10.0, 20.0], [110.0, 70.0], cx);
            v.finish_draw(BoardTool::Ellipse, [0.0, 0.0], [0.0, 0.0], cx);
        });
        assert!(log.borrow().is_empty(), "the save waits for a pause");
        settle(cx);
        let saved = log.borrow().clone();
        assert_eq!(saved.len(), 1);
        let BoardViewEvent::Save(text) = &saved[0] else {
            panic!("a save")
        };
        let board = parse_board(text).unwrap();
        assert_eq!(board.shapes.len(), 2);
        assert_eq!(
            (board.shapes[0].x, board.shapes[0].w, board.shapes[0].h),
            (10.0, 100.0, 50.0)
        );
        assert_eq!(
            board.shapes[1].w, SHAPE_SIZE.0,
            "a click makes the default size"
        );
        assert_eq!(view.read_with(cx, |v, _| v.tool), BoardTool::Select);
    }

    #[gpui_kit::test]
    fn a_save_waits_for_its_answer_and_goes_again_with_what_came_after(cx: &mut TestAppContext) {
        let (view, log) = view_of("{}", cx);
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx)
        });
        settle(cx);
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [60.0, 0.0], [90.0, 50.0], cx)
        });
        settle(cx);
        assert_eq!(
            log.borrow().len(),
            1,
            "no second save before the first answers"
        );
        view.update(cx, |v, cx| v.saved("h1".into(), cx));
        settle(cx);
        assert_eq!(log.borrow().len(), 2);
        assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h1");
        view.update(cx, |v, cx| v.saved("h2".into(), cx));
        assert!(!view.read_with(cx, |v, _| v.is_dirty()));
    }

    const THEIRS: &str = r#"{"shapes":[{"id":"t","kind":"rect","x":0,"y":0,"w":5,"h":5}]}"#;

    fn conflicted(
        cx: &mut TestAppContext,
    ) -> (Entity<BoardView>, Rc<RefCell<Vec<BoardViewEvent>>>) {
        let (view, log) = view_of("{}", cx);
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx)
        });
        settle(cx);
        assert_eq!(log.borrow().len(), 1);
        view.update(cx, |v, cx| v.conflict(THEIRS, "h9", cx));
        (view, log)
    }

    #[gpui_kit::test]
    fn a_conflict_pauses_autosave_and_keeps_the_base(cx: &mut TestAppContext) {
        let (view, log) = conflicted(cx);
        assert!(view.read_with(cx, |v, _| v.has_conflict()
            && v.is_dirty()
            && !v.is_saving()));
        assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h0");
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [60.0, 0.0], [90.0, 50.0], cx);
            v.flush(cx);
        });
        settle(cx);
        assert_eq!(
            log.borrow().len(),
            1,
            "no save while the user has not picked"
        );
    }

    #[gpui_kit::test]
    fn keep_yours_saves_the_edits_on_the_disk_hash(cx: &mut TestAppContext) {
        let (view, log) = conflicted(cx);
        view.update(cx, |v, cx| v.keep_yours(cx));
        assert!(!view.read_with(cx, |v, _| v.has_conflict()));
        assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h9");
        assert_eq!(log.borrow().len(), 2);
        let BoardViewEvent::Save(text) = log.borrow()[1].clone() else {
            panic!("a save")
        };
        assert_eq!(parse_board(&text).unwrap().shapes.len(), 1);
        assert_eq!(parse_board(&text).unwrap().shapes[0].w, 50.0);
    }

    #[gpui_kit::test]
    fn reload_disk_takes_the_disk_and_clears_the_edits(cx: &mut TestAppContext) {
        let (view, log) = conflicted(cx);
        view.update(cx, |v, cx| v.reload_disk(cx));
        settle(cx);
        assert!(view.read_with(cx, |v, _| !v.has_conflict() && !v.is_dirty()));
        assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h9");
        assert_eq!(view.read_with(cx, |v, _| v.board.shapes[0].id.clone()), "t");
        assert_eq!(log.borrow().len(), 1, "nothing saves after a reload");
    }

    #[gpui_kit::test]
    fn a_disk_change_under_unsaved_edits_is_a_conflict(cx: &mut TestAppContext) {
        let (view, _) = view_of("{}", cx);
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx)
        });
        view.update(cx, |v, cx| v.disk_changed(THEIRS, "h1", cx));
        assert!(view.read_with(cx, |v, _| v.has_conflict()));
        assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h0");
        assert_eq!(view.read_with(cx, |v, _| v.board.shapes[0].w), 50.0);
    }

    #[gpui_kit::test]
    fn a_board_that_cannot_serialize_stays_pending_and_reports(cx: &mut TestAppContext) {
        let (view, log) = view_of("{}", cx);
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx);
            v.board.shapes[0].w = f32::NAN;
            v.flush(cx);
        });
        assert!(matches!(
            log.borrow().as_slice(),
            [BoardViewEvent::Error(_)]
        ));
        assert!(view.read_with(cx, |v, _| v.is_dirty() && !v.is_saving()));
    }

    #[test]
    fn resize_clamps_and_keeps_the_corner() {
        let mut b = board();
        let node = BoardSel::Node("node-1".into());
        assert!(resize_item(&mut b, &node, 200.0, 120.0));
        assert_eq!((b.nodes[0].w, b.nodes[0].h), (200.0, 120.0));
        assert!(resize_item(&mut b, &node, 1.0, 1.0));
        assert_eq!((b.nodes[0].w, b.nodes[0].h), NODE_MIN);
        let shape = BoardSel::Shape("shape-1".into());
        assert!(resize_item(&mut b, &shape, 1.0, 300.0));
        assert_eq!(
            (b.shapes[0].x, b.shapes[0].w, b.shapes[0].h),
            (200.0, SHAPE_MIN.0, 300.0)
        );
        assert!(resize_item(
            &mut b,
            &BoardSel::Shape("shape-2".into()),
            50.0,
            50.0
        ));
        assert!(!resize_item(
            &mut b,
            &BoardSel::Shape("shape-3".into()),
            50.0,
            50.0
        ));
        assert!(!resize_item(
            &mut b,
            &BoardSel::Stroke("x".into()),
            50.0,
            50.0
        ));
    }

    #[test]
    fn resize_of_a_flipped_card_keeps_its_top_left() {
        let mut b = Board::default();
        add_text_node(&mut b, 100.0, 100.0, -60.0, -50.0);
        assert!(resize_item(
            &mut b,
            &BoardSel::Node("node-1".into()),
            80.0,
            70.0
        ));
        let n = &b.nodes[0];
        assert_eq!((n.x, n.y, n.w, n.h), (40.0, 50.0, 80.0, 70.0));
    }

    #[gpui_kit::test]
    fn dragging_the_corner_handle_resizes_and_saves(cx: &mut TestAppContext) {
        let (view, cx, log) = open(CARD, cx);
        drag(&view, (150.0, 120.0), &[], cx);
        assert_eq!(
            view.read_with(cx, |v, _| v.selected.clone()),
            Some(BoardSel::Node("n".into()))
        );
        settle(cx);
        drag(&view, (200.0, 150.0), &[(250.0, 180.0), (260.0, 200.0)], cx);
        let n = board_of(&view, cx).nodes[0].clone();
        assert_eq!((n.x, n.y, n.w, n.h), (100.0, 100.0, 160.0, 100.0));
        settle(cx);
        assert_eq!(log.borrow().len(), 1);
    }

    #[gpui_kit::test]
    fn a_modified_backspace_does_not_edit_a_text_card(cx: &mut TestAppContext) {
        let (view, cx, _) = open(CARD, cx);
        view.update(cx, |v, _| v.editing = Some("n".into()));
        cx.simulate_keystrokes("cmd-backspace");
        cx.simulate_keystrokes("alt-backspace");
        assert_eq!(
            board_of(&view, cx).nodes[0].kind,
            BoardNodeKind::Text { text: "a".into() }
        );
        cx.simulate_keystrokes("backspace");
        assert_eq!(
            board_of(&view, cx).nodes[0].kind,
            BoardNodeKind::Text {
                text: String::new()
            }
        );
    }

    #[gpui_kit::test]
    fn a_board_that_cannot_be_read_is_never_written(cx: &mut TestAppContext) {
        let (view, log) = view_of("{ not json", cx);
        assert!(view.read_with(cx, |v, _| v.error.is_some()));
        view.update(cx, |v, cx| {
            v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx);
            v.flush(cx);
        });
        settle(cx);
        assert!(log.borrow().is_empty());
        let good = r#"{"nodes":[]}"#;
        view.update(cx, |v, cx| v.disk_changed(good, "h1", cx));
        assert!(view.read_with(cx, |v, _| v.error.is_none()));
    }

    #[gpui_kit::test]
    fn a_clean_board_follows_the_disk_and_a_dirty_one_keeps_its_edits(cx: &mut TestAppContext) {
        let (view, _) = view_of("{}", cx);
        let one = r#"{"shapes":[{"id":"s","kind":"rect","x":0,"y":0,"w":5,"h":5}]}"#;
        view.update(cx, |v, cx| v.disk_changed(one, "h1", cx));
        assert_eq!(view.read_with(cx, |v, _| v.board.shapes.len()), 1);
        view.update(cx, |v, cx| {
            v.selected = Some(BoardSel::Shape("s".into()));
            v.delete_selected(cx);
        });
        assert!(view.read_with(cx, |v, _| v.board.shapes.is_empty()));
        view.update(cx, |v, cx| v.disk_changed(one, "h2", cx));
        assert!(
            view.read_with(cx, |v, _| v.board.shapes.is_empty()),
            "an unsaved edit is not replaced"
        );
        assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h2");
    }

    type Log = Rc<RefCell<Vec<BoardViewEvent>>>;

    fn open<'a>(
        json: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<BoardView>, &'a mut VisualTestContext, Log) {
        let json = json.to_string();
        let (view, cx) = cx.add_window_view(|_, cx| BoardView::new(&json, "h0", cx));
        let log = Log::default();
        let sink = log.clone();
        cx.update(|window, cx| {
            cx.subscribe(&view, move |_, ev: &BoardViewEvent, _| {
                sink.borrow_mut().push(ev.clone())
            })
            .detach();
            let f = view.read(cx).focus.clone();
            window.focus(&f, cx);
        });
        draw(cx);
        view.update(cx, |v, _| {
            v.pan = [0.0, 0.0];
            v.zoom = 1.0;
        });
        draw(cx);
        (view, cx, log)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// A window point `(x, y)` px into the canvas.
    fn at(view: &Entity<BoardView>, x: f32, y: f32, cx: &mut VisualTestContext) -> Point<Pixels> {
        let o = cx.update(|_, cx| view.read(cx).origin);
        point(o.x + px(x), o.y + px(y))
    }

    fn drag(
        view: &Entity<BoardView>,
        from: (f32, f32),
        steps: &[(f32, f32)],
        cx: &mut VisualTestContext,
    ) {
        let m = Modifiers::default();
        let down = at(view, from.0, from.1, cx);
        cx.simulate_event(MouseDownEvent {
            position: down,
            modifiers: m,
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        let mut last = down;
        for &(x, y) in steps {
            last = at(view, x, y, cx);
            cx.simulate_mouse_move(last, Some(MouseButton::Left), m);
        }
        cx.simulate_mouse_up(last, MouseButton::Left, m);
    }

    fn board_of(view: &Entity<BoardView>, cx: &mut VisualTestContext) -> Board {
        cx.update(|_, cx| view.read(cx).board.clone())
    }

    #[gpui_kit::test]
    fn dragging_with_a_shape_tool_draws_it_and_saves(cx: &mut TestAppContext) {
        let (view, cx, log) = open("{}", cx);
        view.update(cx, |v, cx| v.set_tool(BoardTool::Rect, cx));
        drag(&view, (100.0, 100.0), &[(150.0, 120.0), (200.0, 160.0)], cx);
        let b = board_of(&view, cx);
        assert_eq!(b.shapes.len(), 1);
        let s = &b.shapes[0];
        assert_eq!((s.x, s.y, s.w, s.h), (100.0, 100.0, 100.0, 60.0));
        assert_eq!(view.read_with(cx, |v, _| v.tool), BoardTool::Select);
        settle(cx);
        assert_eq!(log.borrow().len(), 1);
    }

    #[gpui_kit::test]
    fn the_arrow_tool_keeps_its_direction(cx: &mut TestAppContext) {
        let (view, cx, _) = open("{}", cx);
        view.update(cx, |v, cx| v.set_tool(BoardTool::Arrow, cx));
        drag(&view, (200.0, 200.0), &[(120.0, 150.0)], cx);
        let s = board_of(&view, cx).shapes[0].clone();
        assert_eq!(s.kind, ShapeKind::Arrow);
        assert_eq!((s.w, s.h), (-80.0, -50.0));
    }

    #[gpui_kit::test]
    fn a_click_with_the_text_tool_makes_a_card_that_takes_typing(cx: &mut TestAppContext) {
        let (view, cx, log) = open("{}", cx);
        view.update(cx, |v, cx| v.set_tool(BoardTool::Text, cx));
        drag(&view, (50.0, 50.0), &[], cx);
        assert_eq!(board_of(&view, cx).nodes.len(), 1);
        cx.simulate_keystrokes("h i");
        settle(cx);
        let b = board_of(&view, cx);
        assert_eq!(b.nodes[0].kind, BoardNodeKind::Text { text: "hi".into() });
        assert!(!log.borrow().is_empty());
    }

    #[gpui_kit::test]
    fn the_pen_records_points_two_px_apart(cx: &mut TestAppContext) {
        let (view, cx, _) = open("{}", cx);
        view.update(cx, |v, cx| v.set_tool(BoardTool::Pen, cx));
        drag(
            &view,
            (10.0, 10.0),
            &[(11.0, 10.0), (12.0, 10.0), (13.0, 10.0), (20.0, 10.0)],
            cx,
        );
        let b = board_of(&view, cx);
        assert_eq!(b.strokes.len(), 1);
        let xs: Vec<f32> = b.strokes[0].points.iter().map(|p| p[0]).collect();
        assert_eq!(xs, [10.0, 12.0, 20.0]);
    }

    #[gpui_kit::test]
    fn a_pen_click_makes_no_stroke(cx: &mut TestAppContext) {
        let (view, cx, log) = open("{}", cx);
        view.update(cx, |v, cx| v.set_tool(BoardTool::Pen, cx));
        drag(&view, (10.0, 10.0), &[], cx);
        settle(cx);
        assert!(board_of(&view, cx).strokes.is_empty());
        assert!(log.borrow().is_empty());
    }

    const CARD: &str =
        r#"{"nodes":[{"id":"n","type":"text","text":"a","x":100,"y":100,"w":100,"h":50}]}"#;

    #[gpui_kit::test]
    fn dragging_a_selected_card_moves_it_and_delete_removes_it(cx: &mut TestAppContext) {
        let (view, cx, log) = open(CARD, cx);
        drag(&view, (150.0, 120.0), &[(170.0, 150.0), (180.0, 160.0)], cx);
        let n = board_of(&view, cx).nodes[0].clone();
        assert_eq!((n.x, n.y), (130.0, 140.0));
        assert_eq!(
            view.read_with(cx, |v, _| v.selected.clone()),
            Some(BoardSel::Node("n".into()))
        );
        settle(cx);
        assert_eq!(log.borrow().len(), 1);
        cx.simulate_keystrokes("backspace");
        assert!(board_of(&view, cx).nodes.is_empty());
        assert_eq!(view.read_with(cx, |v, _| v.selected.clone()), None);
    }

    #[gpui_kit::test]
    fn dragging_the_background_pans_and_the_scroll_wheel_pans_and_zooms(cx: &mut TestAppContext) {
        let (view, cx, log) = open(CARD, cx);
        let start = view.read_with(cx, |v, _| v.pan);
        drag(&view, (600.0, 400.0), &[(640.0, 420.0)], cx);
        let pan = view.read_with(cx, |v, _| v.pan);
        assert_eq!((pan[0] - start[0], pan[1] - start[1]), (40.0, 20.0));
        settle(cx);
        assert!(log.borrow().is_empty(), "a pan is not an edit");

        let here = at(&view, 300.0, 300.0, cx);
        cx.simulate_event(ScrollEvent {
            position: here,
            delta: ScrollDelta::Pixels(point(px(10.0), px(-5.0))),
            ..Default::default()
        });
        let moved = view.read_with(cx, |v, _| v.pan);
        assert_eq!((moved[0] - pan[0], moved[1] - pan[1]), (10.0, -5.0));

        let before = view.read_with(cx, |v, _| {
            (v.zoom, screen_to_world(v.pan, v.zoom, [300.0, 300.0]))
        });
        cx.simulate_event(ScrollEvent {
            position: here,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-100.0))),
            modifiers: Modifiers::command(),
            ..Default::default()
        });
        let after = view.read_with(cx, |v, _| {
            (v.zoom, screen_to_world(v.pan, v.zoom, [300.0, 300.0]))
        });
        assert!(after.0 > before.0, "Cmd+scroll up zooms in");
        assert!((after.1[0] - before.1[0]).abs() < 1e-2 && (after.1[1] - before.1[1]).abs() < 1e-2);
    }

    #[gpui_kit::test]
    fn plus_minus_and_zero_zoom_and_fit(cx: &mut TestAppContext) {
        let (view, cx, _) = open(CARD, cx);
        let z0 = view.read_with(cx, |v, _| v.zoom);
        cx.simulate_keystrokes("shift-=");
        let z1 = view.read_with(cx, |v, _| v.zoom);
        assert!((z1 - z0 * ZOOM_STEP).abs() < 1e-4);
        cx.simulate_keystrokes("-");
        cx.simulate_keystrokes("-");
        assert!(view.read_with(cx, |v, _| v.zoom) < z0);
        for _ in 0..20 {
            cx.simulate_keystrokes("-");
        }
        assert_eq!(view.read_with(cx, |v, _| v.zoom), ZOOM_MIN);
        cx.simulate_keystrokes("0");
        assert!(view.read_with(cx, |v, _| v.zoom) <= 1.0);
    }

    #[gpui_kit::test]
    fn a_double_click_on_a_note_card_opens_the_note(cx: &mut TestAppContext) {
        let json =
            r#"{"nodes":[{"id":"n","type":"note","path":"A.md","x":100,"y":100,"w":100,"h":50}]}"#;
        let (view, cx, log) = open(json, cx);
        let p = at(&view, 150.0, 120.0, cx);
        cx.simulate_event(MouseDownEvent {
            position: p,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_mouse_up(p, MouseButton::Left, Modifiers::default());
        assert!(log.borrow().is_empty());
        cx.simulate_event(MouseDownEvent {
            position: p,
            modifiers: Modifiers::command(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_mouse_up(p, MouseButton::Left, Modifiers::command());
        assert_eq!(*log.borrow(), [BoardViewEvent::OpenNote("A.md".into())]);
    }

    fn board() -> Board {
        let mut b = Board::default();
        add_text_node(&mut b, 0.0, 0.0, 100.0, 50.0);
        add_shape(&mut b, ShapeKind::Rect, 200.0, 0.0, 100.0, 100.0);
        add_shape(&mut b, ShapeKind::Ellipse, 400.0, 0.0, 100.0, 100.0);
        add_shape(&mut b, ShapeKind::Arrow, 0.0, 300.0, 200.0, 0.0);
        b
    }

    #[test]
    fn world_and_screen_round_trip() {
        let (pan, zoom) = ([37.5, -12.0], 1.75);
        let w = [123.0, -45.5];
        let back = screen_to_world(pan, zoom, world_to_screen(pan, zoom, w));
        assert!((back[0] - w[0]).abs() < 1e-3 && (back[1] - w[1]).abs() < 1e-3);
        assert_eq!(world_to_screen([10.0, 20.0], 2.0, [1.0, 1.0]), [12.0, 22.0]);
    }

    #[test]
    fn zoom_is_clamped() {
        assert_eq!(clamp_zoom(0.01), ZOOM_MIN);
        assert_eq!(clamp_zoom(99.0), ZOOM_MAX);
        assert_eq!(clamp_zoom(1.0), 1.0);
    }

    #[test]
    fn hit_test_picks_cards_shapes_and_lines() {
        let mut b = board();
        assert_eq!(
            hit_test(&b, 50.0, 25.0),
            Some(BoardSel::Node("node-1".into()))
        );
        assert_eq!(
            hit_test(&b, 250.0, 50.0),
            Some(BoardSel::Shape("shape-1".into()))
        );
        assert_eq!(
            hit_test(&b, 450.0, 50.0),
            Some(BoardSel::Shape("shape-2".into()))
        );
        // The corner of the ellipse's box is outside the ellipse.
        assert_eq!(hit_test(&b, 402.0, 2.0), None);
        assert_eq!(
            hit_test(&b, 100.0, 302.0),
            Some(BoardSel::Shape("shape-3".into()))
        );
        assert_eq!(hit_test(&b, 100.0, 200.0), None);
        let id = add_stroke(&mut b, vec![[0.0, 500.0], [100.0, 500.0]]).unwrap();
        assert_eq!(hit_test(&b, 50.0, 501.0), Some(BoardSel::Stroke(id)));
    }

    #[test]
    fn hit_test_takes_the_card_over_the_shape_under_it() {
        let mut b = Board::default();
        add_shape(&mut b, ShapeKind::Rect, 0.0, 0.0, 100.0, 100.0);
        add_text_node(&mut b, 10.0, 10.0, 50.0, 50.0);
        assert_eq!(
            hit_test(&b, 20.0, 20.0),
            Some(BoardSel::Node("node-1".into()))
        );
        assert_eq!(
            hit_test(&b, 90.0, 90.0),
            Some(BoardSel::Shape("shape-1".into()))
        );
    }

    #[test]
    fn groups_hit_on_their_border_only() {
        let mut b = Board::default();
        b.nodes.push(BoardNode {
            id: "g".into(),
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 400.0,
            color: None,
            kind: BoardNodeKind::Group { label: "G".into() },
        });
        assert_eq!(hit_test(&b, 200.0, 200.0), None);
        assert_eq!(hit_test(&b, 200.0, 10.0), Some(BoardSel::Node("g".into())));
        assert_eq!(hit_test(&b, 1.0, 200.0), Some(BoardSel::Node("g".into())));
    }

    #[test]
    fn fit_view_centers_and_scales_the_board() {
        let b = board();
        let (pan, zoom) = fit_view(&b, 800.0, 600.0);
        assert!((ZOOM_MIN..=1.0).contains(&zoom));
        let (x0, y0, x1, y1) = board_bounds(&b).unwrap();
        let a = world_to_screen(pan, zoom, [x0, y0]);
        let c = world_to_screen(pan, zoom, [x1, y1]);
        assert!(a[0] >= 0.0 && a[1] >= 0.0 && c[0] <= 800.0 && c[1] <= 600.0);
        assert!(((a[0] + c[0]) / 2.0 - 400.0).abs() < 1e-2);
        assert!(((a[1] + c[1]) / 2.0 - 300.0).abs() < 1e-2);
    }

    #[test]
    fn fit_view_of_an_empty_board_is_the_origin() {
        assert_eq!(fit_view(&Board::default(), 800.0, 600.0), ([0.0, 0.0], 1.0));
    }

    #[test]
    fn fit_view_does_not_magnify_a_small_board() {
        let mut b = Board::default();
        add_shape(&mut b, ShapeKind::Rect, 0.0, 0.0, 10.0, 10.0);
        assert_eq!(fit_view(&b, 800.0, 600.0).1, 1.0);
    }

    #[test]
    fn add_gives_unique_ids_and_strokes_need_two_points() {
        let mut b = Board::default();
        let a = add_text_node(&mut b, 0.0, 0.0, 1.0, 1.0);
        let c = add_text_node(&mut b, 0.0, 0.0, 1.0, 1.0);
        assert_ne!(a, c);
        assert_eq!(add_stroke(&mut b, vec![[0.0, 0.0]]), None);
        assert!(add_stroke(&mut b, vec![[0.0, 0.0], [1.0, 1.0]]).is_some());
        assert_eq!(b.nodes.len(), 2);
        assert_eq!(b.strokes.len(), 1);
    }

    #[test]
    fn move_changes_the_origin_of_cards_shapes_and_strokes() {
        let mut b = board();
        let node = BoardSel::Node("node-1".into());
        assert!(set_item_origin(&mut b, &node, [10.0, 20.0]));
        assert_eq!(item_origin(&b, &node), Some([10.0, 20.0]));
        let shape = BoardSel::Shape("shape-1".into());
        assert!(set_item_origin(&mut b, &shape, [5.0, 6.0]));
        assert_eq!((b.shapes[0].x, b.shapes[0].y), (5.0, 6.0));
        let id = add_stroke(&mut b, vec![[0.0, 0.0], [10.0, 10.0]]).unwrap();
        assert!(set_item_origin(
            &mut b,
            &BoardSel::Stroke(id),
            [100.0, 100.0]
        ));
        assert_eq!(b.strokes[0].points, vec![[100.0, 100.0], [110.0, 110.0]]);
        assert!(!set_item_origin(
            &mut b,
            &BoardSel::Node("none".into()),
            [0.0, 0.0]
        ));
    }

    #[test]
    fn delete_removes_an_item_and_the_edges_of_a_card() {
        let mut b = board();
        add_text_node(&mut b, 300.0, 300.0, 10.0, 10.0);
        b.edges.push(BoardEdge {
            id: "e".into(),
            from: "node-1".into(),
            to: "node-2".into(),
            label: None,
            color: None,
        });
        assert!(delete_item(&mut b, &BoardSel::Node("node-1".into())));
        assert!(b.edges.is_empty());
        assert_eq!(b.nodes.len(), 1);
        assert!(delete_item(&mut b, &BoardSel::Shape("shape-1".into())));
        assert_eq!(b.shapes.len(), 2);
        assert!(!delete_item(&mut b, &BoardSel::Shape("shape-1".into())));
    }

    #[test]
    fn edges_run_from_card_edge_to_card_edge() {
        let mut b = Board::default();
        add_text_node(&mut b, 0.0, 0.0, 100.0, 100.0);
        add_text_node(&mut b, 300.0, 0.0, 100.0, 100.0);
        let e = BoardEdge {
            id: "e".into(),
            from: "node-1".into(),
            to: "node-2".into(),
            label: None,
            color: None,
        };
        let (a, c) = edge_line(&b, &e).unwrap();
        assert_eq!(a, [100.0, 50.0]);
        assert_eq!(c, [300.0, 50.0]);
    }

    #[test]
    fn arrows_have_a_head() {
        assert_eq!(
            shape_polylines(ShapeKind::Arrow, 0.0, 0.0, 50.0, 0.0).len(),
            2
        );
        assert_eq!(
            shape_polylines(ShapeKind::Line, 0.0, 0.0, 50.0, 0.0).len(),
            1
        );
        assert!(arrow_head([0.0, 0.0], [0.0, 0.0], 10.0).is_empty());
    }

    #[test]
    fn untitled_boards_do_not_collide() {
        let paths: Paths = [
            "Untitled.rboard",
            "untitled 2.rboard",
            "a/Untitled 3.rboard",
        ]
        .into_iter()
        .collect();
        assert_eq!(untitled_board(&paths), "Untitled 3.rboard");
        let none: Paths = ["a.md"].into_iter().collect();
        assert_eq!(untitled_board(&none), "Untitled.rboard");
    }

    #[test]
    fn imports_name_the_board_after_the_file() {
        let paths: Paths = ["Plan.rboard"].into_iter().collect();
        assert_eq!(import_board_path(&paths, "Plan.canvas"), "Plan 2.rboard");
        assert_eq!(import_board_path(&paths, "Map.excalidraw.md"), "Map.rboard");
        assert_eq!(import_board_path(&paths, "Map.excalidraw"), "Map.rboard");
        assert_eq!(import_board_path(&paths, ".canvas"), "Imported.rboard");
    }

    #[test]
    fn imports_pick_the_reader_by_extension() {
        let canvas = r#"{"nodes":[{"id":"a","type":"text","text":"hi","x":0,"y":0,"width":10,"height":10}],"edges":[]}"#;
        assert_eq!(import_board("x.canvas", canvas).unwrap().nodes.len(), 1);
        assert!(import_board("x.canvas", "not json").is_err());
        assert!(import_board("x.txt", canvas).is_err());
    }

    #[test]
    fn colors_read_hex_and_presets() {
        assert_eq!(preset_color("#D64545"), Some(Color(0xD64545)));
        assert_eq!(preset_color("4"), Some(Color(0x1F7A63)));
        assert_eq!(preset_color("nope"), None);
    }
}
