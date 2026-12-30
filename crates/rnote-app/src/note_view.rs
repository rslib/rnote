//! The page of a pane: the folder path, the title and the note's editor in the text
//! column, the notes that link to it after the text, and the start page of a pane
//! with no note.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::input::{Escape, IndentInline, Input, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Entity, MouseButton, SharedString, Window, div, px};
use rnote_core::{PropNode, PropScalar, PropStep, scalar_from_input};

use crate::editor::{Decor, EditorStyle};
use crate::sidebar::{recent, tree};
use crate::style::{
    AGENT_DOT, BACK_BOTTOM, BACK_GAP, BACK_MAX, BACK_TITLE_W, BACK_TOP, BODY_LINE, CRUMB_GAP,
    MEDIUM, PAGE_TOP, PARA_GAP, Page, START_TOP, TITLE_GAP, TITLE_LINE,
};
use crate::theme::{Look, Skin, fill, tint};
use crate::vault::{NoteBody, PropOp};

/// What a note with bytes that are not valid UTF-8 shows above its text.
pub const LOSSY: &str = "This note is not valid UTF-8, so rnote opens it read-only.";

/// Room right of the text column, so the caret at a line end is not cut off.
const EDITOR_SLACK: f32 = 24.0;

/// True when the note's first line (after any YAML front matter) is an H1 with
/// the note's title, so the page shows that line as the title and no second one above it.
pub fn starts_with_title(text: &str, title: &str) -> bool {
    let body = rnote_core::strip_front_matter(text);
    let first = body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    first.strip_prefix("# ").is_some_and(|h| h.trim() == title)
}

/// The folders above the title, each as its name and its full folder path.
fn crumb(path: &str) -> Vec<(String, String)> {
    match path.rsplit_once('/') {
        Some((dir, _)) => tree::folders_to(dir)
            .map(|f| (tree::file_name(f).to_string(), f.to_string()))
            .collect(),
        None => Vec::new(),
    }
}

/// The most characters of a linking line that a backlink row keeps; the row cuts
/// the rest to its width.
pub const LINE_MAX: usize = 240;

/// One note that links to the open note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlink {
    pub path: String,
    pub title: String,
    /// The line that holds the link.
    pub line: String,
}

/// The trimmed line of `text` that holds byte `at`.
pub fn line_at(text: &str, at: usize) -> &str {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    text[start..end].trim()
}

/// A source line as it reads: no list, task, quote or heading mark in front and each
/// `[[target|alias]]` as its shown text.
pub fn plain(line: &str) -> String {
    let mut s = line.trim_start();
    for mark in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ ", "> "] {
        if let Some(rest) = s.strip_prefix(mark) {
            s = rest;
            break;
        }
    }
    let s = s.trim_start_matches('#').trim_start();
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find("[[") {
        let Some(close) = rest[open..].find("]]").map(|i| open + i) else {
            break;
        };
        let before = &rest[..open];
        out.push_str(before.strip_suffix('!').unwrap_or(before));
        let inner = &rest[open + 2..close];
        out.push_str(rnote_core::split_alias(inner).map_or(inner, |(_, alias)| alias));
        rest = &rest[close + 2..];
    }
    out.push_str(rest);
    out
}

/// `s` with at most `max` characters, the last one an ellipsis when it was longer.
pub fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// The notes of a `backlinks` reply as (path, byte of the link), each note once
/// at its first link, in reply order.
pub fn sources(rows: impl IntoIterator<Item = (String, usize)>) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for (p, at) in rows {
        if !out.iter().any(|(q, _)| *q == p) {
            out.push((p, at));
        }
    }
    out
}

use crate::peek::{LIST_PEEK, PeekFn};

/// Opens a note from a list: the path, and true to open it in a split.
pub type OpenNote = Rc<dyn Fn(&str, bool, &mut App)>;

/// Shows a folder in the sidebar's tree: the folder's path.
pub type RevealFolder = Rc<dyn Fn(&str, &mut App)>;

/// Callback invoked from the note header (start or cancel inline title rename).
pub type TitleAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the title slot above the note shows.
#[derive(Clone)]
pub enum TitleHead {
    /// Static title; clicking it starts inline rename.
    Static(String, TitleAction),
    /// Active inline rename input; Escape cancels, Enter/Blur commits.
    Editing(Entity<InputState>, TitleAction),
}

/// What a new property in the strip holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKind {
    Text,
    List,
    Object,
}

/// The input row that is open in the strip.
#[derive(Clone)]
pub enum PropEditView {
    /// The value of the scalar at `path`, which read `current` when the edit began.
    Value {
        path: Vec<PropStep>,
        current: String,
        input: Entity<InputState>,
    },
    /// A new entry in the map at `parent` (the root map when empty).
    Entry {
        parent: Vec<PropStep>,
        key: Entity<InputState>,
        val: Entity<InputState>,
        kind: AddKind,
    },
    /// A new item at the end of the list at `list`.
    Item {
        list: Vec<PropStep>,
        input: Entity<InputState>,
    },
}

impl PropEditView {
    /// The inputs of the row, the first one takes the focus.
    pub fn inputs(&self) -> Vec<&Entity<InputState>> {
        match self {
            PropEditView::Value { input, .. } | PropEditView::Item { input, .. } => vec![input],
            PropEditView::Entry { key, val, .. } => vec![key, val],
        }
    }

