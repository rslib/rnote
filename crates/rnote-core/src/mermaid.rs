//! Pure-Rust Mermaid diagram parser and deterministic layout for flowcharts and sequence diagrams.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

/// Maximum number of nodes retained from a single diagram.
pub const MAX_DIAGRAM_NODES: usize = 200;

/// Maximum number of edges retained from a single diagram.
pub const MAX_DIAGRAM_EDGES: usize = 500;

const MARGIN: f32 = 24.0;
const LAYER_GAP: f32 = 64.0;
const NODE_GAP: f32 = 36.0;
const SEQ_BOX_HEIGHT: f32 = 40.0;
const SEQ_GAP: f32 = 64.0;
const SEQ_STEP_OFFSET: f32 = 36.0;
const SEQ_STEP_HEIGHT: f32 = 44.0;
const SELF_LOOP_OFFSET: f32 = 32.0;

/// Visual shape of a [`DiagramNode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeShape {
    Rect,
    Rounded,
    Diamond,
    Circle,
}

/// Line style of a [`DiagramEdge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeStyle {
    Solid,
    Dashed,
    Thick,
}

/// A positioned node or sequence participant in a [`MermaidLayout`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    pub shape: NodeShape,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A routed edge or sequence message in a [`MermaidLayout`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub style: EdgeStyle,
    pub directed: bool,
    pub points: Vec<(f32, f32)>,
}

/// Vertical participant lifeline in a sequence diagram.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lifeline {
    pub id: String,
    pub x: f32,
    pub y_start: f32,
    pub y_end: f32,
}

/// Deterministic 2D layout produced from Mermaid diagram source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MermaidLayout {
    pub width: f32,
    pub height: f32,
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
    pub lifelines: Vec<Lifeline>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowDir {
    Td,
    Bt,
    Lr,
    Rl,
}

impl FlowDir {
    fn is_horizontal(self) -> bool {
        matches!(self, Self::Lr | Self::Rl)
    }

