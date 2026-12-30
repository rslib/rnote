//! The right panel: Outline, Links, Tags and the local Graph for the active note and vault.
//! A PDF has its Outline and Highlights, and no Graph.

use std::collections::HashSet;

use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, ContentMask, Context, CursorStyle, Entity,
    EntityId, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window, canvas,
    div, point, px, transparent_black,
};
use rnote_client::proto::Op;
use rnote_client::script::{PanelSide, PanelSpec};
use rnote_pdf::{HighlightColor, HighlightKind, OutlineEntry, PdfHighlight};
use serde::Deserialize;

use crate::actions::OpenGraph;
use crate::engine::EngineError;
use crate::frame;
use crate::graph_view::{LOCAL_RADIUS, dot, label, local_graph, paint_edge};
use crate::pdf_view::{PdfView, swatch};
use crate::style::{HEADER_H, MEDIUM, UI_LINE, UNDERLINE};
use crate::theme::{Look, Skin, fill, tint, window_font};
use crate::vault::{EngineHandle, NoteBody, Vault};
use crate::workspace::Workspace;

/// The tabs of the panel with no extension, and the room at their left. A PDF has wider ones.
const TABS_W: f32 = 200.0;
const PDF_TABS_W: f32 = 210.0;
pub const PANEL_W: f32 = 248.0;
const PAD_X: f32 = 16.0;
const TAB_GAP: f32 = 16.0;
const INDENT_STEP: f32 = 12.0;
const ROW_HOVER: f32 = 0.04;
const GRAPH_H: f32 = 220.0;
/// The graph's width: the panel less its padding and its left hairline.
const GRAPH_W: f32 = PANEL_W - 2.0 * PAD_X - 1.0;
/// The most neighbors the local graph shows; more would cover each other's labels.
const GRAPH_SHOWN: usize = 10;
const GRAPH_LABEL_W: f32 = 64.0;
const GRAPH_EDGE: f32 = 0.25;
const HIGHLIGHT_BAR: f32 = 3.0;
const HIGHLIGHT_DOT: f32 = 6.0;
const HIGHLIGHT_GAP: f32 = 8.0;
/// The color filters of the Highlights tab, with the ids of their buttons.
const FILTERS: [(&str, &str, Option<HighlightColor>); 5] = [
    ("hl-filter-all", "All", None),
    ("hl-filter-yellow", "Yellow", Some(HighlightColor::Yellow)),
    ("hl-filter-green", "Green", Some(HighlightColor::Green)),
    ("hl-filter-blue", "Blue", Some(HighlightColor::Blue)),
    ("hl-filter-red", "Red", Some(HighlightColor::Red)),
];

/// Events emitted by [`RightPanel`] for the shell to route to the sidebar or workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RightPanelEvent {
    SearchTag(String),
    JumpToLine(usize),
    OpenLink(String),
}

/// An edit made in [`RightPanel`], which the workspace applies to the target PDF view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelEvent {
    EditHighlightComment {
        view: Entity<PdfView>,
        id: String,
        comment: Option<String>,
    },
}

/// The open comment field of one highlight of one PDF view.
struct CommentEdit {
    view: Entity<PdfView>,
    id: String,
    input: Entity<InputState>,
    initial: String,
    _events: Subscription,
}

/// Active tab of [`RightPanel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanelTab {
    #[default]
    Outline,
    Highlights,
    Links,
    Tags,
    Graph,
}

/// One heading entry shown in the Outline tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    pub level: u8,
    pub text: String,
    pub line: usize,
}

/// One outgoing wiki link shown in the Links tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingLink {
    pub label: String,
    pub target: String,
}

/// The headings of a note with 0-based line numbers, and its outgoing links. Lines end at
/// `\n` alone, as in the editor's buffer.
fn outline_and_links(text: &str) -> (Vec<OutlineItem>, Vec<OutgoingLink>) {
    let note = rnote_core::parse(text);
    (outline(text, note.headings), outgoing(note.links))
}

fn outline(text: &str, headings: Vec<rnote_core::Heading>) -> Vec<OutlineItem> {
    let bytes = text.as_bytes();
    let (mut at, mut line) = (0, 0);
    headings
        .into_iter()
        .map(|h| {
            let end = h.range.start.min(bytes.len());
            if end < at {
                (at, line) = (0, 0);
            }
            line += bytes[at..end].iter().filter(|&&b| b == b'\n').count();
            at = end;
            OutlineItem {
                level: h.level,
                text: h.text,
                line,
            }
        })
        .collect()
}

/// Each wiki link once, in order of appearance, with any `#subpath`.
fn outgoing(links: Vec<rnote_core::Link>) -> Vec<OutgoingLink> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for link in links {
        let target = match link.subpath {
            Some(rnote_core::Subpath::Heading(h)) => format!("{}#{h}", link.target),
            Some(rnote_core::Subpath::Block(b)) => format!("{}#^{b}", link.target),
            None => link.target,
        };
        if target.is_empty() || !seen.insert(target.clone()) {
            continue;
        }
        let label = link
            .alias
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| target.clone());
        out.push(OutgoingLink { label, target });
    }
    out
}

#[derive(Debug, Deserialize)]
struct TagRow {
    tag: String,
}

/// Right-hand inspector showing Outline, Links and Tags for the focused pane.
pub struct RightPanel {
    vault: Entity<Vault>,
    workspace: Entity<Workspace>,
    tab: PanelTab,
    /// The `panel` shown in place of `tab`.
    ext_tab: Option<String>,
    /// The one color the Highlights tab lists; `None` lists all.
    color: Option<HighlightColor>,
    note: Option<CommentEdit>,
    focus: FocusHandle,
    /// A box of the skin holds it and gives it its size.
    pub is_placed: bool,
    tags: Vec<String>,
    tags_stale: bool,
    tags_gen: u64,
    tags_error: Option<String>,
    last_tree_rev: u64,
    last_recent_id: Option<i64>,
    parsed: Option<Parsed>,
    /// The one parse of the open note that runs in the background.
    parsing: Option<gpui_kit::Task<()>>,
    editor_sub: Option<(EntityId, Subscription)>,
    resolved: Option<Resolved>,
    _obs: Vec<Subscription>,
}

/// The files the outgoing links go to, with the tree revision and links they came from.
type Resolved = (u64, Vec<OutgoingLink>, Vec<String>);

/// A note path, its editor and its edit stamp.
type NoteKey = (String, Option<EntityId>, u64);

/// The outline and outgoing links of one note state, keyed by path, editor entity, and edit stamp.
type Parsed = (
    String,
    Option<EntityId>,
    u64,
    Vec<OutlineItem>,
    Vec<OutgoingLink>,
);

impl Focusable for RightPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<RightPanelEvent> for RightPanel {}
impl EventEmitter<PanelEvent> for RightPanel {}

