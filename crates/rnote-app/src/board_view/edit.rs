//! The edits of a board, each on a `Board` in place, and the lookups they need.

use std::collections::HashSet;

use rnote_core::{
    Board, BoardEdge, BoardNode, BoardNodeKind, BoardStroke, BoardStyle, EdgeRoute, ShapeKind,
};

use super::geometry::{is_group, is_line, norm, shape_of};
use super::{BoardSel, Layer, NODE_MIN, SHAPE_MIN, StyleEdit};

/// The source of a block that the Block tool makes.
const BLOCK_STARTER: &str = "flowchart LR\n  A[Start] --> B[End]";
const BLOCK_LANG: &str = "mermaid";
/// How far a copy sits from its original, in board units.
const DUPLICATE_SHIFT: f32 = 24.0;

pub(super) fn next_route(route: EdgeRoute) -> EdgeRoute {
    match route {
        EdgeRoute::Straight => EdgeRoute::Elbow,
        EdgeRoute::Elbow => EdgeRoute::Curved,
        EdgeRoute::Curved => EdgeRoute::Straight,
    }
}

fn used_ids(board: &Board) -> HashSet<&str> {
    board
        .nodes
        .iter()
        .map(|n| n.id.as_str())
        .chain(board.edges.iter().map(|e| e.id.as_str()))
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

pub(super) fn push_node(
    board: &mut Board,
    prefix: &str,
    rect: [f32; 4],
    kind: BoardNodeKind,
) -> String {
    let id = next_id(board, prefix);
    board.nodes.push(BoardNode {
        id: id.clone(),
        x: rect[0],
        y: rect[1],
        w: rect[2],
        h: rect[3],
        color: None,
        parent: None,
        style: BoardStyle::default(),
        kind,
        extra: Default::default(),
    });
    id
}

pub(super) fn add_text_node(board: &mut Board, x: f32, y: f32, w: f32, h: f32) -> String {
    let kind = BoardNodeKind::Text {
        text: String::new(),
    };
    push_node(board, "node", [x, y, w, h], kind)
}

pub(super) fn add_block_node(board: &mut Board, x: f32, y: f32, w: f32, h: f32) -> String {
    let kind = BoardNodeKind::Block {
        lang: BLOCK_LANG.into(),
        source: BLOCK_STARTER.into(),
    };
    push_node(board, "block", [x, y, w, h], kind)
}

pub(super) fn add_shape(
    board: &mut Board,
    kind: ShapeKind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> String {
    let kind = BoardNodeKind::Shape {
        shape: kind,
        label: None,
    };
    push_node(board, "shape", [x, y, w, h], kind)
}

/// Adds an edge between two different nodes that exist.
pub(super) fn add_edge(board: &mut Board, from: &str, to: &str) -> Option<String> {
    let exists = |id: &str| board.nodes.iter().any(|n| n.id == id);
    if from == to || !exists(from) || !exists(to) {
        return None;
    }
    let id = next_id(board, "edge");
    board.edges.push(BoardEdge {
        id: id.clone(),
        from: from.into(),
        to: to.into(),
        from_side: None,
        to_side: None,
        route: EdgeRoute::Straight,
        from_arrow: false,
        to_arrow: true,
        label: None,
        color: None,
        style: BoardStyle::default(),
        extra: Default::default(),
    });
    Some(id)
}

/// Adds a pen stroke of at least two points.
pub(super) fn add_stroke(board: &mut Board, points: Vec<[f32; 2]>) -> Option<String> {
    if points.len() < 2 {
        return None;
    }
    let id = next_id(board, "stroke");
    board.strokes.push(BoardStroke {
        id: id.clone(),
        points,
        width: 2.0,
        color: None,
        style: BoardStyle::default(),
        extra: Default::default(),
    });
    Some(id)
}

pub(super) fn item_origin(board: &Board, sel: &BoardSel) -> Option<[f32; 2]> {
    match sel {
        BoardSel::Node(id) => board.nodes.iter().find(|n| n.id == *id).map(|n| [n.x, n.y]),
        BoardSel::Edge(_) => None,
        BoardSel::Stroke(id) => board
            .strokes
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| s.points.first().copied()),
    }
}

/// True when the parent chain of `node` reaches `ancestor`; a loop in the chain ends it.
fn descends_from(board: &Board, node: &BoardNode, ancestor: &str) -> bool {
    let mut seen = HashSet::new();
    let mut cur = node.parent.as_deref();
    while let Some(id) = cur {
        if id == ancestor {
            return true;
        }
        if !seen.insert(id) {
            return false;
        }
        cur = board
            .nodes
            .iter()
            .find(|n| n.id == id)
            .and_then(|n| n.parent.as_deref());
    }
    false
}

/// The ids of the nodes inside a group, at any depth: those that name it as an ancestor.
fn group_children(board: &Board, id: &str) -> HashSet<String> {
    board
        .nodes
        .iter()
        .filter(|n| n.id != id && descends_from(board, n, id))
        .map(|n| n.id.clone())
        .collect()
}

/// The ids of the nodes that dragging a group moves: its children at any depth, and the
/// nodes whose center lies in its box, which an imported canvas does not name as children.
/// A group that lies whole inside the box counts as inside.
pub(super) fn group_members(board: &Board, id: &str) -> HashSet<String> {
    let mut members = group_children(board, id);
    let Some(g) = board.nodes.iter().find(|n| n.id == id) else {
        return members;
    };
    let (gx0, gy0, gx1, gy1) = norm(g.x, g.y, g.w, g.h);
    for n in board.nodes.iter().filter(|n| n.id != id) {
        let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
        let inside = if is_group(n) {
            x0 >= gx0 && y0 >= gy0 && x1 <= gx1 && y1 <= gy1
        } else {
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            cx >= gx0 && cx <= gx1 && cy >= gy0 && cy <= gy1
        };
        if inside && members.insert(n.id.clone()) {
            members.extend(group_children(board, &n.id));
        }
    }
    members
}

/// Moves a node so its corner is at `to`, and the nodes of `with` by the same shift.
pub(super) fn move_node(board: &mut Board, id: &str, to: [f32; 2], with: &HashSet<String>) -> bool {
    let Some(n) = board.nodes.iter().find(|n| n.id == id) else {
        return false;
    };
    let (dx, dy) = (to[0] - n.x, to[1] - n.y);
    for n in board
        .nodes
        .iter_mut()
        .filter(|n| n.id == id || with.contains(&n.id))
    {
        n.x += dx;
        n.y += dy;
    }
    true
}

/// Moves a node so its corner is at `to`, a stroke by the shift of its first point. A
/// group takes the nodes inside it, at any depth, along.
pub(super) fn set_item_origin(board: &mut Board, sel: &BoardSel, to: [f32; 2]) -> bool {
    match sel {
        BoardSel::Node(id) => {
            let with = if board.nodes.iter().any(|n| n.id == *id && is_group(n)) {
                group_children(board, id)
            } else {
                HashSet::new()
            };
            move_node(board, id, to, &with)
        }
        BoardSel::Edge(_) => false,
        BoardSel::Stroke(id) => board
            .strokes
            .iter_mut()
            .find(|s| s.id == *id)
            .map(|s| {
                let Some(first) = s.points.first().copied() else {
                    return;
                };
                let (dx, dy) = (to[0] - first[0], to[1] - first[1]);
                for p in &mut s.points {
                    p[0] += dx;
                    p[1] += dy;
                }
            })
            .is_some(),
    }
}

/// Removes an item; removing a node also removes the edges that touch it and frees the
/// nodes that named it as their parent.
pub(super) fn delete_item(board: &mut Board, sel: &BoardSel) -> bool {
    match sel {
        BoardSel::Node(id) => {
            let before = board.nodes.len();
            board.nodes.retain(|n| n.id != *id);
            board.edges.retain(|e| e.from != *id && e.to != *id);
            for n in &mut board.nodes {
                if n.parent.as_deref() == Some(id.as_str()) {
                    n.parent = None;
                }
            }
            board.nodes.len() != before
        }
        BoardSel::Edge(id) => {
            let before = board.edges.len();
            board.edges.retain(|e| e.id != *id);
            board.edges.len() != before
        }
        BoardSel::Stroke(id) => {
            let before = board.strokes.len();
            board.strokes.retain(|s| s.id != *id);
            board.strokes.len() != before
        }
    }
}

/// The corner of a selected node that resizes it, in board coordinates: the bottom-right
/// of its box, or the far end of a line or arrow.
pub(super) fn handle_point(board: &Board, sel: &BoardSel) -> Option<[f32; 2]> {
    let BoardSel::Node(id) = sel else {
        return None;
    };
    let n = board.nodes.iter().find(|n| n.id == *id)?;
    if shape_of(n).is_some_and(is_line) {
        return Some([n.x + n.w, n.y + n.h]);
    }
    let (_, _, x1, y1) = norm(n.x, n.y, n.w, n.h);
    Some([x1, y1])
}

/// The corner that stays put while the handle moves.
pub(super) fn handle_anchor(board: &Board, sel: &BoardSel) -> Option<[f32; 2]> {
    let BoardSel::Node(id) = sel else {
        return None;
    };
    let n = board.nodes.iter().find(|n| n.id == *id)?;
    if shape_of(n).is_some_and(is_line) {
        return Some([n.x, n.y]);
    }
    let (x0, y0, ..) = norm(n.x, n.y, n.w, n.h);
    Some([x0, y0])
}

/// Sets the size of a node, keeping its top-left corner; a line or arrow keeps its start
/// and sets its far end. A node is at least 40 x 24 and a shape at least 16 x 16.
pub(super) fn resize_item(board: &mut Board, sel: &BoardSel, w: f32, h: f32) -> bool {
    let BoardSel::Node(id) = sel else {
        return false;
    };
    let Some(n) = board.nodes.iter_mut().find(|n| n.id == *id) else {
        return false;
    };
    let min = match shape_of(n) {
        Some(s) if is_line(s) => {
            n.w = w;
            n.h = h;
            return true;
        }
        Some(_) => SHAPE_MIN,
        None => NODE_MIN,
    };
    if n.w < 0.0 {
        n.x += n.w;
    }
    if n.h < 0.0 {
        n.y += n.h;
    }
    n.w = w.max(min.0);
    n.h = h.max(min.1);
    true
}

pub(super) fn style_of<'a>(board: &'a Board, sel: &BoardSel) -> Option<&'a BoardStyle> {
    match sel {
        BoardSel::Node(id) => board.nodes.iter().find(|n| n.id == *id).map(|n| &n.style),
        BoardSel::Edge(id) => board.edges.iter().find(|e| e.id == *id).map(|e| &e.style),
        BoardSel::Stroke(id) => board.strokes.iter().find(|s| s.id == *id).map(|s| &s.style),
    }
}

