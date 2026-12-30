//! The `@graph` tab and the link graph it draws: the layout and the pane.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ContentMask, Context, CursorStyle, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder,
    Pixels, Point, ScrollEvent, SharedString, Stateful, Subscription, Task, Window, canvas, div,
    point, px,
};

use crate::board_view::{clamp_zoom, screen_to_world, world_to_screen};
use crate::paths::Paths;
use crate::sidebar::tree;
use crate::style::{MEDIUM, SCROLL_LINE};
use crate::theme::{Look, Skin, fill, tint, window_font};
use crate::vault::{NoteBody, Vault};
use crate::workspace::{FileStamp, is_note_path, read_stamped};

pub const GRAPH_PATH: &str = "@graph";
/// The most nodes the graph tab draws.
pub const NODE_CAP: usize = 300;
/// The radius of the circle of neighbors in a local graph.
pub const LOCAL_RADIUS: f32 = 100.0;

const ITERATIONS: usize = 60;
/// The length the layout aims for between linked notes.
const SPACING: f32 = 90.0;
/// The pull toward the center, which keeps unlinked notes from drifting off.
const GRAVITY: f32 = 0.5;
const GOLDEN_ANGLE: f32 = 2.399_963;

const BAR_H: f32 = 36.0;
const BAR_GAP: f32 = 16.0;
const FILTER_W: f32 = 260.0;
const FIT_MARGIN: f32 = 40.0;
const ZOOM_STEP: f32 = 1.25;
/// A drag shorter than this (in px) is still a click.
const CLICK_SLOP: f32 = 4.0;
const DOT_HIT: f32 = 18.0;
const DOT_MIN: f32 = 6.0;
const DOT_MAX: f32 = 14.0;
const LABEL_W: f32 = 120.0;
/// Below this zoom a large graph draws only the labels near the pointer.
const LABEL_ZOOM: f32 = 0.7;
const LABEL_ALL: usize = 60;
const EDGE_INK: f32 = 0.18;
const EDGE_DIM: f32 = 0.08;

pub fn is_graph_tab(path: &str) -> bool {
    path == GRAPH_PATH
}

pub fn tab_label(path: &str) -> Option<&'static str> {
    is_graph_tab(path).then_some("Graph")
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphNode {
    pub path: SharedString,
    pub label: SharedString,
    pub x: f32,
    pub y: f32,
    pub degree: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GraphLayout {
    matched: usize,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

fn node(path: &str) -> GraphNode {
    GraphNode {
        path: path.to_owned().into(),
        label: tree::title(path).to_owned().into(),
        x: 0.0,
        y: 0.0,
        degree: 0,
    }
}

/// The `edges` between `nodes`, one for each linked pair.
fn index_edges(nodes: &[&str], edges: &[(String, String)]) -> Vec<GraphEdge> {
    let at: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, p)| (*p, i)).collect();
    let mut out: Vec<GraphEdge> = edges
        .iter()
        .filter_map(|(a, b)| {
            let (from, to) = (*at.get(a.as_str())?, *at.get(b.as_str())?);
            (from != to).then_some(GraphEdge { from, to })
        })
        .collect();
    let pair = |e: &GraphEdge| (e.from.min(e.to), e.from.max(e.to));
    out.sort_unstable_by_key(|e| (pair(e), e.from));
    out.dedup_by_key(|e| pair(e));
    out
}

fn degrees(n: usize, edges: &[GraphEdge]) -> Vec<usize> {
    let mut out = vec![0; n];
    for e in edges {
        out[e.from] += 1;
        out[e.to] += 1;
    }
    out
}

/// The paths that contain `filter`, ignoring case, sorted and each once.
fn matching<'a>(paths: &'a [String], filter: &str) -> Vec<&'a str> {
    let needle = filter.trim().to_lowercase();
    let mut out: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|p| needle.is_empty() || p.to_lowercase().contains(&needle))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The graph of the `paths` that match `filter`, at most `cap` of them, the most
/// linked first, laid out around (0, 0). The same input gives the same layout.
pub fn build_graph(
    paths: &[String],
    edges: &[(String, String)],
    filter: &str,
    cap: usize,
    cancelled: impl Fn() -> bool,
) -> GraphLayout {
    let mut picked = matching(paths, filter);
    let matched = picked.len();
    if picked.len() > cap {
        let degree = degrees(picked.len(), &index_edges(&picked, edges));
        let mut order: Vec<usize> = (0..picked.len()).collect();
        order.sort_unstable_by_key(|&i| (Reverse(degree[i]), i));
        order.truncate(cap);
        order.sort_unstable();
        picked = order.into_iter().map(|i| picked[i]).collect();
    }
    let edges = index_edges(&picked, edges);
    let mut nodes: Vec<GraphNode> = picked.iter().map(|p| node(p)).collect();
    for (n, d) in nodes.iter_mut().zip(degrees(picked.len(), &edges)) {
        n.degree = d;
    }
    settle(&mut nodes, &edges, cancelled);
    GraphLayout {
        matched,
        nodes,
        edges,
    }
}

