//! The page of a pane: the folder path, the title and the note's editor in the text
//! column, the notes that link to it after the text, and the start page of a pane
//! with no note.

use std::rc::Rc;

use gpui_kit::component::input::{Escape, Input, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Entity, FontWeight, Window, div, px};
use rnote_core::{PropValue, Property};

use crate::editor::{Decor, EditorStyle};
use crate::fonts::UI;
use crate::sidebar::{recent, tree};
use crate::style::{
    AGENT_DOT, BACK_BOTTOM, BACK_GAP, BACK_MAX, BACK_ROW_H, BACK_TITLE_W, BACK_TOP, BODY_LINE,
    BODY_PX, CRUMB_GAP, HEADING_BODY, HEADING_LINE, HEADING_SPACE, HEADINGS, MEDIUM, PAGE_TOP,
    PARA_GAP, Page, SMALL_PX, START_TOP, TITLE_GAP, TITLE_LINE, TITLE_PX, UI_PX,
};
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::NoteBody;

/// What a note with bytes that are not valid UTF-8 shows above its text.
pub const LOSSY: &str = "This note is not valid UTF-8, so rnote opens it read-only.";

/// Room right of the text column, so the caret at a line end is not cut off.
const EDITOR_SLACK: f32 = 24.0;

/// The editor's type and colors from the theme.
pub fn editor_style(look: &Look) -> EditorStyle {
    let p = look.palette;
    let dark = look.is_dark();
    let body = BODY_PX;
    let base = if dark {
        EditorStyle::default_dark()
    } else {
        EditorStyle::default_light()
    };
    let scale = body / HEADING_BODY;
    EditorStyle {
        text_family: UI.into(),
        display_family: UI.into(),
        ui_family: UI.into(),
        body_size: px(body),
        line_height: BODY_LINE,
        heading_sizes: HEADINGS.map(|h| px((h * scale).round())),
        heading_line_heights: [HEADING_LINE; 3],
        heading_space: HEADING_SPACE.map(px),
        title: None,
        title_size: px(TITLE_PX),
        title_line_height: TITLE_LINE,
        ink: fill(p.ink),
        muted: fill(p.muted),
        rule: fill(p.rule),
        selection: tint(p.rule, if dark { 0.28 } else { 0.18 }),
        link_line: fill(p.link_line),
        ..base
    }
}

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

/// What a click on a property starts to edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropTarget {
    /// The value of the property `key`, which now reads `current`.
    Value { key: String, current: String },
    /// A new `key: value` property.
    New,
}

/// Starts an inline property edit.
pub type PropEditAction = Rc<dyn Fn(PropTarget, &mut Window, &mut App)>;

/// The properties strip of a note and how it edits.
#[derive(Clone)]
pub struct PropsStrip {
    pub props: Rc<[Property]>,
    /// The input that is open, and what it edits.
    pub editing: Option<(PropTarget, Entity<InputState>)>,
    pub edit: PropEditAction,
    pub cancel: TitleAction,
    /// Shows the raw YAML in the editor instead of the strip.
    pub raw: TitleAction,
}

/// What the page shows for the note's YAML front matter. The YAML is in the editor
/// or in the strip, never in both.
#[derive(Clone)]
pub enum PropsHead {
    /// No front matter to show: a plain note stays clean.
    Hidden,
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
    p: Palette,
    reveal: RevealFolder,
) -> Decor {
    let crumb = crumb(path);
    Rc::new(move |_, _| {
        v_flex()
            .w_full()
            .pt(px(PAGE_TOP))
            .font_family(UI)
            .child(
                h_flex()
                    .h(px(UI_PX * BODY_LINE))
                    .text_size(px(UI_PX))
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
                            .hover(|d| d.text_color(fill(p.ink)).underline())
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
                        .text_size(px(TITLE_PX))
                        .line_height(px(TITLE_PX * TITLE_LINE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fill(p.ink))
                        .child(t)
                        .on_click(move |_, window, cx| on_rename(window, cx))
                        .into_any_element(),
                    TitleHead::Editing(input, on_cancel) => div()
                        .id("note-title-edit")
                        .w_full()
                        .block_mouse_except_scroll()
                        .border_b_1()
                        .border_color(fill(p.hairline))
                        .on_action(move |_: &Escape, window, cx| on_cancel(window, cx))
                        .child(Styled::h(
                            Input::new(&input)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .p_0()
                                .text_size(px(TITLE_PX))
                                .line_height(px(TITLE_PX * TITLE_LINE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fill(p.ink))
                                .w_full(),
                            px(TITLE_PX * TITLE_LINE),
                        ))
                        .into_any_element(),
                };
                d.child(el).child(div().h(px(TITLE_GAP)))
            })
            .when_some(
                match &props {
                    PropsHead::Hidden => None,
                    PropsHead::Strip(strip) => Some(properties_strip(strip, p)),
                    PropsHead::Folded(fold) => Some(properties_link(fold.clone(), p)),
                },
                |d, el| d.child(el),
            )
            .into_any_element()
    })
}