    fn is_reversed(self) -> bool {
        matches!(self, Self::Bt | Self::Rl)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagramHeader {
    Flowchart(FlowDir),
    Sequence,
}

struct NodeDef {
    id: String,
    label: String,
    shape: NodeShape,
    explicit: bool,
}

struct EdgeDef {
    from_idx: usize,
    to_idx: usize,
    label: Option<String>,
    style: EdgeStyle,
    directed: bool,
}

#[derive(Default)]
struct FlowchartGraph {
    nodes: Vec<NodeDef>,
    index: HashMap<String, usize>,
    edges: Vec<EdgeDef>,
}

impl FlowchartGraph {
    fn upsert_node(
        &mut self,
        id: String,
        label: String,
        shape: NodeShape,
        explicit: bool,
    ) -> Option<usize> {
        if let Some(&idx) = self.index.get(&id) {
            if explicit {
                let node = &mut self.nodes[idx];
                node.label = label;
                node.shape = shape;
                node.explicit = true;
            }
            return Some(idx);
        }
        if self.nodes.len() >= MAX_DIAGRAM_NODES {
            return None;
        }
        let idx = self.nodes.len();
        self.index.insert(id.clone(), idx);
        self.nodes.push(NodeDef {
            id,
            label,
            shape,
            explicit,
        });
        Some(idx)
    }

    fn push_edge(&mut self, edge: EdgeDef) {
        if self.edges.len() < MAX_DIAGRAM_EDGES {
            self.edges.push(edge);
        }
    }
}

/// Parses and lays out a Mermaid flowchart or sequence diagram.
pub fn layout_mermaid(src: &str) -> Result<MermaidLayout, String> {
    let mut lines = src.lines().peekable();
    let header = loop {
        let Some(raw) = lines.next() else {
            return Err("empty mermaid diagram".to_string());
        };
        let cleaned = strip_line_comment(raw).trim();
        if cleaned.is_empty() {
            continue;
        }
        break parse_header(cleaned)?;
    };

    let rest: Vec<&str> = lines.collect();
    match header {
        DiagramHeader::Flowchart(dir) => layout_flowchart(dir, &rest),
        DiagramHeader::Sequence => layout_sequence(&rest),
    }
}

fn parse_header(line: &str) -> Result<DiagramHeader, String> {
    let trimmed = line.trim().trim_end_matches(';').trim();
    let mut parts = trimmed.split_whitespace();
    let kind = parts
        .next()
        .ok_or_else(|| "empty mermaid diagram".to_string())?;

    if kind.eq_ignore_ascii_case("sequenceDiagram") {
        if parts.next().is_some() {
            return Err(format!(
                "unexpected tokens in sequenceDiagram header: {trimmed}"
            ));
        }
        return Ok(DiagramHeader::Sequence);
    }

    if kind.eq_ignore_ascii_case("flowchart") || kind.eq_ignore_ascii_case("graph") {
        let dir = match parts.next() {
            None => FlowDir::Td,
            Some(token) if token.eq_ignore_ascii_case("TD") || token.eq_ignore_ascii_case("TB") => {
                FlowDir::Td
            }
            Some(token) if token.eq_ignore_ascii_case("BT") => FlowDir::Bt,
            Some(token) if token.eq_ignore_ascii_case("LR") => FlowDir::Lr,
            Some(token) if token.eq_ignore_ascii_case("RL") => FlowDir::Rl,
            Some(other) => return Err(format!("unsupported flowchart direction: {other}")),
        };
        if parts.next().is_some() {
            return Err(format!("unexpected tokens in flowchart header: {trimmed}"));
        }
        return Ok(DiagramHeader::Flowchart(dir));
    }

    Err(format!("unsupported diagram type: {kind}"))
}

fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_quote = false;
    let mut escape = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if escape {
            escape = false;
            i += 1;
            continue;
        }
        if b == b'\\' && in_quote {
            escape = true;
            i += 1;
            continue;
        }
        if b == b'"' {
            in_quote = !in_quote;
            i += 1;
            continue;
        }
        if !in_quote && b == b'%' && i + 1 < bytes.len() && bytes[i + 1] == b'%' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn split_statements(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_quote = false;
    let mut escape = false;
    let mut bracket_depth: usize = 0;

    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if escape {
            escape = false;
            i += 1;
            continue;
        }
        if b == b'\\' && in_quote {
            escape = true;
            i += 1;
            continue;
        }
        if b == b'"' {
            in_quote = !in_quote;
        } else if !in_quote {
            match b {
                b'[' | b'(' | b'{' => bracket_depth += 1,
                b']' | b')' | b'}' => bracket_depth = bracket_depth.saturating_sub(1),
                b';' if bracket_depth == 0 => {
                    out.push(&line[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    out.push(&line[start..]);
    out
}

fn is_ignored_flowchart_stmt(stmt: &str) -> bool {
    let trimmed = stmt.trim();
    if trimmed.is_empty() {
        return true;
    }
    let first = trimmed.split_whitespace().next().unwrap_or("");
    matches!(
        first.to_ascii_lowercase().as_str(),
        "subgraph" | "end" | "direction" | "style" | "classdef" | "class" | "click" | "linkstyle"
    )
}

fn layout_flowchart(dir: FlowDir, lines: &[&str]) -> Result<MermaidLayout, String> {
    let mut graph = FlowchartGraph::default();
    for raw in lines {
        let clean = strip_line_comment(raw);
        for stmt in split_statements(clean) {
            if is_ignored_flowchart_stmt(stmt) {
                continue;
            }
            parse_flowchart_statement(stmt.trim(), &mut graph);
        }
    }

    if graph.nodes.is_empty() {
        return Ok(MermaidLayout {
            width: 0.0,
            height: 0.0,
            nodes: Vec::new(),
            edges: Vec::new(),
            lifelines: Vec::new(),
        });
    }

    let n = graph.nodes.len();
    let layers = assign_layers(n, &graph.edges, dir);
    let max_layer = layers.iter().copied().max().unwrap_or(0);
    let ordered_layers = order_layers(n, max_layer, &layers, &graph.edges);

    let sizes: Vec<(f32, f32)> = graph
        .nodes
        .iter()
        .map(|node| node_dimensions(&node.label, node.shape))
        .collect();

    let mut positions = vec![(0.0_f32, 0.0_f32); n];
    place_nodes(dir, &ordered_layers, &sizes, &mut positions);

    let nodes: Vec<DiagramNode> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, def)| DiagramNode {
            id: def.id.clone(),
            label: def.label.clone(),
            shape: def.shape,
            x: positions[i].0,
            y: positions[i].1,
            width: sizes[i].0,
            height: sizes[i].1,
        })
        .collect();

    let edges: Vec<DiagramEdge> = graph
        .edges
        .iter()
        .map(|e| {
            let from_node = &nodes[e.from_idx];
            let to_node = &nodes[e.to_idx];
            let points = route_flowchart_edge(dir, from_node, to_node);
            DiagramEdge {
                from: from_node.id.clone(),
                to: to_node.id.clone(),
                label: e.label.clone(),
                style: e.style,
                directed: e.directed,
                points,
            }
        })
        .collect();

    let (width, height) = compute_bounds(&nodes, &edges, &[]);
    Ok(MermaidLayout {
        width,
        height,
        nodes,
        edges,
        lifelines: Vec::new(),
    })
}

fn parse_flowchart_statement(mut input: &str, graph: &mut FlowchartGraph) {
    let Some((first_group, rest)) = parse_node_group(input, graph) else {
        return;
    };
    let mut prev_group = first_group;
    input = rest;

    while let Some((op, after_op)) = parse_edge_operator(input) {
        let Some((next_group, after_nodes)) = parse_node_group(after_op.trim_start(), graph) else {
            break;
        };
        'expand: for &from_idx in &prev_group {
            for &to_idx in &next_group {
                if graph.edges.len() >= MAX_DIAGRAM_EDGES {
                    break 'expand;
                }
                graph.push_edge(EdgeDef {
                    from_idx,
                    to_idx,
                    label: op.label.clone(),
                    style: op.style,
                    directed: op.directed,
                });
            }
        }
        prev_group = next_group;
        input = after_nodes;
    }
}

fn parse_node_group<'a>(
    mut input: &'a str,
    graph: &mut FlowchartGraph,
) -> Option<(Vec<usize>, &'a str)> {
    let mut group = Vec::new();
    let (first_idx, rest) = parse_single_node(input.trim_start(), graph)?;
    if let Some(idx) = first_idx {
        group.push(idx);
    }
    input = rest;

    loop {
        let trimmed = input.trim_start();
        if let Some(after_amp) = trimmed.strip_prefix('&') {
            let Some((next_idx, next_rest)) = parse_single_node(after_amp.trim_start(), graph)
            else {
                break;
            };
            if let Some(idx) = next_idx {
                group.push(idx);
            }
            input = next_rest;
        } else {
            break;
        }
    }

    if group.is_empty() {
        return None;
    }
    Some((group, input))
}

fn parse_single_node<'a>(
    input: &'a str,
    graph: &mut FlowchartGraph,
) -> Option<(Option<usize>, &'a str)> {
    let bytes = input.as_bytes();
    let mut id_end = 0;
    while id_end < bytes.len() {
        let b = bytes[id_end];
        if b.is_ascii_whitespace() || matches!(b, b'[' | b'(' | b'{' | b'&' | b';') {
            break;
        }
        if id_end + 1 < bytes.len() {
            let pair = &bytes[id_end..id_end + 2];
            if pair == b"--" || pair == b"-." || pair == b"==" {
                break;
            }
        }
        id_end += 1;
    }
    if id_end == 0 {
        return None;
    }

    let id = input[..id_end].to_string();
    let after_id = &input[id_end..];

    let (label, shape, explicit, rest) = if let Some(inner_start) = after_id.strip_prefix("((") {
        if let Some((raw, after_close)) = scan_delimited(inner_start, "))") {
            (
                normalize_label(raw, &id),
                NodeShape::Circle,
                true,
                after_close,
            )
        } else {
            (id.clone(), NodeShape::Rect, false, after_id)
        }
    } else if let Some(inner_start) = after_id.strip_prefix('[') {
        if let Some((raw, after_close)) = scan_delimited(inner_start, "]") {
            (
                normalize_label(raw, &id),
                NodeShape::Rect,
                true,
                after_close,
            )
        } else {
            (id.clone(), NodeShape::Rect, false, after_id)
        }
    } else if let Some(inner_start) = after_id.strip_prefix('(') {
        if let Some((raw, after_close)) = scan_delimited(inner_start, ")") {
            (
                normalize_label(raw, &id),
                NodeShape::Rounded,
                true,
                after_close,
            )
        } else {
            (id.clone(), NodeShape::Rect, false, after_id)
        }
    } else if let Some(inner_start) = after_id.strip_prefix('{') {
        if let Some((raw, after_close)) = scan_delimited(inner_start, "}") {
            (
                normalize_label(raw, &id),
                NodeShape::Diamond,
                true,
                after_close,
            )
        } else {
            (id.clone(), NodeShape::Rect, false, after_id)
        }
    } else {
        (id.clone(), NodeShape::Rect, false, after_id)
    };

    let idx = graph.upsert_node(id, label, shape, explicit);
    Some((idx, rest))
}

fn scan_delimited<'a>(input: &'a str, close: &str) -> Option<(&'a str, &'a str)> {
    let bytes = input.as_bytes();
    let close_bytes = close.as_bytes();
    let mut in_quote = false;
    let mut escape = false;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if escape {
            escape = false;
            i += 1;
            continue;
        }
        if b == b'\\' && in_quote {
            escape = true;
            i += 1;
            continue;
        }
        if b == b'"' {
            in_quote = !in_quote;
            i += 1;
            continue;
        }
        if !in_quote && bytes[i..].starts_with(close_bytes) {
            return Some((&input[..i], &input[i + close_bytes.len()..]));
        }
        i += 1;
    }
    None
}