/// Fruchterman-Reingold from a golden-angle spiral.
fn settle(nodes: &mut [GraphNode], edges: &[GraphEdge], cancelled: impl Fn() -> bool) {
    let n = nodes.len();
    for (i, node) in nodes.iter_mut().enumerate() {
        let r = SPACING * 0.6 * (i as f32 + 0.5).sqrt();
        let a = i as f32 * GOLDEN_ANGLE;
        (node.x, node.y) = (r * a.cos(), r * a.sin());
    }
    let heat = SPACING * (n as f32).sqrt() / 4.0;
    let mut push = vec![[0.0f32; 2]; n];
    for step in 0..ITERATIONS {
        if cancelled() {
            return;
        }
        for (p, node) in push.iter_mut().zip(nodes.iter()) {
            *p = [-node.x * GRAVITY, -node.y * GRAVITY];
        }
        for i in 0..n {
            for j in i + 1..n {
                let (dx, dy) = (nodes[i].x - nodes[j].x, nodes[i].y - nodes[j].y);
                let f = SPACING * SPACING / (dx * dx + dy * dy).max(0.01);
                push[i] = [push[i][0] + dx * f, push[i][1] + dy * f];
                push[j] = [push[j][0] - dx * f, push[j][1] - dy * f];
            }
        }
        for e in edges {
            let (dx, dy) = (
                nodes[e.to].x - nodes[e.from].x,
                nodes[e.to].y - nodes[e.from].y,
            );
            let f = dx.hypot(dy) / SPACING;
            push[e.from] = [push[e.from][0] + dx * f, push[e.from][1] + dy * f];
            push[e.to] = [push[e.to][0] - dx * f, push[e.to][1] - dy * f];
        }
        let limit = heat * (1.0 - step as f32 / ITERATIONS as f32);
        for (node, p) in nodes.iter_mut().zip(&push) {
            let len = p[0].hypot(p[1]);
            if len > 0.0 {
                let by = len.min(limit) / len;
                node.x += p[0] * by;
                node.y += p[1] * by;
            }
        }
    }
}

/// `center` at (0, 0) and each note linked to or from it on a circle around it.
pub fn local_graph(center: &str, backlinks: &[String], outgoing: &[String]) -> GraphLayout {
    let mut around: Vec<&str> = backlinks
        .iter()
        .chain(outgoing)
        .map(String::as_str)
        .filter(|p| *p != center)
        .collect();
    around.sort_unstable();
    around.dedup();
    let back: HashSet<&str> = backlinks.iter().map(String::as_str).collect();
    let mut nodes = vec![node(center)];
    nodes[0].degree = around.len();
    let mut edges = Vec::with_capacity(around.len());
    let step = std::f32::consts::TAU / around.len().max(1) as f32;
    for (i, path) in around.iter().enumerate() {
        let a = i as f32 * step - std::f32::consts::FRAC_PI_2;
        nodes.push(GraphNode {
            x: LOCAL_RADIUS * a.cos(),
            y: LOCAL_RADIUS * a.sin(),
            degree: 1,
            ..node(path)
        });
        edges.push(if back.contains(path) {
            GraphEdge { from: i + 1, to: 0 }
        } else {
            GraphEdge { from: 0, to: i + 1 }
        });
    }
    GraphLayout {
        matched: nodes.len(),
        nodes,
        edges,
    }
}

/// The notes of a vault and the links between them.
#[derive(Default)]
struct Links {
    notes: Vec<String>,
    edges: Vec<(String, String)>,
    /// The link targets that each file held when it was read.
    read: HashMap<String, (FileStamp, Vec<String>)>,
}

fn targets(text: &str) -> Vec<String> {
    let links = rnote_core::parse(text).links;
    links.into_iter().map(|link| link.target).collect()
}