    /// The op that the typed text makes, or None when there is nothing to write.
    pub fn op(&self, cx: &App) -> Option<PropOp> {
        let typed = |i: &Entity<InputState>| i.read(cx).value().to_string();
        match self {
            PropEditView::Value {
                path,
                current,
                input,
            } => value_op(path, current, &typed(input)),
            PropEditView::Entry {
                parent,
                key,
                val,
                kind,
            } => entry_op(parent, &typed(key), *kind, &typed(val)),
            PropEditView::Item { list, input } => item_op(list, &typed(input)),
        }
    }
}

/// What a click in the strip asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropIntent {
    Edit(Vec<PropStep>, String),
    AddEntry(Vec<PropStep>),
    AddItem(Vec<PropStep>),
    Kind(AddKind),
    /// Tab in the name input of a new entry.
    Tab,
    /// Commits the open add row (e.g. clicking the `Add` button).
    Commit,
    Toggle(Vec<PropStep>),
    Apply(PropOp),
}

/// Runs what a click in the strip asks for.
pub type PropAction = Rc<dyn Fn(PropIntent, &mut Window, &mut App)>;

/// The properties strip of a note and how it edits.
#[derive(Clone)]
pub struct PropsStrip {
    pub props: Rc<[(String, PropNode)]>,
    /// Paths of the maps and lists that the user folded.
    pub collapsed: Rc<HashSet<Vec<PropStep>>>,
    pub editing: Option<PropEditView>,
    pub act: PropAction,
    pub cancel: TitleAction,
    /// Shows the raw YAML in the editor instead of the strip.
    pub raw: TitleAction,
}

/// The op that typing `typed` over the scalar at `path` makes, or None when the
/// text did not change. Empty text removes the value.
pub fn value_op(path: &[PropStep], current: &str, typed: &str) -> Option<PropOp> {
    let typed = typed.trim();
    if typed == current.trim() {
        return None;
    }
    Some(if typed.is_empty() {
        PropOp::Remove(path.to_vec())
    } else {
        PropOp::Set(path.to_vec(), PropNode::Scalar(scalar_from_input(typed)))
    })
}

/// The op that a new entry row makes, or None when it has no name.
pub fn entry_op(parent: &[PropStep], name: &str, kind: AddKind, value: &str) -> Option<PropOp> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let node = match kind {
        AddKind::Text => PropNode::Scalar(scalar_from_input(value)),
        AddKind::List => PropNode::List(
            value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| PropNode::Scalar(scalar_from_input(s)))
                .collect(),
        ),
        AddKind::Object => PropNode::Map(Vec::new()),
    };
    Some(PropOp::AddEntry(parent.to_vec(), name.to_string(), node))
}

/// The op that a new list item makes, or None when the text is empty.
pub fn item_op(list: &[PropStep], typed: &str) -> Option<PropOp> {
    let typed = typed.trim();
    (!typed.is_empty())
        .then(|| PropOp::PushItem(list.to_vec(), PropNode::Scalar(scalar_from_input(typed))))
}

/// True when every item is a scalar, so the list reads inline on one row.
pub fn is_flat_list(items: &[PropNode]) -> bool {
    items.iter().all(|i| matches!(i, PropNode::Scalar(_)))
}