impl RightPanel {
    /// Creates a panel observing `vault` and `workspace` for changes.
    pub fn new(vault: Entity<Vault>, workspace: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let vault_sub = cx.observe(&vault, |this, v, cx| {
            let v = v.read(cx);
            let rev = v.tree_rev;
            let recent_id = v.recent.first().map(|r| r.id);
            if rev != this.last_tree_rev || recent_id != this.last_recent_id {
                this.last_tree_rev = rev;
                this.last_recent_id = recent_id;
                this.tags_stale = true;
            }
            cx.notify();
        });
        let panel_entity = cx.entity();
        workspace.update(cx, |_, cx| {
            cx.subscribe(&panel_entity, Workspace::on_panel_event)
                .detach();
        });
        let ws_sub = cx.observe(&workspace, |this, _, cx| {
            this.watch_editor(cx);
            this.drop_stale_note(cx);
            let shown = this.shown_key(cx);
            this.keep_note(shown.as_ref());
            cx.notify();
        });
        let (last_tree_rev, last_recent_id) = {
            let v = vault.read(cx);
            (v.tree_rev, v.recent.first().map(|r| r.id))
        };
        let mut panel = RightPanel {
            vault,
            workspace,
            tab: PanelTab::default(),
            ext_tab: None,
            color: None,
            note: None,
            focus: cx.focus_handle(),
            is_placed: false,
            tags: Vec::new(),
            tags_stale: true,
            tags_gen: 0,
            tags_error: None,
            last_tree_rev,
            last_recent_id,
            parsed: None,
            parsing: None,
            editor_sub: None,
            resolved: None,
            _obs: vec![vault_sub, ws_sub],
        };
        panel.watch_editor(cx);
        panel
    }

    /// Redraws on each edit of the focused pane's editor, so the outline follows the typing.
    fn watch_editor(&mut self, cx: &mut Context<Self>) {
        let view = self.workspace.read(cx).focused_editor();
        let id = view.as_ref().map(|v| v.entity_id());
        if self.editor_sub.as_ref().map(|(i, _)| *i) == id {
            return;
        }
        self.editor_sub = view.map(|v| (v.entity_id(), cx.observe(&v, |_, _, cx| cx.notify())));
    }

    /// Switches the active tab and schedules a redraw.
    pub fn set_tab(&mut self, tab: PanelTab, cx: &mut Context<Self>) {
        if tab != PanelTab::Highlights {
            self.commit_note(cx);
        }
        self.tab = tab;
        self.ext_tab = None;
        if tab == PanelTab::Tags {
            self.tags_stale = true;
            self.forget_note();
        }
        cx.notify();
    }

    /// The tab to show: a PDF has no Graph and another tab has no Highlights, so each
    /// shows the Outline there and comes back with its pane.
    fn shown_tab(&self, pdf: bool) -> PanelTab {
        match self.tab {
            PanelTab::Highlights if !pdf => PanelTab::Outline,
            PanelTab::Graph if pdf => PanelTab::Outline,
            tab => tab,
        }
    }

    /// The files the outgoing links of the parsed note go to, resolved again only
    /// when its links or the tree changed.
    fn resolved_outgoing(&mut self, cx: &App) -> Vec<String> {
        let links = self.parsed.as_ref().map_or(&[][..], |(.., l)| l.as_slice());
        let v = self.vault.read(cx);
        match &self.resolved {
            Some((rev, from, to)) if *rev == v.tree_rev && from == links => to.clone(),
            _ => {
                let to: Vec<String> = links
                    .iter()
                    .filter_map(|l| v.resolve_link(l.target.split('#').next()?))
                    .collect();
                self.resolved = Some((v.tree_rev, links.to_vec(), to.clone()));
                to
            }
        }
    }

    fn active_path(&self, cx: &App) -> Option<String> {
        self.workspace
            .read(cx)
            .current()
            .filter(|p| {
                !crate::tasks_view::is_tasks_tab(p)
                    && !crate::note_tabs::is_note_tab(p)
                    && !crate::graph_view::is_graph_tab(p)
                    && !crate::ext_surface::is_ext_pane_tab(p)
                    && !rnote_core::is_board_path(p)
                    && !rnote_pdf::is_pdf_path(p)
            })
            .map(str::to_string)
    }

    #[cfg(test)]
    pub(crate) fn parsed_key(&self) -> Option<(String, u64)> {
        self.parsed.as_ref().map(|(p, _, g, ..)| (p.clone(), *g))
    }

    fn shown_key(&self, cx: &App) -> Option<NoteKey> {
        self.active_path(cx)?;
        self.workspace.read(cx).active_note_key(cx)
    }

    /// Drops the outline and links when they are not those of `shown`, also while the panel
    /// is closed, so no text of a note that became secret stays here.
    fn keep_note(&mut self, shown: Option<&NoteKey>) {
        let of = self.parsed.as_ref().map(|(p, id, ..)| (p, id));
        if of != shown.map(|(p, id, _)| (p, id)) {
            self.forget_note();
        }
    }

    pub fn has_note(&self) -> bool {
        self.parsed.is_some() || self.parsing.is_some() || self.resolved.is_some()
    }

    /// Drops the outline and links, so the next open never starts with old ones.
    pub fn forget_note(&mut self) {
        (self.parsed, self.parsing, self.resolved) = (None, None, None);
    }

    /// Parses the active note when its path, editor instance, or edit stamp changed. After an
    /// edit the old outline stays until a background parse ends, so a key never waits for it.
    fn refresh_parsed(&mut self, cx: &mut Context<Self>) {
        let key = self.shown_key(cx);
        self.keep_note(key.as_ref());
        let Some((path, ed_id, stamp)) = key else {
            return;
        };
        if let Some((_, _, at, ..)) = &self.parsed {
            if *at == stamp || self.parsing.is_some() {
                return;
            }
            if let Some(ed) = self.workspace.read(cx).focused_editor() {
                let note = ed.read(cx).editor().buffer().clone();
                let parse = cx
                    .background_executor()
                    .spawn(async move { outline_and_links(&note.text()) });
                self.parsing = Some(cx.spawn(async move |this, cx| {
                    let found = parse.await;
                    this.update(cx, |this, cx| this.take_parsed(stamp, found, cx))
                        .ok();
                }));
                return;
            }
        }
        let text = self.workspace.read(cx).active_note_text(cx);
        self.parsed = text.map(|t| {
            let (outline, links) = outline_and_links(&t);
            (path, ed_id, stamp, outline, links)
        });
    }