/// Reads the links of each note: from its `loaded` text, else from its file. A file that
/// did not change since the `last` scan is not read again.
fn scan(root: &Path, files: &Paths, loaded: &HashMap<String, SharedString>, last: &Links) -> Links {
    // Links resolve as the engine resolves them: by the file name first.
    let mut by_name: HashMap<String, Vec<&str>> = HashMap::new();
    for f in files.iter() {
        let key = rnote_core::note_key(f);
        by_name
            .entry(rnote_core::name_key(&key).to_string())
            .or_default()
            .push(f);
    }
    let resolve = |target: &str| {
        let key = rnote_core::link_key(target);
        let found: Vec<&str> = by_name
            .get(rnote_core::name_key(&key))?
            .iter()
            .copied()
            .filter(|p| rnote_core::link_matches(&key, p))
            .collect();
        match rnote_core::pick(target, &found) {
            rnote_core::Resolution::Found(p)
            | rnote_core::Resolution::Ambiguous { path: p, .. } => Some(p),
            rnote_core::Resolution::Missing => None,
        }
    };
    let mut out = Links::default();
    for path in files.iter().filter(|p| is_note_path(p)) {
        out.notes.push(path.to_string());
        let mut link = |target: &String| {
            if let Some(to) = resolve(target) {
                out.edges.push((path.to_string(), to));
            }
        };
        if let Some(text) = loaded.get(path) {
            targets(text).iter().for_each(&mut link);
            continue;
        }
        let kept = last.read.get(path);
        let kept = kept.filter(|(was, _)| FileStamp::at(root, path).as_ref() == Some(was));
        let read = kept.cloned().or_else(|| {
            let (text, stamp) = read_stamped(root, path)?;
            Some((stamp, targets(&text)))
        });
        if let Some(read) = read {
            read.1.iter().for_each(&mut link);
            out.read.insert(path.to_string(), read);
        }
    }
    out
}

/// Strokes one straight line.
pub fn paint_edge(window: &mut Window, a: Point<Pixels>, b: Point<Pixels>, color: Hsla) {
    let mut line = PathBuilder::stroke(px(1.0));
    line.move_to(a);
    line.line_to(b);
    // A path fails to build only for bad geometry; the rest of the graph still paints.
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }
}

/// A square hit area centered on the node at `at`.
pub fn dot(
    id: (&'static str, usize),
    at: [f32; 2],
    node: &GraphNode,
    color: Hsla,
) -> Stateful<gpui_kit::Div> {
    let size = (DOT_MIN + (node.degree as f32).sqrt() * 2.0).min(DOT_MAX);
    let (prefix, i) = id;
    div()
        .id(node.path.clone())
        .debug_selector(move || format!("{prefix}-{i}"))
        .absolute()
        .left(px(at[0] - DOT_HIT / 2.0))
        .top(px(at[1] - DOT_HIT / 2.0))
        .size(px(DOT_HIT))
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorStyle::PointingHand)
        .child(div().size(px(size)).rounded_full().bg(color))
}

