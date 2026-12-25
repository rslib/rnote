//! Draws the lines, shapes and fills of a board, and the miniature of a whole one.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, ContentMask, Hsla, PathBuilder, Pixels, Point, Rgba, Window, canvas, point,
    px,
};
use rnote_core::{
    Board, BoardEdge, BoardNode, BoardStyle, FillStyle, ShapeKind, StrokeStyle, board_bounds,
};

use super::edit::fillable;
use super::geometry::{edge_geometry, norm, shape_of, shape_polylines, world_to_screen};
use super::{
    ARROW_HEAD, CORNER_RADIUS, HATCH_FILL_ALPHA, HATCH_PX, NODE_BORDER, SELECT_BORDER,
    SOLID_FILL_ALPHA, STROKE_MIN_PX, preset_color,
};
use crate::board_rough::{
    dash_polyline, hatch_polygon, hatch_rect, parse_color, rough_polyline, rounded_rect_polyline,
    seed_of,
};
use crate::theme::{Palette, fill, tint};

/// The default width (in px) of a shape's line and of an edge, and of a picked edge.
const SHAPE_LINE: f32 = 1.5;
const EDGE_LINE: f32 = 1.5;
const EDGE_SELECTED: f32 = 2.0;
const MINI_PAD: f32 = 12.0;
const MINI_SCALE_MAX: f32 = 1.5;
/// The widest line (in px) that a miniature draws.
const MINI_WIDTH_MAX: f32 = 3.0;

pub(super) fn to_px(
    origin: Point<Pixels>,
    pan: [f32; 2],
    zoom: f32,
    world: [f32; 2],
) -> Point<Pixels> {
    let s = world_to_screen(pan, zoom, world);
    point(origin.x + px(s[0]), origin.y + px(s[1]))
}

pub(super) fn paint_polyline(window: &mut Window, pts: &[Point<Pixels>], width: f32, color: Hsla) {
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

pub(super) fn paint_world_polylines(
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

/// A color from a hex string, or a canvas preset.
pub(super) fn color_of(c: &str) -> Option<Hsla> {
    parse_color(c).or_else(|| preset_color(c).map(fill))
}

pub(super) fn faded(mut c: Hsla, opacity: Option<f32>) -> Hsla {
    c.a *= opacity.unwrap_or(1.0).clamp(0.0, 1.0);
    c
}

/// `top` laid over the opaque `ground`.
pub(super) fn over(top: Hsla, ground: Hsla) -> Hsla {
    let (t, g) = (Rgba::from(top), Rgba::from(ground));
    let mix = |a: f32, b: f32| a * t.a + b * (1.0 - t.a);
    Rgba {
        r: mix(t.r, g.r),
        g: mix(t.g, g.g),
        b: mix(t.b, g.b),
        a: 1.0,
    }
    .into()
}

/// How a line of an item is drawn: the color and opacity, the width in px and in board
/// units, the dash pattern and the roughness.
pub(super) struct Pen {
    pub(super) color: Hsla,
    pub(super) px: f32,
    pub(super) world: f32,
    pub(super) line: StrokeStyle,
    rough: u8,
}

impl Pen {
    /// The pen of an item's style. `legacy` is the item's old `color`. A width that the
    /// style sets grows with the zoom; `default_w` grows with it only when `scales`.
    pub(super) fn of(
        style: &BoardStyle,
        legacy: &Option<String>,
        default: Hsla,
        default_w: f32,
        scales: bool,
        z: f32,
    ) -> Pen {
        let color = style
            .stroke
            .as_deref()
            .and_then(color_of)
            .or_else(|| legacy.as_deref().and_then(color_of))
            .unwrap_or(default);
        let px = match style.stroke_width {
            Some(w) => (w * z).max(STROKE_MIN_PX),
            None if scales => (default_w * z).max(STROKE_MIN_PX),
            None => default_w,
        };
        Pen {
            color: faded(color, style.opacity),
            px,
            world: style.stroke_width.unwrap_or(default_w),
            line: style.stroke_style,
            rough: style.roughness,
        }
    }

    /// True when the line needs a path of its own: a border cannot draw it.
    pub(super) fn is_custom(&self) -> bool {
        self.rough > 0 || self.line != StrokeStyle::Solid
    }
}

/// Paints one board-space line by hand: wobbled, then dashed, as its pen says.
pub(super) fn paint_styled(
    window: &mut Window,
    origin: Point<Pixels>,
    pan: [f32; 2],
    zoom: f32,
    line: &[[f32; 2]],
    seed: u64,
    pen: &Pen,
) {
    if !pen.is_custom() {
        let pts: Vec<_> = line.iter().map(|&w| to_px(origin, pan, zoom, w)).collect();
        paint_polyline(window, &pts, pen.px, pen.color);
        return;
    }
    for pass in rough_polyline(seed, line, pen.rough) {
        let pieces = dash_polyline(&pass, pen.line, pen.world);
        paint_world_polylines(window, origin, pan, zoom, &pieces, pen.px, pen.color);
    }
}

pub(super) fn paint_filled(
    window: &mut Window,
    origin: Point<Pixels>,
    pan: [f32; 2],
    zoom: f32,
    poly: &[[f32; 2]],
    color: Hsla,
) {
    let mut pts = poly.iter().map(|&w| to_px(origin, pan, zoom, w));
    let Some(first) = pts.next() else {
        return;
    };
    let mut b = PathBuilder::fill();
    b.move_to(first);
    for p in pts {
        b.line_to(p);
    }
    b.close();
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// The closed outline of a node's box, round when the style says so.
pub(super) fn box_outline(n: &BoardNode) -> Vec<[f32; 2]> {
    let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
    if n.style.rounded {
        rounded_rect_polyline(x0, y0, x1, y1, CORNER_RADIUS)
    } else {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]
    }
}

/// The outline polylines of a node: the shape of a Shape node, else its box.
pub(super) fn node_outline(n: &BoardNode) -> Vec<Vec<[f32; 2]>> {
    match shape_of(n) {
        Some(ShapeKind::Rect) if n.style.rounded => vec![box_outline(n)],
        Some(shape) => shape_polylines(shape, n.x, n.y, n.w, n.h),
        None => vec![box_outline(n)],
    }
}

/// The border pen of a card: a picked card keeps a color that its style sets.
pub(super) fn card_pen(n: &BoardNode, selected: bool, p: Palette, z: f32) -> Pen {
    let mut pen = Pen::of(&n.style, &n.color, fill(p.hairline), NODE_BORDER, false, z);
    if selected {
        if n.style.stroke.is_none() {
            pen.color = faded(fill(p.ink), n.style.opacity);
        }
        pen.px = pen.px.max(SELECT_BORDER);
    }
    pen
}

pub(super) fn shape_pen(n: &BoardNode, selected: bool, p: Palette, z: f32) -> Pen {
    let mut pen = Pen::of(&n.style, &n.color, fill(p.ink), SHAPE_LINE, false, z);
    if selected && n.style.stroke.is_none() {
        pen.color = faded(fill(p.ink), n.style.opacity);
    }
    pen
}

pub(super) fn edge_pen(e: &BoardEdge, selected: bool, p: Palette, z: f32) -> Pen {
    let mut pen = Pen::of(&e.style, &e.color, fill(p.muted), EDGE_LINE, false, z);
    if selected {
        if e.style.stroke.is_none() {
            pen.color = faded(fill(p.ink), e.style.opacity);
        }
        pen.px = pen.px.max(EDGE_SELECTED);
    }
    pen
}

/// The hatch of a card as an element under its content.
pub(super) fn hatch_el(n: &BoardNode, color: Hsla, z: f32) -> AnyElement {
    let lines = hatch_lines(n);
    let (x0, y0, ..) = norm(n.x, n.y, n.w, n.h);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let pan = [-x0 * z, -y0 * z];
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let hatch_color = faded(color, Some(HATCH_FILL_ALPHA));
                paint_world_polylines(window, bounds.origin, pan, z, &lines, HATCH_PX, hatch_color);
            });
        },
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// The fill color of a node's style, before the tint of a solid fill.
pub(super) fn fill_color(style: &BoardStyle) -> Option<Hsla> {
    style
        .fill
        .as_deref()
        .and_then(color_of)
        .map(|c| faded(c, style.opacity))
}

