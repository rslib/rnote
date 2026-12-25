//! Edits of a board for the board tools.

use rmcp::model::CallToolResult;
use rnote_core::{Board, BoardEdge, BoardLayoutMode, BoardNode, BoardNodeKind};
use serde_json::Value;

use super::{BOARD_STEP, bad, check_unsealed, tool_error};

const BOARD_ORIGIN: f32 = 60.0;

pub(super) fn check_board_path(path: &str) -> Result<(), Box<CallToolResult>> {
    check_unsealed(path)?;
    if rnote_core::is_board_path(path) {
        Ok(())
    } else {
        Err(Box::new(tool_error(bad(format!(
            "{path:?} is not a .rboard file; board tools only edit .rboard paths"
        )))))
    }
}

pub(super) fn board_bounds_json(board: &Board) -> Value {
    rnote_core::board_bounds(board).map_or(Value::Null, |(x0, y0, x1, y1)| {
        serde_json::json!([x0, y0, x1, y1])
    })
}

fn default_node_size(node_type: &str) -> (f32, f32) {
    match node_type {
        "note" | "block" | "board" => (280.0, 180.0),
        "group" => (400.0, 260.0),
        _ => (220.0, 100.0),
    }
}

/// Whether a node, edge or stroke of the board already uses this ID.
fn id_taken(board: &Board, id: &str) -> bool {
    board.nodes.iter().any(|n| n.id == id)
        || board.edges.iter().any(|e| e.id == id)
        || board.strokes.iter().any(|s| s.id == id)
}

/// The first `{prefix}-N` that no node, edge or stroke uses.
fn fresh_id(prefix: &str, board: &Board) -> String {
    (1..)
        .map(|n| format!("{prefix}-{n}"))
        .find(|id| !id_taken(board, id))
        .expect("unbounded range")
}

fn blank_id(map: &serde_json::Map<String, Value>) -> bool {
    match map.get("id") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    }
}

/// Appends the nodes, filling an omitted ID, size and position, and returns the new IDs.
pub(super) fn add_nodes(board: &mut Board, nodes: Vec<Value>) -> Result<Vec<String>, String> {
    let mut added = Vec::new();
    for (i, node) in nodes.into_iter().enumerate() {
        let Value::Object(mut map) = node else {
            return Err(bad(format!("nodes[{i}] must be an object")));
        };
        if blank_id(&map) {
            let id = fresh_id("node", board);
            map.insert("id".into(), Value::String(id));
        }
        let node_type = map.get("type").and_then(Value::as_str).unwrap_or_default();
        let (dw, dh) = default_node_size(node_type);
        for (key, default) in [("w", dw), ("h", dh)] {
            if map.get(key).is_none_or(Value::is_null) {
                map.insert(key.into(), serde_json::json!(default));
            }
        }
        let (auto_x, auto_y) = rnote_core::board_bounds(board)
            .map_or((BOARD_ORIGIN, BOARD_ORIGIN), |(_, y0, x1, _)| {
                (x1 + BOARD_STEP, y0)
            });
        for (key, default) in [("x", auto_x), ("y", auto_y)] {
            if map.get(key).is_none_or(Value::is_null) {
                map.insert(key.into(), serde_json::json!(default));
            }
        }
        let node: BoardNode = serde_json::from_value(Value::Object(map))
            .map_err(|e| bad(format!("nodes[{i}]: {e}")))?;
        if let BoardNodeKind::Unknown { node_type, .. } = &node.kind {
            return Err(bad(format!(
                "nodes[{i}]: unknown type {node_type:?}; use text, note, block, board, file, link, group or shape"
            )));
        }
        if id_taken(board, &node.id) {
            return Err(bad(format!(
                "nodes[{i}]: id {:?} is already used by a node, edge or stroke",
                node.id
            )));
        }
        added.push(node.id.clone());
        board.nodes.push(node);
    }
    let first_new = board.nodes.len() - added.len();
    for node in &board.nodes[first_new..] {
        let Some(pid) = &node.parent else { continue };
        let is_group = *pid != node.id
            && board
                .nodes
                .iter()
                .any(|n| n.id == *pid && matches!(n.kind, BoardNodeKind::Group { .. }));
        if !is_group {
            return Err(bad(format!(
                "node {:?} has parent {pid:?}, which is not a group node on the board",
                node.id
            )));
        }
    }
    Ok(added)
}