/// What the page shows for the note's YAML front matter. The YAML is in the editor
/// or in the strip, never in both.
#[derive(Clone)]
pub enum PropsHead {
    /// No front matter to show: a plain note stays clean.
    Hidden,
    /// The editor keeps the raw YAML visible for repair.
    Error(&'static str),
    Strip(PropsStrip),
    /// The raw YAML is in the editor; the link folds it back into the strip.
    Folded(TitleAction),
}

/// The part above the note's first line: the folder path, then the title unless the
/// note starts with it as an H1, then a compact properties strip when YAML front
/// matter is present. A click on a folder reveals it in the tree; a click on the
/// title renames the note inline.
pub fn head(
    path: &str,
    title: Option<TitleHead>,
    props: PropsHead,
    p: Skin,
    reveal: RevealFolder,
) -> Decor {
    let crumb = crumb(path);
    Rc::new(move |_, cx| {
        let style = EditorStyle::new(cx.global::<Look>());
        let (face, size) = (style.heads[0].clone(), style.title_size);
        v_flex()
            .w_full()
            .pt(px(PAGE_TOP))
            .child(
                h_flex()
                    .h(px(p.sizes.ui_size * BODY_LINE))
                    .text_size(px(p.sizes.ui_size))
                    .text_color(fill(p.muted))
                    .children(crumb.iter().enumerate().flat_map(|(i, (name, folder))| {
                        let reveal = reveal.clone();
                        let folder = folder.clone();
                        let selector = format!("crumb-{name}");
                        let segment = div()
                            .id(("crumb", i))
                            .debug_selector(|| selector)
                            .flex_none()
                            .cursor_pointer()
                            .block_mouse_except_scroll()
                            .hover(|d| d.text_color(fill(p.text)).underline())
                            .child(name.clone())
                            .on_click(move |_, _, cx| reveal(&folder, cx))
                            .into_any_element();
                        let divider =
                            (i > 0).then(|| div().flex_none().child(" / ").into_any_element());
                        divider.into_iter().chain(Some(segment))
                    })),
            )
            .child(div().h(px(CRUMB_GAP)))
            .when_some(title.clone(), |d, head_title| {
                let el = match head_title {
                    TitleHead::Static(t, on_rename) => div()
                        .id("note-title")
                        .cursor_text()
                        .block_mouse_except_scroll()
                        .font_family(face.family)
                        .text_size(size)
                        .line_height(size * TITLE_LINE)
                        .font_weight(face.weight)
                        .when(face.is_italic, |d| d.italic())
                        .text_color(face.color)
                        .child(t)
                        .on_click(move |_, window, cx| on_rename(window, cx))
                        .into_any_element(),
                    TitleHead::Editing(input, on_cancel) => div()
                        .id("note-title-edit")
                        .w_full()
                        .block_mouse_except_scroll()
                        .border_b_1()
                        .border_color(fill(p.line))
                        .on_action(move |_: &Escape, window, cx| on_cancel(window, cx))
                        .child(Styled::h(
                            Input::new(&input)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .p_0()
                                .font_family(face.family)
                                .text_size(size)
                                .line_height(size * TITLE_LINE)
                                .font_weight(face.weight)
                                .when(face.is_italic, |d| d.italic())
                                .text_color(face.color)
                                .w_full(),
                            size * TITLE_LINE,
                        ))
                        .into_any_element(),
                };
                d.child(el).child(div().h(px(TITLE_GAP)))
            })
            .when_some(
                match &props {
                    PropsHead::Hidden => None,
                    PropsHead::Error(reason) => Some(
                        div()
                            .mb(px(TITLE_GAP))
                            .text_size(px(p.sizes.small()))
                            .text_color(fill(p.muted))
                            .child(*reason)
                            .into_any_element(),
                    ),
                    PropsHead::Strip(strip) => Some(properties_strip(strip, p)),
                    PropsHead::Folded(fold) => Some(properties_link(fold.clone(), p)),
                },
                |d, el| d.child(el),
            )
            .into_any_element()
    })
}

/// The path to the item of a list that the note is zoomed in to: the note, the items above it and
/// the item itself. A click shows that part.
pub fn zoom_head(
    note: SharedString,
    path: Vec<(usize, SharedString)>,
    p: Skin,
    go: impl Fn(Option<usize>, &mut App) + Clone + 'static,
) -> Decor {
    let steps: Vec<_> = std::iter::once((None, note))
        .chain(path.into_iter().map(|(line, words)| (Some(line), words)))
        .collect();
    Rc::new(move |_, _| {
        let last = steps.len() - 1;
        let step = |(i, (to, words)): (usize, &(Option<usize>, SharedString))| {
            let (to, go) = (*to, go.clone());
            let name = div()
                .id(("zoom-step", i))
                .debug_selector(move || format!("zoom-step-{i}"))
                .min_w_0()
                .truncate()
                .child(words.clone());
            let name = if i == last {
                name.text_color(fill(p.text))
            } else {
                name.cursor_pointer()
                    .block_mouse_except_scroll()
                    .hover(|d| d.text_color(fill(p.text)).underline())
                    .on_click(move |_, _, cx| go(to, cx))
            };
            let divider = (i > 0).then(|| div().flex_none().child("/").into_any_element());
            divider.into_iter().chain(Some(name.into_any_element()))
        };
        v_flex()
            .w_full()
            .pt(px(PAGE_TOP))
            .child(
                h_flex()
                    .h(px(p.sizes.ui_size * BODY_LINE))
                    .gap(px(6.))
                    .text_size(px(p.sizes.ui_size))
                    .text_color(fill(p.muted))
                    .children(steps.iter().enumerate().flat_map(step)),
            )
            .child(div().h(px(CRUMB_GAP)))
            .into_any_element()
    })
}

/// The link above raw YAML that folds it back into the properties strip.
fn properties_link(fold: TitleAction, p: Skin) -> AnyElement {
    div()
        .id("note-properties-fold")
        .mb(px(TITLE_GAP))
        .text_size(px(p.sizes.small()))
        .text_color(fill(p.muted))
        .cursor_pointer()
        .block_mouse_except_scroll()
        .hover(|d| d.text_color(fill(p.text)))
        .child("Properties")
        .on_click(move |_, window, cx| fold(window, cx))
        .into_any_element()
}

/// The deepest level of nested maps and lists that the strip draws open.
const MAX_DEPTH: usize = 6;
/// The width of the name column of a property row.
const KEY_W: f32 = 92.0;
/// Space left of the rows of a nested map or list.
const NEST_PAD: f32 = 14.0;

fn is_tag_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "tags" | "tag" | "labels" | "label"
    )
}

fn child_path(path: &[PropStep], step: PropStep) -> Vec<PropStep> {
    let mut out = path.to_vec();
    out.push(step);
    out
}

fn path_id(prefix: &str, path: &[PropStep]) -> SharedString {
    let mut id = prefix.to_string();
    for step in path {
        match step {
            PropStep::Key(k) => id.push_str(&format!("/k{}:{k}", k.len())),
            PropStep::Index(i) => id.push_str(&format!("/i{i}")),
        }
    }
    id.into()
}

/// The rows of the properties strip: one per node, nested maps and lists indented
/// under a left hairline.
struct Rows<'a> {
    strip: &'a PropsStrip,
    p: Skin,
}