/// The link above raw YAML that folds it back into the properties strip.
fn properties_link(fold: TitleAction, p: Palette) -> AnyElement {
    div()
        .id("note-properties-fold")
        .mb(px(TITLE_GAP))
        .text_size(px(SMALL_PX))
        .text_color(fill(p.muted))
        .cursor_pointer()
        .block_mouse_except_scroll()
        .hover(|d| d.text_color(fill(p.ink)))
        .child("Properties")
        .on_click(move |_, window, cx| fold(window, cx))
        .into_any_element()
}

/// A borderless input at the strip's type size on a hairline.
fn strip_input(input: &Entity<InputState>, cancel: TitleAction, p: Palette) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .border_b_1()
        .border_color(fill(p.hairline))
        .on_action(move |_: &Escape, window, cx| cancel(window, cx))
        .child(Styled::h(
            Input::new(input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .p_0()
                .text_size(px(SMALL_PX))
                .text_color(fill(p.ink))
                .w_full(),
            px(SMALL_PX * BODY_LINE),
        ))
        .into_any_element()
}

/// The text that a click on a value puts in the input, or None for a list, which
/// the strip shows but does not edit.
fn editable_value(value: &PropValue) -> Option<String> {
    match value {
        PropValue::Text(s) | PropValue::Number(s) => Some(s.clone()),
        PropValue::Bool(b) => Some(b.to_string()),
        PropValue::Null => Some(String::new()),
        PropValue::List(_) => None,
    }
}

/// Strip of YAML front matter properties on flat paper between thin hairlines (no
/// gray panels or pills). A click on a value edits it; the last row adds a property
/// or shows the raw YAML.
fn properties_strip(strip: &PropsStrip, p: Palette) -> AnyElement {
    let rows = strip.props.iter().enumerate().map(|(i, prop)| {
        let is_tags = matches!(
            prop.key.to_ascii_lowercase().as_str(),
            "tags" | "tag" | "labels" | "label"
        );
        let editing = strip
            .editing
            .as_ref()
            .filter(|(t, _)| matches!(t, PropTarget::Value { key, .. } if *key == prop.key));
        let val_el: AnyElement = if let Some((_, input)) = editing {
            strip_input(input, strip.cancel.clone(), p)
        } else {
            let shown = div().flex_1().min_w_0().truncate();
            let shown = match &prop.value {
                PropValue::List(items) => {
                    let joined = if is_tags {
                        items
                            .iter()
                            .map(|s| format!("#{}", s.trim_start_matches('#')))
                            .collect::<Vec<_>>()
                            .join("  ")
                    } else {
                        items.join(", ")
                    };
                    shown
                        .text_color(fill(if is_tags { p.muted } else { p.ink }))
                        .child(if joined.is_empty() {
                            "\u{2014}".to_string()
                        } else {
                            joined
                        })
                }
                PropValue::Bool(b) => shown.text_color(fill(p.muted)).child(b.to_string()),
                PropValue::Text(s) | PropValue::Number(s) => {
                    shown.text_color(fill(p.ink)).child(s.clone())
                }
                PropValue::Null => shown.text_color(fill(p.muted)).child("\u{2014}"),
            };
            match editable_value(&prop.value) {
                Some(current) => {
                    let edit = strip.edit.clone();
                    let key = prop.key.clone();
                    shown
                        .id(("note-prop-value", i))
                        .cursor_text()
                        .on_click(move |_, window, cx| {
                            let target = PropTarget::Value {
                                key: key.clone(),
                                current: current.clone(),
                            };
                            edit(target, window, cx);
                        })
                        .into_any_element()
                }
                None => shown.into_any_element(),
            }
        };
        h_flex()
            .w_full()
            .items_start()
            .gap(px(12.0))
            .child(
                div()
                    .flex_none()
                    .w(px(92.0))
                    .truncate()
                    .text_color(fill(p.muted))
                    .child(prop.key.clone()),
            )
            .child(val_el)
    });
    let adding = strip
        .editing
        .as_ref()
        .filter(|(t, _)| *t == PropTarget::New);
    let add: AnyElement = if let Some((_, input)) = adding {
        strip_input(input, strip.cancel.clone(), p)
    } else {
        let edit = strip.edit.clone();
        div()
            .id("note-prop-add")
            .flex_none()
            .text_color(fill(p.muted))
            .cursor_pointer()
            .hover(|d| d.text_color(fill(p.ink)))
            .child("+ Add property")
            .on_click(move |_, window, cx| edit(PropTarget::New, window, cx))
            .into_any_element()
    };
    let raw = strip.raw.clone();
    v_flex()
        .id("note-properties")
        .w_full()
        .py(px(8.0))
        .mb(px(TITLE_GAP))
        .border_t_1()
        .border_b_1()
        .border_color(fill(p.hairline))
        .gap(px(4.0))
        .font_family(UI)
        .text_size(px(SMALL_PX))
        .block_mouse_except_scroll()
        .children(rows)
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
                        .hover(|d| d.text_color(fill(p.ink)))
                        .child("YAML")
                        .on_click(move |_, window, cx| raw(window, cx)),
                ),
        )
        .into_any_element()
}

