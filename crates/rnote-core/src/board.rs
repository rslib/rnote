//! Unified `.rboard` JSON board model, serialization, bounds, and importers
//! for Obsidian JSON Canvas and Excalidraw.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::de::{DeserializeOwned, Error as DeError};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Current `.rboard` schema version.
pub const BOARD_VERSION: u32 = 1;

const fn default_board_version() -> u32 {
    BOARD_VERSION
}

const fn default_stroke_width() -> f32 {
    2.0
}

/// A 2D visual workspace saved as `.rboard` JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    #[serde(default = "default_board_version")]
    pub version: u32,
    #[serde(default)]
    pub nodes: Vec<BoardNode>,
    #[serde(default)]
    pub edges: Vec<BoardEdge>,
    #[serde(default)]
    pub strokes: Vec<BoardStroke>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            version: BOARD_VERSION,
            nodes: Vec::new(),
            edges: Vec::new(),
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

/// Fill pattern for a [`BoardStyle`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillStyle {
    #[default]
    Solid,
    Hachure,
    CrossHatch,
}

/// Stroke dash pattern for a [`BoardStyle`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

fn is_default_fill_style(style: &FillStyle) -> bool {
    *style == FillStyle::Solid
}

fn is_default_stroke_style(style: &StrokeStyle) -> bool {
    *style == StrokeStyle::Solid
}

fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

/// Excalidraw-compatible visual styling for nodes, edges, and strokes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "is_default_fill_style")]
    pub fill_style: FillStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<f32>,
    #[serde(default, skip_serializing_if = "is_default_stroke_style")]
    pub stroke_style: StrokeStyle,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub roughness: u8,
    #[serde(default, skip_serializing_if = "is_false")]
    pub rounded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl BoardStyle {
    /// Returns `true` when all style fields hold their default values.
    pub fn is_default(&self) -> bool {
        self.stroke.is_none()
            && self.fill.is_none()
            && self.fill_style == FillStyle::default()
            && self.stroke_width.is_none()
            && self.stroke_style == StrokeStyle::default()
            && self.roughness == 0
            && !self.rounded
            && self.opacity.is_none()
            && self.extra.is_empty()
    }
}

/// A spatial item on a board.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardNode {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: Option<String>,
    pub parent: Option<String>,
    pub style: BoardStyle,
    pub kind: BoardNodeKind,
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Payload and variant of a [`BoardNode`].
#[derive(Debug, Clone, PartialEq)]
pub enum BoardNodeKind {
    Text {
        text: String,
    },
    Note {
        path: String,
        subpath: Option<String>,
    },
    Block {
        lang: String,
        source: String,
    },
    Board {
        path: String,
    },
    File {
        path: String,
    },
    Link {
        url: String,
    },
    Group {
        label: String,
    },
    Shape {
        shape: ShapeKind,
        label: Option<String>,
    },
    Unknown {
        node_type: String,
        fields: BTreeMap<String, serde_json::Value>,
    },
}

fn is_reserved_node_key(key: &str, kind: &BoardNodeKind) -> bool {
    if matches!(
        key,
        "id" | "x" | "y" | "w" | "h" | "color" | "parent" | "style" | "type"
    ) {
        return true;
    }
    match kind {
        BoardNodeKind::Text { .. } => key == "text",
        BoardNodeKind::Note { .. } => matches!(key, "path" | "subpath"),
        BoardNodeKind::Block { .. } => matches!(key, "lang" | "source"),
        BoardNodeKind::Board { .. } | BoardNodeKind::File { .. } => key == "path",
        BoardNodeKind::Link { .. } => key == "url",
        BoardNodeKind::Group { .. } => key == "label",
        BoardNodeKind::Shape { .. } => matches!(key, "shape" | "label"),
        BoardNodeKind::Unknown { .. } => false,
    }
}

fn serialize_kind_entries<M: SerializeMap>(
    map: &mut M,
    kind: &BoardNodeKind,
) -> Result<(), M::Error> {
    match kind {
        BoardNodeKind::Text { text } => {
            map.serialize_entry("type", "text")?;
            map.serialize_entry("text", text)?;
        }
        BoardNodeKind::Note { path, subpath } => {
            map.serialize_entry("type", "note")?;
            map.serialize_entry("path", path)?;
            if let Some(subpath) = subpath {
                map.serialize_entry("subpath", subpath)?;
            }
        }
        BoardNodeKind::Block { lang, source } => {
            map.serialize_entry("type", "block")?;
            map.serialize_entry("lang", lang)?;
            map.serialize_entry("source", source)?;
        }
        BoardNodeKind::Board { path } => {
            map.serialize_entry("type", "board")?;
            map.serialize_entry("path", path)?;
        }
        BoardNodeKind::File { path } => {
            map.serialize_entry("type", "file")?;
            map.serialize_entry("path", path)?;
        }
        BoardNodeKind::Link { url } => {
            map.serialize_entry("type", "link")?;
            map.serialize_entry("url", url)?;
        }
        BoardNodeKind::Group { label } => {
            map.serialize_entry("type", "group")?;
            map.serialize_entry("label", label)?;
        }
        BoardNodeKind::Shape { shape, label } => {
            map.serialize_entry("type", "shape")?;
            map.serialize_entry("shape", shape)?;
            if let Some(label) = label {
                map.serialize_entry("label", label)?;
            }
        }
        BoardNodeKind::Unknown { node_type, fields } => {
            map.serialize_entry("type", node_type)?;
            for (k, v) in fields {
                if !is_reserved_node_key(k, kind) {
                    map.serialize_entry(k, v)?;
                }
            }
        }
    }
    Ok(())
}

fn take_required<T: DeserializeOwned, E: DeError>(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &'static str,
) -> Result<T, E> {
    let val = map.remove(key).ok_or_else(|| E::missing_field(key))?;
    serde_json::from_value(val).map_err(E::custom)
}

fn take_optional<T: DeserializeOwned, E: DeError>(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &'static str,
) -> Result<Option<T>, E> {
    match map.remove(key) {
        Some(val) => serde_json::from_value(val).map_err(E::custom),
        None => Ok(None),
    }
}

fn deserialize_kind_from_map<E: DeError>(
    node_type: String,
    map: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<BoardNodeKind, E> {
    Ok(match node_type.as_str() {
        "text" => BoardNodeKind::Text {
            text: take_required(map, "text")?,
        },
        "note" => BoardNodeKind::Note {
            path: take_required(map, "path")?,
            subpath: take_optional(map, "subpath")?,
        },
        "block" => BoardNodeKind::Block {
            lang: take_required(map, "lang")?,
            source: take_required(map, "source")?,
        },
        "board" => BoardNodeKind::Board {
            path: take_required(map, "path")?,
        },
        "file" => BoardNodeKind::File {
            path: take_required(map, "path")?,
        },
        "link" => BoardNodeKind::Link {
            url: take_required(map, "url")?,
        },
        "group" => BoardNodeKind::Group {
            label: take_optional::<String, E>(map, "label")?.unwrap_or_default(),
        },
        "shape" => BoardNodeKind::Shape {
            shape: take_required(map, "shape")?,
            label: take_optional(map, "label")?,
        },
        _ => {
            let fields = std::mem::take(map).into_iter().collect();
            BoardNodeKind::Unknown { node_type, fields }
        }
    })
}

impl Serialize for BoardNodeKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        serialize_kind_entries(&mut map, self)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for BoardNodeKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        let node_type: String = take_required(&mut map, "type")?;
        deserialize_kind_from_map(node_type, &mut map)
    }
}

impl Serialize for BoardNode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("x", &self.x)?;
        map.serialize_entry("y", &self.y)?;
        map.serialize_entry("w", &self.w)?;
        map.serialize_entry("h", &self.h)?;
        if let Some(color) = &self.color {
            map.serialize_entry("color", color)?;
        }
        if let Some(parent) = &self.parent {
            map.serialize_entry("parent", parent)?;
        }
        if !self.style.is_default() {
            map.serialize_entry("style", &self.style)?;
        }
        serialize_kind_entries(&mut map, &self.kind)?;
        for (k, v) in &self.extra {
            if !is_reserved_node_key(k, &self.kind)
                && !matches!(&self.kind, BoardNodeKind::Unknown { fields, .. } if fields.contains_key(k))
            {
                map.serialize_entry(k, v)?;
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for BoardNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        let id = take_required(&mut map, "id")?;
        let x = take_required(&mut map, "x")?;
        let y = take_required(&mut map, "y")?;
        let w = take_required(&mut map, "w")?;
        let h = take_required(&mut map, "h")?;
        let color = take_optional(&mut map, "color")?;
        let parent = take_optional(&mut map, "parent")?;
        let style = take_optional(&mut map, "style")?.unwrap_or_default();
        let node_type: String = take_required(&mut map, "type")?;
        let kind = deserialize_kind_from_map(node_type, &mut map)?;
        let extra = map.into_iter().collect();
        Ok(Self {
            id,
            x,
            y,
            w,
            h,
            color,
            parent,
            style,
            kind,
            extra,
        })
    }
}

/// Anchor side on a node for an edge endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeSide {
    Top,
    Right,
    Bottom,
    Left,
}

/// Routing style of a [`BoardEdge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeRoute {
    #[default]
    Straight,
    Elbow,
    Curved,
}

fn is_default_edge_route(route: &EdgeRoute) -> bool {
    *route == EdgeRoute::Straight
}

fn is_false(value: &bool) -> bool {
    !*value
}

const fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// A directed connection between two board nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_side: Option<EdgeSide>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_side: Option<EdgeSide>,
    #[serde(default, skip_serializing_if = "is_default_edge_route")]
    pub route: EdgeRoute,
    #[serde(default, skip_serializing_if = "is_false")]
    pub from_arrow: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub to_arrow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "BoardStyle::is_default")]
    pub style: BoardStyle,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Kind of vector shape in [`BoardNodeKind::Shape`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Diamond,
    Arrow,
    Line,
    Text,
}

/// A freehand stroke on a board, in board coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardStroke {
    pub id: String,
    pub points: Vec<[f32; 2]>,
    #[serde(default = "default_stroke_width")]
    pub width: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "BoardStyle::is_default")]
    pub style: BoardStyle,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

const MAX_COORD: f32 = 1_000_000.0;

fn check_finite(value: f32, label: &str) -> Result<(), String> {
    if value.is_finite() && value.abs() <= MAX_COORD {
        Ok(())
    } else {
        Err(format!("out-of-range coordinate or dimension for {label}"))
    }
}

fn validate_style(style: &BoardStyle, context: &str) -> Result<(), String> {
    if let Some(w) = style.stroke_width
        && (!w.is_finite() || w <= 0.0 || w > 24.0)
    {
        return Err(format!("invalid {context}.style.stroke_width: {w}"));
    }
    if let Some(o) = style.opacity
        && (!o.is_finite() || o <= 0.0 || o > 1.0)
    {
        return Err(format!("invalid {context}.style.opacity: {o}"));
    }
    if style.roughness > 2 {
        return Err(format!(
            "invalid {context}.style.roughness: {}",
            style.roughness
        ));
    }
    Ok(())
}