impl Rows<'_> {
    fn node(
        &self,
        label: String,
        path: Vec<PropStep>,
        node: &PropNode,
        depth: usize,
    ) -> AnyElement {
        match node {
            PropNode::Scalar(s) => self.scalar_row(label, path, s),
            PropNode::List(items) if is_flat_list(items) => self.flat_list_row(label, path, items),
            PropNode::List(_) | PropNode::Map(_) => self.branch_row(label, path, node, depth),
        }
    }

    fn name(&self, label: String) -> AnyElement {
        div()
            .flex_none()
            .w(px(KEY_W))
            .truncate()
            .text_color(fill(self.p.muted))
            .child(label)
            .into_any_element()
    }

    fn quiet(&self, id: SharedString, text: &str, intent: PropIntent) -> AnyElement {
        let (act, p) = (self.strip.act.clone(), self.p);
        div()
            .id(id)
            .flex_none()
            .text_color(fill(p.muted))
            .cursor_pointer()
            .hover(|d| d.text_color(fill(p.text)))
            .child(text.to_string())
            .on_click(move |_, window, cx| act(intent.clone(), window, cx))
            .into_any_element()
    }

    fn remove(&self, path: &[PropStep]) -> AnyElement {
        self.quiet(
            path_id("prop-rm", path),
            "\u{d7}",
            PropIntent::Apply(PropOp::Remove(path.to_vec())),
        )
    }

    fn bare_input(&self, input: &Entity<InputState>) -> AnyElement {
        Styled::h(
            Input::new(input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .p_0()
                .text_size(px(self.p.sizes.small()))
                .text_color(fill(self.p.text))
                .w_full(),
            px(self.p.sizes.small() * BODY_LINE),
        )
        .into_any_element()
    }

    /// A borderless input that closes on Escape; `width` None fills the row.
    fn input(&self, input: &Entity<InputState>, width: Option<f32>) -> AnyElement {
        let cancel = self.strip.cancel.clone();
        let cell = match width {
            Some(w) => div().flex_none().w(px(w)),
            None => div().flex_1().min_w_0(),
        };
        cell.on_action(move |_: &Escape, window, cx| cancel(window, cx))
            .child(self.bare_input(input))
            .into_any_element()
    }

    fn scalar_row(&self, label: String, path: Vec<PropStep>, s: &PropScalar) -> AnyElement {
        let p = self.p;
        let editing = match &self.strip.editing {
            Some(PropEditView::Value {
                path: ep, input, ..
            }) if *ep == path => Some(input),
            _ => None,
        };
        let cell = if let Some(input) = editing {
            self.input(input, None)
        } else if let PropScalar::Bool(b) = s {
            let act = self.strip.act.clone();
            let toggled = PropOp::Set(path.clone(), PropNode::Scalar(PropScalar::Bool(!b)));
            h_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .id(path_id("prop-bool", &path))
                        .flex_none()
                        .text_color(fill(p.text))
                        .cursor_pointer()
                        .hover(|d| d.underline())
                        .child(b.to_string())
                        .on_click(move |_, window, cx| {
                            act(PropIntent::Apply(toggled.clone()), window, cx)
                        }),
                )
                .into_any_element()
        } else {
            let act = self.strip.act.clone();
            let current = s.to_text();
            let (text, color) = if matches!(s, PropScalar::Null) {
                ("\u{2014}".to_string(), p.muted)
            } else {
                (current.clone(), p.text)
            };
            let edit_path = path.clone();
            div()
                .id(path_id("prop-val", &path))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(fill(color))
                .cursor_text()
                .child(text)
                .on_click(move |_, window, cx| {
                    act(
                        PropIntent::Edit(edit_path.clone(), current.clone()),
                        window,
                        cx,
                    )
                })
                .into_any_element()
        };
        h_flex()
            .w_full()
            .items_start()
            .gap(px(12.0))
            .child(self.name(label))
            .child(cell)
            .child(self.remove(&path))
            .into_any_element()
    }

    fn flat_list_row(&self, label: String, path: Vec<PropStep>, items: &[PropNode]) -> AnyElement {
        let p = self.p;
        let tags = path.len() == 1 && matches!(&path[0], PropStep::Key(k) if is_tag_key(k));
        let adding = match &self.strip.editing {
            Some(PropEditView::Item { list, input }) if *list == path => Some(input),
            _ => None,
        };
        let shown = items.iter().enumerate().map(|(i, item)| {
            let at = child_path(&path, PropStep::Index(i));
            let text = match item {
                PropNode::Scalar(PropScalar::Null) => "\u{2014}".to_string(),
                PropNode::Scalar(s) if tags => {
                    format!("#{}", s.to_text().trim_start_matches('#'))
                }
                PropNode::Scalar(s) => s.to_text(),
                _ => String::new(),
            };
            let (color, rm) = (if tags { p.muted } else { p.text }, self.remove(&at));
            h_flex()
                .flex_none()
                .gap(px(2.0))
                .child(div().text_color(fill(color)).child(text))
                .child(rm)
        });
        let tail = match adding {
            Some(input) => self.input(input, Some(120.0)),
            None => self.quiet(
                path_id("prop-push", &path),
                "+",
                PropIntent::AddItem(path.clone()),
            ),
        };
        h_flex()
            .w_full()
            .items_start()
            .gap(px(12.0))
            .child(self.name(label))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(10.0))
                    .gap_y(px(2.0))
                    .children(shown)
                    .child(tail),
            )
            .child(self.remove(&path))
            .into_any_element()
    }

    fn branch_row(
        &self,
        label: String,
        path: Vec<PropStep>,
        node: &PropNode,
        depth: usize,
    ) -> AnyElement {
        let p = self.p;
        let (count, open, close) = match node {
            PropNode::Map(e) => (e.len(), '{', '}'),
            PropNode::List(i) => (i.len(), '[', ']'),
            PropNode::Scalar(_) => return div().into_any_element(),
        };
        let collapsed = self.strip.collapsed.contains(&path);
        let arrow = if collapsed { '\u{25b8}' } else { '\u{25be}' };
        let act = self.strip.act.clone();
        let toggle_path = path.clone();
        let head = h_flex()
            .w_full()
            .items_start()
            .gap(px(12.0))
            .child(
                div()
                    .id(path_id("prop-fold", &path))
                    .flex_none()
                    .w(px(KEY_W))
                    .truncate()
                    .text_color(fill(p.muted))
                    .cursor_pointer()
                    .hover(|d| d.text_color(fill(p.text)))
                    .child(format!("{arrow} {label}"))
                    .on_click(move |_, window, cx| {
                        act(PropIntent::Toggle(toggle_path.clone()), window, cx)
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(fill(p.muted))
                    .when(collapsed, |d| d.child(format!("{open}{count}{close}"))),
            )
            .child(self.remove(&path));
        let body = (!collapsed).then(|| {
            let rows: Vec<AnyElement> = match node {
                PropNode::Map(entries) => entries
                    .iter()
                    .map(|(k, c)| {
                        let at = child_path(&path, PropStep::Key(k.clone()));
                        self.node(k.clone(), at, c, depth + 1)
                    })
                    .collect(),
                PropNode::List(items) => items
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let at = child_path(&path, PropStep::Index(i));
                        self.node(format!("[{i}]"), at, c, depth + 1)
                    })
                    .collect(),
                PropNode::Scalar(_) => Vec::new(),
            };
            let tail = match node {
                PropNode::Map(_) => self.entry_tail(&path),
                _ => self.item_tail(&path),
            };
            let mut box_el = v_flex().w_full().gap(px(4.0));
            if depth < MAX_DEPTH {
                box_el = box_el
                    .pl(px(NEST_PAD))
                    .border_l_1()
                    .border_color(fill(p.line));
                v_flex()
                    .w_full()
                    .pl(px(4.0))
                    .child(box_el.children(rows).child(tail))
            } else {
                box_el.children(rows).child(tail)
            }
        });
        v_flex()
            .w_full()
            .gap(px(4.0))
            .child(head)
            .children(body)
            .into_any_element()
    }

    /// The end of a map: the new entry row when it is open here, else `+ Add`.
    fn entry_tail(&self, path: &[PropStep]) -> AnyElement {
        match &self.strip.editing {
            Some(PropEditView::Entry {
                parent,
                key,
                val,
                kind,
            }) if parent == path => self.add_row(key, val, *kind),
            _ => self.quiet(
                path_id("prop-add", path),
                "+ Add",
                PropIntent::AddEntry(path.to_vec()),
            ),
        }
    }

    /// The end of a list of maps and lists: the item input when it is open, else
    /// the buttons that add an item.
    fn item_tail(&self, path: &[PropStep]) -> AnyElement {
        match &self.strip.editing {
            Some(PropEditView::Item { list, input }) if list == path => self.input(input, None),
            _ => h_flex()
                .gap(px(10.0))
                .child(self.quiet(
                    path_id("prop-add-text", path),
                    "+ Text",
                    PropIntent::AddItem(path.to_vec()),
                ))
                .child(self.quiet(
                    path_id("prop-add-obj", path),
                    "+ Object",
                    PropIntent::Apply(PropOp::PushItem(path.to_vec(), PropNode::Map(Vec::new()))),
                ))
                .into_any_element(),
        }
    }

    /// The row of a new entry: the name under the name column, then the type
    /// switcher and, for text, the value.
    fn add_row(
        &self,
        key: &Entity<InputState>,
        val: &Entity<InputState>,
        kind: AddKind,
    ) -> AnyElement {
        let p = self.p;
        let cancel = self.strip.cancel.clone();
        let tab = self.strip.act.clone();
        let kinds = [
            (AddKind::Text, "Text"),
            (AddKind::List, "List"),
            (AddKind::Object, "Object"),
        ]
        .map(|(k, text)| {
            let act = self.strip.act.clone();
            div()
                .id(text)
                .flex_none()
                .text_color(fill(if k == kind { p.text } else { p.muted }))
                .cursor_pointer()
                .hover(|d| d.text_color(fill(p.text)))
                .child(text)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    act(PropIntent::Kind(k), window, cx);
                    cx.stop_propagation();
                })
        });
        let commit = self.strip.act.clone();
        h_flex()
            .w_full()
            .items_center()
            .gap(px(12.0))
            .on_action(move |_: &Escape, window, cx| cancel(window, cx))
            .child(
                div()
                    .flex_none()
                    .w(px(KEY_W))
                    .on_action(move |_: &IndentInline, window, cx| tab(PropIntent::Tab, window, cx))
                    .child(self.bare_input(key)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(10.0))
                    .child(h_flex().flex_none().gap(px(8.0)).children(kinds))
                    .when(kind != AddKind::Object, |d| {
                        d.child(div().flex_1().min_w_0().child(self.bare_input(val)))
                    })
                    .when(kind == AddKind::Object, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(fill(p.muted))
                                .child("{}"),
                        )
                    })
                    .child(
                        div()
                            .id("prop-add-commit")
                            .flex_none()
                            .cursor_pointer()
                            .text_color(fill(p.muted))
                            .hover(|d| d.text_color(fill(p.text)))
                            .child("Add")
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                commit(PropIntent::Commit, window, cx);
                                cx.stop_propagation();
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// Strip of YAML front matter properties on flat paper between thin hairlines (no
/// gray panels or pills). Every value shows by its type: a click edits a scalar,
/// toggles a boolean, folds a map or adds to a list. The last row adds a property
/// or shows the raw YAML.
fn properties_strip(strip: &PropsStrip, p: Skin) -> AnyElement {
    let rows = Rows { strip, p };
    let items: Vec<AnyElement> = strip
        .props
        .iter()
        .map(|(k, n)| rows.node(k.clone(), vec![PropStep::Key(k.clone())], n, 0))
        .collect();
    let adding_root = match &strip.editing {
        Some(PropEditView::Entry {
            parent,
            key,
            val,
            kind,
        }) if parent.is_empty() => Some(rows.add_row(key, val, *kind)),
        _ => None,
    };
    let add: AnyElement = if adding_root.is_some() {
        div().into_any_element()
    } else {
        rows.quiet(
            "note-prop-add".into(),
            "+ Add property",
            PropIntent::AddEntry(Vec::new()),
        )
    };
    let raw = strip.raw.clone();
    v_flex()
        .id("note-properties")
        .w_full()
        .py(px(8.0))
        .mb(px(TITLE_GAP))
        .border_t_1()
        .border_b_1()
        .border_color(fill(p.line))
        .gap(px(4.0))
        .text_size(px(p.sizes.small()))
        .block_mouse_except_scroll()
        .children(items)
        .children(adding_root)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(add)
                .child(
                    div()
                        .id("note-prop-yaml")
                        .flex_none()
                        .text_color(fill(p.muted))
                        .cursor_pointer()
                        .hover(|d| d.text_color(fill(p.text)))
                        .child("YAML")
                        .on_click(move |_, window, cx| raw(window, cx)),
                ),
        )
        .into_any_element()
}