fn style_mut<'a>(board: &'a mut Board, sel: &BoardSel) -> Option<&'a mut BoardStyle> {
    match sel {
        BoardSel::Node(id) => board
            .nodes
            .iter_mut()
            .find(|n| n.id == *id)
            .map(|n| &mut n.style),
        BoardSel::Edge(id) => board
            .edges
            .iter_mut()
            .find(|e| e.id == *id)
            .map(|e| &mut e.style),
        BoardSel::Stroke(id) => board
            .strokes
            .iter_mut()
            .find(|s| s.id == *id)
            .map(|s| &mut s.style),
    }
}

/// True for a node that a fill can cover: a card or a closed shape.
pub(super) fn fillable(n: &BoardNode) -> bool {
    shape_of(n).is_none_or(|s| !is_line(s) && s != ShapeKind::Text)
}

/// True for a node with square corners that can round: a card or a rectangle.
pub(super) fn roundable(n: &BoardNode) -> bool {
    shape_of(n).is_none_or(|s| s == ShapeKind::Rect)
}

pub(super) fn node_of<'a>(board: &'a Board, sel: &BoardSel) -> Option<&'a BoardNode> {
    match sel {
        BoardSel::Node(id) => board.nodes.iter().find(|n| n.id == *id),
        _ => None,
    }
}