fn validate_board(board: &Board) -> Result<(), String> {
    if board.version > BOARD_VERSION {
        return Err(format!(
            "unsupported board version {} (max supported is {BOARD_VERSION})",
            board.version
        ));
    }
    for node in &board.nodes {
        check_finite(node.x, "node.x")?;
        check_finite(node.y, "node.y")?;
        check_finite(node.w, "node.w")?;
        check_finite(node.h, "node.h")?;
        validate_style(&node.style, "node")?;
    }
    for edge in &board.edges {
        validate_style(&edge.style, "edge")?;
    }
    for stroke in &board.strokes {
        check_finite(stroke.width, "stroke.width")?;
        validate_style(&stroke.style, "stroke")?;
        for &[px, py] in &stroke.points {
            check_finite(px, "stroke.point.x")?;
            check_finite(py, "stroke.point.y")?;
        }
    }
    Ok(())
}

/// Returns `true` when `path` has a `.rboard` extension (case-insensitive).
pub fn is_board_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rboard"))
}

/// Parses `.rboard` JSON, rejecting unsupported future versions and non-finite coordinates.
pub fn parse_board(src: &str) -> Result<Board, String> {
    let board: Board = serde_json::from_str(src).map_err(|e| format!("invalid board JSON: {e}"))?;
    validate_board(&board)?;
    Ok(board)
}

/// Serializes a [`Board`] as pretty JSON with a trailing newline.
pub fn serialize_board(board: &Board) -> Result<String, String> {
    validate_board(board)?;
    let mut out = serde_json::to_string_pretty(board)
        .map_err(|e| format!("failed to serialize board: {e}"))?;
    out.push('\n');
    Ok(out)
}

#[derive(Default)]
struct Bounds {
    bounds: Option<(f32, f32, f32, f32)>,
}

impl Bounds {
    fn include_point(&mut self, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.bounds = Some(match self.bounds {
            None => (x, y, x, y),
            Some((min_x, min_y, max_x, max_y)) => {
                (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
            }
        });
    }

    fn include_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
            return;
        }
        self.include_point(x, y);
        self.include_point(x + w, y + h);
    }
}

/// Returns `(min_x, min_y, max_x, max_y)` across all nodes and stroke points.
pub fn board_bounds(board: &Board) -> Option<(f32, f32, f32, f32)> {
    let mut acc = Bounds::default();
    for node in &board.nodes {
        acc.include_rect(node.x, node.y, node.w, node.h);
    }
    for stroke in &board.strokes {
        for &[px, py] in &stroke.points {
            acc.include_point(px, py);
        }
    }
    acc.bounds
}

const LAYOUT_ORIGIN: f32 = 60.0;
const LAYOUT_GAP_MIN: f32 = 16.0;
const LAYOUT_GAP_MAX: f32 = 400.0;
const LAYOUT_GAP_DEFAULT: f32 = 60.0;
const GROUP_PAD_SIDE: f32 = 24.0;
const GROUP_PAD_BOTTOM: f32 = 24.0;
const GROUP_PAD_TOP: f32 = 40.0;

/// Arrangement strategy used by [`layout_board`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardLayoutMode {
    #[default]
    FlowLr,
    FlowTd,
    Grid,
    Row,
    Column,
}

fn is_group(node: &BoardNode) -> bool {
    matches!(node.kind, BoardNodeKind::Group { .. })
}

fn node_size(node: &BoardNode) -> (f32, f32) {
    let w = if node.w.is_finite() {
        node.w.abs()
    } else {
        0.0
    };
    let h = if node.h.is_finite() {
        node.h.abs()
    } else {
        0.0
    };
    (w, h)
}

fn node_rect(node: &BoardNode) -> Option<(f32, f32, f32, f32)> {
    if !node.x.is_finite() || !node.y.is_finite() {
        return None;
    }
    let (w, h) = node_size(node);
    let x0 = if node.w.is_finite() && node.w < 0.0 {
        node.x + node.w
    } else {
        node.x
    };
    let y0 = if node.h.is_finite() && node.h < 0.0 {
        node.y + node.h
    } else {
        node.y
    };
    let x1 = x0 + w;
    let y1 = y0 + h;
    if x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite() {
        Some((x0, y0, x1, y1))
    } else {
        None
    }
}

fn set_node_top_left(node: &mut BoardNode, bx: f32, by: f32) {
    node.x = if node.w.is_finite() && node.w < 0.0 {
        let adjusted = bx - node.w;
        if adjusted.is_finite() { adjusted } else { bx }
    } else {
        bx
    };
    node.y = if node.h.is_finite() && node.h < 0.0 {
        let adjusted = by - node.h;
        if adjusted.is_finite() { adjusted } else { by }
    } else {
        by
    };
}

fn layout_linear(board: &mut Board, items: &[usize], gap: f32, horizontal: bool) {
    let mut cursor = LAYOUT_ORIGIN;
    for &idx in items {
        let (w, h) = node_size(&board.nodes[idx]);
        let (bx, by) = if horizontal {
            (cursor, LAYOUT_ORIGIN)
        } else {
            (LAYOUT_ORIGIN, cursor)
        };
        set_node_top_left(&mut board.nodes[idx], bx, by);
        cursor += if horizontal { w } else { h } + gap;
    }
}

fn layout_grid(board: &mut Board, items: &[usize], gap: f32) {
    let n = items.len();
    if n == 0 {
        return;
    }
    let cols = (n as f32).sqrt().ceil().max(1.0) as usize;
    let rows = n.div_ceil(cols);
    let mut col_widths = vec![0.0_f32; cols];
    let mut row_heights = vec![0.0_f32; rows];
    for (pos, &idx) in items.iter().enumerate() {
        let (w, h) = node_size(&board.nodes[idx]);
        col_widths[pos % cols] = col_widths[pos % cols].max(w);
        row_heights[pos / cols] = row_heights[pos / cols].max(h);
    }

    let mut col_x = Vec::with_capacity(cols);
    let mut x = LAYOUT_ORIGIN;
    for cw in col_widths {
        col_x.push(x);
        x += cw + gap;
    }

    let mut row_y = Vec::with_capacity(rows);
    let mut y = LAYOUT_ORIGIN;
    for rh in row_heights {
        row_y.push(y);
        y += rh + gap;
    }

    for (pos, &idx) in items.iter().enumerate() {
        set_node_top_left(&mut board.nodes[idx], col_x[pos % cols], row_y[pos / cols]);
    }
}

fn assign_board_layers(
    node_count: usize,
    resolved_edges: &[(usize, usize)],
    forest: &GroupForest,
    items: &[usize],
) -> Vec<Vec<usize>> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }

    let mut node_to_item = vec![None; node_count];
    let mut stack = Vec::new();
    for (pos, &item) in items.iter().enumerate() {
        stack.push(item);
        while let Some(cur) = stack.pop() {
            node_to_item[cur] = Some(pos);
            stack.extend_from_slice(&forest.children[cur]);
        }
    }

    let mut seen_edges = HashSet::new();
    let mut edges = Vec::new();
    let mut adj = vec![Vec::new(); n];
    let mut raw_in_degree = vec![0_usize; n];
    for &(u_node, v_node) in resolved_edges {
        let (Some(u), Some(v)) = (node_to_item[u_node], node_to_item[v_node]) else {
            continue;
        };
        if u == v || !seen_edges.insert((u, v)) {
            continue;
        }
        let ei = edges.len();
        edges.push((u, v));
        adj[u].push((v, ei));
        raw_in_degree[v] += 1;
    }

    // Break cycles via DFS back-edges so Kahn's algorithm assigns every node.
    let mut state = vec![0_u8; n];
    let mut is_back_edge = vec![false; edges.len()];
    let mut roots: Vec<usize> = (0..n).filter(|&i| raw_in_degree[i] == 0).collect();
    roots.extend(0..n);

    for root in roots {
        if state[root] != 0 {
            continue;
        }
        let mut stack = vec![(root, 0_usize)];
        state[root] = 1;
        while let Some((u, pos)) = stack.last_mut() {
            let u = *u;
            if *pos < adj[u].len() {
                let (v, ei) = adj[u][*pos];
                *pos += 1;
                if state[v] == 1 {
                    is_back_edge[ei] = true;
                } else if state[v] == 0 {
                    state[v] = 1;
                    stack.push((v, 0));
                }
            } else {
                state[u] = 2;
                stack.pop();
            }
        }
    }

    let mut dag_adj = vec![Vec::new(); n];
    let mut in_degree = vec![0_usize; n];
    for (ei, &(u, v)) in edges.iter().enumerate() {
        if !is_back_edge[ei] {
            dag_adj[u].push(v);
            in_degree[v] += 1;
        }
    }

    let mut queue = VecDeque::new();
    for (i, &deg) in in_degree.iter().enumerate() {
        if deg == 0 {
            queue.push_back(i);
        }
    }

    let mut layers = vec![0_usize; n];
    while let Some(u) = queue.pop_front() {
        for &v in &dag_adj[u] {
            layers[v] = layers[v].max(layers[u] + 1);
            in_degree[v] -= 1;
            if in_degree[v] == 0 {
                queue.push_back(v);
            }
        }
    }

    let max_layer = layers.iter().copied().max().unwrap_or(0);
    let mut grouped = vec![Vec::new(); max_layer + 1];
    for (pos, &layer) in layers.iter().enumerate() {
        grouped[layer].push(items[pos]);
    }
    grouped
}

fn layout_flow(
    board: &mut Board,
    forest: &GroupForest,
    resolved_edges: &[(usize, usize)],
    items: &[usize],
    gap: f32,
    horizontal: bool,
) {
    let layers = assign_board_layers(board.nodes.len(), resolved_edges, forest, items);
    let mut major = LAYOUT_ORIGIN;
    for layer in layers {
        if layer.is_empty() {
            continue;
        }
        let mut max_major_span = 0.0_f32;
        let mut minor = LAYOUT_ORIGIN;
        for &idx in &layer {
            let (w, h) = node_size(&board.nodes[idx]);
            let (bx, by, major_span, minor_span) = if horizontal {
                (major, minor, w, h)
            } else {
                (minor, major, h, w)
            };
            set_node_top_left(&mut board.nodes[idx], bx, by);
            max_major_span = max_major_span.max(major_span);
            minor += minor_span + gap;
        }
        major += max_major_span + gap;
    }
}

struct GroupForest {
    roots: Vec<usize>,
    children: Vec<Vec<usize>>,
}

fn build_group_forest(nodes: &[BoardNode]) -> GroupForest {
    let n = nodes.len();
    let mut id_to_group = HashMap::new();
    for (idx, node) in nodes.iter().enumerate() {
        if is_group(node) {
            id_to_group.entry(node.id.as_str()).or_insert(idx);
        }
    }

    let mut parent = vec![None; n];
    for (idx, node) in nodes.iter().enumerate() {
        if let Some(pid) = node.parent.as_deref()
            && let Some(&pidx) = id_to_group.get(pid)
            && pidx != idx
        {
            parent[idx] = Some(pidx);
        }
    }

    // Break parent cycles so the forest is strictly acyclic and idempotent across calls.
    let mut state = vec![0_u8; n];
    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        let mut cur = start;
        let mut path = Vec::new();
        loop {
            state[cur] = 1;
            path.push(cur);
            let Some(p) = parent[cur] else {
                break;
            };
            if state[p] == 1 {
                parent[cur] = None;
                break;
            }
            if state[p] == 2 {
                break;
            }
            cur = p;
        }
        for node_idx in path {
            state[node_idx] = 2;
        }
    }

    let mut roots = Vec::new();
    let mut children = vec![Vec::new(); n];
    for (idx, p) in parent.into_iter().enumerate() {
        match p {
            Some(pidx) => children[pidx].push(idx),
            None => roots.push(idx),
        }
    }
    GroupForest { roots, children }
}