fn normalize_label(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim()
    } else {
        trimmed
    };
    if unquoted.is_empty() {
        fallback.to_string()
    } else {
        unquoted.to_string()
    }
}

struct ParsedEdgeOp {
    style: EdgeStyle,
    directed: bool,
    label: Option<String>,
}

fn parse_edge_operator(input: &str) -> Option<(ParsedEdgeOp, &str)> {
    let s = input.trim_start();
    if s.starts_with("==") {
        return parse_thick_op(s);
    }
    if s.starts_with("-.") {
        return parse_dashed_op(s);
    }
    if s.starts_with("--") {
        return parse_solid_op(s);
    }
    None
}

fn parse_pipe_label(input: &str) -> (Option<String>, &str) {
    let s = input.trim_start();
    if let Some(after_open) = s.strip_prefix('|')
        && let Some((raw, after_close)) = scan_delimited(after_open, "|")
    {
        let label = normalize_label(raw, "");
        let label = if label.is_empty() { None } else { Some(label) };
        return (label, after_close);
    }
    (None, input)
}

fn parse_thick_op(s: &str) -> Option<(ParsedEdgeOp, &str)> {
    let eq_count = s.bytes().take_while(|&b| b == b'=').count();
    let after_eq = &s[eq_count..];
    if let Some(rest) = after_eq.strip_prefix('>') {
        let (label, next) = parse_pipe_label(rest);
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Thick,
                directed: true,
                label,
            },
            next,
        ));
    }
    if eq_count >= 3
        && (after_eq.is_empty() || after_eq.starts_with(|c: char| c.is_whitespace() || c == '|'))
    {
        let (label, next) = parse_pipe_label(after_eq);
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Thick,
                directed: false,
                label,
            },
            next,
        ));
    }
    if let Some((raw_label, rest, directed)) = find_inline_edge_end(after_eq, "==>", "===") {
        let label = normalize_label(raw_label, "");
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Thick,
                directed,
                label: if label.is_empty() { None } else { Some(label) },
            },
            rest,
        ));
    }
    None
}