    fn take_parsed(
        &mut self,
        stamp: u64,
        found: (Vec<OutlineItem>, Vec<OutgoingLink>),
        cx: &mut Context<Self>,
    ) {
        self.parsing = None;
        let Some((_, _, at, outline, links)) = &mut self.parsed else {
            return;
        };
        *at = stamp;
        let changed = (&*outline, &*links) != (&found.0, &found.1);
        if changed {
            (*outline, *links) = found;
        }
        // A redraw parses newer edits. A closed panel has none, so it stays idle.
        if changed || self.shown_key(cx).is_some_and(|(.., now)| now != stamp) {
            cx.notify();
        }
    }

    fn refresh_tags(&mut self, cx: &mut Context<Self>) {
        if !self.tags_stale {
            return;
        }
        let Some(name) = self.vault.read(cx).name.clone() else {
            return;
        };
        if !cx.has_global::<EngineHandle>() {
            return;
        }
        self.tags_stale = false;
        self.tags_gen += 1;
        let generation = self.tags_gen;
        let engine = cx.global::<EngineHandle>().0.clone();
        cx.spawn(async move |this, cx| {
            let r = engine.call::<Vec<TagRow>>(Some(&name), Op::Tags).await;
            this.update(cx, |panel, cx| panel.apply_tags(generation, r, cx))
                .ok();
        })
        .detach();
    }

    /// Takes the reply of request `generation`; a reply that a newer request outran is dropped.
    fn apply_tags(
        &mut self,
        generation: u64,
        reply: Result<Vec<TagRow>, EngineError>,
        cx: &mut Context<Self>,
    ) {
        if self.tags_gen != generation {
            return;
        }
        match reply {
            Ok(rows) => {
                self.tags_error = None;
                self.tags = rows
                    .into_iter()
                    .filter_map(|r| {
                        let t = r.tag.trim_start_matches('#').to_string();
                        (!t.is_empty()).then_some(t)
                    })
                    .collect();
                self.tags.sort();
                self.tags.dedup();
            }
            Err(e) => self.tags_error = Some(e.to_string()),
        }
        cx.notify();
    }

    fn collect_tags(&self, cx: &App) -> Vec<String> {
        let v = self.vault.read(cx);
        let mut tags = if v.name.is_some() && cx.has_global::<EngineHandle>() {
            self.tags.clone()
        } else {
            let mut out: Vec<String> = v
                .tasks
                .notes
                .iter()
                .flat_map(|n| n.tags.iter().cloned())
                .collect();
            for body in v.notes.values() {
                if let NoteBody::Text(t, _) | NoteBody::Lossy(t) = body {
                    out.extend(rnote_core::parse(t).tags);
                }
            }
            out
        };
        for t in &mut tags {
            if let Some(stripped) = t.strip_prefix('#') {
                *t = stripped.to_string();
            }
        }
        tags.retain(|t| !t.is_empty());
        tags.sort();
        tags.dedup();
        tags
    }