fn translate_descendants(
    board: &mut Board,
    forest: &GroupForest,
    group_idx: usize,
    dx: f32,
    dy: f32,
) {
    if (dx == 0.0 && dy == 0.0) || !dx.is_finite() || !dy.is_finite() {
        return;
    }
    let mut stack = forest.children[group_idx].clone();
    while let Some(cur) = stack.pop() {
        board.nodes[cur].x += dx;
        board.nodes[cur].y += dy;
        stack.extend_from_slice(&forest.children[cur]);
    }
}

fn resize_group_to_children(board: &mut Board, gidx: usize, children: &[usize]) {
    let mut acc = Bounds::default();
    for &child in children {
        if let Some((x0, y0, x1, y1)) = node_rect(&board.nodes[child]) {
            acc.include_point(x0, y0);
            acc.include_point(x1, y1);
        }
    }
    if let Some((min_x, min_y, max_x, max_y)) = acc.bounds {
        board.nodes[gidx].x = min_x - GROUP_PAD_SIDE;
        board.nodes[gidx].y = min_y - GROUP_PAD_TOP;
        board.nodes[gidx].w = (max_x - min_x) + GROUP_PAD_SIDE * 2.0;
        board.nodes[gidx].h = (max_y - min_y) + GROUP_PAD_TOP + GROUP_PAD_BOTTOM;
    }
}

fn layout_container(
    board: &mut Board,
    forest: &GroupForest,
    resolved_edges: &[(usize, usize)],
    items: &[usize],
    mode: BoardLayoutMode,
    gap: f32,
) {
    if items.is_empty() {
        return;
    }
    let old_positions: Vec<(f32, f32)> = items
        .iter()
        .map(|&idx| (board.nodes[idx].x, board.nodes[idx].y))
        .collect();

    match mode {
        BoardLayoutMode::FlowLr => layout_flow(board, forest, resolved_edges, items, gap, true),
        BoardLayoutMode::FlowTd => layout_flow(board, forest, resolved_edges, items, gap, false),
        BoardLayoutMode::Grid => layout_grid(board, items, gap),
        BoardLayoutMode::Row => layout_linear(board, items, gap, true),
        BoardLayoutMode::Column => layout_linear(board, items, gap, false),
    }

    for (&idx, (old_x, old_y)) in items.iter().zip(old_positions) {
        if !forest.children[idx].is_empty() {
            let dx = board.nodes[idx].x - old_x;
            let dy = board.nodes[idx].y - old_y;
            translate_descendants(board, forest, idx, dx, dy);
        }
    }
}