/// The notes that link here, after the note: a 48 px gap, a hairline, "Linked from",
/// then one line each, the title and the linking line. Past `BACK_MAX` the rest is a
/// count. A click opens the note, Cmd+click in a split. None when nothing links here.
pub fn foot(back: &[Backlink], p: Skin, open: OpenNote, peek: PeekFn) -> Option<Decor> {
    if back.is_empty() {
        return None;
    }
    let back: Rc<[Backlink]> = back.into();
    Some(Rc::new(move |_, _| {
        v_flex()
            .w_full()
            .pb(px(BACK_BOTTOM))
            .child(div().h(px(BACK_TOP)))
            .child(backlinks(&back, p, &open, &peek))
            .into_any_element()
    }))
}

/// The backlinks list under a hairline: each note's title and the line that links here.
fn backlinks(back: &[Backlink], p: Skin, open: &OpenNote, peek: &PeekFn) -> AnyElement {
    let rows = back.iter().take(BACK_MAX).enumerate().map(|(i, b)| {
        let open = open.clone();
        let path = b.path.clone();
        let (peek, peek_path) = (peek.clone(), b.path.clone());
        h_flex()
            .id(("backlink", i))
            .hoverable_tooltip(move |_, cx| peek(&peek_path, cx))
            .tooltip_show_delay(LIST_PEEK)
            .h(px(p.sizes.row_height))
            .items_center()
            .gap(px(BACK_GAP))
            .cursor_pointer()
            .child(
                div()
                    .flex_none()
                    .min_w_0()
                    .max_w(px(BACK_TITLE_W))
                    .truncate()
                    .font_weight(MEDIUM)
                    .text_color(fill(p.text))
                    .child(b.title.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(fill(p.muted))
                    .child(b.line.clone()),
            )
            .on_click(move |ev: &ClickEvent, _, cx| open(&path, ev.modifiers().secondary(cx), cx))
    });
    let more = back.len().saturating_sub(BACK_MAX);
    v_flex()
        .id("backlinks")
        .w_full()
        .pt(px(16.0))
        .border_t_1()
        .border_color(fill(p.line))
        .text_size(px(p.sizes.ui_size))
        .block_mouse_except_scroll()
        .child(
            div()
                .pb(px(4.0))
                .text_color(fill(p.muted))
                .child("Linked from"),
        )
        .children(rows)
        .when(more > 0, |d| {
            d.child(
                div()
                    .h(px(p.sizes.row_height))
                    .flex()
                    .items_center()
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.muted))
                    .child(format!("{more} more")),
            )
        })
        .into_any_element()
}