fn parse_dashed_op(s: &str) -> Option<(ParsedEdgeOp, &str)> {
    if let Some(rest) = strip_dotted_arrow_prefix(s) {
        let (label, next) = parse_pipe_label(rest);
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Dashed,
                directed: true,
                label,
            },
            next,
        ));
    }
    if let Some(rest) = s.strip_prefix("-.-")
        && (rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == '|'))
    {
        let (label, next) = parse_pipe_label(rest);
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Dashed,
                directed: false,
                label,
            },
            next,
        ));
    }
    if let Some(after_prefix) = s.strip_prefix("-.")
        && let Some((raw_label, rest, directed)) = find_inline_edge_end(after_prefix, ".->", ".-")
    {
        let label = normalize_label(raw_label, "");
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Dashed,
                directed,
                label: if label.is_empty() { None } else { Some(label) },
            },
            rest,
        ));
    }
    None
}

fn strip_dotted_arrow_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.len() < 4 || bytes[0] != b'-' || bytes[1] != b'.' {
        return None;
    }
    let mut i = 2;
    let mut saw_dash = false;
    while i < bytes.len() && bytes[i] == b'-' {
        saw_dash = true;
        i += 1;
    }
    if saw_dash && i < bytes.len() && bytes[i] == b'>' {
        return Some(&s[i + 1..]);
    }
    None
}

fn parse_solid_op(s: &str) -> Option<(ParsedEdgeOp, &str)> {
    let dash_count = s.bytes().take_while(|&b| b == b'-').count();
    let after_dashes = &s[dash_count..];
    if let Some(rest) = after_dashes.strip_prefix('>') {
        let (label, next) = parse_pipe_label(rest);
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Solid,
                directed: true,
                label,
            },
            next,
        ));
    }
    if dash_count >= 3
        && (after_dashes.is_empty()
            || after_dashes.starts_with(|c: char| c.is_whitespace() || c == '|'))
    {
        let (label, next) = parse_pipe_label(after_dashes);
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Solid,
                directed: false,
                label,
            },
            next,
        ));
    }
    if let Some((raw_label, rest, directed)) = find_inline_edge_end(after_dashes, "-->", "---") {
        let label = normalize_label(raw_label, "");
        return Some((
            ParsedEdgeOp {
                style: EdgeStyle::Solid,
                directed,
                label: if label.is_empty() { None } else { Some(label) },
            },
            rest,
        ));
    }
    None
}

fn find_inline_edge_end<'a>(
    s: &'a str,
    arrow_end: &str,
    line_end: &str,
) -> Option<(&'a str, &'a str, bool)> {
    let arrow_pos = s.find(arrow_end);
    let line_pos = s.find(line_end);
    match (arrow_pos, line_pos) {
        (Some(a), Some(l)) if a <= l => Some((&s[..a], &s[a + arrow_end.len()..], true)),
        (Some(a), None) => Some((&s[..a], &s[a + arrow_end.len()..], true)),
        (_, Some(l)) => Some((&s[..l], &s[l + line_end.len()..], false)),
        (None, None) => None,
    }
}