/// Applies a style change to an item; true when the item changed. A fill and rounded
/// corners are for the nodes that can take them, and a route is for an edge.
pub(super) fn set_style(board: &mut Board, sel: &BoardSel, edit: StyleEdit) -> bool {
    if let StyleEdit::Route(route) = edit {
        let BoardSel::Edge(id) = sel else {
            return false;
        };
        return board
            .edges
            .iter_mut()
            .find(|e| e.id == *id)
            .is_some_and(|e| std::mem::replace(&mut e.route, route) != route);
    }
    let node = node_of(board, sel);
    let allowed = match edit {
        StyleEdit::Fill(_) | StyleEdit::FillStyle(_) => node.is_some_and(fillable),
        StyleEdit::Rounded(_) => node.is_some_and(roundable),
        _ => true,
    };
    if !allowed {
        return false;
    }
    let Some(style) = style_mut(board, sel) else {
        return false;
    };
    let before = style.clone();
    match edit {
        StyleEdit::Stroke(c) => style.stroke = c,
        StyleEdit::Fill(c) => style.fill = c,
        StyleEdit::FillStyle(f) => style.fill_style = f,
        StyleEdit::Width(w) => style.stroke_width = w,
        StyleEdit::Line(l) => style.stroke_style = l,
        StyleEdit::Roughness(r) => style.roughness = r.min(2),
        StyleEdit::Rounded(r) => style.rounded = r,
        StyleEdit::Opacity(o) => style.opacity = o,
        StyleEdit::Route(_) => {}
    }
    *style != before
}