/// A one-line node label of `width`, centered under `at`.
pub fn label(
    text: SharedString,
    at: [f32; 2],
    width: f32,
    size: f32,
    color: Hsla,
) -> gpui_kit::Div {
    div()
        .absolute()
        .left(px(at[0] - width / 2.0))
        .top(px(at[1] + DOT_HIT / 2.0 - 2.0))
        .w(px(width))
        .text_center()
        .truncate()
        .text_size(px(size))
        .text_color(color)
        .child(text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphViewEvent {
    /// A node was clicked: its vault path.
    OpenNote(String),
}

struct Drag {
    mouse: [f32; 2],
    pan: [f32; 2],
    moved: bool,
}

/// The graph of a vault's notes, in the `@graph` tab.
pub struct GraphView {
    vault: Entity<Vault>,
    filter: Entity<InputState>,
    focus: FocusHandle,
    links: Arc<Links>,
    /// The tree revision, newest change and loaded text revision the links were read at.
    key: Option<(u64, Option<i64>, u64)>,
    scanning: Option<Task<()>>,
    layout: GraphLayout,
    arranging: Option<Task<()>>,
    pan: [f32; 2],
    zoom: f32,
    origin: Point<Pixels>,
    viewport: [f32; 2],
    /// The next frame centers the graph.
    refit: bool,
    drag: Option<Drag>,
    hover: Option<usize>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<GraphViewEvent> for GraphView {}

impl Focusable for GraphView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GraphView {
    pub fn new(vault: Entity<Vault>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by folder or title..."));
        let typed = cx.subscribe(&filter, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.hover = None;
                this.refit = true;
                this.lay_out(true, cx);
            }
        });
        let changed = cx.observe(&vault, |_, _, cx| cx.notify());
        GraphView {
            vault,
            filter,
            focus: cx.focus_handle(),
            links: Arc::default(),
            key: None,
            scanning: None,
            layout: GraphLayout::default(),
            arranging: None,
            pan: [0.0, 0.0],
            zoom: 1.0,
            origin: Point::default(),
            viewport: [0.0, 0.0],
            refit: true,
            drag: None,
            hover: None,
            _subs: vec![typed, changed],
        }
    }

    #[cfg(test)]
    pub(crate) fn graph(&self) -> &GraphLayout {
        &self.layout
    }

    #[cfg(test)]
    pub(crate) fn zoom(&self) -> f32 {
        self.zoom
    }

    /// True while the keyboard is in the filter field.
    pub fn filter_focused(&self, window: &Window, cx: &App) -> bool {
        self.filter.focus_handle(cx).is_focused(window)
    }

    /// Reads the links again, off the UI thread, when the tree or a note changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        let key = (v.tree_rev, v.recent.first().map(|r| r.id), v.content_rev());
        // A running scan goes to its end, so frequent saves cannot starve the first one.
        if self.key == Some(key) || self.scanning.is_some() {
            return;
        }
        self.key = Some(key);
        let (root, files) = (std::path::PathBuf::from(&v.path), v.files.clone());
        let loaded: HashMap<String, SharedString> = v
            .notes
            .iter()
            .filter_map(|(path, body)| match body {
                NoteBody::Text(t, _) => Some((path.clone(), t.clone())),
                _ => None,
            })
            .collect();
        let last = self.links.clone();
        let read = cx
            .background_executor()
            .spawn(async move { scan(&root, &files, &loaded, &last) });
        self.scanning = Some(cx.spawn(async move |this, cx| {
            let links = read.await;
            this.update(cx, |this, cx| {
                this.links = Arc::new(links);
                this.scanning = None;
                this.hover = None;
                this.lay_out(false, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn lay_out(&mut self, typing: bool, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value();
        let links = self.links.clone();
        self.arranging = Some(cx.spawn(async move |this, cx| {
            if typing {
                cx.background_executor()
                    .timer(crate::finder::SEARCH_PAUSE)
                    .await;
            }
            // Replacing the pending task drops the only strong reference.
            let current = Arc::new(());
            let worker = Arc::downgrade(&current);
            let layout = cx
                .background_executor()
                .spawn(async move {
                    build_graph(&links.notes, &links.edges, &filter, NODE_CAP, || {
                        worker.strong_count() == 0
                    })
                })
                .await;
            drop(current);
            this.update(cx, |this, cx| {
                this.arranging = None;
                this.layout = layout;
                this.hover = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Centers the whole graph, no larger than its own size.
    fn fit(&mut self, cx: &mut Context<Self>) {
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for n in &self.layout.nodes {
            lo = [lo[0].min(n.x), lo[1].min(n.y)];
            hi = [hi[0].max(n.x), hi[1].max(n.y)];
        }
        if self.layout.nodes.is_empty() {
            (lo, hi) = ([0.0; 2], [0.0; 2]);
        }
        let room = [0, 1].map(|i| (self.viewport[i] - 2.0 * FIT_MARGIN).max(1.0));
        let span = [0, 1].map(|i| (hi[i] - lo[i]).max(1.0));
        self.zoom = clamp_zoom((room[0] / span[0]).min(room[1] / span[1]).min(1.0));
        self.pan = [0, 1].map(|i| self.viewport[i] / 2.0 - (lo[i] + hi[i]) / 2.0 * self.zoom);
        cx.notify();
    }

    fn set_viewport(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.origin = bounds.origin;
        let size = [bounds.size.width.as_f32(), bounds.size.height.as_f32()];
        let resized = size != self.viewport;
        self.viewport = size;
        if self.refit
            && self.arranging.is_none()
            && !self.layout.nodes.is_empty()
            && size[0] > 0.0
            && size[1] > 0.0
        {
            self.refit = false;
            self.fit(cx);
        } else if resized {
            cx.notify();
        }
    }

    fn local(&self, p: Point<Pixels>) -> [f32; 2] {
        [
            (p.x - self.origin.x).as_f32(),
            (p.y - self.origin.y).as_f32(),
        ]
    }

    /// Sets the zoom with the point `at` of the canvas held still.
    fn zoom_at(&mut self, at: [f32; 2], zoom: f32, cx: &mut Context<Self>) {
        let world = screen_to_world(self.pan, self.zoom, at);
        self.zoom = clamp_zoom(zoom);
        self.pan = [0, 1].map(|i| at[i] - world[i] * self.zoom);
        cx.notify();
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.drag = Some(Drag {
            mouse: self.local(e.position),
            pan: self.pan,
            moved: false,
        });
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let at = self.local(e.position);
        let Some(drag) = &mut self.drag else {
            return;
        };
        let by = [at[0] - drag.mouse[0], at[1] - drag.mouse[1]];
        drag.moved |= by[0].abs() + by[1].abs() > CLICK_SLOP;
        if drag.moved {
            self.pan = [drag.pan[0] + by[0], drag.pan[1] + by[1]];
            cx.notify();
        }
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(SCROLL_LINE));
        if e.modifiers.secondary(cx) {
            let at = self.local(e.position);
            self.zoom_at(at, self.zoom * (-d.y.as_f32() / 200.0).exp(), cx);
        } else {
            self.pan = [self.pan[0] + d.x.as_f32(), self.pan[1] + d.y.as_f32()];
            cx.notify();
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.platform || m.control || m.alt {
            return;
        }
        let center = [self.viewport[0] / 2.0, self.viewport[1] / 2.0];
        match e.keystroke.key_char.as_deref() {
            Some("+" | "=") => self.zoom_at(center, self.zoom * ZOOM_STEP, cx),
            Some("-") => self.zoom_at(center, self.zoom / ZOOM_STEP, cx),
            Some("0") => self.fit(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn set_hover(&mut self, path: &SharedString, over: bool, cx: &mut Context<Self>) {
        let Some(node) = self.layout.nodes.iter().position(|n| n.path == *path) else {
            return;
        };
        // The leave of one node can come after the enter of the next.
        if over {
            self.hover = Some(node);
        } else if self.hover == Some(node) {
            self.hover = None;
        }
        cx.notify();
    }

    fn on_node_click(&mut self, path: &str, cx: &mut Context<Self>) {
        let dragged = self.drag.take().is_some_and(|d| d.moved);
        if !dragged {
            cx.emit(GraphViewEvent::OpenNote(path.to_owned()));
        }
    }

    fn at(&self, n: &GraphNode) -> [f32; 2] {
        world_to_screen(self.pan, self.zoom, [n.x, n.y])
    }

    fn visible(&self, at: [f32; 2]) -> bool {
        (0..2).all(|i| at[i] > -LABEL_W && at[i] < self.viewport[i] + LABEL_W)
    }

    /// The dots and labels of the nodes in view.
    fn node_els(&self, p: Skin, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let near: HashSet<usize> = match self.hover {
            Some(h) => self
                .layout
                .edges
                .iter()
                .filter(|e| e.from == h || e.to == h)
                .flat_map(|e| [e.from, e.to])
                .chain([h])
                .collect(),
            None => HashSet::new(),
        };
        let all_labels = self.zoom >= LABEL_ZOOM || self.layout.nodes.len() <= LABEL_ALL;
        let mut out = Vec::new();
        for (i, n) in self.layout.nodes.iter().enumerate() {
            let at = self.at(n);
            if !self.visible(at) {
                continue;
            }
            let lit = near.contains(&i);
            let color = if lit { fill(p.text) } else { fill(p.muted) };
            let hover = n.path.clone();
            let click = n.path.clone();
            out.push(
                dot(("graph-node", i), at, n, color)
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        this.set_hover(&hover, *over, cx);
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.on_node_click(&click, cx)))
                    .into_any_element(),
            );
            if all_labels || lit {
                out.push(
                    label(n.label.clone(), at, LABEL_W, p.sizes.small(), color).into_any_element(),
                );
            }
        }
        out
    }

    fn paint_edges(&self, origin: Point<Pixels>, p: Skin, window: &mut Window) {
        let px_of = |n: &GraphNode| {
            let at = self.at(n);
            origin + point(px(at[0]), px(at[1]))
        };
        for e in &self.layout.edges {
            let color = match self.hover {
                Some(h) if h == e.from || h == e.to => fill(p.text),
                Some(_) => tint(p.text, EDGE_DIM),
                None => tint(p.text, EDGE_INK),
            };
            let (a, b) = (&self.layout.nodes[e.from], &self.layout.nodes[e.to]);
            paint_edge(window, px_of(a), px_of(b), color);
        }
    }

    fn bar(&self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.layout.nodes.len();
        let notes = if shown < self.layout.matched {
            format!("{shown} of {} notes", self.layout.matched)
        } else {
            format!("{shown} notes")
        };
        h_flex()
            .h(px(BAR_H))
            .flex_none()
            .px(px(BAR_GAP))
            .gap(px(BAR_GAP))
            .items_center()
            .border_b_1()
            .border_color(fill(p.line))
            .child(
                div()
                    .debug_selector(|| "graph-filter".into())
                    .w(px(FILTER_W))
                    .min_w_0()
                    .child(Input::new(&self.filter).appearance(false).bordered(false)),
            )
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(fill(p.muted))
                    .child(format!("{notes} \u{b7} {} links", self.layout.edges.len())),
            )
            .child(
                div()
                    .id("graph-reset")
                    .debug_selector(|| "graph-reset".into())
                    .flex_none()
                    .cursor(CursorStyle::PointingHand)
                    .text_color(fill(p.muted))
                    .hover(move |d| d.text_color(fill(p.text)))
                    .child("Reset view")
                    .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
            )
            .into_any_element()
    }
}

impl Render for GraphView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx
            .try_global::<Look>()
            .map_or_else(Skin::default, Look::skin);
        self.refresh(cx);
        let empty = match (
            self.layout.nodes.is_empty(),
            &self.scanning,
            &self.arranging,
        ) {
            (true, Some(_), _) => Some("Reading links..."),
            (true, None, None) => Some("No notes match."),
            _ => None,
        };
        let hovered = self
            .hover
            .and_then(|h| self.layout.nodes.get(h))
            .map(|n| n.path.clone());
        let (prep, paint) = (cx.entity(), cx.entity());
        let area = div()
            .id("graph-canvas")
            .debug_selector(|| "graph-canvas".into())
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds, _, cx| prep.update(cx, |this, cx| this.set_viewport(bounds, cx)),
                    move |bounds, (), window, cx| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            paint.read(cx).paint_edges(bounds.origin, p, window);
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(self.node_els(p, cx))
            .when_some(empty, |d, text| {
                d.child(
                    div()
                        .debug_selector(move || text.into())
                        .p(px(BAR_GAP))
                        .text_color(fill(p.muted))
                        .child(text),
                )
            })
            .when_some(hovered, |d, path| {
                d.child(
                    div()
                        .absolute()
                        .left(px(BAR_GAP))
                        .bottom(px(BAR_GAP / 2.0))
                        .bg(fill(p.page))
                        .font_weight(MEDIUM)
                        .child(path),
                )
            });
        v_flex()
            .size_full()
            .bg(fill(p.page))
            .map(|d| crate::frame::round_page(d, cx))
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui_size))
            .text_color(fill(p.text))
            .child(self.bar(p, cx))
            .child(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    fn links(e: &[(&str, &str)]) -> Vec<(String, String)> {
        e.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn names(g: &GraphLayout) -> Vec<&str> {
        g.nodes.iter().map(|n| n.path.as_ref()).collect()
    }

    fn assert_spread(g: &GraphLayout) {
        for (i, a) in g.nodes.iter().enumerate() {
            assert!(a.x.is_finite() && a.y.is_finite(), "{a:?}");
            for b in &g.nodes[i + 1..] {
                let d = (a.x - b.x).hypot(a.y - b.y);
                assert!(d > 10.0, "{} and {} are {d} apart", a.path, b.path);
            }
        }
    }

    fn open_graph(
        cx: &mut gpui_kit::TestAppContext,
    ) -> (Entity<GraphView>, &mut gpui_kit::VisualTestContext) {
        let d = crate::workspace::wiring_tests::dir_vault(&[("A.md", ""), ("B.md", "")], cx);
        let (view, cx) = cx.add_window_view(|window, cx| GraphView::new(d.vault, window, cx));
        for _ in 0..3 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        assert_eq!(view.read_with(cx, |v, _| v.layout.nodes.len()), 2);
        (view, cx)
    }

    fn graph_clicks(
        view: &Entity<GraphView>,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> std::rc::Rc<std::cell::RefCell<Vec<GraphViewEvent>>> {
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(view, move |_, event: &GraphViewEvent, _| {
                log.borrow_mut().push(event.clone())
            })
            .detach();
        });
        opened
    }

    #[gpui_kit::test]
    fn graph_clicks_open_the_note_that_was_drawn(cx: &mut gpui_kit::TestAppContext) {
        let (view, cx) = open_graph(cx);
        let opened = graph_clicks(&view, cx);
        let at = cx.debug_bounds("graph-node-1").unwrap().center();
        cx.simulate_mouse_down(at, MouseButton::Left, gpui_kit::Modifiers::none());
        view.update(cx, |v, _| v.layout.nodes.swap(0, 1));
        cx.simulate_mouse_up(at, MouseButton::Left, gpui_kit::Modifiers::none());
        assert_eq!(*opened.borrow(), [GraphViewEvent::OpenNote("B.md".into())]);
    }

    #[gpui_kit::test]
    fn graph_hover_ignores_a_removed_note(cx: &mut gpui_kit::TestAppContext) {
        let (view, cx) = open_graph(cx);
        view.update(cx, |v, cx| {
            let kept = v.layout.nodes[1].path.clone();
            let removed = v.layout.nodes.remove(0).path;
            v.set_hover(&removed, true, cx);
            assert!(v.hover.is_none());
            v.set_hover(&kept, true, cx);
            v.set_hover(&removed, false, cx);
            assert_eq!(v.hover, Some(0));
        });
    }

    #[gpui_kit::test]
    fn a_graph_dot_keeps_its_click_when_its_index_changes(cx: &mut gpui_kit::TestAppContext) {
        let (view, cx) = open_graph(cx);
        let opened = graph_clicks(&view, cx);
        let at = cx.debug_bounds("graph-node-1").unwrap().center();
        cx.simulate_mouse_down(at, MouseButton::Left, gpui_kit::Modifiers::none());
        view.update(cx, |v, cx| {
            v.layout.nodes.remove(0);
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(at, cx.debug_bounds("graph-node-0").unwrap().center());
        cx.simulate_mouse_up(at, MouseButton::Left, gpui_kit::Modifiers::none());
        assert_eq!(*opened.borrow(), [GraphViewEvent::OpenNote("B.md".into())]);
    }

    #[gpui_kit::test]
    fn an_empty_graph_waits_for_layout_before_saying_no_match(cx: &mut gpui_kit::TestAppContext) {
        let (view, cx) = open_graph(cx);
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.layout = GraphLayout::default();
                v.lay_out(false, cx);
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("No notes match.").is_none());
    }

    #[gpui_kit::test]
    fn graph_typing_waits_for_the_last_key_before_layout(cx: &mut gpui_kit::TestAppContext) {
        let (view, cx) = open_graph(cx);
        let at = cx.debug_bounds("graph-filter").unwrap().center();
        cx.simulate_click(at, gpui_kit::Modifiers::none());
        for key in ["b", "."] {
            cx.simulate_input(key);
            cx.executor().advance_clock(crate::finder::SEARCH_PAUSE / 2);
            cx.run_until_parked();
            assert_eq!(view.read_with(cx, |v, _| v.layout.nodes.len()), 2);
        }
        cx.executor().advance_clock(crate::finder::SEARCH_PAUSE);
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!(names(&v.layout), ["B.md"]));
    }

    #[gpui_kit::test]
    fn only_the_latest_graph_filter_updates_the_view_after_input(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let d = crate::workspace::wiring_tests::dir_vault(&[], cx);
        let view =
            d.w.update(cx, |_, window, cx| {
                let view = cx.new(|cx| GraphView::new(d.vault.clone(), window, cx));
                view.update(cx, |v, cx| {
                    v.links = Links {
                        notes: (0..5_000).map(|i| format!("Projects/{i}.md")).collect(),
                        ..Default::default()
                    }
                    .into();
                    v.filter
                        .update(cx, |input, cx| input.set_value("proj", window, cx));
                    v.lay_out(false, cx);
                    assert!(v.layout.nodes.is_empty(), "input must not run layout");
                });
                view
            })
            .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert_eq!(v.layout.matched, 5_000);
            assert_eq!(v.layout.nodes.len(), NODE_CAP);
        });
        d.w.update(cx, |_, window, cx| {
            let filter = view.read(cx).filter.clone();
            filter.update(cx, |input, cx| input.set_value("projects/2", window, cx));
            view.update(cx, |v, cx| v.lay_out(false, cx));
            filter.update(cx, |input, cx| {
                input.set_value("projects/22.md", window, cx)
            });
            view.update(cx, |v, cx| v.lay_out(false, cx));
        })
        .unwrap();
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert_eq!(v.layout.matched, 1);
            assert_eq!(names(&v.layout), ["Projects/22.md"]);
        });
    }

    #[test]
    fn a_cancelled_layout_stops_between_passes() {
        let checks = std::cell::Cell::new(0);
        let mut nodes = [node("A.md"), node("B.md")];
        settle(&mut nodes, &[], || {
            checks.set(checks.get() + 1);
            checks.get() >= 2
        });
        assert_eq!(checks.get(), 2);
    }

    #[test]
    fn build_graph_links_nodes_once_and_counts_degrees() {
        let g = build_graph(
            &paths(&["a.md", "b.md", "c.md"]),
            &links(&[
                ("a.md", "b.md"),
                ("b.md", "a.md"),
                ("a.md", "a.md"),
                ("a.md", "gone.md"),
                ("c.md", "a.md"),
            ]),
            "",
            10,
            || false,
        );
        assert_eq!(names(&g), ["a.md", "b.md", "c.md"]);
        assert_eq!(g.nodes[0].label, "a");
        assert_eq!(
            g.nodes.iter().map(|n| n.degree).collect::<Vec<_>>(),
            [2, 1, 1]
        );
        assert_eq!(
            g.edges,
            [GraphEdge { from: 0, to: 1 }, GraphEdge { from: 2, to: 0 }]
        );
        assert_spread(&g);
    }

    #[test]
    fn build_graph_is_deterministic_for_any_input_order() {
        let p: Vec<String> = (0..40).map(|i| format!("n{i:02}.md")).collect();
        let e: Vec<(String, String)> = (1..40).map(|i| (p[i].clone(), p[i / 3].clone())).collect();
        let g = build_graph(&p, &e, "", 300, || false);
        assert_eq!(g, build_graph(&p, &e, "", 300, || false));
        let (mut rp, mut re) = (p.clone(), e.clone());
        rp.reverse();
        re.reverse();
        assert_eq!(g, build_graph(&rp, &re, "", 300, || false));
        assert_spread(&g);
    }

    #[test]
    fn build_graph_stays_finite_and_apart_at_the_cap_and_for_loose_nodes() {
        let p: Vec<String> = (0..300).map(|i| format!("n{i:03}.md")).collect();
        let hub: Vec<(String, String)> = (1..200).map(|i| (p[i].clone(), p[0].clone())).collect();
        let g = build_graph(&p, &hub, "", 300, || false);
        assert_eq!(g.nodes.len(), 300);
        assert_spread(&g);
        let far = g.nodes.iter().map(|n| n.x.hypot(n.y)).fold(0.0, f32::max);
        assert!(far < 6000.0, "{far}");
    }

    #[test]
    fn build_graph_filters_by_path_ignoring_case() {
        let p = paths(&["Projects/a.md", "projects/b.md", "Daily/c.md"]);
        let e = links(&[("Projects/a.md", "Daily/c.md")]);
        let g = build_graph(&p, &e, "PROJECTS/", 300, || false);
        assert_eq!(names(&g), ["Projects/a.md", "projects/b.md"]);
        assert!(g.edges.is_empty());
        assert!(build_graph(&p, &e, "zzz", 300, || false).nodes.is_empty());
    }

    #[test]
    fn build_graph_caps_to_the_most_linked_notes() {
        let p = paths(&["a.md", "b.md", "c.md", "d.md"]);
        let e = links(&[("d.md", "c.md"), ("b.md", "c.md"), ("d.md", "b.md")]);
        let g = build_graph(&p, &e, "", 3, || false);
        assert_eq!(names(&g), ["b.md", "c.md", "d.md"]);
        assert_eq!(g.edges.len(), 3);
        assert!(build_graph(&p, &e, "", 0, || false).nodes.is_empty());
    }

    #[test]
    fn local_graph_puts_the_neighbors_once_around_the_center() {
        let g = local_graph(
            "c.md",
            &paths(&["a.md", "b.md", "c.md", "a.md"]),
            &paths(&["b.md", "d.md", "c.md"]),
        );
        assert_eq!(names(&g), ["c.md", "a.md", "b.md", "d.md"]);
        assert_eq!((g.nodes[0].x, g.nodes[0].y), (0.0, 0.0));
        assert_eq!(g.nodes[0].degree, 3);
        assert_eq!(
            g.edges,
            [
                GraphEdge { from: 1, to: 0 },
                GraphEdge { from: 2, to: 0 },
                GraphEdge { from: 0, to: 3 },
            ]
        );
        for n in &g.nodes[1..] {
            assert!((n.x.hypot(n.y) - LOCAL_RADIUS).abs() < 0.01, "{n:?}");
            assert_eq!(n.degree, 1);
        }
        assert_spread(&g);
        assert_eq!(local_graph("c.md", &[], &[]).nodes.len(), 1);
    }

    #[gpui_kit::test]
    fn a_change_during_a_graph_scan_waits_for_its_end(cx: &mut gpui_kit::TestAppContext) {
        let (view, cx) = open_graph(cx);
        let vault = view.read_with(cx, |v, _| v.vault.clone());
        let save = |text: &str, cx: &mut gpui_kit::VisualTestContext| {
            vault.update(cx, |v, cx| {
                v.took_save("A.md", text.into());
                cx.notify();
            });
        };
        view.update(cx, |v, cx| {
            v.key = None;
            v.refresh(cx);
            assert!(v.scanning.is_some());
        });
        let first = view.read_with(cx, |v, _| v.key);
        save("[[B]]", cx);
        view.update(cx, |v, cx| {
            v.refresh(cx);
            assert_eq!(v.key, first);
        });
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert_ne!(v.key, first);
            assert_eq!(v.links.edges.len(), 1);
        });
    }

    #[test]
    fn a_graph_scan_reads_whole_notes_and_reads_again_only_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        write("a.md", &format!("{}\n[[b]]\n", "word ".repeat(20_000)));
        write("b.md", "[[c]]");
        write("c.md", "");
        let files: Paths = ["a.md", "b.md", "c.md", "gone.md"].iter().collect();
        let none = HashMap::new();
        let mut first = scan(&root, &files, &none, &Links::default());
        assert_eq!(first.edges, links(&[("a.md", "b.md"), ("b.md", "c.md")]));

        first.read.get_mut("a.md").unwrap().1 = vec!["c".into()];
        write("b.md", "[[a]] now");
        let next = scan(&root, &files, &none, &first);
        assert_eq!(next.edges, links(&[("a.md", "c.md"), ("b.md", "a.md")]));

        let open = HashMap::from([("b.md".to_string(), SharedString::from("no link"))]);
        let last = scan(&root, &files, &open, &next);
        assert_eq!(last.edges, links(&[("a.md", "c.md")]));
    }
}