    fn tab_button(
        &self,
        label: &'static str,
        tab: PanelTab,
        shown: Option<PanelTab>,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = shown == Some(tab);
        frame::takes_press(div().id(label))
            .debug_selector(move || format!("panel-tab-{label}"))
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(if active { fill(p.text) } else { fill(p.muted) })
            .when(active, |d| {
                d.font_weight(MEDIUM)
                    .border_b(px(UNDERLINE))
                    .border_color(fill(p.text))
            })
            .when(!active, |d| d.hover(|h| h.text_color(fill(p.text))))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)))
    }

    fn ext_tab_button(
        &self,
        spec: &PanelSpec,
        active: bool,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = spec.id.clone();
        let name = spec.id.clone();
        frame::takes_press(div().id(SharedString::from(format!("panel-ext-{name}"))))
            .debug_selector(move || format!("panel-ext-{name}"))
            .h_full()
            .flex()
            .flex_none()
            .items_center()
            .cursor_pointer()
            .text_color(if active { fill(p.text) } else { fill(p.muted) })
            .when(active, |d| {
                d.font_weight(MEDIUM)
                    .border_b(px(UNDERLINE))
                    .border_color(fill(p.text))
            })
            .when(!active, |d| d.hover(|h| h.text_color(fill(p.text))))
            .child(spec.title.clone())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.commit_note(cx);
                this.ext_tab = Some(id.clone());
                cx.notify();
            }))
    }

    fn render_pdf_outline(
        &self,
        entries: Vec<OutlineEntry>,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if entries.is_empty() {
            return empty_state("No outline.", p);
        }
        v_flex()
            .w_full()
            .children(entries.into_iter().enumerate().map(|(i, e)| {
                let indent = e.depth as f32 * INDENT_STEP;
                let page = e.page;
                let row = div()
                    .id((SharedString::from(format!("pdf-outline-item-{page:?}")), i))
                    .debug_selector(move || format!("pdf-outline-item-{i}"))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pl(px(indent))
                    .py(px(4.0))
                    .text_color(fill(if page.is_some() { p.text } else { p.muted }))
                    .child(div().flex_1().min_w_0().truncate().child(e.title))
                    .children(page.map(|n| {
                        div()
                            .flex_none()
                            .text_color(fill(p.muted))
                            .child(n.to_string())
                    }));
                match page {
                    Some(n) => row
                        .cursor_pointer()
                        .hover(move |d| d.bg(tint(p.text, ROW_HOVER)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace
                                .update(cx, |w, cx| w.jump_active_pdf_page(n, cx));
                        }))
                        .into_any_element(),
                    None => row.into_any_element(),
                }
            }))
            .into_any_element()
    }

    /// Opens the comment field of highlight `id` of `view`, after the one now open commits.
    fn edit_note(
        &mut self,
        view: Entity<PdfView>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(note) = &self.note
            && note.view == view
            && note.id == id
        {
            window.focus(&note.input.focus_handle(cx), cx);
            return;
        }
        self.commit_note(cx);
        let Some(comment) = view
            .read(cx)
            .highlights()
            .iter()
            .find(|h| h.id == id)
            .map(|h| h.comment.clone().unwrap_or_default())
        else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Add comment..."));
        input.update(cx, |s, cx| s.set_value(comment, window, cx));
        let initial = input.read(cx).value().to_string();
        let events = cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.close_note(true, window, cx),
                InputEvent::Blur => this.commit_note(cx),
                _ => {}
            },
        );
        window.focus(&input.focus_handle(cx), cx);
        self.note = Some(CommentEdit {
            view,
            id,
            input,
            initial,
            _events: events,
        });
        cx.notify();
    }

    /// Enter or Escape: the field goes, with or without its text, and the PDF takes
    /// the keyboard.
    fn close_note(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.note.as_ref().map(|n| n.view.clone()) else {
            return;
        };
        if keep {
            self.commit_note(cx);
        }
        self.note = None;
        window.focus(&view.focus_handle(cx), cx);
        cx.notify();
    }

    /// Closes the comment field and sends the text that the user changed.
    fn commit_note(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.note.take() else {
            return;
        };
        cx.notify();
        if !note
            .view
            .read(cx)
            .highlights()
            .iter()
            .any(|h| h.id == note.id)
        {
            return;
        }
        let value = note.input.read(cx).value();
        // An untouched field must not write over a comment that changed since it opened.
        if value.as_ref() == note.initial {
            return;
        }
        let value = value.trim();
        cx.emit(PanelEvent::EditHighlightComment {
            view: note.view,
            id: note.id,
            comment: (!value.is_empty()).then(|| value.to_string()),
        });
    }

    /// Commits the comment field when its PDF loses focus, or drops it unsaved if its
    /// highlight was deleted.
    fn drop_stale_note(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.note.as_ref() else {
            return;
        };
        if !note
            .view
            .read(cx)
            .highlights()
            .iter()
            .any(|h| h.id == note.id)
        {
            self.note = None;
        } else if self.workspace.read(cx).active_pdf().as_ref() != Some(&note.view) {
            self.commit_note(cx);
        }
    }

    fn render_highlights(&self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let none = "No highlights yet. Drag on the PDF to highlight.";
        let Some(view) = self.workspace.read(cx).active_pdf() else {
            return empty_state(none, p);
        };
        let mut all: Vec<PdfHighlight> = view.read(cx).highlights().to_vec();
        if all.is_empty() {
            return empty_state(none, p);
        }
        // By page, then from the top of the page down.
        let at = |h: &PdfHighlight| h.rects.first().map_or((0.0, 0.0), |r| (r[1], r[0]));
        all.sort_by(|a, b| {
            let ((ay, ax), (by, bx)) = (at(a), at(b));
            a.page
                .cmp(&b.page)
                .then(ay.total_cmp(&by))
                .then(ax.total_cmp(&bx))
        });
        let filters = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(HIGHLIGHT_GAP))
            .text_size(px(p.sizes.small()))
            .children(FILTERS.map(|(id, label, color)| self.filter(id, label, color, p, cx)));
        let export = div()
            .id("panel-highlights-export")
            .debug_selector(|| "panel-highlights-export".into())
            .py(px(HIGHLIGHT_GAP))
            .border_b_1()
            .border_color(fill(p.line))
            .cursor_pointer()
            .text_size(px(p.sizes.small()))
            .text_color(fill(p.muted))
            .hover(move |d| d.text_color(fill(p.text)))
            .child("Copy Markdown")
            .on_click(cx.listener({
                let view = view.clone();
                move |_, _, _, cx| {
                    let markdown = view.read(cx).highlights_markdown();
                    cx.write_to_clipboard(ClipboardItem::new_string(markdown));
                }
            }));
        let color = self.color;
        let rows: Vec<AnyElement> = all
            .into_iter()
            .filter(|h| color.is_none_or(|c| c == h.color))
            .enumerate()
            .map(|(i, h)| self.highlight_row(i, h, &view, p, cx))
            .collect();
        let empty = rows.is_empty().then(|| {
            let name = color.map_or("", HighlightColor::name);
            empty_state(format!("No {name} highlights."), p)
        });
        v_flex()
            .w_full()
            .child(filters)
            .child(export)
            .children(rows)
            .children(empty)
            .into_any_element()
    }

    fn filter(
        &self,
        id: &'static str,
        label: &'static str,
        color: Option<HighlightColor>,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.color == color;
        h_flex()
            .id(id)
            .debug_selector(move || id.to_string())
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .border_b_1()
            .border_color(if active {
                fill(p.text)
            } else {
                transparent_black()
            })
            .text_color(if active { fill(p.text) } else { fill(p.muted) })
            .hover(move |d| d.text_color(fill(p.text)))
            .children(color.map(|c| {
                div()
                    .flex_none()
                    .size(px(HIGHLIGHT_DOT))
                    .rounded_full()
                    .bg(fill(swatch(c)))
                    .border_1()
                    .border_color(tint(p.text, ROW_HOVER))
            }))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                // The filter can hide the row whose field is open.
                this.commit_note(cx);
                this.color = color;
                cx.notify();
            }))
            .into_any_element()
    }

    /// The quote, comment, page and actions of highlight `h`; a click jumps to it.
    fn highlight_row(
        &self,
        i: usize,
        h: PdfHighlight,
        view: &Entity<PdfView>,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let area = h.kind == HighlightKind::Area && h.quote.is_empty();
        let quote = if area {
            "[Area highlight]".to_string()
        } else {
            h.quote
        };
        let action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || format!("{id}-{i}"))
                .cursor_pointer()
                .hover(move |d| d.text_color(fill(p.text)))
                .child(label)
        };
        let link = view.read(cx).highlight_link(&h.id);
        let copy = action("panel-highlight-copy", "Copy").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
            cx.stop_propagation();
        });
        let editor = self
            .note
            .as_ref()
            .filter(|n| n.view == *view && n.id == h.id)
            .map(|n| n.input.clone());
        let edit = || {
            let (view, id) = (view.clone(), h.id.clone());
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.edit_note(view.clone(), id.clone(), window, cx);
            })
        };
        let label = match h.comment {
            Some(_) => "Edit",
            None => "Note",
        };
        let open = edit();
        let note = action("panel-highlight-note", label).on_click(move |ev, window, cx| {
            open(ev, window, cx);
            cx.stop_propagation();
        });
        let comment = match editor {
            Some(input) => Some(
                div()
                    .id("panel-highlight-field")
                    .debug_selector(move || format!("panel-highlight-field-{i}"))
                    .w_full()
                    .border_b_1()
                    .border_color(fill(p.line))
                    // A click in the field must not jump to the highlight.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_action(cx.listener(|this, _: &Escape, window, cx| {
                        this.close_note(false, window, cx)
                    }))
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .p_0()
                            .text_color(fill(p.text)),
                    ),
            ),
            None => h.comment.map(|c| {
                div()
                    .id("panel-highlight-comment")
                    .debug_selector(move || format!("panel-highlight-comment-{i}"))
                    .italic()
                    .line_clamp(3)
                    .text_color(fill(p.muted))
                    .child(c)
                    // No stop: the row then jumps to the highlight being noted.
                    .on_click(edit())
            }),
        };
        let (id, view) = (h.id.clone(), view.clone());
        let delete = action("panel-highlight-delete", "Delete").on_click(move |_, _, cx| {
            view.update(cx, |v, cx| v.delete_highlight(&id, cx));
            cx.stop_propagation();
        });
        let body = v_flex()
            .w_full()
            .min_w_0()
            .pl(px(HIGHLIGHT_GAP))
            .border_l(px(HIGHLIGHT_BAR))
            .border_color(fill(swatch(h.color)))
            .child(
                div()
                    .line_clamp(3)
                    .when(area, |d| d.text_color(fill(p.muted)))
                    .child(quote),
            )
            .children(comment)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(HIGHLIGHT_GAP))
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.muted))
                    .child(div().flex_1().child(format!("p. {}", h.page)))
                    .child(note)
                    .child(copy)
                    .child(delete),
            );
        let id = h.id;
        div()
            .id(SharedString::from(format!("panel-highlight-{id}")))
            .debug_selector(move || format!("panel-highlight-{i}"))
            .w_full()
            .py(px(HIGHLIGHT_GAP))
            .border_b_1()
            .border_color(fill(p.line))
            .cursor_pointer()
            .hover(move |d| d.bg(tint(p.text, ROW_HOVER)))
            .child(body)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.workspace
                    .update(cx, |w, cx| w.jump_active_pdf_highlight(&id, cx));
            }))
            .into_any_element()
    }

    fn render_outline(&self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        if let Some(entries) = self.workspace.read(cx).active_pdf_outline(cx) {
            return self.render_pdf_outline(entries, p, cx);
        }
        let items = match &self.parsed {
            Some((_, _, _, items, _)) if !items.is_empty() => items.clone(),
            _ => return empty_state("No headings.", p),
        };
        v_flex()
            .w_full()
            .children(items.into_iter().enumerate().map(|(i, item)| {
                let indent = f32::from(item.level.saturating_sub(1)) * INDENT_STEP;
                let line = item.line;
                panel_row(("outline-item", i), line, item.text, indent, false, p).on_click(
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(RightPanelEvent::JumpToLine(line));
                    }),
                )
            }))
            .into_any_element()
    }

    fn render_links(&mut self, path: Option<&str>, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let backlinks = match path {
            Some(path) => self.vault.update(cx, |v, cx| v.backlinks(path, cx)),
            None => Vec::new(),
        };
        let outgoing = self
            .parsed
            .as_ref()
            .map(|(.., links)| links.clone())
            .unwrap_or_default();
        let back_rows = if backlinks.is_empty() {
            vec![empty_state("No backlinks.", p)]
        } else {
            backlinks
                .into_iter()
                .enumerate()
                .map(|(i, b)| {
                    let target = b.path;
                    panel_row(("panel-backlink", i), &target, b.title, 0.0, false, p)
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            this.workspace.update(cx, |w, cx| {
                                w.open_from_list(&target, ev.modifiers().secondary(cx), cx)
                            });
                        }))
                        .into_any_element()
                })
                .collect()
        };
        let out_rows = if outgoing.is_empty() {
            vec![empty_state("No outgoing links.", p)]
        } else {
            outgoing
                .into_iter()
                .enumerate()
                .map(|(i, link)| {
                    let target = link.target;
                    panel_row(("panel-outlink", i), &target, link.label, 0.0, false, p)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(RightPanelEvent::OpenLink(target.clone()));
                        }))
                        .into_any_element()
                })
                .collect()
        };
        v_flex()
            .w_full()
            .child(section_label("Backlinks", p))
            .children(back_rows)
            .child(div().my(px(10.0)).h(px(1.0)).w_full().bg(fill(p.line)))
            .child(section_label("Outgoing links", p))
            .children(out_rows)
            .into_any_element()
    }

    fn render_graph(&mut self, path: Option<&str>, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let graph = match path {
            Some(path) => self.local_canvas(path, p, cx),
            None => empty_state("No note.", p),
        };
        v_flex()
            .w_full()
            .child(graph)
            .child(
                div()
                    .id("open-full-graph")
                    .debug_selector(|| "open-full-graph".into())
                    .pt(px(8.0))
                    .cursor(CursorStyle::PointingHand)
                    .text_color(fill(p.muted))
                    .hover(move |d| d.text_color(fill(p.text)))
                    .child("Open full graph")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenGraph), cx)),
            )
            .into_any_element()
    }

    /// The note at `path` and the notes one link away from it.
    fn local_canvas(&mut self, path: &str, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let mut back: Vec<String> = self
            .vault
            .update(cx, |v, cx| v.backlinks(path, cx))
            .into_iter()
            .map(|b| b.path)
            .collect();
        let mut out = self.resolved_outgoing(cx);
        let mut graph = local_graph(path, &back, &out);
        let more = graph.nodes.len().saturating_sub(GRAPH_SHOWN + 1);
        if more > 0 {
            let shown: HashSet<&str> = graph.nodes[..=GRAPH_SHOWN]
                .iter()
                .map(|n| n.path.as_ref())
                .collect();
            back.retain(|b| shown.contains(b.as_str()));
            out.retain(|o| shown.contains(o.as_str()));
            graph = local_graph(path, &back, &out);
        }
        // An ellipse that leaves room for the labels at its sides and foot.
        let reach = [(GRAPH_W - GRAPH_LABEL_W) / 2.0, GRAPH_H / 2.0 - 24.0];
        let at: Vec<[f32; 2]> = graph
            .nodes
            .iter()
            .map(|n| {
                [
                    GRAPH_W / 2.0 + n.x / LOCAL_RADIUS * reach[0],
                    GRAPH_H / 2.0 + n.y / LOCAL_RADIUS * reach[1],
                ]
            })
            .collect();
        let lines: Vec<([f32; 2], [f32; 2])> =
            graph.edges.iter().map(|e| (at[e.from], at[e.to])).collect();
        let mut nodes = Vec::with_capacity(2 * graph.nodes.len());
        for (i, (n, at)) in graph.nodes.into_iter().zip(at).enumerate() {
            let color = if i == 0 { fill(p.text) } else { fill(p.muted) };
            let node = dot(("local-node", i), at, &n, color);
            nodes.push(if i == 0 {
                node.cursor(CursorStyle::Arrow).into_any_element()
            } else {
                node.on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(RightPanelEvent::OpenLink(n.path.to_string()));
                }))
                .into_any_element()
            });
            nodes
                .push(label(n.label, at, GRAPH_LABEL_W, p.sizes.small(), color).into_any_element());
        }
        let line_color = tint(p.text, GRAPH_EDGE);
        v_flex()
            .w_full()
            .child(
                div()
                    .relative()
                    .w(px(GRAPH_W))
                    .h(px(GRAPH_H))
                    .overflow_hidden()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, _| {
                                let o = bounds.origin;
                                let to = |a: [f32; 2]| o + point(px(a[0]), px(a[1]));
                                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                    for (a, b) in &lines {
                                        paint_edge(window, to(*a), to(*b), line_color);
                                    }
                                });
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(nodes),
            )
            .when(more > 0, |d| {
                d.child(
                    div()
                        .text_size(px(p.sizes.small()))
                        .text_color(fill(p.muted))
                        .child(format!("{more} more in Links")),
                )
            })
            .into_any_element()
    }

    fn render_tags(&mut self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        self.refresh_tags(cx);
        let tags = self.collect_tags(cx);
        if let (true, Some(e)) = (tags.is_empty(), &self.tags_error) {
            return empty_state(format!("Tags unavailable: {e}"), p);
        }
        if tags.is_empty() {
            return empty_state("No tags.", p);
        }
        v_flex()
            .w_full()
            .children(tags.into_iter().enumerate().map(|(i, tag)| {
                let label = format!("#{tag}");
                panel_row(("panel-tag", i), &tag, label, 0.0, true, p).on_click(cx.listener(
                    move |_, _, _, cx| {
                        cx.emit(RightPanelEvent::SearchTag(tag.clone()));
                    },
                ))
            }))
            .into_any_element()
    }
}