/// The page of one pane: the note in the editor in the text column. The editor
/// scrolls the head and the foot with the text.
pub fn render(body: &NoteBody, p: Skin, page: Page, editor: Option<AnyElement>) -> AnyElement {
    let content = match (body, editor) {
        (NoteBody::Gone | NoteBody::Unreadable(_), _) => div()
            .pt(px(PAGE_TOP))
            .text_size(px(p.sizes.ui_size))
            .text_color(fill(p.muted))
            .child(match body {
                NoteBody::Unreadable(message) => message.clone(),
                _ => "This note is gone.".into(),
            })
            .into_any_element(),
        (NoteBody::Lossy(text), _) => v_flex()
            .id("lossy")
            .size_full()
            .pt(px(PAGE_TOP))
            .overflow_y_scroll()
            .gap(px(PARA_GAP))
            .child(
                div()
                    .text_size(px(p.sizes.ui_size))
                    .text_color(fill(p.muted))
                    .child(LOSSY),
            )
            .child(
                div()
                    .line_height(gpui_kit::relative(BODY_LINE))
                    .text_color(fill(p.text))
                    .whitespace_normal()
                    .child(text.clone()),
            )
            .into_any_element(),
        (_, Some(e)) => e,
        (_, None) => div().into_any_element(),
    };
    let column = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(page.text_x))
        .w(px(page.text_w + EDITOR_SLACK))
        .child(content);
    div()
        .size_full()
        .relative()
        .child(column)
        .into_any_element()
}

/// What the start page can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartAction {
    NewNote,
    Today,
    Find,
    Open(String),
}

/// The rows of the start page, copied out of the vault's Recent list.
pub struct StartRow {
    pub path: String,
    pub title: String,
    /// The agent that changed the note, for the "Changed by agents" rows.
    pub agent: Option<String>,
    pub reason: Option<String>,
    pub when: String,
}

