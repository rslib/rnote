//! Where the items of a board are: hits, shapes and the routes of edges.

use rnote_core::{
    Board, BoardEdge, BoardNode, BoardNodeKind, EdgeRoute, EdgeSide, ShapeKind, board_bounds,
};

#[cfg(test)]
use super::HIT_SLOP_PX;
use super::{ARROW_HEAD, BoardSel, CURVE_STEPS, ZOOM_MAX, ZOOM_MIN};

const FIT_MARGIN: f32 = 40.0;
const GROUP_HEADER: f32 = 24.0;
const ARROW_SPREAD: f32 = 0.45;
const ELLIPSE_STEPS: usize = 48;
const CURVE_MIN_REACH: f32 = 24.0;
const CURVE_REACH: f32 = 0.4;

const fn side_dir(side: EdgeSide) -> [f32; 2] {
    match side {
        EdgeSide::Top => [0.0, -1.0],
        EdgeSide::Right => [1.0, 0.0],
        EdgeSide::Bottom => [0.0, 1.0],
        EdgeSide::Left => [-1.0, 0.0],
    }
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
pub(super) fn fit_view(board: &Board, viewport_w: f32, viewport_h: f32) -> ([f32; 2], f32) {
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

pub(super) fn norm(x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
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

pub(super) fn shape_of(n: &BoardNode) -> Option<ShapeKind> {
    match n.kind {
        BoardNodeKind::Shape { shape, .. } => Some(shape),
        _ => None,
    }
}

pub(super) fn is_group(n: &BoardNode) -> bool {
    matches!(n.kind, BoardNodeKind::Group { .. })
}

pub(super) fn is_line(shape: ShapeKind) -> bool {
    matches!(shape, ShapeKind::Line | ShapeKind::Arrow)
}

/// The topmost item at a world point, with the slop of a line at zoom 1.
#[cfg(test)]
pub(super) fn hit_test(board: &Board, x: f32, y: f32) -> Option<BoardSel> {
    hit_test_slop(board, x, y, HIT_SLOP_PX)
}

/// The topmost item at a world point: a stroke, else a node, else an edge, else the
/// border of a group. A line counts as hit within `slop` world units.
pub(super) fn hit_test_slop(board: &Board, x: f32, y: f32, slop: f32) -> Option<BoardSel> {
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
    if let Some(n) = top_node(board, p, slop) {
        return Some(BoardSel::Node(n.id.clone()));
    }
    for e in board.edges.iter().rev() {
        let near = edge_geometry(board, e, ARROW_HEAD)
            .is_some_and(|g| g.route.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= slop));
        if near {
            return Some(BoardSel::Edge(e.id.clone()));
        }
    }
    for n in board.nodes.iter().rev().filter(|n| is_group(n)) {
        let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
        let in_outer = x >= x0 - slop && x <= x1 + slop && y >= y0 - slop && y <= y1 + slop;
        let in_inner = x > x0 + slop && x < x1 - slop && y > y0 + GROUP_HEADER && y < y1 - slop;
        if in_outer && !in_inner {
            return Some(BoardSel::Node(n.id.clone()));
        }
    }
    None
}

/// The topmost node that is not a group at a point, in paint order: shapes paint under
/// cards, so a card wins over a shape and a later node over an earlier one.
fn top_node(board: &Board, p: [f32; 2], slop: f32) -> Option<&BoardNode> {
    let cards = board
        .nodes
        .iter()
        .rev()
        .filter(|n| !is_group(n) && shape_of(n).is_none());
    let shapes = board.nodes.iter().rev().filter(|n| shape_of(n).is_some());
    cards.chain(shapes).find(|n| node_hit(n, p, slop))
}

/// The topmost node that holds the point, a group included: where an edge may end.
pub(super) fn node_at(board: &Board, p: [f32; 2], slop: f32) -> Option<&BoardNode> {
    top_node(board, p, slop).or_else(|| {
        board.nodes.iter().rev().filter(|n| is_group(n)).find(|n| {
            let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
            p[0] >= x0 && p[0] <= x1 && p[1] >= y0 && p[1] <= y1
        })
    })
}

fn node_hit(n: &BoardNode, p: [f32; 2], slop: f32) -> bool {
    let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
    let Some(shape) = shape_of(n) else {
        return p[0] >= x0 && p[0] <= x1 && p[1] >= y0 && p[1] <= y1;
    };
    match shape {
        ShapeKind::Line | ShapeKind::Arrow => {
            seg_dist(p, [n.x, n.y], [n.x + n.w, n.y + n.h]) <= slop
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

pub(super) fn node_center(n: &BoardNode) -> [f32; 2] {
    [n.x + n.w / 2.0, n.y + n.h / 2.0]
}

/// The midpoint of one side of a node.
fn side_point(n: &BoardNode, side: EdgeSide) -> [f32; 2] {
    let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    match side {
        EdgeSide::Top => [cx, y0],
        EdgeSide::Right => [x1, cy],
        EdgeSide::Bottom => [cx, y1],
        EdgeSide::Left => [x0, cy],
    }
}

/// The side of a node centered at `from` that faces `to`.
fn facing_side(from: [f32; 2], to: [f32; 2]) -> EdgeSide {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    if dx.abs() >= dy.abs() {
        if dx >= 0.0 {
            EdgeSide::Right
        } else {
            EdgeSide::Left
        }
    } else if dy >= 0.0 {
        EdgeSide::Bottom
    } else {
        EdgeSide::Top
    }
}

fn is_horizontal(side: EdgeSide) -> bool {
    matches!(side, EdgeSide::Left | EdgeSide::Right)
}

fn bezier(p: [[f32; 2]; 4], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    [
        a * p[0][0] + b * p[1][0] + c * p[2][0] + d * p[3][0],
        a * p[0][1] + b * p[1][1] + c * p[2][1] + d * p[3][1],
    ]
}

/// The line of an edge between two points leaving `sa` and entering `sb`, and the points
/// the first and last barbs lean from: the next point along the line, or for a curve its
/// control point, so a head follows the true tangent.
fn route_points(
    route: EdgeRoute,
    a: [f32; 2],
    sa: EdgeSide,
    b: [f32; 2],
    sb: EdgeSide,
) -> (Vec<[f32; 2]>, [f32; 2], [f32; 2]) {
    match route {
        EdgeRoute::Straight => (vec![a, b], b, a),
        EdgeRoute::Elbow => {
            let mut pts = match (is_horizontal(sa), is_horizontal(sb)) {
                (true, true) => {
                    let mx = (a[0] + b[0]) / 2.0;
                    vec![a, [mx, a[1]], [mx, b[1]], b]
                }
                (false, false) => {
                    let my = (a[1] + b[1]) / 2.0;
                    vec![a, [a[0], my], [b[0], my], b]
                }
                (true, false) => vec![a, [b[0], a[1]], b],
                (false, true) => vec![a, [a[0], b[1]], b],
            };
            pts.dedup();
            let first = pts.get(1).copied().unwrap_or(b);
            let last = pts.len().checked_sub(2).map_or(a, |i| pts[i]);
            (pts, first, last)
        }
        EdgeRoute::Curved => {
            let dist = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            let reach = (dist * CURVE_REACH).max(CURVE_MIN_REACH);
            let (da, db) = (side_dir(sa), side_dir(sb));
            let c1 = [a[0] + da[0] * reach, a[1] + da[1] * reach];
            let c2 = [b[0] + db[0] * reach, b[1] + db[1] * reach];
            let pts = (0..=CURVE_STEPS)
                .map(|i| bezier([a, c1, c2, b], i as f32 / CURVE_STEPS as f32))
                .collect();
            (pts, c1, c2)
        }
    }
}

/// The point halfway along a polyline by length.
fn polyline_mid(pts: &[[f32; 2]]) -> [f32; 2] {
    let len = |w: &[[f32; 2]]| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
    let total: f32 = pts.windows(2).map(len).sum();
    let mut left = total / 2.0;
    for w in pts.windows(2) {
        let l = len(w);
        if l >= left && l > 0.0 {
            let t = left / l;
            return [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
        }
        left -= l;
    }
    pts.first().copied().unwrap_or([0.0, 0.0])
}

/// The drawn form of an edge in board coordinates.
pub(super) struct EdgeGeometry {
    pub(super) route: Vec<[f32; 2]>,
    pub(super) heads: Vec<Vec<[f32; 2]>>,
    pub(super) mid: [f32; 2],
}

/// The route, arrow heads and label spot of an edge, when both its nodes exist.
pub(super) fn edge_geometry(board: &Board, e: &BoardEdge, head: f32) -> Option<EdgeGeometry> {
    let from = board.nodes.iter().find(|n| n.id == e.from)?;
    let to = board.nodes.iter().find(|n| n.id == e.to)?;
    let (cf, ct) = (node_center(from), node_center(to));
    let sa = e.from_side.unwrap_or_else(|| facing_side(cf, ct));
    let sb = e.to_side.unwrap_or_else(|| facing_side(ct, cf));
    let (a, b) = (side_point(from, sa), side_point(to, sb));
    let (route, start_from, end_from) = route_points(e.route, a, sa, b, sb);
    let mut heads = Vec::new();
    if e.to_arrow {
        let h = arrow_head(end_from, b, head);
        if !h.is_empty() {
            heads.push(h);
        }
    }
    if e.from_arrow {
        let h = arrow_head(start_from, a, head);
        if !h.is_empty() {
            heads.push(h);
        }
    }
    let mid = polyline_mid(&route);
    Some(EdgeGeometry { route, heads, mid })
}