fn section_label(label: &'static str, p: Skin) -> impl IntoElement {
    div()
        .pb(px(4.0))
        .text_size(px(p.sizes.small()))
        .text_color(fill(p.muted))
        .child(label)
}

fn empty_state(label: impl Into<String>, p: Skin) -> AnyElement {
    div()
        .py(px(4.0))
        .text_color(fill(p.muted))
        .child(label.into())
        .into_any_element()
}

fn panel_row(
    id: (&'static str, usize),
    target: impl std::fmt::Display,
    label: String,
    indent: f32,
    muted: bool,
    p: Skin,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let (prefix, index) = id;
    div()
        .id(SharedString::from(format!("{prefix}-{target}")))
        .debug_selector(move || format!("{prefix}-{index}"))
        .w_full()
        .pl(px(indent))
        .py(px(4.0))
        .truncate()
        .cursor_pointer()
        .text_color(if muted { fill(p.muted) } else { fill(p.text) })
        .hover(move |d| d.text_color(fill(p.text)).bg(tint(p.text, ROW_HOVER)))
        .child(label)
}

impl Render for RightPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().skin();
        self.watch_editor(cx);
        let path = self.active_path(cx);
        let pdf = self
            .workspace
            .read(cx)
            .current()
            .is_some_and(rnote_pdf::is_pdf_path);
        let tab = self.shown_tab(pdf);
        let ext = self.workspace.read(cx).ext_panels(PanelSide::Right);
        let picked = ext
            .iter()
            .find(|(s, _)| Some(&s.id) == self.ext_tab.as_ref())
            .map(|(s, view)| (s.id.clone(), view.clone()));
        if tab != PanelTab::Tags {
            self.refresh_parsed(cx);
        }
        let body = match tab {
            PanelTab::Outline => self.render_outline(p, cx),
            PanelTab::Highlights => self.render_highlights(p, cx),
            PanelTab::Links => self.render_links(path.as_deref(), p, cx),
            PanelTab::Tags => self.render_tags(p, cx),
            PanelTab::Graph => self.render_graph(path.as_deref(), p, cx),
        };
        let body = match &picked {
            Some((_, view)) => view.clone().into_any_element(),
            None => body,
        };
        // With an extension panel shown, no built-in tab has the underline.
        let mark = picked.is_none().then_some(tab);
        let ext_tabs: Vec<_> = ext
            .iter()
            .map(|(spec, _)| {
                let active = picked.as_ref().is_some_and(|(id, _)| *id == spec.id);
                self.ext_tab_button(spec, active, p, cx)
            })
            .collect();
        let room = match self.is_placed {
            true => 0.,
            false => frame::room(window, cx).right,
        };
        // Under the window buttons when they are too wide to be beside the tabs.
        let is_under = room > PANEL_W - if pdf { PDF_TABS_W } else { TABS_W };
        let header = || div().h(px(HEADER_H)).flex_none();
        let tabs = h_flex()
            .id("right-panel-tabs")
            .debug_selector(|| "right-panel-tabs".into())
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .gap(px(TAB_GAP))
            .items_stretch()
            .child(self.tab_button("Outline", PanelTab::Outline, mark, p, cx))
            .children(pdf.then(|| self.tab_button("Highlights", PanelTab::Highlights, mark, p, cx)))
            .child(self.tab_button("Links", PanelTab::Links, mark, p, cx))
            .child(self.tab_button("Tags", PanelTab::Tags, mark, p, cx))
            .children((!pdf).then(|| self.tab_button("Graph", PanelTab::Graph, mark, p, cx)))
            .children(ext_tabs);
        v_flex()
            .id("right-panel")
            .debug_selector(|| "right-panel".into())
            .track_focus(&self.focus)
            .h_full()
            .bg(fill(p.page))
            .map(|d| frame::round(d, frame::RIGHT, window, cx))
            .map(|d| match self.is_placed {
                true => d.w_full(),
                false => d.w(px(PANEL_W)).flex_none().border_l_1(),
            })
            .border_color(fill(p.line))
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui_size))
            .line_height(gpui_kit::relative(UI_LINE))
            .text_color(fill(p.text))
            .when(is_under, |d| {
                d.child(frame::drag_row(header().w_full(), window))
            })
            .child(
                header()
                    .flex()
                    .w_full()
                    .pl(px(PAD_X))
                    .pr(px(if is_under { PAD_X } else { room.max(PAD_X) }))
                    .border_b_1()
                    .border_color(fill(p.line))
                    .when(!self.is_placed, |d| frame::drag_row(d, window))
                    .child(tabs),
            )
            .child(
                v_flex()
                    .id("right-panel-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(PAD_X))
                    .py(px(12.0))
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui_kit::{Modifiers, TestAppContext};

    use super::*;
    use crate::engine::Engine;
    use crate::state::Saved;
    use crate::vault::text_hash;

    #[test]
    fn extract_outline_handles_levels_front_matter_fences_and_utf8() {
        let doc = "\
---
title: Notes
tags: [a, b]
---
# Heading 1

Intro café — résumé 日本語

## Heading 2

```markdown
# Not a heading
### Also ignored
```

### Heading 3
#### Heading 4
##### Heading 5
###### Heading 6
";
        let items = outline_and_links(doc).0;
        assert_eq!(
            items,
            vec![
                OutlineItem {
                    level: 1,
                    text: "Heading 1".into(),
                    line: 4,
                },
                OutlineItem {
                    level: 2,
                    text: "Heading 2".into(),
                    line: 8,
                },
                OutlineItem {
                    level: 3,
                    text: "Heading 3".into(),
                    line: 15,
                },
                OutlineItem {
                    level: 4,
                    text: "Heading 4".into(),
                    line: 16,
                },
                OutlineItem {
                    level: 5,
                    text: "Heading 5".into(),
                    line: 17,
                },
                OutlineItem {
                    level: 6,
                    text: "Heading 6".into(),
                    line: 18,
                },
            ]
        );
    }

    #[test]
    fn extract_outline_handles_empty_and_multibyte_lines() {
        assert!(outline_and_links("").0.is_empty());
        let doc = "αβγ\nδ\n## Café\n";
        assert_eq!(
            outline_and_links(doc).0,
            vec![OutlineItem {
                level: 2,
                text: "Café".into(),
                line: 2,
            }]
        );
    }

    #[test]
    fn extract_outgoing_links_preserves_subpath_and_dedups_in_order() {
        let doc = "\
See [[Note]] and [[Note#Heading]] and [[Note|Alias]].
Also [[Other#^block]] and [[#Local]] and [[Note#Heading|Ignored dup]].
```\n[[CodeFence]]\n```
";
        let links = outline_and_links(doc).1;
        assert_eq!(
            links,
            vec![
                OutgoingLink {
                    label: "Note".into(),
                    target: "Note".into(),
                },
                OutgoingLink {
                    label: "Note#Heading".into(),
                    target: "Note#Heading".into(),
                },
                OutgoingLink {
                    label: "Other#^block".into(),
                    target: "Other#^block".into(),
                },
                OutgoingLink {
                    label: "#Local".into(),
                    target: "#Local".into(),
                },
            ]
        );
    }

    #[test]
    fn extract_outgoing_links_uses_alias_and_handles_empty() {
        assert!(outline_and_links("").1.is_empty());
        let links = outline_and_links("[[Note|Custom Label]] and [[Second#Sec|Sec Alias]]").1;
        assert_eq!(
            links,
            vec![
                OutgoingLink {
                    label: "Custom Label".into(),
                    target: "Note".into(),
                },
                OutgoingLink {
                    label: "Sec Alias".into(),
                    target: "Second#Sec".into(),
                },
            ]
        );
    }

    #[test]
    fn extract_outline_counts_newlines_only() {
        let heading = |line| {
            vec![OutlineItem {
                level: 1,
                text: "H".into(),
                line,
            }]
        };
        assert_eq!(outline_and_links("a\r\nb\r\n# H\r\n").0, heading(2));
        assert_eq!(outline_and_links("a\rb\n# H\n").0, heading(1));
    }

    #[test]
    fn extract_outline_numbers_many_headings_in_one_pass() {
        let doc: String = (0..2000).map(|i| format!("# H{i}\n\ntext\n")).collect();
        let items = outline_and_links(&doc).0;
        assert_eq!(items.len(), 2000);
        assert!(items.iter().enumerate().all(|(i, h)| h.line == i * 3));
    }

    struct Fixture {
        panel: Entity<RightPanel>,
        vault: Entity<Vault>,
    }

    fn fixture(
        name: Option<&str>,
        cx: &mut TestAppContext,
    ) -> (Fixture, gpui_kit::VisualTestContext) {
        let data = crate::test_dir();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Look::default());
            cx.set_global(Saved::load_from(data));
            cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
        });
        let note = "# Top\n\nSee [[Other]].\n";
        let name = name.map(str::to_string);
        let vault = cx.update(|cx| {
            cx.new(|cx| {
                let mut v = Vault::bare("/vault".into(), cx);
                v.name = name;
                v.files = Arc::new(["Main.md", "Other.md"].iter().collect());
                v.notes.insert(
                    "Main.md".into(),
                    NoteBody::Text(note.into(), text_hash(note).into()),
                );
                v
            })
        });
        let ws = cx.update(|cx| cx.new(|cx| Workspace::new(vault.clone(), cx)));
        ws.update(cx, |w, cx| w.open_note("Main.md", cx));
        let (panel, vcx) = cx.add_window_view({
            let vault = vault.clone();
            |_, cx| RightPanel::new(vault, ws, cx)
        });
        (Fixture { panel, vault }, vcx.clone())
    }

    fn redraw(vcx: &mut gpui_kit::VisualTestContext) {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn set_note(f: &Fixture, text: &str, vcx: &mut gpui_kit::VisualTestContext) {
        f.vault.update(vcx, |v, cx| {
            v.notes.insert(
                "Main.md".into(),
                NoteBody::Text(text.into(), text_hash(text).into()),
            );
            cx.notify();
        });
    }

    fn parsed_key(f: &Fixture, vcx: &gpui_kit::VisualTestContext) -> Option<(String, u64)> {
        f.panel.read_with(vcx, |p, _| p.parsed_key())
    }

    #[gpui_kit::test]
    fn an_unchanged_note_is_not_parsed_again_and_the_tags_tab_never_parses(
        cx: &mut TestAppContext,
    ) {
        let (f, mut vcx) = fixture(None, cx);
        redraw(&mut vcx);
        let first = parsed_key(&f, &vcx).expect("parsed");
        f.panel.update(&mut vcx, |p, _| {
            p.parsed.as_mut().unwrap().3.clear();
        });
        f.panel.update(&mut vcx, |_, cx| cx.notify());
        redraw(&mut vcx);
        assert_eq!(parsed_key(&f, &vcx).unwrap(), first);
        assert!(
            f.panel
                .read_with(&vcx, |p, _| p.parsed.as_ref().unwrap().3.is_empty()),
            "a redraw at the same stamp keeps the cache"
        );

        f.panel
            .update(&mut vcx, |p, cx| p.set_tab(PanelTab::Tags, cx));
        set_note(&f, "# One\n\n## Two\n", &mut vcx);
        redraw(&mut vcx);
        assert_eq!(parsed_key(&f, &vcx), None, "no parse on Tags");

        f.panel
            .update(&mut vcx, |p, cx| p.set_tab(PanelTab::Outline, cx));
        redraw(&mut vcx);
        assert_ne!(parsed_key(&f, &vcx).unwrap(), first);
        assert!(vcx.debug_bounds("outline-item-1").is_some());
    }

    #[gpui_kit::test]
    fn tags_go_stale_only_when_the_tree_changes(cx: &mut TestAppContext) {
        let (f, mut vcx) = fixture(None, cx);
        let stale = |f: &Fixture, vcx: &gpui_kit::VisualTestContext| {
            f.panel.read_with(vcx, |p, _| p.tags_stale)
        };
        f.panel.update(&mut vcx, |p, _| p.tags_stale = false);
        f.vault.update(&mut vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
        assert!(!stale(&f, &vcx), "an unrelated vault change");
        f.vault.update(&mut vcx, |v, cx| {
            v.tree_rev += 1;
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(stale(&f, &vcx), "a tree change");
    }

    fn row(tag: &str) -> TagRow {
        TagRow { tag: tag.into() }
    }

    fn engine_error() -> EngineError {
        EngineError {
            kind: None,
            message: "down".into(),
        }
    }

    #[gpui_kit::test]
    fn a_new_graph_neighbor_cannot_take_a_click_on_another_note(cx: &mut TestAppContext) {
        let (f, mut vcx) = fixture(None, cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        let _sub = vcx.update(|_, cx| {
            cx.subscribe(&f.panel, move |_, ev: &RightPanelEvent, _| {
                log.borrow_mut().push(ev.clone())
            })
        });
        f.panel
            .update(&mut vcx, |p, cx| p.set_tab(PanelTab::Graph, cx));
        redraw(&mut vcx);
        let at = vcx.debug_bounds("local-node-1").unwrap().center();
        vcx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Modifiers::none());
        f.vault.update(&mut vcx, |v, cx| {
            v.files = Arc::new(["Main.md", "Other.md", "Z.md"].iter().collect());
            v.tree_rev += 1;
            cx.notify();
        });
        set_note(&f, "[[Z]]", &mut vcx);
        redraw(&mut vcx);
        assert_eq!(
            f.panel.update(&mut vcx, |p, cx| p.resolved_outgoing(cx)),
            ["Z.md"]
        );
        vcx.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Modifiers::none());
        assert!(
            !events
                .borrow()
                .contains(&RightPanelEvent::OpenLink("Z.md".into()))
        );
    }

    #[gpui_kit::test]
    fn a_late_tag_cannot_take_a_click_on_another_tag(cx: &mut TestAppContext) {
        let (f, mut vcx) = fixture(Some("v"), cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        let _sub = vcx.update(|_, cx| {
            cx.subscribe(&f.panel, move |_, ev: &RightPanelEvent, _| {
                log.borrow_mut().push(ev.clone())
            })
        });
        f.panel.update(&mut vcx, |p, cx| {
            p.set_tab(PanelTab::Tags, cx);
            p.tags_stale = false;
            p.apply_tags(p.tags_gen, Ok(vec![row("z")]), cx);
        });
        redraw(&mut vcx);
        let at = vcx.debug_bounds("panel-tag-0").unwrap().center();
        vcx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Modifiers::none());
        f.panel.update(&mut vcx, |p, cx| {
            p.apply_tags(p.tags_gen, Ok(vec![row("a"), row("z")]), cx)
        });
        redraw(&mut vcx);
        vcx.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Modifiers::none());
        assert!(
            !events
                .borrow()
                .contains(&RightPanelEvent::SearchTag("a".into()))
        );

        events.borrow_mut().clear();
        let moved = vcx.debug_bounds("panel-tag-1").unwrap().center();
        vcx.simulate_mouse_down(moved, gpui_kit::MouseButton::Left, Modifiers::none());
        f.panel.update(&mut vcx, |p, cx| {
            p.apply_tags(p.tags_gen, Ok(vec![row("z")]), cx)
        });
        redraw(&mut vcx);
        vcx.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Modifiers::none());
        assert!(
            events
                .borrow()
                .contains(&RightPanelEvent::SearchTag("z".into()))
        );
    }

    #[gpui_kit::test]
    fn a_stale_tags_reply_is_dropped_and_a_current_one_is_kept(cx: &mut TestAppContext) {
        let (f, mut vcx) = fixture(Some("v"), cx);
        let tags = |f: &Fixture, vcx: &gpui_kit::VisualTestContext| {
            f.panel.read_with(vcx, |p, _| p.tags.clone())
        };
        f.panel.update(&mut vcx, |p, cx| {
            p.tags_gen = 2;
            p.apply_tags(1, Ok(vec![row("#old")]), cx);
        });
        assert!(tags(&f, &vcx).is_empty(), "generation 1 lost to 2");
        f.panel.update(&mut vcx, |p, cx| {
            p.apply_tags(2, Ok(vec![row("#b"), row("a"), row("#a")]), cx);
        });
        assert_eq!(tags(&f, &vcx), ["a", "b"]);
        f.panel.update(&mut vcx, |p, cx| {
            p.tags_gen = 3;
            p.apply_tags(2, Err(engine_error()), cx);
        });
        assert!(f.panel.read_with(&vcx, |p, _| p.tags_error.is_none()));
    }

    #[gpui_kit::test]
    fn a_tags_error_is_kept_without_a_refetch_or_a_local_scan(cx: &mut TestAppContext) {
        let (f, mut vcx) = fixture(Some("v"), cx);
        f.panel.update(&mut vcx, |p, cx| {
            p.tags_stale = false;
            p.tags_gen = 1;
            p.apply_tags(1, Err(engine_error()), cx);
        });
        let (stale, gen_, error) = f.panel.read_with(&vcx, |p, _| {
            (p.tags_stale, p.tags_gen, p.tags_error.clone())
        });
        assert!(!stale, "no refetch on the next frame");
        assert_eq!(gen_, 1);
        assert_eq!(error.as_deref(), Some("down"));
        let tags = f.panel.read_with(&vcx, |p, cx| p.collect_tags(cx));
        assert!(tags.is_empty(), "the note scan is for a missing engine");
    }

    #[gpui_kit::test]
    fn right_panel_renders_tabs_and_emits_events(cx: &mut TestAppContext) {
        let data = crate::test_dir();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Look::default());
            cx.set_global(Saved::load_from(data));
            cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
        });
        let note = "# Top\n\nSee [[Other#Part]] and #rust.\n\n## Sub\n";
        let vault = cx.update(|cx| {
            cx.new(|cx| {
                let mut v = Vault::bare("/vault".into(), cx);
                v.files = Arc::new(["Main.md", "Other.md"].iter().collect());
                v.notes.insert(
                    "Main.md".into(),
                    NoteBody::Text(note.into(), text_hash(note).into()),
                );
                v
            })
        });
        let ws = cx.update(|cx| cx.new(|cx| Workspace::new(vault.clone(), cx)));
        ws.update(cx, |w, cx| w.open_note("Main.md", cx));
        let (panel, vcx) = cx.add_window_view(|_, cx| RightPanel::new(vault, ws, cx));
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        let _sub = vcx.update(|_, cx| {
            cx.subscribe(&panel, move |_, ev: &RightPanelEvent, _| {
                log.borrow_mut().push(ev.clone());
            })
        });

        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let at = vcx
            .debug_bounds("outline-item-0")
            .expect("first outline item")
            .center();
        vcx.simulate_click(at, Modifiers::none());
        let at = vcx
            .debug_bounds("outline-item-1")
            .expect("second outline item")
            .center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();

        panel.update(vcx, |p, cx| p.set_tab(PanelTab::Links, cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let at = vcx
            .debug_bounds("panel-outlink-0")
            .expect("outgoing link item")
            .center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();

        panel.update(vcx, |p, cx| p.set_tab(PanelTab::Graph, cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let at = vcx
            .debug_bounds("local-node-1")
            .expect("the linked note")
            .center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();

        panel.update(vcx, |p, cx| p.set_tab(PanelTab::Tags, cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let at = vcx.debug_bounds("panel-tag-0").expect("tag item").center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();

        assert_eq!(
            *events.borrow(),
            vec![
                RightPanelEvent::JumpToLine(0),
                RightPanelEvent::JumpToLine(4),
                RightPanelEvent::OpenLink("Other#Part".into()),
                RightPanelEvent::OpenLink("Other.md".into()),
                RightPanelEvent::SearchTag("rust".into()),
            ]
        );
    }
}