fn assign_layers(n: usize, edges: &[EdgeDef], dir: FlowDir) -> Vec<usize> {
    let mut adj = vec![Vec::new(); n];
    let mut raw_in_degree = vec![0_usize; n];
    for (ei, e) in edges.iter().enumerate() {
        if e.from_idx != e.to_idx {
            adj[e.from_idx].push((e.to_idx, ei));
            raw_in_degree[e.to_idx] += 1;
        }
    }

    // Iterative DFS marks back-edges so longest-path layering always sees a DAG.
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
    for (ei, e) in edges.iter().enumerate() {
        if e.from_idx != e.to_idx && !is_back_edge[ei] {
            dag_adj[e.from_idx].push(e.to_idx);
            in_degree[e.to_idx] += 1;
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

    if dir.is_reversed() {
        let max_layer = layers.iter().copied().max().unwrap_or(0);
        for l in &mut layers {
            *l = max_layer - *l;
        }
    }
    layers
}

fn order_layers(
    n: usize,
    max_layer: usize,
    layers: &[usize],
    edges: &[EdgeDef],
) -> Vec<Vec<usize>> {
    let mut grouped = vec![Vec::new(); max_layer + 1];
    for (idx, &l) in layers.iter().enumerate() {
        grouped[l].push(idx);
    }

    let mut preds = vec![Vec::new(); n];
    for e in edges {
        if e.from_idx != e.to_idx {
            preds[e.to_idx].push(e.from_idx);
        }
    }

    let mut pos_in_layer = vec![0_usize; n];
    for (pos, &idx) in grouped[0].iter().enumerate() {
        pos_in_layer[idx] = pos;
    }

    for (l, layer_nodes) in grouped.iter_mut().enumerate().skip(1) {
        let prev_layer = l - 1;
        layer_nodes.sort_by(|&a, &b| {
            let key_a = barycenter_key(a, prev_layer, layers, &preds, &pos_in_layer);
            let key_b = barycenter_key(b, prev_layer, layers, &preds, &pos_in_layer);
            key_a.total_cmp(&key_b).then_with(|| a.cmp(&b))
        });
        for (pos, &idx) in layer_nodes.iter().enumerate() {
            pos_in_layer[idx] = pos;
        }
    }
    grouped
}

fn barycenter_key(
    node: usize,
    prev_layer: usize,
    layers: &[usize],
    preds: &[Vec<usize>],
    pos_in_layer: &[usize],
) -> f32 {
    let mut sum = 0.0_f32;
    let mut count = 0_usize;
    for &p in &preds[node] {
        if layers[p] == prev_layer {
            sum += pos_in_layer[p] as f32;
            count += 1;
        }
    }
    if count == 0 {
        node as f32 + 1000.0
    } else {
        sum / count as f32
    }
}

fn node_dimensions(label: &str, shape: NodeShape) -> (f32, f32) {
    let chars = label.chars().count() as f32;
    let base_w = (chars * 8.0 + 28.0).clamp(64.0, 240.0);
    match shape {
        NodeShape::Rect | NodeShape::Rounded => (base_w, 42.0),
        NodeShape::Diamond => ((base_w * 1.15).clamp(76.0, 260.0), 56.0),
        NodeShape::Circle => {
            let d = base_w.clamp(56.0, 140.0);
            (d, d)
        }
    }
}

fn place_nodes(
    dir: FlowDir,
    ordered_layers: &[Vec<usize>],
    sizes: &[(f32, f32)],
    positions: &mut [(f32, f32)],
) {
    if dir.is_horizontal() {
        let mut col_metrics = Vec::with_capacity(ordered_layers.len());
        let mut max_col_h = 0.0_f32;
        for col in ordered_layers {
            let col_w = col.iter().map(|&i| sizes[i].0).fold(0.0_f32, f32::max);
            let sum_h: f32 = col.iter().map(|&i| sizes[i].1).sum();
            let col_h = if col.is_empty() {
                0.0
            } else {
                sum_h + NODE_GAP * (col.len().saturating_sub(1) as f32)
            };
            max_col_h = max_col_h.max(col_h);
            col_metrics.push((col_w, col_h));
        }

        let mut x = MARGIN;
        for (col, (col_w, col_h)) in ordered_layers.iter().zip(col_metrics) {
            let mut y = MARGIN + (max_col_h - col_h) / 2.0;
            for &idx in col {
                let (w, h) = sizes[idx];
                positions[idx] = (x + (col_w - w) / 2.0, y);
                y += h + NODE_GAP;
            }
            x += col_w + LAYER_GAP;
        }
    } else {
        let mut row_metrics = Vec::with_capacity(ordered_layers.len());
        let mut max_row_w = 0.0_f32;
        for row in ordered_layers {
            let sum_w: f32 = row.iter().map(|&i| sizes[i].0).sum();
            let row_w = if row.is_empty() {
                0.0
            } else {
                sum_w + NODE_GAP * (row.len().saturating_sub(1) as f32)
            };
            let row_h = row.iter().map(|&i| sizes[i].1).fold(0.0_f32, f32::max);
            max_row_w = max_row_w.max(row_w);
            row_metrics.push((row_w, row_h));
        }

        let mut y = MARGIN;
        for (row, (row_w, row_h)) in ordered_layers.iter().zip(row_metrics) {
            let mut x = MARGIN + (max_row_w - row_w) / 2.0;
            for &idx in row {
                let (w, h) = sizes[idx];
                positions[idx] = (x, y + (row_h - h) / 2.0);
                x += w + NODE_GAP;
            }
            y += row_h + LAYER_GAP;
        }
    }
}

fn route_flowchart_edge(dir: FlowDir, from: &DiagramNode, to: &DiagramNode) -> Vec<(f32, f32)> {
    let from_cx = from.x + from.width / 2.0;
    let from_cy = from.y + from.height / 2.0;
    let to_cx = to.x + to.width / 2.0;
    let to_cy = to.y + to.height / 2.0;

    if from.id == to.id {
        let right = from.x + from.width;
        return vec![
            (right, from_cy - 8.0),
            (right + SELF_LOOP_OFFSET, from_cy - 8.0),
            (right + SELF_LOOP_OFFSET, from_cy + 12.0),
            (right, from_cy + 12.0),
        ];
    }

    if dir.is_horizontal() {
        if (to_cx - from_cx).abs() < 1.0 {
            if to_cy >= from_cy {
                return vec![(from_cx, from.y + from.height), (to_cx, to.y)];
            }
            return vec![(from_cx, from.y), (to_cx, to.y + to.height)];
        }
        if to_cx > from_cx {
            vec![(from.x + from.width, from_cy), (to.x, to_cy)]
        } else {
            vec![(from.x, from_cy), (to.x + to.width, to_cy)]
        }
    } else {
        if (to_cy - from_cy).abs() < 1.0 {
            if to_cx >= from_cx {
                return vec![(from.x + from.width, from_cy), (to.x, to_cy)];
            }
            return vec![(from.x, from_cy), (to.x + to.width, to_cy)];
        }
        if to_cy > from_cy {
            vec![(from_cx, from.y + from.height), (to_cx, to.y)]
        } else {
            vec![(from_cx, from.y), (to_cx, to.y + to.height)]
        }
    }
}

struct SeqMessage {
    from_idx: usize,
    to_idx: usize,
    label: Option<String>,
    style: EdgeStyle,
}

#[derive(Default)]
struct SequenceSpec {
    participants: Vec<(String, String)>,
    index: HashMap<String, usize>,
    messages: Vec<SeqMessage>,
}

impl SequenceSpec {
    fn upsert_participant(&mut self, id: String, label: Option<String>) -> Option<usize> {
        if let Some(&idx) = self.index.get(&id) {
            if let Some(new_label) = label {
                self.participants[idx].1 = new_label;
            }
            return Some(idx);
        }
        if self.participants.len() >= MAX_DIAGRAM_NODES {
            return None;
        }
        let idx = self.participants.len();
        let display = label.unwrap_or_else(|| id.clone());
        self.index.insert(id.clone(), idx);
        self.participants.push((id, display));
        Some(idx)
    }
}

fn layout_sequence(lines: &[&str]) -> Result<MermaidLayout, String> {
    let mut seq = SequenceSpec::default();
    for raw in lines {
        let clean = strip_line_comment(raw).trim();
        if clean.is_empty() {
            continue;
        }
        parse_sequence_line(clean, &mut seq);
    }

    if seq.participants.is_empty() {
        return Ok(MermaidLayout {
            width: 0.0,
            height: 0.0,
            nodes: Vec::new(),
            edges: Vec::new(),
            lifelines: Vec::new(),
        });
    }

    let mut nodes = Vec::with_capacity(seq.participants.len());
    let mut x = MARGIN;
    for (id, label) in &seq.participants {
        let width = (label.chars().count() as f32 * 8.0 + 28.0).clamp(72.0, 200.0);
        nodes.push(DiagramNode {
            id: id.clone(),
            label: label.clone(),
            shape: NodeShape::Rect,
            x,
            y: MARGIN,
            width,
            height: SEQ_BOX_HEIGHT,
        });
        x += width + SEQ_GAP;
    }

    let mut edges = Vec::with_capacity(seq.messages.len());
    let mut y = MARGIN + SEQ_BOX_HEIGHT + SEQ_STEP_OFFSET;
    for msg in &seq.messages {
        let from_node = &nodes[msg.from_idx];
        let to_node = &nodes[msg.to_idx];
        let from_x = from_node.x + from_node.width / 2.0;
        let to_x = to_node.x + to_node.width / 2.0;

        let (points, next_y) = if msg.from_idx == msg.to_idx {
            (
                vec![
                    (from_x, y),
                    (from_x + SELF_LOOP_OFFSET, y),
                    (from_x + SELF_LOOP_OFFSET, y + 20.0),
                    (from_x, y + 20.0),
                ],
                y + SEQ_STEP_HEIGHT + 16.0,
            )
        } else {
            (vec![(from_x, y), (to_x, y)], y + SEQ_STEP_HEIGHT)
        };

        edges.push(DiagramEdge {
            from: from_node.id.clone(),
            to: to_node.id.clone(),
            label: msg.label.clone(),
            style: msg.style,
            directed: true,
            points,
        });
        y = next_y;
    }

    let bottom_y = if edges.is_empty() {
        MARGIN + SEQ_BOX_HEIGHT + 64.0
    } else {
        y
    };

    let lifelines: Vec<Lifeline> = nodes
        .iter()
        .map(|node| Lifeline {
            id: node.id.clone(),
            x: node.x + node.width / 2.0,
            y_start: node.y + node.height,
            y_end: bottom_y,
        })
        .collect();

    let (width, height) = compute_bounds(&nodes, &edges, &lifelines);
    Ok(MermaidLayout {
        width,
        height,
        nodes,
        edges,
        lifelines,
    })
}

fn parse_sequence_line(line: &str, seq: &mut SequenceSpec) {
    let trimmed = line.trim().trim_end_matches(';').trim();
    if let Some(rest) =
        strip_keyword_ci(trimmed, "participant").or_else(|| strip_keyword_ci(trimmed, "actor"))
    {
        let (id, label) = split_participant_alias(rest);
        if !id.is_empty() {
            seq.upsert_participant(id, label);
        }
        return;
    }

    let first = trimmed.split_whitespace().next().unwrap_or("");
    if matches!(
        first.to_ascii_lowercase().as_str(),
        "autonumber"
            | "activate"
            | "deactivate"
            | "note"
            | "loop"
            | "alt"
            | "else"
            | "opt"
            | "par"
            | "and"
            | "end"
            | "rect"
            | "box"
            | "title"
    ) {
        return;
    }

    if let Some((from_id, to_id, style, label)) = parse_sequence_message(trimmed)
        && seq.messages.len() < MAX_DIAGRAM_EDGES
        && let Some(from_idx) = seq.upsert_participant(from_id, None)
        && let Some(to_idx) = seq.upsert_participant(to_id, None)
    {
        seq.messages.push(SeqMessage {
            from_idx,
            to_idx,
            label,
            style,
        });
    }
}

fn strip_keyword_ci<'a>(line: &'a str, kw: &str) -> Option<&'a str> {
    if line.len() <= kw.len()
        || !line.is_char_boundary(kw.len())
        || !line[..kw.len()].eq_ignore_ascii_case(kw)
    {
        return None;
    }
    let after = &line[kw.len()..];
    if after.starts_with(char::is_whitespace) {
        Some(after.trim_start())
    } else {
        None
    }
}