/// The start page rows from the vault's Recent list, newest first.
pub fn start_rows(rows: &[recent::Entry], now_ms: i64) -> (Vec<StartRow>, Vec<StartRow>) {
    let offset = recent::local_offset(now_ms);
    let today = recent::day_of(now_ms, offset);
    let (agents, all) = recent::start_lists(rows, START_AGENTS, START_RECENT);
    let row = |i: usize, agent: bool| {
        let e = &rows[i];
        StartRow {
            path: e.path.clone(),
            title: e.title.clone(),
            agent: agent.then(|| e.who()),
            reason: e.reason.clone().filter(|_| agent),
            when: recent::when(e.time_ms, today, offset),
        }
    };
    (
        agents.into_iter().map(|i| row(i, true)).collect(),
        all.into_iter().map(|i| row(i, false)).collect(),
    )
}

/// The most rows of each start page list.
const START_AGENTS: usize = 5;
const START_RECENT: usize = 6;
const START_AGENT_ROW_H: f32 = 32.0;
const START_ROW_H: f32 = 28.0;

/// Runs a start page action.
pub type OnStart = Rc<dyn Fn(&StartAction, &mut Window, &mut App)>;

/// The page of a pane with no note: one row of actions, the notes agents changed
/// (when any) and the notes changed last, in the text column 64 px from the top.
pub fn start(
    page: Page,
    p: Skin,
    agents: &[StartRow],
    recent: &[StartRow],
    on: OnStart,
) -> AnyElement {
    let action = |label: &'static str, a: StartAction| {
        let on = on.clone();
        div()
            .id(label)
            .text_color(fill(p.text))
            .cursor_pointer()
            .hover(|d| d.underline())
            .child(label)
            .on_click(move |_, window, cx| on(&a, window, cx))
    };
    let label = |text: &'static str| {
        div()
            .pt(px(32.0))
            .pb(px(8.0))
            .text_color(fill(p.muted))
            .child(text)
    };
    let row = |i: usize, r: &StartRow, h: f32| {
        let on = on.clone();
        let a = StartAction::Open(r.path.clone());
        h_flex()
            .id(("start-row", i))
            .debug_selector(move || format!("start-row-{i}"))
            .h(px(h))
            .gap(px(12.0))
            .items_center()
            .cursor_pointer()
            .hover(|d| d.bg(tint(p.text, 0.04)))
            .when_some(r.agent.clone(), |d, who| {
                d.child(
                    h_flex()
                        .flex_none()
                        .gap(px(4.0))
                        .items_center()
                        .text_color(fill(p.agent))
                        .child(div().size(px(AGENT_DOT)).rounded_full().bg(fill(p.agent)))
                        .child(crate::sidebar::initial(&who)),
                )
            })
            .child(
                div()
                    .flex_none()
                    .max_w(px(page.text_w * 0.5))
                    .truncate()
                    .text_color(fill(p.text))
                    .child(r.title.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(fill(p.muted))
                    .children(r.reason.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.muted))
                    .child(r.when.clone()),
            )
            .on_click(move |_, window, cx| on(&a, window, cx))
    };
    let column = v_flex()
        .pt(px(START_TOP))
        .pb(px(START_TOP))
        .ml(px(page.text_x))
        .w(px(page.text_w))
        .text_size(px(p.sizes.ui_size))
        .child(
            h_flex()
                .gap(px(24.0))
                .child(action("New note", StartAction::NewNote))
                .child(action("Today", StartAction::Today))
                .child(action("Find", StartAction::Find)),
        )
        .when(!agents.is_empty(), |d| {
            d.child(label("Changed by agents")).children(
                agents
                    .iter()
                    .enumerate()
                    .map(|(i, r)| row(i, r, START_AGENT_ROW_H)),
            )
        })
        .when(!recent.is_empty(), |d| {
            d.child(label("Recent")).children(
                recent
                    .iter()
                    .enumerate()
                    .map(|(i, r)| row(100 + i, r, START_ROW_H)),
            )
        });
    div()
        .id("start")
        .size_full()
        .overflow_y_scroll()
        .child(column)
        .into_any_element()
}

/// A centered pair of lines: a large line and a muted hint.
fn notice(p: Skin, line: &'static str, hint: String) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(div().text_size(px(p.sizes.title_size * 0.75)).child(line))
        .child(
            div()
                .text_size(px(p.sizes.ui_size))
                .text_color(fill(p.muted))
                .child(hint),
        )
        .into_any_element()
}