/// Arranges groups and nodes hierarchically according to `mode` and `gap`,
/// resizing non-empty groups to wrap their children.
pub fn layout_board(board: &mut Board, mode: BoardLayoutMode, gap: f32) {
    let gap = if gap.is_finite() {
        gap.clamp(LAYOUT_GAP_MIN, LAYOUT_GAP_MAX)
    } else {
        LAYOUT_GAP_DEFAULT
    };
    let forest = build_group_forest(&board.nodes);
    let resolved_edges: Vec<(usize, usize)> =
        if matches!(mode, BoardLayoutMode::FlowLr | BoardLayoutMode::FlowTd) {
            let mut id_to_node = HashMap::with_capacity(board.nodes.len());
            for (idx, node) in board.nodes.iter().enumerate() {
                id_to_node.entry(node.id.as_str()).or_insert(idx);
            }
            board
                .edges
                .iter()
                .filter_map(|edge| {
                    let &u = id_to_node.get(edge.from.as_str())?;
                    let &v = id_to_node.get(edge.to.as_str())?;
                    Some((u, v))
                })
                .collect()
        } else {
            Vec::new()
        };

    let mut post_order_groups = Vec::new();
    let mut stack: Vec<(usize, bool)> = forest.roots.iter().rev().map(|&r| (r, false)).collect();
    while let Some((idx, expanded)) = stack.pop() {
        if forest.children[idx].is_empty() {
            continue;
        }
        if expanded {
            post_order_groups.push(idx);
        } else {
            stack.push((idx, true));
            for &child in forest.children[idx].iter().rev() {
                if !forest.children[child].is_empty() {
                    stack.push((child, false));
                }
            }
        }
    }

    for gidx in post_order_groups {
        layout_container(
            board,
            &forest,
            &resolved_edges,
            &forest.children[gidx],
            mode,
            gap,
        );
        resize_group_to_children(board, gidx, &forest.children[gidx]);
    }
    layout_container(board, &forest, &resolved_edges, &forest.roots, mode, gap);
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct JsonCanvasFile {
    nodes: Vec<JsonCanvasNode>,
    edges: Vec<JsonCanvasEdge>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct JsonCanvasNode {
    id: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    #[serde(default)]
    color: Option<String>,
    #[serde(flatten)]
    kind: JsonCanvasNodeKind,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum JsonCanvasNodeKind {
    Text {
        text: String,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_json::Value>,
    },
    File {
        file: String,
        #[serde(default)]
        subpath: Option<String>,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_json::Value>,
    },
    Link {
        url: String,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_json::Value>,
    },
    Group {
        #[serde(default)]
        label: String,
        #[serde(flatten)]
        extra: BTreeMap<String, serde_json::Value>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonCanvasEdge {
    id: String,
    from_node: String,
    to_node: String,
    #[serde(default)]
    from_side: Option<EdgeSide>,
    #[serde(default)]
    to_side: Option<EdgeSide>,
    #[serde(default)]
    from_end: Option<String>,
    #[serde(default)]
    to_end: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    color: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

/// Imports an Obsidian JSON Canvas 1.0 document into a [`Board`].
pub fn import_json_canvas(src: &str) -> Result<Board, String> {
    let canvas: JsonCanvasFile =
        serde_json::from_str(src).map_err(|e| format!("invalid JSON Canvas: {e}"))?;

    let nodes = canvas
        .nodes
        .into_iter()
        .map(|node| {
            let (kind, extra) = match node.kind {
                JsonCanvasNodeKind::Text { text, extra } => (BoardNodeKind::Text { text }, extra),
                JsonCanvasNodeKind::File {
                    file,
                    subpath,
                    mut extra,
                } => {
                    let kind = if crate::resolve::strip_md(&file).len() < file.len() {
                        BoardNodeKind::Note {
                            path: file,
                            subpath,
                        }
                    } else {
                        if let Some(subpath) = subpath {
                            extra.insert("subpath".into(), subpath.into());
                        }
                        if is_board_path(&file) {
                            BoardNodeKind::Board { path: file }
                        } else {
                            BoardNodeKind::File { path: file }
                        }
                    };
                    (kind, extra)
                }
                JsonCanvasNodeKind::Link { url, extra } => (BoardNodeKind::Link { url }, extra),
                JsonCanvasNodeKind::Group { label, extra } => {
                    (BoardNodeKind::Group { label }, extra)
                }
            };
            BoardNode {
                id: node.id,
                x: node.x,
                y: node.y,
                w: node.width,
                h: node.height,
                color: node.color,
                parent: None,
                style: BoardStyle::default(),
                kind,
                extra,
            }
        })
        .collect();

    let edges = canvas
        .edges
        .into_iter()
        .map(|edge| BoardEdge {
            id: edge.id,
            from: edge.from_node,
            to: edge.to_node,
            from_side: edge.from_side,
            to_side: edge.to_side,
            route: EdgeRoute::Straight,
            from_arrow: edge.from_end.as_deref() == Some("arrow"),
            to_arrow: edge.to_end.as_deref() != Some("none"),
            label: edge.label,
            color: edge.color,
            style: BoardStyle::default(),
            extra: edge.extra,
        })
        .collect();

    let board = Board {
        version: BOARD_VERSION,
        nodes,
        edges,
        strokes: Vec::new(),
        extra: canvas.extra,
    };
    for key in ["version", "strokes"] {
        if board.extra.contains_key(key) {
            return Err(format!(
                "JSON Canvas field {key:?} conflicts with a board field"
            ));
        }
    }
    for node in &board.nodes {
        if let Some(key) = node
            .extra
            .keys()
            .find(|k| is_reserved_node_key(k, &node.kind))
        {
            return Err(format!(
                "JSON Canvas node {:?} has a conflicting field {key:?}",
                node.id
            ));
        }
    }
    for edge in &board.edges {
        if let Some(key) = edge.extra.keys().find(|k| {
            matches!(
                k.as_str(),
                "from"
                    | "to"
                    | "from_side"
                    | "to_side"
                    | "route"
                    | "from_arrow"
                    | "to_arrow"
                    | "style"
            )
        }) {
            return Err(format!(
                "JSON Canvas edge {:?} has a conflicting field {key:?}",
                edge.id
            ));
        }
    }
    validate_board(&board)?;
    Ok(board)
}

#[derive(Deserialize)]
struct ExcalidrawFile {
    elements: Vec<ExcalidrawElement>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExcalidrawElement {
    #[serde(default)]
    id: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    width: f32,
    #[serde(default)]
    height: f32,
    #[serde(default)]
    is_deleted: bool,
    #[serde(default)]
    stroke_color: Option<String>,
    #[serde(default)]
    background_color: Option<String>,
    #[serde(default)]
    fill_style: Option<String>,
    #[serde(default)]
    stroke_width: Option<f32>,
    #[serde(default)]
    stroke_style: Option<String>,
    #[serde(default)]
    roughness: Option<f32>,
    #[serde(default)]
    roundness: Option<serde_json::Value>,
    #[serde(default)]
    opacity: Option<f32>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    points: Vec<[f32; 2]>,
}

fn parse_fence_open(line: &str) -> Option<(char, usize, String)> {
    let trimmed = line.trim_start();
    let fence_char = trimmed.chars().next()?;
    if fence_char != '`' && fence_char != '~' {
        return None;
    }
    let fence_len = trimmed
        .bytes()
        .take_while(|&b| b == fence_char as u8)
        .count();
    if fence_len < 3 {
        return None;
    }
    let info = trimmed[fence_len..].trim();
    if fence_char == '`' && info.contains('`') {
        return None;
    }
    let lang = info
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    Some((fence_char, fence_len, lang))
}

fn is_fence_close(line: &str, fence_char: char, min_len: usize) -> bool {
    let trimmed = line.trim_start();
    let count = trimmed
        .bytes()
        .take_while(|&b| b == fence_char as u8)
        .count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn extract_excalidraw_file(src: &str) -> Result<ExcalidrawFile, String> {
    if src.trim_start().starts_with('{') {
        return serde_json::from_str::<ExcalidrawFile>(src)
            .map_err(|e| format!("invalid Excalidraw JSON: {e}"));
    }

    let mut active: Option<(char, usize, String, String)> = None;
    let mut saw_compressed = false;
    let mut last_json_err: Option<String> = None;

    for line in src.lines() {
        if let Some((fc, flen, ref lang, ref mut body)) = active {
            if is_fence_close(line, fc, flen) {
                if lang == "compressed-json" {
                    saw_compressed = true;
                } else if lang == "json" {
                    match serde_json::from_str::<serde_json::Value>(body) {
                        Ok(val) if val.get("elements").is_some_and(serde_json::Value::is_array) => {
                            return serde_json::from_value::<ExcalidrawFile>(val)
                                .map_err(|e| format!("invalid Excalidraw JSON: {e}"));
                        }
                        Ok(_) => {}
                        Err(e) => last_json_err = Some(e.to_string()),
                    }
                }
                active = None;
            } else {
                body.push_str(line);
                body.push('\n');
            }
        } else if let Some((fc, flen, lang)) = parse_fence_open(line) {
            active = Some((fc, flen, lang, String::new()));
        }
    }

    if saw_compressed {
        return Err(
            "compressed Excalidraw drawings (compressed-json) are not supported; save uncompressed in Obsidian Excalidraw or export as .excalidraw JSON"
                .into(),
        );
    }
    if let Some(err) = last_json_err {
        return Err(format!("invalid Excalidraw JSON block: {err}"));
    }
    Err("no Excalidraw JSON block with \"elements\" found".into())
}

/// Imports plain `.excalidraw` JSON or uncompressed `.excalidraw.md` into a [`Board`].
pub fn import_excalidraw(src: &str) -> Result<Board, String> {
    let file = extract_excalidraw_file(src)?;
    let mut nodes = Vec::new();
    let mut strokes = Vec::new();

    for (idx, elem) in file.elements.into_iter().enumerate() {
        if elem.is_deleted {
            continue;
        }
        let id = elem.id.unwrap_or_else(|| format!("excalidraw-{idx}"));
        let color = elem
            .stroke_color
            .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("transparent"));
        let fill = elem
            .background_color
            .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("transparent"));
        let fill_style = match elem.fill_style.as_deref() {
            Some("hachure") => FillStyle::Hachure,
            Some("cross-hatch") => FillStyle::CrossHatch,
            _ => FillStyle::Solid,
        };
        let stroke_style = match elem.stroke_style.as_deref() {
            Some("dashed") => StrokeStyle::Dashed,
            Some("dotted") => StrokeStyle::Dotted,
            _ => StrokeStyle::Solid,
        };
        let roughness = elem
            .roughness
            .filter(|r| r.is_finite())
            .map(|r| r.round().clamp(0.0, 2.0) as u8)
            .unwrap_or(0);
        let rounded = elem.roundness.as_ref().is_some_and(|v| !v.is_null());
        let opacity = elem.opacity.filter(|o| o.is_finite()).and_then(|o| {
            if o >= 100.0 {
                None
            } else {
                Some((o / 100.0).clamp(0.05, 1.0))
            }
        });
        let stroke_width = elem
            .stroke_width
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| w.clamp(0.5, 24.0));
        let style = BoardStyle {
            stroke: color.clone(),
            fill,
            fill_style,
            stroke_width,
            stroke_style,
            roughness,
            rounded,
            opacity,
            extra: BTreeMap::new(),
        };

        let shape_kind = match elem.kind.as_str() {
            "rectangle" => ShapeKind::Rect,
            "ellipse" => ShapeKind::Ellipse,
            "diamond" => ShapeKind::Diamond,
            "arrow" => ShapeKind::Arrow,
            "line" => ShapeKind::Line,
            "text" => ShapeKind::Text,
            "freedraw" => {
                let points = elem
                    .points
                    .into_iter()
                    .map(|[dx, dy]| [elem.x + dx, elem.y + dy])
                    .collect();
                strokes.push(BoardStroke {
                    id,
                    points,
                    width: elem.stroke_width.unwrap_or_else(default_stroke_width),
                    color,
                    style,
                    extra: BTreeMap::new(),
                });
                continue;
            }
            _ => continue,
        };

        let (x, y, w, h) =
            if matches!(shape_kind, ShapeKind::Arrow | ShapeKind::Line) && elem.points.len() >= 2 {
                let first = elem.points[0];
                let last = elem.points[elem.points.len() - 1];
                (
                    elem.x + first[0],
                    elem.y + first[1],
                    last[0] - first[0],
                    last[1] - first[1],
                )
            } else {
                (elem.x, elem.y, elem.width, elem.height)
            };

        nodes.push(BoardNode {
            id,
            x,
            y,
            w,
            h,
            color,
            parent: None,
            style,
            kind: BoardNodeKind::Shape {
                shape: shape_kind,
                label: (shape_kind == ShapeKind::Text)
                    .then_some(elem.text)
                    .flatten(),
            },
            extra: BTreeMap::new(),
        });
    }

    let board = Board {
        version: BOARD_VERSION,
        nodes,
        edges: Vec::new(),
        strokes,
        extra: BTreeMap::new(),
    };
    validate_board(&board)?;
    Ok(board)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_board_path_checks_extension_case_insensitively() {
        assert!(is_board_path("arch.rboard"));
        assert!(is_board_path("dir/Arch.RBOARD"));
        assert!(!is_board_path("arch.md"));
        assert!(!is_board_path(".rboard"));
        assert!(!is_board_path("dir.rboard/note.md"));
    }

    #[test]
    fn board_edits_keep_random_fields_on_every_record() {
        use serde_json::json;
        let mut board = json!({
            "nodes": [
                {"type":"text","text":"a"}, {"type":"note","path":"a.md"},
                {"type":"block","lang":"md","source":"b"}, {"type":"board","path":"a.rboard"},
                {"type":"file","path":"a.png"}, {"type":"link","url":"https://example.org"},
                {"type":"group"}, {"type":"shape","shape":"rect"}, {"type":"plugin"}
            ],
            "edges": [{"id":"e","from":"0","to":"1"}],
            "strokes": [{"id":"s","points":[[1,2],[3,4]],"pressure":[0.3,0.7]}]
        });
        let nodes = board["nodes"].as_array_mut().unwrap();
        for (i, node) in nodes.iter_mut().enumerate() {
            node["id"] = json!(i.to_string());
            for k in ["x", "y", "w", "h"] {
                node[k] = json!(20);
            }
        }
        check_random_fields(board, parse_board);
    }

    fn check_random_fields(mut board: serde_json::Value, read: fn(&str) -> Result<Board, String>) {
        use serde_json::{Value, json};
        let native = board.get("strokes").is_some();
        let collections: &[&str] = if native {
            &["nodes", "edges", "strokes"]
        } else {
            &["nodes", "edges"]
        };
        let mut seed = 3_u64;
        for _ in 0..24 {
            let mut insert = |record: &mut Value| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                record[format!("field{seed}")] = json!({"values":[null,seed,true,"x"]});
            };
            insert(&mut board);
            for &collection in collections {
                for record in board[collection].as_array_mut().unwrap() {
                    insert(record);
                    if native {
                        insert(&mut record["style"]);
                    }
                }
            }
            let mut edited = read(&board.to_string()).unwrap();
            edited.nodes[0].x += 10.0;
            let saved: Value = serde_json::from_str(&serialize_board(&edited).unwrap()).unwrap();
            let check = |before: &Value, after: &Value| {
                for (key, value) in before.as_object().unwrap() {
                    if key.starts_with("field") || key == "style" || key == "pressure" {
                        assert_eq!(after.get(key), Some(value), "{key}");
                    }
                }
            };
            check(&board, &saved);
            for &collection in collections {
                for (i, record) in board[collection].as_array().unwrap().iter().enumerate() {
                    check(record, &saved[collection][i]);
                }
            }
        }
    }

    #[test]
    fn canvas_import_keeps_extra_fields_and_avoids_duplicate_board_keys() {
        use serde_json::{Value, json};
        let mut canvas = json!({
            "metadata":{"a":1},
            "nodes":[{"type":"text","text":"a"}, {"type":"file","file":"a.md"},
                {"type":"file","file":"a.pdf","subpath":"#page=2"},
                {"type":"link","url":"https://example.org"}, {"type":"group","background":"bg.png"}],
            "edges":[{"id":"e","fromNode":"0","toNode":"1","plugin":false}]
        });
        let nodes = canvas["nodes"].as_array_mut().unwrap();
        for (i, node) in nodes.iter_mut().enumerate() {
            node["id"] = json!(i.to_string());
            node["plugin"] = json!([i]);
            for k in ["x", "y", "width", "height"] {
                node[k] = json!(20);
            }
        }
        check_random_fields(canvas.clone(), import_json_canvas);
        let board = import_json_canvas(&canvas.to_string()).unwrap();
        let out = serialize_board(&board).unwrap();
        assert_eq!(parse_board(&out).unwrap(), board);
        let saved: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(saved["metadata"], canvas["metadata"]);
        for i in 0..5 {
            assert_eq!(saved["nodes"][i]["plugin"], json!([i]));
        }
        assert_eq!(saved["nodes"][2]["subpath"], "#page=2");
        assert_eq!(saved["nodes"][4]["background"], "bg.png");
        assert_eq!(saved["edges"][0]["plugin"], false);
        for path in ["/version", "/strokes", "/nodes/1/path", "/edges/0/from"] {
            let mut conflict = canvas.clone();
            let (parent, key) = path.rsplit_once('/').unwrap();
            conflict.pointer_mut(parent).unwrap()[key] = json!("plugin");
            let why = import_json_canvas(&conflict.to_string()).unwrap_err();
            assert!(why.contains(key), "{path}: {why}");
            if parent == "/nodes/1" {
                assert!(why.contains("node") && why.contains('1'), "{why}");
            } else if parent == "/edges/0" {
                assert!(why.contains("edge") && why.contains("\"e\""), "{why}");
            }
        }
    }

    #[test]
    fn round_trip_preserves_extra_fields_and_trailing_newline() {
        let raw = r##"{
  "version": 1,
  "nodes": [
    {
      "id": "n1",
      "x": 10.0,
      "y": 20.0,
      "w": 200.0,
      "h": 120.0,
      "parent": "g1",
      "type": "note",
      "path": "Design/Arch.md",
      "subpath": "#Overview",
      "nodeExtra": 42
    },
    {
      "id": "s1",
      "x": 0.0,
      "y": 0.0,
      "w": 50.0,
      "h": 40.0,
      "type": "shape",
      "shape": "rect"
    }
  ],
  "edges": [
    {
      "id": "e1",
      "from": "n1",
      "to": "s1",
      "from_side": "right",
      "to_side": "left",
      "route": "elbow",
      "from_arrow": true,
      "to_arrow": false,
      "label": "links",
      "edgeExtra": "keep"
    }
  ],
  "strokes": [
    {
      "id": "st1",
      "points": [[1.0, 2.0], [3.0, 4.0]]
    }
  ],
  "viewport": { "x": 12, "y": 34, "zoom": 1.5 },
  "customTag": "keep-me"
}"##;
        let board = parse_board(raw).expect("valid board should parse");
        assert_eq!(board.version, BOARD_VERSION);
        assert_eq!(board.nodes.len(), 2);
        assert_eq!(board.nodes[0].parent.as_deref(), Some("g1"));
        assert_eq!(
            board.nodes[0].extra.get("nodeExtra"),
            Some(&serde_json::json!(42))
        );
        assert_eq!(
            board.edges[0].extra.get("edgeExtra"),
            Some(&serde_json::json!("keep"))
        );
        assert_eq!(board.strokes[0].width, 2.0);
        assert!(board.extra.contains_key("viewport"));
        assert_eq!(
            board.extra.get("customTag"),
            Some(&serde_json::json!("keep-me"))
        );

        let serialized = serialize_board(&board).expect("board should serialize");
        assert!(serialized.ends_with('\n'));
        let reparsed = parse_board(&serialized).expect("serialized board should reparse");
        assert_eq!(board, reparsed);
    }

    #[test]
    fn round_trips_all_nine_node_kinds_and_unknown_types() {
        let raw = r##"{
  "version": 1,
  "nodes": [
    { "id": "t1", "x": 0, "y": 0, "w": 100, "h": 50, "type": "text", "text": "hello", "pin": true },
    { "id": "n1", "x": 10, "y": 10, "w": 100, "h": 50, "parent": "g1", "type": "note", "path": "A.md", "subpath": "#^blk" },
    { "id": "b1", "x": 20, "y": 20, "w": 200, "h": 150, "type": "block", "lang": "mermaid", "source": "flowchart TD; A-->B;" },
    { "id": "bd1", "x": 30, "y": 30, "w": 180, "h": 120, "type": "board", "path": "Sub/Child.rboard" },
    { "id": "f1", "x": 40, "y": 40, "w": 120, "h": 90, "type": "file", "path": "img.png" },
    { "id": "l1", "x": 50, "y": 50, "w": 140, "h": 60, "type": "link", "url": "https://example.org" },
    { "id": "g1", "x": -10, "y": -10, "w": 400, "h": 300, "type": "group", "label": "Group A" },
    { "id": "s1", "x": 60, "y": 60, "w": 80, "h": 80, "type": "shape", "shape": "diamond", "label": "Branch" },
    { "id": "u1", "x": 70, "y": 70, "w": 90, "h": 40, "color": "3", "parent": "g1", "style": { "stroke": "#111111", "rounded": true }, "type": "future_plugin", "payload": { "nested": [1, 2] }, "flag": false }
  ]
}"##;
        let board = parse_board(raw).expect("all 9 node kinds should parse");
        assert_eq!(board.nodes.len(), 9);
        assert_eq!(
            board.nodes[0].kind,
            BoardNodeKind::Text {
                text: "hello".into()
            }
        );
        assert_eq!(
            board.nodes[0].extra.get("pin"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            board.nodes[1].kind,
            BoardNodeKind::Note {
                path: "A.md".into(),
                subpath: Some("#^blk".into()),
            }
        );
        assert_eq!(board.nodes[1].parent.as_deref(), Some("g1"));
        assert_eq!(
            board.nodes[2].kind,
            BoardNodeKind::Block {
                lang: "mermaid".into(),
                source: "flowchart TD; A-->B;".into(),
            }
        );
        assert_eq!(
            board.nodes[3].kind,
            BoardNodeKind::Board {
                path: "Sub/Child.rboard".into(),
            }
        );
        assert_eq!(
            board.nodes[4].kind,
            BoardNodeKind::File {
                path: "img.png".into(),
            }
        );
        assert_eq!(
            board.nodes[5].kind,
            BoardNodeKind::Link {
                url: "https://example.org".into(),
            }
        );
        assert_eq!(
            board.nodes[6].kind,
            BoardNodeKind::Group {
                label: "Group A".into(),
            }
        );
        assert_eq!(
            board.nodes[7].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Diamond,
                label: Some("Branch".into()),
            }
        );
        assert_eq!(
            board.nodes[8].kind,
            BoardNodeKind::Unknown {
                node_type: "future_plugin".into(),
                fields: BTreeMap::from([
                    ("flag".into(), serde_json::json!(false)),
                    ("payload".into(), serde_json::json!({ "nested": [1, 2] })),
                ]),
            }
        );
        assert_eq!(board.nodes[8].color.as_deref(), Some("3"));
        assert_eq!(board.nodes[8].parent.as_deref(), Some("g1"));
        assert_eq!(board.nodes[8].style.stroke.as_deref(), Some("#111111"));
        assert!(board.nodes[8].style.rounded);
        assert!(board.nodes[8].extra.is_empty());

        let serialized = serialize_board(&board).expect("board should serialize");
        assert!(!serialized.contains("\"parent\": null"));
        let reparsed = parse_board(&serialized).expect("reparsed board should match");
        assert_eq!(board, reparsed);
    }

    #[test]
    fn board_edge_supports_sides_routes_arrows_and_defaults() {
        let raw = r##"{
  "version": 1,
  "edges": [
    { "id": "e_min", "from": "a", "to": "b" },
    {
      "id": "e_full",
      "from": "b",
      "to": "c",
      "from_side": "bottom",
      "to_side": "top",
      "route": "curved",
      "from_arrow": true,
      "to_arrow": false,
      "label": "flow",
      "color": "#00aa00",
      "weight": 2
    }
  ]
}"##;
        let board = parse_board(raw).expect("edges should parse");
        let e_min = &board.edges[0];
        assert_eq!(e_min.from_side, None);
        assert_eq!(e_min.to_side, None);
        assert_eq!(e_min.route, EdgeRoute::Straight);
        assert!(!e_min.from_arrow);
        assert!(e_min.to_arrow);

        let e_full = &board.edges[1];
        assert_eq!(e_full.from_side, Some(EdgeSide::Bottom));
        assert_eq!(e_full.to_side, Some(EdgeSide::Top));
        assert_eq!(e_full.route, EdgeRoute::Curved);
        assert!(e_full.from_arrow);
        assert!(!e_full.to_arrow);
        assert_eq!(e_full.label.as_deref(), Some("flow"));
        assert_eq!(e_full.color.as_deref(), Some("#00aa00"));
        assert_eq!(e_full.extra.get("weight"), Some(&serde_json::json!(2)));

        let serialized = serialize_board(&board).expect("serialize should succeed");
        let val: serde_json::Value = serde_json::from_str(&serialized).unwrap();
        let min_obj = val["edges"][0].as_object().unwrap();
        assert!(!min_obj.contains_key("route"));
        assert!(!min_obj.contains_key("from_arrow"));
        assert!(!min_obj.contains_key("to_arrow"));

        let reparsed = parse_board(&serialized).unwrap();
        assert_eq!(board, reparsed);
    }

    #[test]
    fn parse_board_defaults_version_and_rejects_future_version_and_non_finite_coords() {
        let minimal = parse_board("{}").expect("empty object should default version");
        assert_eq!(minimal.version, BOARD_VERSION);

        let future = r#"{ "version": 99 }"#;
        let err = parse_board(future).unwrap_err();
        assert!(err.contains("99"), "unexpected error: {err}");

        let inf_node = r#"{
  "version": 1,
  "nodes": [{ "id": "n1", "x": 1e40, "y": 0, "w": 10, "h": 10, "type": "text", "text": "x" }]
}"#;
        assert!(parse_board(inf_node).is_err());

        let inf_shape = r#"{
  "version": 1,
  "nodes": [{ "id": "s1", "x": 0, "y": 0, "w": -1e40, "h": 10, "type": "shape", "shape": "rect" }]
}"#;
        assert!(parse_board(inf_shape).is_err());

        let inf_stroke = r#"{
  "version": 1,
  "strokes": [{ "id": "st1", "points": [[0, 1e40]] }]
}"#;
        assert!(parse_board(inf_stroke).is_err());

        let missing_block_source = r#"{
  "version": 1,
  "nodes": [{ "id": "b1", "x": 0, "y": 0, "w": 10, "h": 10, "type": "block", "lang": "typst" }]
}"#;
        assert!(parse_board(missing_block_source).is_err());

        let mut nan_board = Board::default();
        nan_board.nodes.push(BoardNode {
            id: "n1".into(),
            x: f32::NAN,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            color: None,
            parent: None,
            style: BoardStyle::default(),
            kind: BoardNodeKind::Text { text: "bad".into() },
            extra: BTreeMap::new(),
        });
        assert!(serialize_board(&nan_board).is_err());
    }

    #[test]
    fn board_bounds_covers_nodes_negative_shapes_and_strokes() {
        assert_eq!(board_bounds(&Board::default()), None);

        let board = Board {
            version: BOARD_VERSION,
            nodes: vec![
                BoardNode {
                    id: "n1".into(),
                    x: 10.0,
                    y: 20.0,
                    w: 100.0,
                    h: 50.0,
                    color: None,
                    parent: None,
                    style: BoardStyle::default(),
                    kind: BoardNodeKind::Text { text: "hi".into() },
                    extra: BTreeMap::new(),
                },
                BoardNode {
                    id: "s1".into(),
                    x: 0.0,
                    y: 40.0,
                    w: -30.0,
                    h: 80.0,
                    color: None,
                    parent: None,
                    style: BoardStyle::default(),
                    kind: BoardNodeKind::Shape {
                        shape: ShapeKind::Arrow,
                        label: None,
                    },
                    extra: BTreeMap::new(),
                },
            ],
            edges: Vec::new(),
            strokes: vec![BoardStroke {
                extra: BTreeMap::new(),
                id: "st1".into(),
                points: vec![[5.0, -15.0], [150.0, 60.0]],
                width: 2.0,
                color: None,
                style: BoardStyle::default(),
            }],
            extra: BTreeMap::new(),
        };

        assert_eq!(board_bounds(&board), Some((-30.0, -15.0, 150.0, 120.0)));
    }

    #[test]
    fn import_json_canvas_maps_all_node_types_and_edges() {
        let canvas = r##"{
  "nodes": [
    { "id": "t1", "type": "text", "x": 0, "y": 0, "width": 120, "height": 60, "text": "Hello", "color": "1" },
    { "id": "f1", "type": "file", "x": 200, "y": 0, "width": 300, "height": 200, "file": "Notes/Spec.md", "subpath": "#Goals" },
    { "id": "f2", "type": "file", "x": 200, "y": 250, "width": 300, "height": 200, "file": "Papers/paper.pdf" },
    { "id": "f3", "type": "file", "x": 200, "y": 500, "width": 300, "height": 200, "file": "Boards/Sub.rboard" },
    { "id": "l1", "type": "link", "x": 550, "y": 0, "width": 200, "height": 80, "url": "https://example.com" },
    { "id": "g1", "type": "group", "x": -20, "y": -20, "width": 800, "height": 500, "label": "Cluster" }
  ],
  "edges": [
    { "id": "e1", "fromNode": "t1", "toNode": "f1", "fromSide": "right", "toSide": "left", "fromEnd": "arrow", "toEnd": "none", "label": "reads", "color": "#ff0000" },
    { "id": "e2", "fromNode": "f1", "toNode": "f2" }
  ]
}"##;
        let board = import_json_canvas(canvas).expect("canvas should import");
        assert_eq!(board.version, BOARD_VERSION);
        assert_eq!(board.nodes.len(), 6);
        assert_eq!(
            board.nodes[0].kind,
            BoardNodeKind::Text {
                text: "Hello".into()
            }
        );
        assert_eq!(board.nodes[0].w, 120.0);
        assert_eq!(board.nodes[0].h, 60.0);
        assert_eq!(board.nodes[0].color.as_deref(), Some("1"));
        assert_eq!(
            board.nodes[1].kind,
            BoardNodeKind::Note {
                path: "Notes/Spec.md".into(),
                subpath: Some("#Goals".into()),
            }
        );
        assert_eq!(
            board.nodes[2].kind,
            BoardNodeKind::File {
                path: "Papers/paper.pdf".into()
            }
        );
        assert_eq!(
            board.nodes[3].kind,
            BoardNodeKind::Board {
                path: "Boards/Sub.rboard".into()
            }
        );
        assert_eq!(
            board.nodes[4].kind,
            BoardNodeKind::Link {
                url: "https://example.com".into()
            }
        );
        assert_eq!(
            board.nodes[5].kind,
            BoardNodeKind::Group {
                label: "Cluster".into()
            }
        );

        assert_eq!(board.edges.len(), 2);
        assert_eq!(board.edges[0].from, "t1");
        assert_eq!(board.edges[0].to, "f1");
        assert_eq!(board.edges[0].from_side, Some(EdgeSide::Right));
        assert_eq!(board.edges[0].to_side, Some(EdgeSide::Left));
        assert!(board.edges[0].from_arrow);
        assert!(!board.edges[0].to_arrow);
        assert_eq!(board.edges[0].label.as_deref(), Some("reads"));
        assert_eq!(board.edges[0].color.as_deref(), Some("#ff0000"));

        assert_eq!(board.edges[1].from_side, None);
        assert_eq!(board.edges[1].to_side, None);
        assert!(!board.edges[1].from_arrow);
        assert!(board.edges[1].to_arrow);
    }

    #[test]
    fn import_excalidraw_plain_json_converts_shapes_and_freedraw() {
        let json = r##"{
  "type": "excalidraw",
  "version": 2,
  "elements": [
    { "id": "r1", "type": "rectangle", "x": 10, "y": 20, "width": 100, "height": 50, "strokeColor": "#1e1e1e", "isDeleted": false },
    { "id": "e1", "type": "ellipse", "x": 30, "y": 40, "width": 60, "height": 60, "isDeleted": false },
    { "id": "d1", "type": "diamond", "x": 50, "y": 60, "width": 70, "height": 70, "isDeleted": false },
    { "id": "a1", "type": "arrow", "x": 70, "y": 80, "width": 90, "height": 10, "isDeleted": false },
    { "id": "l1", "type": "line", "x": 80, "y": 90, "width": 40, "height": 0, "isDeleted": false },
    { "id": "t1", "type": "text", "x": 90, "y": 100, "width": 80, "height": 24, "text": "Title", "isDeleted": false },
    { "id": "dead", "type": "rectangle", "x": 0, "y": 0, "width": 10, "height": 10, "isDeleted": true },
    { "id": "fd1", "type": "freedraw", "x": 100, "y": 200, "width": 15, "height": 25, "strokeWidth": 4, "strokeColor": "#0000ff", "points": [[0, 0], [5, -10], [15, 15]], "isDeleted": false }
  ]
}"##;
        let board = import_excalidraw(json).expect("excalidraw json should import");
        assert_eq!(board.nodes.len(), 6);
        assert_eq!(
            board.nodes[0].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Rect,
                label: None,
            }
        );
        assert_eq!(board.nodes[0].color.as_deref(), Some("#1e1e1e"));
        assert_eq!(
            board.nodes[1].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Ellipse,
                label: None,
            }
        );
        assert_eq!(
            board.nodes[2].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Diamond,
                label: None,
            }
        );
        assert_eq!(
            board.nodes[3].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Arrow,
                label: None,
            }
        );
        assert_eq!(
            board.nodes[4].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Line,
                label: None,
            }
        );
        assert_eq!(
            board.nodes[5].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Text,
                label: Some("Title".into()),
            }
        );

        assert_eq!(board.strokes.len(), 1);
        assert_eq!(board.strokes[0].id, "fd1");
        assert_eq!(board.strokes[0].width, 4.0);
        assert_eq!(board.strokes[0].color.as_deref(), Some("#0000ff"));
        assert_eq!(
            board.strokes[0].points,
            vec![[100.0, 200.0], [105.0, 190.0], [115.0, 215.0]]
        );
    }

    #[test]
    fn import_excalidraw_markdown_handles_uncompressed_and_rejects_compressed() {
        let md = r#"---
excalidraw-plugin: parsed
---
# Excalidraw Data

## Text Elements
Note ^abc

```json
{ "not": "excalidraw" }
```

## Drawing
```json
{
  "type": "excalidraw",
  "version": 2,
  "elements": [
    { "id": "r1", "type": "rectangle", "x": 10, "y": 10, "width": 80, "height": 40 },
    { "id": "fd1", "type": "freedraw", "x": 5, "y": 5, "points": [[1, 2], [3, 4]] }
  ]
}
```
"#;
        let board = import_excalidraw(md).expect("uncompressed excalidraw.md should import");
        assert_eq!(board.nodes.len(), 1);
        assert_eq!(
            board.nodes[0].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Rect,
                label: None,
            }
        );
        assert_eq!(board.strokes.len(), 1);
        assert_eq!(board.strokes[0].points, vec![[6.0, 7.0], [8.0, 9.0]]);

        let compressed_md = r#"---