fn split_participant_alias(rest: &str) -> (String, Option<String>) {
    let bytes = rest.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let tail = rest[i..].trim_start();
            if let Some(after_as) = strip_keyword_ci(tail, "as") {
                let id = rest[..i].trim().to_string();
                let label = normalize_label(after_as, &id);
                return (id, Some(label));
            }
            break;
        }
    }
    (rest.trim().to_string(), None)
}

fn parse_sequence_message(line: &str) -> Option<(String, String, EdgeStyle, Option<String>)> {
    const OPS: [(&str, EdgeStyle); 6] = [
        ("-->>", EdgeStyle::Dashed),
        ("->>", EdgeStyle::Solid),
        ("-->", EdgeStyle::Dashed),
        ("->", EdgeStyle::Solid),
        ("--x", EdgeStyle::Dashed),
        ("-x", EdgeStyle::Solid),
    ];

    let mut best: Option<(usize, &str, EdgeStyle)> = None;
    for &(op, style) in &OPS {
        if let Some(pos) = line.find(op) {
            match best {
                Some((best_pos, best_op, _))
                    if best_pos < pos || (best_pos == pos && best_op.len() >= op.len()) => {}
                _ => best = Some((pos, op, style)),
            }
        }
    }

    let (pos, op, style) = best?;
    let from_id = line[..pos].trim();
    if from_id.is_empty() {
        return None;
    }

    let after_op = &line[pos + op.len()..];
    let (target_part, label) = match after_op.split_once(':') {
        Some((target, text)) => {
            let t = text.trim();
            (
                target,
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                },
            )
        }
        None => (after_op, None),
    };

    let to_id = target_part
        .trim()
        .trim_start_matches(['+', '-'])
        .trim_end_matches(['+', '-'])
        .trim();
    if to_id.is_empty() {
        return None;
    }

    Some((from_id.to_string(), to_id.to_string(), style, label))
}