/// Appends the edges, filling an omitted ID, and returns the new IDs.
/// Both ends of an edge must be nodes of the board.
pub(super) fn add_edges(board: &mut Board, edges: Vec<Value>) -> Result<Vec<String>, String> {
    let mut added = Vec::new();
    for (i, edge) in edges.into_iter().enumerate() {
        let Value::Object(mut map) = edge else {
            return Err(bad(format!("edges[{i}] must be an object")));
        };
        if blank_id(&map) {
            let id = fresh_id("edge", board);
            map.insert("id".into(), Value::String(id));
        }
        let edge: BoardEdge = serde_json::from_value(Value::Object(map))
            .map_err(|e| bad(format!("edges[{i}]: {e}")))?;
        for end in [&edge.from, &edge.to] {
            if !board.nodes.iter().any(|n| &n.id == end) {
                return Err(bad(format!(
                    "edges[{i}] points at node {end:?}, which is not on the board"
                )));
            }
        }
        if id_taken(board, &edge.id) {
            return Err(bad(format!(
                "edges[{i}]: id {:?} is already used by a node, edge or stroke",
                edge.id
            )));
        }
        added.push(edge.id.clone());
        board.edges.push(edge);
    }
    Ok(added)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Removed {
    pub(super) nodes: usize,
    pub(super) edges: usize,
    pub(super) strokes: usize,
}

/// Removes the nodes, edges and strokes with these IDs, the edges of a removed node
/// and the `parent` link to a removed node. An ID that matches nothing is an error.
pub(super) fn remove_ids(board: &mut Board, ids: &[String]) -> Result<Removed, String> {
    let known = |id: &String| {
        board.nodes.iter().any(|n| &n.id == id)
            || board.edges.iter().any(|e| &e.id == id)
            || board.strokes.iter().any(|s| &s.id == id)
    };
    if let Some(id) = ids.iter().find(|id| !known(id)) {
        return Err(bad(format!(
            "no node, edge or stroke has id {id:?}; read the board for its ids"
        )));
    }
    let gone = |id: &String| ids.contains(id);
    let removed_nodes: Vec<String> = board
        .nodes
        .iter()
        .filter(|n| gone(&n.id))
        .map(|n| n.id.clone())
        .collect();
    let nodes = board.nodes.len();
    board.nodes.retain(|n| !gone(&n.id));
    let edges = board.edges.len();
    board.edges.retain(|e| {
        !gone(&e.id) && !removed_nodes.contains(&e.from) && !removed_nodes.contains(&e.to)
    });
    let strokes = board.strokes.len();
    board.strokes.retain(|s| !gone(&s.id));
    for n in &mut board.nodes {
        if n.parent.as_ref().is_some_and(|p| removed_nodes.contains(p)) {
            n.parent = None;
        }
    }
    Ok(Removed {
        nodes: nodes - board.nodes.len(),
        edges: edges - board.edges.len(),
        strokes: strokes - board.strokes.len(),
    })
}

pub(super) fn parse_layout_mode(mode: Option<&str>) -> Result<BoardLayoutMode, String> {
    match mode.unwrap_or("flow_lr") {
        "flow_lr" => Ok(BoardLayoutMode::FlowLr),
        "flow_td" => Ok(BoardLayoutMode::FlowTd),
        "grid" => Ok(BoardLayoutMode::Grid),
        "row" => Ok(BoardLayoutMode::Row),
        "column" => Ok(BoardLayoutMode::Column),
        other => Err(bad(format!(
            "unknown mode {other:?}; use flow_lr, flow_td, grid, row or column"
        ))),
    }
}