/// The hatch lines inside a node, in board space.
pub(super) fn hatch_lines(n: &BoardNode) -> Vec<Vec<[f32; 2]>> {
    let (fs, rough, seed) = (n.style.fill_style, n.style.roughness, seed_of(&n.id));
    if !n.style.rounded && matches!(shape_of(n), None | Some(ShapeKind::Rect)) {
        let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
        return hatch_rect(seed, x0, y0, x1, y1, fs, rough);
    }
    let poly = node_outline(n).into_iter().next().unwrap_or_default();
    hatch_polygon(seed_of(&n.id), &poly, n.style.fill_style, n.style.roughness)
}

/// Paints a crisp miniature of `board` that fits `bounds`: node outlines, edges and
/// strokes in hairlines, with no text.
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
        let width = |style: &BoardStyle, base: f32| {
            style
                .stroke_width
                .map_or(base, |w| (w * zoom).clamp(base, MINI_WIDTH_MAX))
        };
        for e in &board.edges {
            if let Some(g) = edge_geometry(board, e, ARROW_HEAD / zoom.max(0.5)) {
                let pen = Pen::of(&e.style, &e.color, muted, 1.0, false, zoom);
                let w = width(&e.style, 1.0);
                paint_world_polylines(window, o, pan, zoom, &[g.route], w, pen.color);
                paint_world_polylines(window, o, pan, zoom, &g.heads, w, pen.color);
            }
        }
        for n in &board.nodes {
            let pen = Pen::of(&n.style, &n.color, ink, 1.0, false, zoom);
            let w = width(&n.style, 1.0);
            if let Some(c) = fill_color(&n.style).filter(|_| n.style.fill_style == FillStyle::Solid)
                && fillable(n)
                && let Some(poly) = node_outline(n).first()
            {
                let tint = faded(c, Some(SOLID_FILL_ALPHA));
                paint_filled(window, o, pan, zoom, poly, tint);
            }
            paint_world_polylines(window, o, pan, zoom, &node_outline(n), w, pen.color);
        }
        for s in &board.strokes {
            let lines = [s.points.clone()];
            let pen = Pen::of(&s.style, &s.color, ink, 1.5, false, zoom);
            let w = width(&s.style, 1.5);
            paint_world_polylines(window, o, pan, zoom, &lines, w, pen.color);
        }
    });
}