excalidraw-plugin: parsed
---
## Drawing
```compressed-json
N4IgLgngDgpiBcIYA8DGBzAXgSwM4HsAHCAYwE8BXAOwDoAmgFwFMATKgYQCcBLAgOwC2qAMwAaJAA50wAO5Q8AFjgQAZiQCMKAOZIA9kQAO2ABwgAZlQA0+iQF0gA
```
"#;
        let err = import_excalidraw(compressed_md).unwrap_err();
        assert!(
            err.contains("compressed-json") && err.contains(".excalidraw"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn import_excalidraw_preserves_arrow_direction_from_points_and_rejects_huge_coords() {
        let json = r#"{
            "elements": [
                {
                    "id": "a1",
                    "type": "arrow",
                    "x": 200,
                    "y": 150,
                    "width": 120,
                    "height": 60,
                    "points": [[0, 0], [-120, -60]]
                }
            ]
        }"#;
        let board = import_excalidraw(json).unwrap();
        assert_eq!(board.nodes.len(), 1);
        assert_eq!(
            board.nodes[0].kind,
            BoardNodeKind::Shape {
                shape: ShapeKind::Arrow,
                label: None,
            }
        );
        assert_eq!(board.nodes[0].x, 200.0);
        assert_eq!(board.nodes[0].y, 150.0);
        assert_eq!(board.nodes[0].w, -120.0);
        assert_eq!(board.nodes[0].h, -60.0);

        let huge = r#"{ "version": 1, "nodes": [{ "id": "n1", "type": "text", "text": "x", "x": 1e12, "y": 0, "w": 10, "h": 10 }] }"#;
        assert!(parse_board(huge).is_err());
    }

    #[test]
    fn board_style_round_trips_on_nodes_edges_and_strokes_and_omits_defaults() {
        let style = BoardStyle {
            stroke: Some("#e03131".into()),
            fill: Some("#ffc9c9".into()),
            fill_style: FillStyle::Hachure,
            stroke_width: Some(3.5),
            stroke_style: StrokeStyle::Dashed,
            roughness: 2,
            rounded: true,
            opacity: Some(0.8),
            extra: BTreeMap::new(),
        };
        let board = Board {
            version: BOARD_VERSION,
            nodes: vec![
                BoardNode {
                    id: "n1".into(),
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 60.0,
                    color: None,
                    parent: None,
                    style: style.clone(),
                    kind: BoardNodeKind::Shape {
                        shape: ShapeKind::Rect,
                        label: None,
                    },
                    extra: BTreeMap::new(),
                },
                BoardNode {
                    id: "n_default".into(),
                    x: 10.0,
                    y: 10.0,
                    w: 50.0,
                    h: 50.0,
                    color: None,
                    parent: None,
                    style: BoardStyle::default(),
                    kind: BoardNodeKind::Text {
                        text: "plain".into(),
                    },
                    extra: BTreeMap::new(),
                },
            ],
            edges: vec![
                BoardEdge {
                    id: "e1".into(),
                    from: "n1".into(),
                    to: "n_default".into(),
                    from_side: None,
                    to_side: None,
                    route: EdgeRoute::Straight,
                    from_arrow: false,
                    to_arrow: true,
                    label: None,
                    color: None,
                    style: BoardStyle {
                        stroke: Some("#1971c2".into()),
                        stroke_style: StrokeStyle::Dotted,
                        ..BoardStyle::default()
                    },
                    extra: BTreeMap::new(),
                },
                BoardEdge {
                    id: "e_default".into(),
                    from: "n_default".into(),
                    to: "n1".into(),
                    from_side: None,
                    to_side: None,
                    route: EdgeRoute::Straight,
                    from_arrow: false,
                    to_arrow: true,
                    label: None,
                    color: None,
                    style: BoardStyle::default(),
                    extra: BTreeMap::new(),
                },
            ],
            strokes: vec![
                BoardStroke {
                    extra: BTreeMap::new(),
                    id: "s1".into(),
                    points: vec![[0.0, 0.0], [10.0, 10.0]],
                    width: 2.0,
                    color: None,
                    style: BoardStyle {
                        stroke: Some("#2f9e44".into()),
                        roughness: 1,
                        opacity: Some(0.5),
                        ..BoardStyle::default()
                    },
                },
                BoardStroke {
                    extra: BTreeMap::new(),
                    id: "s_default".into(),
                    points: vec![[1.0, 1.0], [2.0, 2.0]],
                    width: 2.0,
                    color: None,
                    style: BoardStyle::default(),
                },
            ],
            extra: BTreeMap::new(),
        };

        let serialized = serialize_board(&board).expect("styled board should serialize");
        let val: serde_json::Value = serde_json::from_str(&serialized).unwrap();
        assert!(val["nodes"][0].get("style").is_some());
        assert!(val["nodes"][1].get("style").is_none());
        assert!(val["edges"][0].get("style").is_some());
        assert!(val["edges"][1].get("style").is_none());
        assert!(val["strokes"][0].get("style").is_some());
        assert!(val["strokes"][1].get("style").is_none());

        let reparsed = parse_board(&serialized).expect("styled board should reparse");
        assert_eq!(board, reparsed);
        assert!(reparsed.nodes[0].extra.is_empty());
        assert!(reparsed.edges[0].extra.is_empty());
    }

    #[test]
    fn board_style_validation_rejects_invalid_values() {
        let make_board_with_style = |style: BoardStyle| Board {
            version: BOARD_VERSION,
            nodes: vec![BoardNode {
                id: "n1".into(),
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
                color: None,
                parent: None,
                style,
                kind: BoardNodeKind::Text { text: "x".into() },
                extra: BTreeMap::new(),
            }],
            edges: Vec::new(),
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };

        for bad_w in [0.0, -1.0, 24.5, f32::NAN, f32::INFINITY] {
            let b = make_board_with_style(BoardStyle {
                stroke_width: Some(bad_w),
                ..BoardStyle::default()
            });
            assert!(
                serialize_board(&b).is_err(),
                "expected stroke_width={bad_w} to fail"
            );
        }

        for bad_o in [0.0, -0.1, 1.1, f32::NAN, f32::NEG_INFINITY] {
            let b = make_board_with_style(BoardStyle {
                opacity: Some(bad_o),
                ..BoardStyle::default()
            });
            assert!(
                serialize_board(&b).is_err(),
                "expected opacity={bad_o} to fail"
            );
        }

        let bad_rough = make_board_with_style(BoardStyle {
            roughness: 3,
            ..BoardStyle::default()
        });
        assert!(serialize_board(&bad_rough).is_err());

        assert!(
            parse_board(
                r#"{ "version": 1, "nodes": [{ "id": "n1", "x": 0, "y": 0, "w": 10, "h": 10, "type": "text", "text": "x", "style": { "stroke_width": 0 } }] }"#
            )
            .is_err()
        );
        assert!(
            parse_board(
                r#"{ "version": 1, "edges": [{ "id": "e1", "from": "a", "to": "b", "style": { "opacity": 1.5 } }] }"#
            )
            .is_err()
        );
        assert!(
            parse_board(
                r#"{ "version": 1, "strokes": [{ "id": "s1", "points": [[0, 0]], "style": { "roughness": 4 } }] }"#
            )
            .is_err()
        );
    }

    #[test]
    fn import_excalidraw_maps_full_style_on_shapes_and_strokes() {
        let json = r##"{
  "type": "excalidraw",
  "version": 2,
  "elements": [
    {
      "id": "r1",
      "type": "rectangle",
      "x": 10,
      "y": 20,
      "width": 120,
      "height": 80,
      "strokeColor": "#e03131",
      "backgroundColor": "#ffc9c9",
      "fillStyle": "hachure",
      "strokeWidth": 4,
      "strokeStyle": "dashed",
      "roughness": 2,
      "roundness": { "type": 3 },
      "opacity": 80
    },
    {
      "id": "e1",
      "type": "ellipse",
      "x": 200,
      "y": 20,
      "width": 60,
      "height": 60,
      "strokeColor": "transparent",
      "backgroundColor": "transparent",
      "fillStyle": "cross-hatch",
      "strokeStyle": "dotted",
      "roughness": 9,
      "roundness": null,
      "opacity": 100
    },
    {
      "id": "fd1",
      "type": "freedraw",
      "x": 5,
      "y": 5,
      "strokeColor": "#1971c2",
      "strokeWidth": 2,
      "strokeStyle": "dashed",
      "roughness": 1,
      "opacity": 60,
      "points": [[0, 0], [10, 10]]
    }
  ]
}"##;
        let board = import_excalidraw(json).expect("styled excalidraw should import");
        assert_eq!(board.nodes.len(), 2);

        let r1 = &board.nodes[0];
        assert_eq!(r1.color.as_deref(), Some("#e03131"));
        assert_eq!(
            r1.style,
            BoardStyle {
                stroke: Some("#e03131".into()),
                fill: Some("#ffc9c9".into()),
                fill_style: FillStyle::Hachure,
                stroke_width: Some(4.0),
                stroke_style: StrokeStyle::Dashed,
                roughness: 2,
                rounded: true,
                opacity: Some(0.8),
                extra: BTreeMap::new(),
            }
        );

        let e1 = &board.nodes[1];
        assert_eq!(e1.color, None);
        assert_eq!(
            e1.style,
            BoardStyle {
                stroke: None,
                fill: None,
                fill_style: FillStyle::CrossHatch,
                stroke_width: None,
                stroke_style: StrokeStyle::Dotted,
                roughness: 2,
                rounded: false,
                opacity: None,
                extra: BTreeMap::new(),
            }
        );

        assert_eq!(board.strokes.len(), 1);
        let fd1 = &board.strokes[0];
        assert_eq!(fd1.color.as_deref(), Some("#1971c2"));
        assert_eq!(fd1.width, 2.0);
        assert_eq!(
            fd1.style,
            BoardStyle {
                stroke: Some("#1971c2".into()),
                fill: None,
                fill_style: FillStyle::Solid,
                stroke_width: Some(2.0),
                stroke_style: StrokeStyle::Dashed,
                roughness: 1,
                rounded: false,
                opacity: Some(0.6),
                extra: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn style_preserves_unknown_fields_and_excalidraw_clamps_extremes() {
        let json = r##"{
            "version": 1,
            "nodes": [{
                "id": "n1", "type": "text", "x": 0, "y": 0, "w": 80, "h": 40, "text": "hi",
                "style": { "stroke": "#1971c2", "futureGlow": 42 }
            }]
        }"##;
        let parsed = parse_board(json).expect("unknown style fields parse");
        assert_eq!(
            parsed.nodes[0].style.extra.get("futureGlow"),
            Some(&serde_json::json!(42))
        );
        let back = serialize_board(&parsed).expect("round-trip");
        assert!(back.contains("\"futureGlow\": 42"));

        let ex = r#"{
            "type": "excalidraw",
            "elements": [{
                "id": "x1", "type": "rectangle", "x": 0, "y": 0, "width": 50, "height": 40,
                "strokeWidth": 0, "opacity": -10
            }, {
                "id": "x2", "type": "rectangle", "x": 60, "y": 0, "width": 50, "height": 40,
                "strokeWidth": 99, "opacity": 50
            }]
        }"#;
        let imported = import_excalidraw(ex).expect("clamped excalidraw imports");
        assert_eq!(imported.nodes[0].style.stroke_width, None);
        assert_eq!(imported.nodes[0].style.opacity, Some(0.05));
        assert_eq!(imported.nodes[1].style.stroke_width, Some(24.0));
        assert_eq!(imported.nodes[1].style.opacity, Some(0.5));
    }

    fn make_text_node(id: &str, w: f32, h: f32, parent: Option<&str>) -> BoardNode {
        BoardNode {
            id: id.into(),
            x: 0.0,
            y: 0.0,
            w,
            h,
            color: None,
            parent: parent.map(str::to_string),
            style: BoardStyle::default(),
            kind: BoardNodeKind::Text { text: id.into() },
            extra: BTreeMap::new(),
        }
    }

    fn make_group_node(
        id: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        parent: Option<&str>,
    ) -> BoardNode {
        BoardNode {
            id: id.into(),
            x,
            y,
            w,
            h,
            color: None,
            parent: parent.map(str::to_string),
            style: BoardStyle::default(),
            kind: BoardNodeKind::Group { label: id.into() },
            extra: BTreeMap::new(),
        }
    }

    fn make_edge(id: &str, from: &str, to: &str) -> BoardEdge {
        BoardEdge {
            id: id.into(),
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
            extra: BTreeMap::new(),
        }
    }

    fn normalized_rect(n: &BoardNode) -> (f32, f32, f32, f32) {
        let x0 = n.x.min(n.x + n.w);
        let x1 = n.x.max(n.x + n.w);
        let y0 = n.y.min(n.y + n.h);
        let y1 = n.y.max(n.y + n.h);
        (x0, y0, x1, y1)
    }

    fn assert_no_non_group_overlaps(board: &Board) {
        let items: Vec<&BoardNode> = board
            .nodes
            .iter()
            .filter(|n| !matches!(n.kind, BoardNodeKind::Group { .. }))
            .collect();
        assert_no_box_overlaps(&items);
    }

    fn find_node<'a>(board: &'a Board, id: &str) -> &'a BoardNode {
        board.nodes.iter().find(|n| n.id == id).unwrap()
    }

    #[test]
    fn board_layout_mode_serializes_as_snake_case() {
        let modes = [
            (BoardLayoutMode::FlowLr, "\"flow_lr\""),
            (BoardLayoutMode::FlowTd, "\"flow_td\""),
            (BoardLayoutMode::Grid, "\"grid\""),
            (BoardLayoutMode::Row, "\"row\""),
            (BoardLayoutMode::Column, "\"column\""),
        ];
        for (mode, expected) in modes {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, expected);
            let back: BoardLayoutMode = serde_json::from_str(&json).unwrap();
            assert_eq!(back, mode);
        }
    }

    #[test]
    fn layout_board_flow_lr_and_flow_td_respect_edges_and_cycles() {
        let mut dag = Board {
            version: BOARD_VERSION,
            nodes: vec![
                make_text_node("c", 120.0, 50.0, None),
                make_text_node("a", 100.0, 40.0, None),
                make_text_node("b", 140.0, 60.0, None),
                make_group_node("g_ignored", 0.0, 0.0, 20.0, 20.0, None),
            ],
            edges: vec![
                make_edge("e1", "a", "b"),
                make_edge("e2", "b", "c"),
                make_edge("e3", "a", "c"),
                make_edge("e_self", "a", "a"),
                make_edge("e_missing", "a", "does_not_exist"),
                make_edge("e_group", "g_ignored", "a"),
            ],
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };

        let mut lr = dag.clone();
        layout_board(&mut lr, BoardLayoutMode::FlowLr, 50.0);
        assert_no_non_group_overlaps(&lr);
        let a = find_node(&lr, "a");
        let b = find_node(&lr, "b");
        let c = find_node(&lr, "c");
        assert!(a.x + a.w + 50.0 <= b.x + f32::EPSILON);
        assert!(b.x + b.w + 50.0 <= c.x + f32::EPSILON);

        layout_board(&mut dag, BoardLayoutMode::FlowTd, 50.0);
        assert_no_non_group_overlaps(&dag);
        let a = find_node(&dag, "a");
        let b = find_node(&dag, "b");
        let c = find_node(&dag, "c");
        assert!(a.y + a.h + 50.0 <= b.y + f32::EPSILON);
        assert!(b.y + b.h + 50.0 <= c.y + f32::EPSILON);

        let mut cyclic = Board {
            version: BOARD_VERSION,
            nodes: vec![
                make_text_node("d", 80.0, 40.0, None),
                make_text_node("x", 80.0, 40.0, None),
                make_text_node("y", 80.0, 40.0, None),
                make_text_node("z", 80.0, 40.0, None),
            ],
            edges: vec![
                make_edge("c1", "x", "y"),
                make_edge("c2", "y", "z"),
                make_edge("c3", "z", "x"),
                make_edge("c4", "z", "d"),
            ],
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };
        let mut cyclic_td = cyclic.clone();
        layout_board(&mut cyclic, BoardLayoutMode::FlowLr, 40.0);
        assert_no_non_group_overlaps(&cyclic);
        let first = cyclic.clone();
        layout_board(&mut cyclic, BoardLayoutMode::FlowLr, 40.0);
        assert_eq!(cyclic, first);

        layout_board(&mut cyclic_td, BoardLayoutMode::FlowTd, 40.0);
        assert_no_non_group_overlaps(&cyclic_td);
    }

    #[test]
    fn layout_board_grid_row_column_no_overlaps_and_gap_clamping() {
        let neg_shape = BoardNode {
            id: "arrow".into(),
            x: 500.0,
            y: 500.0,
            w: -80.0,
            h: -40.0,
            color: None,
            parent: None,
            style: BoardStyle::default(),
            kind: BoardNodeKind::Shape {
                shape: ShapeKind::Arrow,
                label: None,
            },
            extra: BTreeMap::new(),
        };
        let base = Board {
            version: BOARD_VERSION,
            nodes: vec![
                make_text_node("n1", 100.0, 50.0, None),
                neg_shape,
                make_text_node("n3", 150.0, 90.0, None),
                make_text_node("n4", 70.0, 30.0, None),
                make_text_node("n5", 110.0, 60.0, None),
            ],
            edges: Vec::new(),
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };

        let mut row = base.clone();
        layout_board(&mut row, BoardLayoutMode::Row, 2.0);
        assert_no_non_group_overlaps(&row);
        assert_eq!(find_node(&row, "n1").x, 60.0);
        assert_eq!(find_node(&row, "n1").y, 60.0);
        let arrow_row = find_node(&row, "arrow");
        assert_eq!(arrow_row.w, -80.0);
        assert_eq!(arrow_row.h, -40.0);
        assert_eq!(normalized_rect(arrow_row), (176.0, 60.0, 256.0, 100.0));
        assert_eq!(find_node(&row, "n3").x, 272.0);

        let mut col = base.clone();
        layout_board(&mut col, BoardLayoutMode::Column, f32::NAN);
        assert_no_non_group_overlaps(&col);
        assert_eq!(find_node(&col, "n1").x, 60.0);
        assert_eq!(find_node(&col, "n1").y, 60.0);
        assert_eq!(normalized_rect(find_node(&col, "arrow")).1, 170.0);

        let mut grid = base;
        layout_board(&mut grid, BoardLayoutMode::Grid, 1000.0);
        assert_no_non_group_overlaps(&grid);
        assert_eq!(find_node(&grid, "n1").x, 60.0);
        assert_eq!(find_node(&grid, "n1").y, 60.0);
        // 5 items -> 3 cols; col 0 max_w = max(100, 70) = 100, clamped gap = 400 -> col 1 at 560.
        assert_eq!(normalized_rect(find_node(&grid, "arrow")).0, 560.0);
        // row 0 max_h = max(50, 40, 90) = 90, clamped gap = 400 -> row 1 at 550.
        assert_eq!(find_node(&grid, "n4").y, 550.0);
    }

    #[test]
    fn layout_board_resizes_nested_groups_and_handles_group_cycles() {
        let mut board = Board {
            version: BOARD_VERSION,
            nodes: vec![
                make_group_node("g_outer", 0.0, 0.0, 10.0, 10.0, None),
                make_group_node("g_inner", 0.0, 0.0, 10.0, 10.0, Some("g_outer")),
                make_group_node("g_empty", -5.0, -5.0, 42.0, 33.0, None),
                make_text_node("n1", 100.0, 40.0, Some("g_inner")),
                make_text_node("n2", 120.0, 50.0, Some("g_inner")),
                make_text_node("n3", 80.0, 60.0, Some("g_outer")),
            ],
            edges: vec![make_edge("e1", "n1", "n2"), make_edge("e2", "n2", "n3")],
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };

        layout_board(&mut board, BoardLayoutMode::FlowLr, 60.0);
        assert_no_non_group_overlaps(&board);

        let n1 = normalized_rect(find_node(&board, "n1"));
        let n2 = normalized_rect(find_node(&board, "n2"));
        let n3 = normalized_rect(find_node(&board, "n3"));
        let inner = find_node(&board, "g_inner");
        let outer = find_node(&board, "g_outer");
        let empty = find_node(&board, "g_empty");

        let inner_min_x = n1.0.min(n2.0);
        let inner_min_y = n1.1.min(n2.1);
        let inner_max_x = n1.2.max(n2.2);
        let inner_max_y = n1.3.max(n2.3);
        assert_eq!(inner.x, inner_min_x - 24.0);
        assert_eq!(inner.y, inner_min_y - 40.0);
        assert_eq!(inner.w, (inner_max_x - inner_min_x) + 48.0);
        assert_eq!(inner.h, (inner_max_y - inner_min_y) + 64.0);

        let inner_rect = normalized_rect(inner);
        let outer_min_x = inner_rect.0.min(n3.0);
        let outer_min_y = inner_rect.1.min(n3.1);
        let outer_max_x = inner_rect.2.max(n3.2);
        let outer_max_y = inner_rect.3.max(n3.3);
        assert_eq!(outer.x, outer_min_x - 24.0);
        assert_eq!(outer.y, outer_min_y - 40.0);
        assert_eq!(outer.w, (outer_max_x - outer_min_x) + 48.0);
        assert_eq!(outer.h, (outer_max_y - outer_min_y) + 64.0);

        assert_eq!((empty.w, empty.h), (42.0, 33.0));
        assert_no_box_overlaps(&[outer, empty]);
        assert_no_box_overlaps(&[inner, find_node(&board, "n3")]);

        let mut cyclic_groups = Board {
            version: BOARD_VERSION,
            nodes: vec![
                make_group_node("ga", 0.0, 0.0, 10.0, 10.0, Some("gb")),
                make_group_node("gb", 0.0, 0.0, 10.0, 10.0, Some("ga")),
                make_text_node("item", 100.0, 50.0, Some("ga")),
            ],
            edges: Vec::new(),
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };
        layout_board(&mut cyclic_groups, BoardLayoutMode::Row, 60.0);
        for node in &cyclic_groups.nodes {
            assert!(
                node.x.is_finite()
                    && node.y.is_finite()
                    && node.w.is_finite()
                    && node.h.is_finite()
            );
        }
    }

    fn assert_no_box_overlaps(nodes: &[&BoardNode]) {
        for (i, a) in nodes.iter().enumerate() {
            assert!(
                a.x.is_finite() && a.y.is_finite() && a.w.is_finite() && a.h.is_finite(),
                "non-finite node {}",
                a.id
            );
            let (ax0, ay0, ax1, ay1) = normalized_rect(a);
            for b in nodes.iter().skip(i + 1) {
                let (bx0, by0, bx1, by1) = normalized_rect(b);
                let overlap_x = ax0 < bx1 && ax1 > bx0;
                let overlap_y = ay0 < by1 && ay1 > by0;
                assert!(
                    !(overlap_x && overlap_y),
                    "boxes {} ({ax0},{ay0}..{ax1},{ay1}) and {} ({bx0},{by0}..{bx1},{by1}) overlap",
                    a.id,
                    b.id
                );
            }
        }
    }

    #[test]
    fn layout_board_hierarchical_groups_prevent_overlap_and_lift_edges() {
        let base = Board {
            version: BOARD_VERSION,
            nodes: vec![
                make_group_node("g_empty", 60.0, 60.0, 42.0, 33.0, None),
                make_text_node("g1_a", 100.0, 40.0, Some("g1")),
                make_text_node("g2_a", 110.0, 50.0, Some("g2")),
                make_text_node("ungrouped", 90.0, 45.0, None),
                make_text_node("g1_b", 120.0, 60.0, Some("g1")),
                make_text_node("g2_b", 80.0, 35.0, Some("g2")),
                make_group_node("g1", 0.0, 0.0, 10.0, 10.0, None),
                make_group_node("g2", 0.0, 0.0, 10.0, 10.0, None),
            ],
            edges: vec![
                make_edge("e_in_g1", "g1_a", "g1_b"),
                make_edge("e_in_g2", "g2_a", "g2_b"),
                make_edge("e_cross", "g1_b", "g2_a"),
                make_edge("e_out", "g2_b", "ungrouped"),
            ],
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };

        for mode in [
            BoardLayoutMode::FlowLr,
            BoardLayoutMode::FlowTd,
            BoardLayoutMode::Grid,
            BoardLayoutMode::Row,
            BoardLayoutMode::Column,
        ] {
            let mut board = base.clone();
            let gap = 50.0;
            layout_board(&mut board, mode, gap);

            let g1 = find_node(&board, "g1");
            let g2 = find_node(&board, "g2");
            let g_empty = find_node(&board, "g_empty");
            let ungrouped = find_node(&board, "ungrouped");
            let g1_a = find_node(&board, "g1_a");
            let g1_b = find_node(&board, "g1_b");
            let g2_a = find_node(&board, "g2_a");
            let g2_b = find_node(&board, "g2_b");

            assert_no_box_overlaps(&[g1, g2, g_empty, ungrouped]);
            assert_no_box_overlaps(&[g1_a, g1_b]);
            assert_no_box_overlaps(&[g2_a, g2_b]);
            assert_eq!((g_empty.w, g_empty.h), (42.0, 33.0));

            for (group, children) in [(g1, [g1_a, g1_b]), (g2, [g2_a, g2_b])] {
                for child in children {
                    assert!(child.x >= group.x + GROUP_PAD_SIDE - f32::EPSILON);
                    assert!(child.y >= group.y + GROUP_PAD_TOP - f32::EPSILON);
                    assert!(child.x + child.w <= group.x + group.w - GROUP_PAD_SIDE + f32::EPSILON);
                    assert!(
                        child.y + child.h <= group.y + group.h - GROUP_PAD_BOTTOM + f32::EPSILON
                    );
                }
            }

            if mode == BoardLayoutMode::FlowLr {
                assert!(g1_a.x + g1_a.w + gap <= g1_b.x + f32::EPSILON);
                assert!(g2_a.x + g2_a.w + gap <= g2_b.x + f32::EPSILON);
                assert!(g1.x + g1.w + gap <= g2.x + f32::EPSILON);
                assert!(g2.x + g2.w + gap <= ungrouped.x + f32::EPSILON);
            } else if mode == BoardLayoutMode::FlowTd {
                assert!(g1_a.y + g1_a.h + gap <= g1_b.y + f32::EPSILON);
                assert!(g2_a.y + g2_a.h + gap <= g2_b.y + f32::EPSILON);
                assert!(g1.y + g1.h + gap <= g2.y + f32::EPSILON);
                assert!(g2.y + g2.h + gap <= ungrouped.y + f32::EPSILON);
            }
        }
    }

    #[test]
    fn layout_board_cyclic_group_parents_are_idempotent() {
        let mut board = Board {
            version: BOARD_VERSION,
            nodes: vec![
                make_group_node("g1", 0.0, 0.0, 10.0, 10.0, Some("g2")),
                make_group_node("g2", 0.0, 0.0, 10.0, 10.0, Some("g1")),
                make_text_node("n1", 100.0, 50.0, Some("g1")),
                make_text_node("n2", 120.0, 40.0, Some("g2")),
            ],
            edges: Vec::new(),
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        };

        layout_board(&mut board, BoardLayoutMode::FlowLr, 60.0);
        let first = board.clone();
        for node in &first.nodes {
            assert!(
                node.x.is_finite()
                    && node.y.is_finite()
                    && node.w.is_finite()
                    && node.h.is_finite()
            );
        }

        for _ in 0..4 {
            layout_board(&mut board, BoardLayoutMode::FlowLr, 60.0);
            assert_eq!(board, first);
        }
    }
}