/// What a window with no vault shows.
pub fn welcome(p: Skin, cx: &App) -> AnyElement {
    let key = crate::commands::spell("secondary-o", cx);
    notice(
        p,
        "Open a folder to start.",
        format!("{key} opens a vault."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> PropStep {
        PropStep::Key(k.into())
    }

    fn text(s: &str) -> PropNode {
        PropNode::Scalar(PropScalar::Text(s.into()))
    }

    #[test]
    fn a_value_edit_sets_removes_or_ignores() {
        let path = [key("status")];
        assert_eq!(value_op(&path, "todo", "todo "), None);
        assert_eq!(value_op(&path, "", "  "), None, "a null stays null");
        assert_eq!(
            value_op(&path, "todo", " done "),
            Some(PropOp::Set(path.to_vec(), text("done")))
        );
        assert_eq!(
            value_op(&path, "todo", ""),
            Some(PropOp::Remove(path.to_vec()))
        );
        assert_eq!(
            value_op(&path, "a", "3"),
            Some(PropOp::Set(
                path.to_vec(),
                PropNode::Scalar(PropScalar::Number("3".into()))
            ))
        );
    }

    #[test]
    fn a_new_entry_needs_a_name_and_follows_its_kind() {
        let parent = [key("meta")];
        assert_eq!(entry_op(&parent, "  ", AddKind::Text, "x"), None);
        assert_eq!(
            entry_op(&parent, " k ", AddKind::Text, ""),
            Some(PropOp::AddEntry(
                parent.to_vec(),
                "k".into(),
                PropNode::Scalar(PropScalar::Null)
            )),
            "an empty value is a null"
        );
        assert_eq!(
            entry_op(&[], "k", AddKind::Text, "true"),
            Some(PropOp::AddEntry(
                Vec::new(),
                "k".into(),
                PropNode::Scalar(PropScalar::Bool(true))
            ))
        );
        let node = |kind, val| match entry_op(&[], "k", kind, val) {
            Some(PropOp::AddEntry(_, _, n)) => n,
            other => panic!("{other:?}"),
        };
        assert_eq!(node(AddKind::List, ""), PropNode::List(Vec::new()));
        assert_eq!(
            node(AddKind::List, "a, b"),
            PropNode::List(vec![text("a"), text("b")])
        );
        assert_eq!(node(AddKind::Object, "ignored"), PropNode::Map(Vec::new()));
    }

    #[test]
    fn a_new_item_needs_text() {
        let list = [key("tags")];
        assert_eq!(item_op(&list, "  "), None);
        assert_eq!(
            item_op(&list, " x "),
            Some(PropOp::PushItem(list.to_vec(), text("x")))
        );
    }

    #[test]
    fn only_a_list_of_scalars_is_flat() {
        assert!(is_flat_list(&[]));
        assert!(is_flat_list(&[
            text("a"),
            PropNode::Scalar(PropScalar::Null)
        ]));
        assert!(!is_flat_list(&[text("a"), PropNode::Map(Vec::new())]));
        assert!(!is_flat_list(&[PropNode::List(Vec::new())]));
    }

    #[test]
    fn a_path_names_its_element_once() {
        let a = path_id("p", &[key("a"), PropStep::Index(1)]);
        let b = path_id("p", &[key("a"), key("1")]);
        assert_ne!(a, b);
    }

    #[test]
    fn the_linking_line_is_the_line_around_the_link() {
        let text = "# Start\n\n  See [[Target]] for more.  \nlast";
        let at = text.find("[[").unwrap();
        assert_eq!(line_at(text, at), "See [[Target]] for more.");
        assert_eq!(line_at(text, 0), "# Start");
        assert_eq!(line_at(text, text.len()), "last");
        assert_eq!(line_at(text, text.len() + 9), "last", "past the end");
        assert_eq!(line_at("a\u{e9}b", 2), "a\u{e9}b", "inside a char");
    }

    #[test]
    fn a_backlink_line_reads_without_its_marks() {
        assert_eq!(
            plain("- Checkpoint study: see [[Checkpoint IO at scale]]."),
            "Checkpoint study: see Checkpoint IO at scale."
        );
        assert_eq!(plain("- [x] Ask [[Mohan 2021|Mohan]]"), "Ask Mohan");
        assert_eq!(plain("> See ![[Plot]] and [[A]]"), "See Plot and A");
        assert_eq!(
            plain("Look!![[Plot]]"),
            "Look!Plot",
            "only the embed mark goes"
        );
        assert_eq!(
            plain("[[a|b|c]]"),
            "b|c",
            "the alias starts at the first bar"
        );
        assert_eq!(
            plain("## Notes on [[A"),
            "Notes on [[A",
            "an open link stays"
        );
    }

    #[test]
    fn a_long_line_is_cut_with_an_ellipsis() {
        assert_eq!(cut("short", 10), "short");
        assert_eq!(cut("abcdef", 4), "abc\u{2026}");
        assert_eq!(cut("\u{e9}\u{e9}\u{e9}", 3), "\u{e9}\u{e9}\u{e9}");
        assert_eq!(cut("\u{e9}\u{e9}\u{e9}\u{e9}", 3), "\u{e9}\u{e9}\u{2026}");
    }

    #[test]
    fn backlinks_list_each_note_once() {
        let rows = vec![
            ("Projects/Target.md".to_string(), 3),
            ("A.md".to_string(), 1),
            ("Projects/Target.md".to_string(), 9),
        ];
        assert_eq!(
            sources(rows),
            [
                ("Projects/Target.md".to_string(), 3),
                ("A.md".to_string(), 1)
            ]
        );
    }

    #[test]
    fn a_first_h1_with_the_title_is_the_title() {
        assert!(starts_with_title("# Plan\n\ntext", "Plan"));
        assert!(starts_with_title("# Plan  \n", "Plan"));
        assert!(starts_with_title(
            "---\ntags: [a]\n---\n\n# Plan\ntext",
            "Plan"
        ));
        assert!(!starts_with_title(
            "---\ntags: [a]\n---\nbody\n# Plan\n",
            "Plan"
        ));
        assert!(!starts_with_title("# Plans\n", "Plan"));
        assert!(!starts_with_title("## Plan\n", "Plan"));
        assert!(!starts_with_title("text\n# Plan\n", "Plan"));
        assert!(!starts_with_title("", "Plan"));
    }

    #[test]
    fn the_crumb_gives_each_folder_with_its_path() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            crumb("Projects/DFTracer/a.md"),
            [
                pair("Projects", "Projects"),
                pair("DFTracer", "Projects/DFTracer")
            ]
        );
        assert!(crumb("a.md").is_empty());
    }
}
