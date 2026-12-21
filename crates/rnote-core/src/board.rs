//! Unified `.rboard` JSON board model, serialization, bounds, and importers
//! for Obsidian JSON Canvas and Excalidraw.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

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
    pub shapes: Vec<BoardShape>,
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
            shapes: Vec::new(),
            strokes: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

/// A spatial card on a board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardNode {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(flatten)]
    pub kind: BoardNodeKind,
}

/// Payload and variant of a [`BoardNode`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BoardNodeKind {
    Text {
        text: String,
    },
    Note {
        path: String,
    },
    File {
        path: String,
    },
    Link {
        url: String,
    },
    Group {
        #[serde(default)]
        label: String,
    },
}

/// A directed connection between two board nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Kind of vector [`BoardShape`].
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

/// A vector shape or label placed on a board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardShape {
    pub id: String,
    pub kind: ShapeKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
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
}

const MAX_COORD: f32 = 1_000_000.0;

fn check_finite(value: f32, label: &str) -> Result<(), String> {
    if value.is_finite() && value.abs() <= MAX_COORD {
        Ok(())
    } else {
        Err(format!("out-of-range coordinate or dimension for {label}"))
    }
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
    }
    for shape in &board.shapes {
        check_finite(shape.x, "shape.x")?;
        check_finite(shape.y, "shape.y")?;
        check_finite(shape.w, "shape.w")?;
        check_finite(shape.h, "shape.h")?;
    }
    for stroke in &board.strokes {
        check_finite(stroke.width, "stroke.width")?;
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

/// Returns `(min_x, min_y, max_x, max_y)` across all nodes, shapes, and stroke points.
pub fn board_bounds(board: &Board) -> Option<(f32, f32, f32, f32)> {
    let mut acc = Bounds::default();
    for node in &board.nodes {
        acc.include_rect(node.x, node.y, node.w, node.h);
    }
    for shape in &board.shapes {
        acc.include_rect(shape.x, shape.y, shape.w, shape.h);
    }
    for stroke in &board.strokes {
        for &[px, py] in &stroke.points {
            acc.include_point(px, py);
        }
    }
    acc.bounds
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct JsonCanvasFile {
    nodes: Vec<JsonCanvasNode>,
    edges: Vec<JsonCanvasEdge>,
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
    },
    File {
        file: String,
    },
    Link {
        url: String,
    },
    Group {
        #[serde(default)]
        label: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonCanvasEdge {
    id: String,
    from_node: String,
    to_node: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    color: Option<String>,
}

/// Imports an Obsidian JSON Canvas 1.0 document into a [`Board`].
pub fn import_json_canvas(src: &str) -> Result<Board, String> {
    let canvas: JsonCanvasFile =
        serde_json::from_str(src).map_err(|e| format!("invalid JSON Canvas: {e}"))?;

    let nodes = canvas
        .nodes
        .into_iter()
        .map(|node| {
            let kind = match node.kind {
                JsonCanvasNodeKind::Text { text } => BoardNodeKind::Text { text },
                JsonCanvasNodeKind::File { file } => {
                    if crate::resolve::strip_md(&file).len() < file.len() {
                        BoardNodeKind::Note { path: file }
                    } else {
                        BoardNodeKind::File { path: file }
                    }
                }
                JsonCanvasNodeKind::Link { url } => BoardNodeKind::Link { url },
                JsonCanvasNodeKind::Group { label } => BoardNodeKind::Group { label },
            };
            BoardNode {
                id: node.id,
                x: node.x,
                y: node.y,
                w: node.width,
                h: node.height,
                color: node.color,
                kind,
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
            label: edge.label,
            color: edge.color,
        })
        .collect();

    let board = Board {
        version: BOARD_VERSION,
        nodes,
        edges,
        shapes: Vec::new(),
        strokes: Vec::new(),
        extra: BTreeMap::new(),
    };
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
    stroke_width: Option<f32>,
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
    let mut shapes = Vec::new();
    let mut strokes = Vec::new();

    for (idx, elem) in file.elements.into_iter().enumerate() {
        if elem.is_deleted {
            continue;
        }
        let id = elem.id.unwrap_or_else(|| format!("excalidraw-{idx}"));
        let color = elem
            .stroke_color
            .filter(|c| !c.is_empty() && c != "transparent");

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

        shapes.push(BoardShape {
            id,
            kind: shape_kind,
            x,
            y,
            w,
            h,
            label: (shape_kind == ShapeKind::Text)
                .then_some(elem.text)
                .flatten(),
            color,
        });
    }

    let board = Board {
        version: BOARD_VERSION,
        nodes: Vec::new(),
        edges: Vec::new(),
        shapes,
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
    fn round_trip_preserves_extra_fields_and_trailing_newline() {
        let raw = r#"{
  "version": 1,
  "nodes": [
    {
      "id": "n1",
      "x": 10.0,
      "y": 20.0,
      "w": 200.0,
      "h": 120.0,
      "type": "note",
      "path": "Design/Arch.md"
    }
  ],
  "edges": [
    {
      "id": "e1",
      "from": "n1",
      "to": "n2",
      "label": "links"
    }
  ],
  "shapes": [
    {
      "id": "s1",
      "kind": "rect",
      "x": 0.0,
      "y": 0.0,
      "w": 50.0,
      "h": 40.0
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
}"#;
        let board = parse_board(raw).expect("valid board should parse");
        assert_eq!(board.version, BOARD_VERSION);
        assert_eq!(board.nodes.len(), 1);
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
  "shapes": [{ "id": "s1", "kind": "rect", "x": 0, "y": 0, "w": -1e40, "h": 10 }]
}"#;
        assert!(parse_board(inf_shape).is_err());

        let inf_stroke = r#"{
  "version": 1,
  "strokes": [{ "id": "st1", "points": [[0, 1e40]] }]
}"#;
        assert!(parse_board(inf_stroke).is_err());

        let mut nan_board = Board::default();
        nan_board.nodes.push(BoardNode {
            id: "n1".into(),
            x: f32::NAN,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            color: None,
            kind: BoardNodeKind::Text { text: "bad".into() },
        });
        assert!(serialize_board(&nan_board).is_err());
    }

    #[test]
    fn board_bounds_covers_nodes_shapes_and_strokes() {
        assert_eq!(board_bounds(&Board::default()), None);

        let board = Board {
            version: BOARD_VERSION,
            nodes: vec![BoardNode {
                id: "n1".into(),
                x: 10.0,
                y: 20.0,
                w: 100.0,
                h: 50.0,
                color: None,
                kind: BoardNodeKind::Text { text: "hi".into() },
            }],
            edges: Vec::new(),
            shapes: vec![BoardShape {
                id: "s1".into(),
                kind: ShapeKind::Rect,
                x: -30.0,
                y: 40.0,
                w: 20.0,
                h: 80.0,
                label: None,
                color: None,
            }],
            strokes: vec![BoardStroke {
                id: "st1".into(),
                points: vec![[5.0, -15.0], [150.0, 60.0]],
                width: 2.0,
                color: None,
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
    { "id": "f1", "type": "file", "x": 200, "y": 0, "width": 300, "height": 200, "file": "Notes/Spec.md" },
    { "id": "f2", "type": "file", "x": 200, "y": 250, "width": 300, "height": 200, "file": "Papers/paper.pdf" },
    { "id": "l1", "type": "link", "x": 550, "y": 0, "width": 200, "height": 80, "url": "https://example.com" },
    { "id": "g1", "type": "group", "x": -20, "y": -20, "width": 800, "height": 500, "label": "Cluster" }
  ],
  "edges": [
    { "id": "e1", "fromNode": "t1", "toNode": "f1", "label": "reads", "color": "#ff0000" }
  ]
}"##;
        let board = import_json_canvas(canvas).expect("canvas should import");
        assert_eq!(board.version, BOARD_VERSION);
        assert_eq!(board.nodes.len(), 5);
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
                path: "Notes/Spec.md".into()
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
            BoardNodeKind::Link {
                url: "https://example.com".into()
            }
        );
        assert_eq!(
            board.nodes[4].kind,
            BoardNodeKind::Group {
                label: "Cluster".into()
            }
        );

        assert_eq!(board.edges.len(), 1);
        assert_eq!(board.edges[0].from, "t1");
        assert_eq!(board.edges[0].to, "f1");
        assert_eq!(board.edges[0].label.as_deref(), Some("reads"));
        assert_eq!(board.edges[0].color.as_deref(), Some("#ff0000"));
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
        assert_eq!(board.shapes.len(), 6);
        assert_eq!(board.shapes[0].kind, ShapeKind::Rect);
        assert_eq!(board.shapes[0].color.as_deref(), Some("#1e1e1e"));
        assert_eq!(board.shapes[1].kind, ShapeKind::Ellipse);
        assert_eq!(board.shapes[2].kind, ShapeKind::Diamond);
        assert_eq!(board.shapes[3].kind, ShapeKind::Arrow);
        assert_eq!(board.shapes[4].kind, ShapeKind::Line);
        assert_eq!(board.shapes[5].kind, ShapeKind::Text);
        assert_eq!(board.shapes[5].label.as_deref(), Some("Title"));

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
        assert_eq!(board.shapes.len(), 1);
        assert_eq!(board.shapes[0].kind, ShapeKind::Rect);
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
        assert_eq!(board.shapes.len(), 1);
        assert_eq!(board.shapes[0].x, 200.0);
        assert_eq!(board.shapes[0].y, 150.0);
        assert_eq!(board.shapes[0].w, -120.0);
        assert_eq!(board.shapes[0].h, -60.0);

        let huge = r#"{ "version": 1, "nodes": [{ "id": "n1", "type": "text", "text": "x", "x": 1e12, "y": 0, "w": 10, "h": 10 }] }"#;
        assert!(parse_board(huge).is_err());
    }
}