/// Moves a node in the paint order; true when its place changed.
pub(super) fn move_layer(board: &mut Board, id: &str, to: Layer) -> bool {
    let Some(i) = board.nodes.iter().position(|n| n.id == id) else {
        return false;
    };
    let last = board.nodes.len() - 1;
    let j = match to {
        Layer::Back => 0,
        Layer::Backward => i.saturating_sub(1),
        Layer::Forward => (i + 1).min(last),
        Layer::Front => last,
    };
    if i == j {
        return false;
    }
    let n = board.nodes.remove(i);
    board.nodes.insert(j, n);
    true
}

/// The id prefix of `id` without its number: `shape` for `shape-3`.
pub(super) fn id_prefix(id: &str) -> &str {
    id.rsplit_once('-')
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or("node", |(p, _)| p)
}

/// Copies a node or a stroke, shifted down and right, with a new id on top of the others.
pub(super) fn duplicate_item(board: &mut Board, sel: &BoardSel) -> Option<BoardSel> {
    match sel {
        BoardSel::Node(id) => {
            let mut n = board.nodes.iter().find(|n| n.id == *id)?.clone();
            n.id = next_id(board, id_prefix(id));
            n.x += DUPLICATE_SHIFT;
            n.y += DUPLICATE_SHIFT;
            let copy = BoardSel::Node(n.id.clone());
            board.nodes.push(n);
            Some(copy)
        }
        BoardSel::Stroke(id) => {
            let mut s = board.strokes.iter().find(|s| s.id == *id)?.clone();
            s.id = next_id(board, "stroke");
            for p in &mut s.points {
                p[0] += DUPLICATE_SHIFT;
                p[1] += DUPLICATE_SHIFT;
            }
            let copy = BoardSel::Stroke(s.id.clone());
            board.strokes.push(s);
            Some(copy)
        }
        BoardSel::Edge(_) => None,
    }
}

pub(super) fn sel_exists(board: &Board, sel: &BoardSel) -> bool {
    match sel {
        BoardSel::Node(id) => board.nodes.iter().any(|n| n.id == *id),
        BoardSel::Edge(id) => board.edges.iter().any(|e| e.id == *id),
        BoardSel::Stroke(id) => board.strokes.iter().any(|s| s.id == *id),
    }
}

/// The text a node edits inline, or `None` for a node with nothing to type.
pub(super) fn edit_text(n: &BoardNode) -> Option<String> {
    match &n.kind {
        BoardNodeKind::Text { text } => Some(text.clone()),
        BoardNodeKind::Shape { shape, .. } if is_line(*shape) => None,
        BoardNodeKind::Shape { label, .. } => Some(label.clone().unwrap_or_default()),
        BoardNodeKind::Block { source, .. } => Some(source.clone()),
        _ => None,
    }
}

/// Writes inline-edited `value` into a node; true when the node changed.
pub(super) fn set_edit_text(n: &mut BoardNode, value: &str) -> bool {
    match &mut n.kind {
        BoardNodeKind::Text { text } if text != value => {
            *text = value.to_string();
            true
        }
        BoardNodeKind::Shape { label, .. } => {
            let new = (!value.is_empty()).then(|| value.to_string());
            if *label == new {
                return false;
            }
            *label = new;
            true
        }
        BoardNodeKind::Block { source, .. } if source != value => {
            *source = value.to_string();
            true
        }
        _ => false,
    }
}