/// The notes that link here, after the note: a 48 px gap, a hairline, "Linked from",
/// then one line each, the title and the linking line. Past `BACK_MAX` the rest is a
/// count. A click opens the note, Cmd+click in a split. None when nothing links here.
pub fn foot(back: &[Backlink], p: Palette, open: OpenNote, peek: PeekFn) -> Option<Decor> {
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
fn backlinks(back: &[Backlink], p: Palette, open: &OpenNote, peek: &PeekFn) -> AnyElement {
    let rows = back.iter().take(BACK_MAX).enumerate().map(|(i, b)| {
        let open = open.clone();
        let path = b.path.clone();
        let (peek, peek_path) = (peek.clone(), b.path.clone());
        h_flex()
            .id(("backlink", i))
            .hoverable_tooltip(move |_, cx| peek(&peek_path, cx))
            .tooltip_show_delay(LIST_PEEK)
            .h(px(BACK_ROW_H))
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
                    .text_color(fill(p.ink))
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
            .on_click(move |ev: &ClickEvent, _, cx| open(&path, ev.modifiers().platform, cx))
    });
    let more = back.len().saturating_sub(BACK_MAX);
    v_flex()
        .id("backlinks")
        .w_full()
        .pt(px(16.0))
        .border_t_1()
        .border_color(fill(p.hairline))
        .font_family(UI)
        .text_size(px(UI_PX))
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
                    .h(px(BACK_ROW_H))
                    .flex()
                    .items_center()
                    .text_size(px(SMALL_PX))
                    .text_color(fill(p.muted))
                    .child(format!("{more} more")),
            )
        })
        .into_any_element()
}

/// The page of one pane: the note in the editor in the text column. The editor
/// scrolls the head and the foot with the text.
pub fn render(body: &NoteBody, p: Palette, page: Page, editor: Option<AnyElement>) -> AnyElement {
    let content = match (body, editor) {
        (NoteBody::Gone, _) => div()
            .pt(px(PAGE_TOP))
            .font_family(UI)
            .text_size(px(UI_PX))
            .text_color(fill(p.muted))
            .child("This note is gone.")
            .into_any_element(),
        (NoteBody::Lossy(text), _) => v_flex()
            .id("lossy")
            .size_full()
            .pt(px(PAGE_TOP))
            .overflow_y_scroll()
            .gap(px(PARA_GAP))
            .font_family(UI)
            .child(
                div()
                    .text_size(px(UI_PX))
                    .text_color(fill(p.muted))
                    .child(LOSSY),
            )
            .child(
                div()
                    .line_height(gpui_kit::relative(BODY_LINE))
                    .text_color(fill(p.ink))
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
    p: Palette,
    agents: &[StartRow],
    recent: &[StartRow],
    on: OnStart,
) -> AnyElement {
    let action = |label: &'static str, a: StartAction| {
        let on = on.clone();
        div()
            .id(label)
            .text_color(fill(p.ink))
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
            .h(px(h))
            .gap(px(12.0))
            .items_center()
            .cursor_pointer()
            .hover(|d| d.bg(tint(p.ink, 0.04)))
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
                    .text_color(fill(p.ink))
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
                    .text_size(px(SMALL_PX))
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
        .font_family(UI)
        .text_size(px(UI_PX))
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
fn notice(p: Palette, line: &'static str, hint: &'static str) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(
            div()
                .font_family(UI)
                .text_size(px(TITLE_PX * 0.75))
                .child(line),
        )
        .child(
            div()
                .font_family(UI)
                .text_size(px(UI_PX))
                .text_color(fill(p.muted))
                .child(hint),
        )
        .into_any_element()
}

/// What a window with no vault shows.
pub fn welcome(p: Palette) -> AnyElement {
    notice(p, "Open a folder to start.", "Cmd+O opens a vault.")
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_dark_theme_on_a_light_window_styles_the_editor_dark() {
        let config = crate::theme::ThemeConfig {
            mode: crate::theme::Mode::Dark,
            ..Default::default()
        };
        let look = Look {
            config,
            dark_window: false,
            palette: config.palette(false),
        };
        let style = editor_style(&look);
        assert_eq!(style.selection, tint(look.palette.rule, 0.28));
    }
}