fn compute_bounds(
    nodes: &[DiagramNode],
    edges: &[DiagramEdge],
    lifelines: &[Lifeline],
) -> (f32, f32) {
    let mut max_x = 0.0_f32;
    let mut max_y = 0.0_f32;
    for n in nodes {
        max_x = max_x.max(n.x + n.width);
        max_y = max_y.max(n.y + n.height);
    }
    for e in edges {
        for &(px, py) in &e.points {
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
    }
    for l in lifelines {
        max_x = max_x.max(l.x);
        max_y = max_y.max(l.y_end);
    }
    (max_x + MARGIN, max_y + MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node<'a>(layout: &'a MermaidLayout, id: &str) -> &'a DiagramNode {
        layout
            .nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap_or_else(|| panic!("missing node {id}"))
    }

    #[test]
    fn rejects_empty_and_unsupported_diagrams() {
        assert!(layout_mermaid("").is_err());
        assert!(layout_mermaid("   \n%% comment only\n").is_err());
        assert!(layout_mermaid("pie\n  \"A\" : 10").is_err());
        assert!(layout_mermaid("flowchart XY\n  A --> B").is_err());
    }

    #[test]
    fn parses_flowchart_td_shapes_and_labels() {
        let src = r#"
%% Flowchart example
flowchart TD
    A["Start Process"] --> B(Validate)
    B -->|ok| C{Is Valid?}
    C -- yes --> D((Done))
    C -.->|retry| B
    D ==> E[Archive]
    A --- F[Notes]
"#;
        let layout = layout_mermaid(src).expect("valid TD flowchart");
        assert!(layout.width > 0.0 && layout.height > 0.0);
        assert!(layout.lifelines.is_empty());
        assert_eq!(layout.nodes.len(), 6);
        assert_eq!(layout.edges.len(), 6);

        let a = node(&layout, "A");
        let b = node(&layout, "B");
        let c = node(&layout, "C");
        let d = node(&layout, "D");
        assert_eq!(a.label, "Start Process");
        assert_eq!(a.shape, NodeShape::Rect);
        assert_eq!(b.shape, NodeShape::Rounded);
        assert_eq!(c.shape, NodeShape::Diamond);
        assert_eq!(d.shape, NodeShape::Circle);
        assert!(a.width > b.width);
        assert!(a.y < b.y);
        assert!(b.y < c.y);
        assert!(c.y < d.y);

        assert_eq!(layout.edges[1].label.as_deref(), Some("ok"));
        assert_eq!(layout.edges[2].label.as_deref(), Some("yes"));
        assert_eq!(layout.edges[3].style, EdgeStyle::Dashed);
        assert_eq!(layout.edges[4].style, EdgeStyle::Thick);
        assert!(!layout.edges[5].directed);
        assert!(layout.edges[0].points.len() >= 2);
    }

    #[test]
    fn lays_out_flowchart_lr_rl_and_bt_directions() {
        let lr = layout_mermaid("graph LR\n  A[One] --> B[Two] --> C[Three]").unwrap();
        assert!(node(&lr, "A").x < node(&lr, "B").x);
        assert!(node(&lr, "B").x < node(&lr, "C").x);

        let rl = layout_mermaid("flowchart RL\n  A --> B --> C").unwrap();
        assert!(node(&rl, "A").x > node(&rl, "B").x);
        assert!(node(&rl, "B").x > node(&rl, "C").x);

        let bt = layout_mermaid("flowchart BT\n  A --> B").unwrap();
        assert!(node(&bt, "A").y > node(&bt, "B").y);
    }

    #[test]
    fn handles_cycles_subgraphs_and_deterministic_layout() {
        let src = r#"
flowchart TD
    subgraph Loop
        A[Alpha] --> B[Beta]
        B --> C[Gamma]
        C --> A
    end
    C --> D[Exit]
"#;
        let first = layout_mermaid(src).unwrap();
        let second = layout_mermaid(src).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.nodes.len(), 4);
        assert_eq!(first.edges.len(), 4);
    }

    #[test]
    fn caps_nodes_and_edges_on_pathological_input() {
        let mut src = String::from("flowchart TD\n");
        for i in 0..300 {
            src.push_str(&format!("  N{i} --> N{}\n", i + 1));
        }
        let layout = layout_mermaid(&src).unwrap();
        assert!(layout.nodes.len() <= MAX_DIAGRAM_NODES);
        assert!(layout.edges.len() <= MAX_DIAGRAM_EDGES);

        let mut dense = String::from("flowchart LR\n");
        for i in 0..40 {
            for j in 0..20 {
                dense.push_str(&format!("  N{i} --> N{j}\n"));
            }
        }
        let dense_layout = layout_mermaid(&dense).unwrap();
        assert!(dense_layout.nodes.len() <= MAX_DIAGRAM_NODES);
        assert_eq!(dense_layout.edges.len(), MAX_DIAGRAM_EDGES);
    }

    #[test]
    fn a_line_of_repeated_ampersand_groups_stops_at_the_edge_cap() {
        let side = |id: &str| vec![id; 3000].join(" & ");
        let src = format!("flowchart TD\n  {} --> {}\n", side("A"), side("B"));
        let layout = layout_mermaid(&src).unwrap();
        assert_eq!(layout.edges.len(), MAX_DIAGRAM_EDGES);
        assert_eq!(layout.nodes.len(), 2);
    }

    #[test]
    fn parses_and_lays_out_sequence_diagram() {
        let src = r#"
sequenceDiagram
    %% Sequence test
    participant U as User
    participant S as Server
    U->>S: Login request
    S-->>U: Session token
    U->S: Fetch notes
"#;
        let layout = layout_mermaid(src).unwrap();
        assert_eq!(layout.nodes.len(), 2);
        assert_eq!(layout.lifelines.len(), 2);
        assert_eq!(layout.edges.len(), 3);

        let u = node(&layout, "U");
        let s = node(&layout, "S");
        assert_eq!(u.label, "User");
        assert_eq!(s.label, "Server");
        assert!((u.y - s.y).abs() < f32::EPSILON);
        assert!(u.x < s.x);

        assert!(layout.lifelines[0].y_start < layout.lifelines[0].y_end);
        assert!(layout.edges[0].points[0].1 < layout.edges[1].points[0].1);
        assert!(layout.edges[1].points[0].1 < layout.edges[2].points[0].1);
        assert_eq!(layout.edges[0].style, EdgeStyle::Solid);
        assert_eq!(layout.edges[1].style, EdgeStyle::Dashed);
        assert_eq!(layout.edges[0].label.as_deref(), Some("Login request"));
    }

    #[test]
    fn handles_utf8_labels_and_self_loops_without_panicking() {
        let fc =
            layout_mermaid("flowchart TD\n  A[\"Café résumé\"] -->|α| B(Über)\n  B --> B").unwrap();
        assert_eq!(node(&fc, "A").label, "Café résumé");
        assert_eq!(fc.edges[0].label.as_deref(), Some("α"));
        assert!(fc.edges[1].points.len() >= 4);

        let seq = layout_mermaid("sequenceDiagram\n  participant A as Alice\n  A->>A: Über check")
            .unwrap();
        assert_eq!(seq.edges[0].label.as_deref(), Some("Über check"));
        assert!(seq.edges[0].points.len() >= 4);
    }
}
