//! The Cmd+K finder: one box over the window for notes, text in notes and commands.
//! Note names rank on the UI thread with nucleo; text search and the preview go to the engine.

mod rank;
#[cfg(test)]
mod tests;

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{Icon, IconName, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, App, BoxShadow, ClickEvent, Context, Div, Entity, EventEmitter,
    FocusHandle, Focusable, HighlightStyle, ScrollHandle, SharedString, StyledText, Subscription,
    Task, Window, div, hsla, point, px,
};
use rnote_client::proto::Op;
use rnote_client::script::theme::{PartState, SkinPart};
use serde::Deserialize;

use crate::commands::spell;
use crate::drawn::{Drawn, Paper};
use crate::dress::Dress;
use crate::engine::{EngineError, NoteText};
use crate::paths::Paths;
use crate::theme::{Look, Skin, fill, tint, window_font};
use rank::{Ranker, folder, match_ranges, stem, words};

/// The key context of the finder.
pub const FINDER: &str = "Finder";
/// A pause in typing this long sends the text search.
pub const SEARCH_PAUSE: Duration = Duration::from_millis(60);
const NOTE_LIMIT: usize = 20;
const TEXT_LIMIT: usize = 20;
/// Commands shown with notes and text; a `>` query shows them all.
const MIXED_COMMANDS: usize = 3;
/// The preview reads only this much of a note.
const PREVIEW_BYTES: usize = 6000;
/// The preview of a text hit starts this many lines above it.
const PREVIEW_CONTEXT: usize = 2;

const TOP: f32 = 72.0;
const BOX_MAX_W: f32 = 920.0;
const BOX_PAD_X: f32 = 32.0;
/// The height of the list, and the least of it in a low window.
const LIST_H: f32 = 470.0;
const LIST_MIN_H: f32 = 120.0;
/// The pads of the lines above and below the list, and the room under the box.
const AROUND_LIST: f32 = 64.0;
/// The height of a line, as a part of the text size.
const LINE: f32 = 1.618;
const LIST_W: f32 = 420.0;
const QUERY_PX: f32 = 18.0;
const ROW_PX: f32 = 13.0;
const SMALL_PX: f32 = 12.0;
const GROUP_PX: f32 = 11.0;
const PREVIEW_PX: f32 = 15.0;
const PREVIEW_TITLE_PX: f32 = 21.0;
/// The selected row, as ink over paper (#F1F1EE on white).
const SELECTED: f32 = 0.06;
/// The window under the box.
const DIM: f32 = 0.18;

gpui_kit::actions!(rnote, [InsertLink]);

/// Binds the finder's own keys. Up, Down, Return and Escape come from the query field.
pub fn bind_keys(cx: &mut App) {
    let key = crate::commands::bind("secondary-l", Box::new(InsertLink), Some(FINDER), cx);
    cx.bind_keys([key]);
}

/// A boxed engine reply, as `Engine::call::<serde_json::Value>` gives it.
pub type Reply = Pin<Box<dyn Future<Output = Result<serde_json::Value, EngineError>>>>;
/// Sends one engine op (`Search` or `Read`) for the open vault.
pub type EngineCall = Rc<dyn Fn(Op) -> Reply>;

/// A command the finder lists. The caller runs `action` when it gets `FinderEvent::Run`.
pub struct Command {
    pub name: SharedString,
    /// The key as the user reads it, such as "Cmd+\\".
    pub key_hint: SharedString,
    /// Other words that find it.
    pub words: SharedString,
    pub action: Box<dyn Action>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinderEvent {
    /// Open the file; `line` (1-based) is set for a text hit in a note.
    Open {
        path: String,
        line: Option<usize>,
        /// Set for a text hit in a PDF (1-based).
        page: Option<usize>,
        split: bool,
    },
    InsertLink {
        path: String,
    },
    /// Run the command at this index of the list given to `Finder::new`.
    Run(usize),
    /// The template file at this vault path was picked in a `Finder::templates` box.
    PickTemplate {
        path: String,
    },
    Dismiss,
    /// The keyboard went elsewhere, as when a shortcut closed the tab under the finder.
    /// The finder closes and leaves the focus where it went.
    FocusLost,
}

/// One row of a `search` reply.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Hit {
    pub path: String,
    pub line: Option<usize>,
    /// The page of a hit in a PDF (1-based).
    #[serde(default)]
    pub page: Option<usize>,
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Note(usize),
    Text(usize),
    Command(usize),
}

struct Preview {
    path: String,
    line: Option<usize>,
    /// None while the read is on the way.
    body: Option<Result<String, String>>,
}

/// What the box lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Notes, text in notes and commands.
    All,
    /// The files of the templates folder, and nothing else.
    Templates,
}

pub struct Finder {
    mode: Mode,
    input: Entity<InputState>,
    paths: Arc<Paths>,
    commands: Vec<Command>,
    call: EngineCall,
    ranker: Ranker,
    query: String,
    notes: Vec<usize>,
    note_total: usize,
    hits: Vec<Hit>,
    cmds: Vec<usize>,
    selected: usize,
    navigated: bool,
    /// "N results in M ms", or why the search failed.
    status: String,
    search_task: Option<Task<()>>,
    preview: Option<Preview>,
    preview_task: Option<Task<()>>,
    scroll: ScrollHandle,
    /// What the skins of the window drew.
    drawn: Option<(Entity<Drawn>, Subscription)>,
    _input_sub: Subscription,
    _focus_sub: Subscription,
}

impl EventEmitter<FinderEvent> for Finder {}

impl Focusable for Finder {
    /// The query field: focusing the finder puts the caret in it.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Finder {
    /// `paths` are the vault's notes in the order an empty query lists them.
    pub fn new(
        paths: Arc<Paths>,
        commands: Vec<Command>,
        call: EngineCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Finder {
        Finder::build(Mode::All, paths, commands, call, window, cx)
    }

    pub fn set_drawn(&mut self, drawn: Entity<Drawn>, cx: &mut Context<Self>) {
        let events = cx.observe(&drawn, |_, _, cx| cx.notify());
        self.drawn = Some((drawn, events));
    }

    /// A box over the template files `paths`; Return gives `FinderEvent::PickTemplate`.
    pub fn templates(
        paths: Arc<Paths>,
        call: EngineCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Finder {
        Finder::build(Mode::Templates, paths, Vec::new(), call, window, cx)
    }

    fn build(
        mode: Mode,
        paths: Arc<Paths>,
        commands: Vec<Command>,
        call: EngineCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Finder {
        let placeholder = match mode {
            Mode::All => "Find notes and commands",
            Mode::Templates => "Insert template",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                let q = input.read(cx).value().to_string();
                this.set_query(q, cx);
            }
        });
        let focus = input.focus_handle(cx);
        let focus_sub = cx.on_focus_out(&focus, window, |_, _, _, cx| {
            cx.emit(FinderEvent::FocusLost);
        });
        let mut f = Finder {
            mode,
            input,
            paths,
            commands,
            call,
            ranker: Ranker::new(),
            query: String::new(),
            notes: Vec::new(),
            note_total: 0,
            hits: Vec::new(),
            cmds: Vec::new(),
            selected: 0,
            navigated: false,
            status: String::new(),
            search_task: None,
            preview: None,
            preview_task: None,
            drawn: None,
            scroll: ScrollHandle::new(),
            _input_sub: sub,
            _focus_sub: focus_sub,
        };
        f.set_query(String::new(), cx);
        f
    }

    pub fn command(&self, ix: usize) -> Option<&Command> {
        self.commands.get(ix)
    }

    fn rows(&self) -> Vec<Row> {
        let notes = self.notes.iter().map(|&i| Row::Note(i));
        let text = (0..self.hits.len()).map(Row::Text);
        let cmds = self.cmds.iter().map(|&i| Row::Command(i));
        notes.chain(text).chain(cmds).collect()
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        let started = Instant::now();
        self.selected = 0;
        self.navigated = false;
        self.search_task = None;
        self.hits.clear();
        if self.mode == Mode::Templates {
            self.cmds.clear();
            (self.notes, self.note_total) = self.ranker.notes(&self.paths, &query, NOTE_LIMIT);
        } else if let Some(rest) = query.strip_prefix('>') {
            self.notes.clear();
            self.note_total = 0;
            self.cmds = self.rank_commands(rest);
        } else {
            (self.notes, self.note_total) = self.ranker.notes(&self.paths, &query, NOTE_LIMIT);
            if query.trim().is_empty() {
                self.cmds.clear();
            } else {
                self.cmds = self.rank_commands(&query);
                self.cmds.truncate(MIXED_COMMANDS);
                self.search_task = Some(self.search(query.clone(), started, cx));
            }
        }
        self.query = query;
        self.set_status(started.elapsed());
        self.after_select(cx);
    }

    /// The commands that match `query` by name, then the ones that match by their words.
    fn rank_commands(&mut self, query: &str) -> Vec<usize> {
        let names: Vec<&str> = self.commands.iter().map(|c| c.name.as_ref()).collect();
        let words: Vec<&str> = self.commands.iter().map(|c| c.words.as_ref()).collect();
        let mut found = self.ranker.names(&names, query);
        let more = self.ranker.names(&words, query);
        let more: Vec<usize> = more.into_iter().filter(|i| !found.contains(i)).collect();
        found.extend(more);
        found
    }

    fn set_status(&mut self, took: Duration) {
        let n = self.note_total + self.hits.len() + self.cmds.len();
        let word = if n == 1 { "result" } else { "results" };
        self.status = format!("{n} {word} in {} ms", took.as_millis());
    }

    /// Waits for a pause in typing, then asks the engine. A newer key drops this task.
    fn search(&self, query: String, started: Instant, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_PAUSE).await;
            let op = Op::Search {
                query,
                limit: TEXT_LIMIT,
            };
            let Ok(reply) = this.update(cx, |this, _| (this.call)(op)) else {
                return;
            };
            let r = reply.await;
            this.update(cx, |this, cx| this.got_hits(r, started, cx))
                .ok();
        })
    }

    fn got_hits(
        &mut self,
        r: Result<serde_json::Value, EngineError>,
        started: Instant,
        cx: &mut Context<Self>,
    ) {
        let chosen = self
            .navigated
            .then(|| self.rows().get(self.selected).copied())
            .flatten();
        let hits = r.and_then(|v| {
            serde_json::from_value::<Vec<Hit>>(v).map_err(|e| EngineError {
                kind: None,
                message: e.to_string(),
            })
        });
        match hits {
            Ok(h) => {
                self.hits = h;
                self.set_status(started.elapsed());
            }
            Err(e) => {
                self.hits.clear();
                self.status = format!("Text search failed: {e}");
            }
        }
        let rows = self.rows();
        self.selected = chosen
            .and_then(|row| rows.iter().position(|r| *r == row))
            .unwrap_or(0);
        self.after_select(cx);
    }

    fn move_by(&mut self, step: isize, cx: &mut Context<Self>) {
        let last = self.rows().len().saturating_sub(1);
        self.navigated = true;
        self.selected = self.selected.saturating_add_signed(step).min(last);
        self.after_select(cx);
    }

    /// The selected file, line and page, for a note or text row.
    fn target(&self) -> Option<(String, Option<usize>, Option<usize>)> {
        match self.rows().get(self.selected)? {
            Row::Note(i) => Some((self.paths[*i].to_string(), None, None)),
            Row::Text(i) => {
                let h = &self.hits[*i];
                Some((h.path.clone(), h.line, h.page))
            }
            Row::Command(_) => None,
        }
    }

    fn after_select(&mut self, cx: &mut Context<Self>) {
        let groups = [self.notes.len(), self.hits.len(), self.cmds.len()];
        self.scroll
            .scroll_to_item(list_child(groups, self.selected));
        match self.target() {
            None => {
                self.preview = None;
                self.preview_task = None;
            }
            // A PDF's bytes are not text, so its preview reads nothing.
            Some((path, ..))
                if rnote_pdf::is_pdf_path(&path) || rnote_core::is_sealed_path(&path) =>
            {
                self.preview_task = None;
                self.preview = Some(Preview {
                    path,
                    line: None,
                    body: None,
                });
            }
            Some((path, line, _)) => {
                if let Some(p) = self.preview.as_mut().filter(|p| p.path == path) {
                    p.line = line;
                } else {
                    self.preview_task = Some(self.read(path.clone(), cx));
                    self.preview = Some(Preview {
                        path,
                        line,
                        body: None,
                    });
                }
            }
        }
        cx.notify();
    }

    fn read(&self, path: String, cx: &mut Context<Self>) -> Task<()> {
        let reply = (self.call)(Op::Read { path: path.clone() });
        cx.spawn(async move |this, cx| {
            let body = match reply.await {
                Ok(v) => serde_json::from_value::<NoteText>(v)
                    .map(|n| n.text)
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            this.update(cx, |this, cx| {
                if let Some(p) = this.preview.as_mut().filter(|p| p.path == path) {
                    p.body = Some(body);
                    cx.notify();
                }
            })
            .ok();
        })
    }

    fn confirm(&mut self, split: bool, cx: &mut Context<Self>) {
        match self.rows().get(self.selected) {
            Some(Row::Command(i)) => cx.emit(FinderEvent::Run(*i)),
            Some(_) => {
                if let Some((path, line, page)) = self.target() {
                    cx.emit(match self.mode {
                        Mode::All => FinderEvent::Open {
                            path,
                            line,
                            page,
                            split,
                        },
                        Mode::Templates => FinderEvent::PickTemplate { path },
                    });
                }
            }
            None => {}
        }
    }

    fn on_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(-1, cx);
        cx.stop_propagation();
    }

    fn on_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(1, cx);
        cx.stop_propagation();
    }

    fn on_enter(&mut self, e: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        self.confirm(e.secondary, cx);
        cx.stop_propagation();
    }

    fn on_escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(FinderEvent::Dismiss);
        cx.stop_propagation();
    }

    fn on_insert_link(&mut self, _: &InsertLink, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::All
            && let Some((path, ..)) = self.target()
        {
            cx.emit(FinderEvent::InsertLink { path });
        }
    }

    fn render_row(
        &self,
        ix: usize,
        row: Row,
        words: &[String],
        p: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (main, sub, key): (AnyElement, String, Option<SharedString>) = match row {
            Row::Note(i) => {
                let path = &self.paths[i];
                (
                    stem(path).to_string().into_any_element(),
                    folder(path),
                    None,
                )
            }
            Row::Text(i) => {
                let h = &self.hits[i];
                let snippet = h.snippet.clone().unwrap_or_default();
                (
                    highlighted(snippet, words, p).into_any_element(),
                    place(h),
                    None,
                )
            }
            Row::Command(i) => {
                let c = &self.commands[i];
                (
                    c.name.clone().into_any_element(),
                    String::new(),
                    Some(c.key_hint.clone()),
                )
            }
        };
        let selected = ix == self.selected;
        let dress = Dress::new(SkinPart::Result, cx);
        let quiet = fill(dress.inside(selected).muted);
        div()
            .id(match row {
                Row::Note(i) => ("finder-note", i).into(),
                Row::Command(i) => ("finder-command", i).into(),
                Row::Text(i) => {
                    let hit = &self.hits[i];
                    gpui_kit::ElementId::named_usize(
                        format!("finder-text-{}-{:?}-{:?}", hit.path, hit.line, hit.page),
                        i,
                    )
                }
            })
            .debug_selector(move || format!("finder-row-{ix}"))
            .flex_none()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(p.sizes.corner(7.0)))
            .map(|d| dress.plain(d, p.text))
            .when(selected, |d| {
                dress.state(d, PartState::Selected, SELECTED, None)
            })
            .when(!selected && dress.has(PartState::Hover), |d| {
                d.hover(|d| dress.again(d, PartState::Hover))
            })
            .when(dress.has(PartState::Pressed), |d| {
                d.active(|d| dress.again(d, PartState::Pressed))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let Some(index) = this.rows().iter().position(|r| *r == row) else {
                    return;
                };
                this.selected = index;
                this.after_select(cx);
                this.confirm(false, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().child(main))
                    .children(key.map(|k| {
                        div()
                            .ml_auto()
                            .pl(px(12.0))
                            .text_size(px(p.sizes.ui(SMALL_PX)))
                            .text_color(quiet)
                            .child(k)
                    })),
            )
            .when(!sub.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(p.sizes.ui(SMALL_PX)))
                        .text_color(quiet)
                        .truncate()
                        .child(sub),
                )
            })
            .into_any_element()
    }

    fn render_list(&self, p: &Skin, cx: &mut Context<Self>) -> impl IntoElement {
        let words = words(&self.query);
        let rows = self.rows();
        let mut children: Vec<AnyElement> = Vec::new();
        let mut last_group = None;
        for (ix, row) in rows.into_iter().enumerate() {
            let group = match row {
                Row::Note(_) if self.mode == Mode::Templates => "Templates",
                Row::Note(_) => "Notes",
                Row::Text(_) => "Text",
                Row::Command(_) => "Commands",
            };
            if last_group != Some(group) {
                children.push(
                    div()
                        .flex_none()
                        .px(px(10.0))
                        .pt(px(if last_group.is_none() { 8.0 } else { 12.0 }))
                        .pb(px(4.0))
                        .text_size(px(p.sizes.ui(GROUP_PX)))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(fill(p.muted))
                        .child(group)
                        .into_any_element(),
                );
                last_group = Some(group);
            }
            children.push(self.render_row(ix, row, &words, p, cx));
        }
        div()
            .id("finder-list")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .flex_none()
            .w(px(LIST_W))
            .p(px(8.0))
            .border_r_1()
            .border_color(fill(p.line))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .line_height(gpui_kit::relative(1.35))
            .children(children)
    }

    fn render_preview(&self, p: &Skin) -> impl IntoElement {
        let pane = div()
            .flex_1()
            .min_w_0()
            .px(px(30.0))
            .py(px(22.0))
            .overflow_hidden();
        let Some(pv) = &self.preview else {
            return pane;
        };
        let words = words(&self.query);
        if rnote_pdf::is_pdf_path(&pv.path) {
            return self.render_pdf_preview(pane, &pv.path, &words, p);
        }
        let (head, body) = match &pv.body {
            None => (folder(&pv.path), None),
            Some(Err(e)) => (format!("Cannot read the note: {e}"), None),
            Some(Ok(text)) => {
                let n = match_ranges(text, &words).len();
                let place = folder(&pv.path);
                let head = match (place.is_empty(), n) {
                    (_, 0) => place,
                    (true, n) => format!("{n} {}", if n == 1 { "match" } else { "matches" }),
                    (false, n) => {
                        format!("{place}, {n} {}", if n == 1 { "match" } else { "matches" })
                    }
                };
                (head, Some(excerpt(text, pv.line)))
            }
        };
        pane.child(preview_head(head, p))
            .child(preview_title(&pv.path, p))
            .children(body.map(|paras| {
                div()
                    .text_size(px(p.sizes.ui(PREVIEW_PX)))
                    .line_height(gpui_kit::relative(1.6))
                    .text_color(fill(p.text))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(paras.into_iter().map(|t| highlighted(t, &words, p)))
            }))
    }

    /// The preview of a PDF: its name, and the page and text of a hit in it.
    fn render_pdf_preview(&self, pane: Div, path: &str, words: &[String], p: &Skin) -> Div {
        let hit = match self.rows().get(self.selected) {
            Some(Row::Text(i)) => self.hits.get(*i),
            _ => None,
        };
        pane.child(preview_head(folder(path), p))
            .child(preview_title(path, p))
            .children(hit.and_then(|h| h.page).map(|n| {
                div()
                    .debug_selector(move || format!("finder-pdf-page-{n}"))
                    .text_size(px(p.sizes.ui(SMALL_PX)))
                    .text_color(fill(p.muted))
                    .mb(px(8.0))
                    .child(format!("Page {n}"))
            }))
            .children(hit.and_then(|h| h.snippet.clone()).map(|text| {
                div()
                    .text_size(px(p.sizes.ui(PREVIEW_PX)))
                    .line_height(gpui_kit::relative(1.6))
                    .text_color(fill(p.text))
                    .child(highlighted(text, words, p))
            }))
    }
}

/// The small line above the preview's title.
fn preview_head(text: String, p: &Skin) -> Div {
    div()
        .text_size(px(p.sizes.ui(SMALL_PX)))
        .text_color(fill(p.muted))
        .mb(px(8.0))
        .child(text)
}

fn preview_title(path: &str, p: &Skin) -> Div {
    div()
        .text_size(px(p.sizes.ui(PREVIEW_TITLE_PX)))
        .text_color(fill(p.text))
        .mb(px(10.0))
        .child(stem(path).to_string())
}

/// Where a text hit is: the file, then its page or line.
fn place(hit: &Hit) -> String {
    let name = stem(&hit.path);
    match (hit.page, hit.line) {
        (Some(n), _) => format!("{name}, p. {n}"),
        (None, Some(n)) => format!("{name}, line {n}"),
        (None, None) => name.to_string(),
    }
}

/// The index among the list's children (group labels count) of row `ix`,
/// for groups of these sizes; an empty group has no label.
fn list_child(groups: [usize; 3], ix: usize) -> usize {
    let mut before = 0;
    let mut labels = 0;
    for n in groups.into_iter().filter(|&n| n > 0) {
        labels += 1;
        if ix < before + n {
            break;
        }
        before += n;
    }
    ix + labels
}

/// `text` with each of `words` on the highlighter color.
fn highlighted(text: String, words: &[String], p: &Skin) -> StyledText {
    let style = HighlightStyle {
        background_color: Some(fill(p.highlight)),
        ..Default::default()
    };
    let ranges = match_ranges(&text, words);
    StyledText::new(text).with_highlights(ranges.into_iter().map(move |r| (r, style)))
}

/// The paragraphs the preview shows: from a little above `line`, without a leading
/// `# Title` line (the title is shown above), cut to `PREVIEW_BYTES`.
fn excerpt(text: &str, line: Option<usize>) -> Vec<String> {
    let filtered = rnote_core::without_secret_parts(text);
    let text = filtered.as_ref();
    let from = line.map_or(0, |l| l.saturating_sub(1 + PREVIEW_CONTEXT));
    let mut lines = text.lines().skip(from).peekable();
    if from == 0 && lines.peek().is_some_and(|l| l.starts_with("# ")) {
        lines.next();
    }
    let mut paras = Vec::new();
    let mut cur = String::new();
    let mut size = 0;
    for l in lines {
        if size > PREVIEW_BYTES {
            break;
        }
        size += l.len() + 1;
        if l.trim().is_empty() {
            if !cur.is_empty() {
                paras.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(l.trim());
    }
    if !cur.is_empty() {
        paras.push(cur);
    }
    paras
}

impl Render for Finder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().skin();
        let query_row = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .px(px(20.0))
            .py(px(16.0))
            .border_b_1()
            .border_color(fill(p.line))
            .child(
                Icon::new(IconName::Search)
                    .size(px(p.sizes.ui(QUERY_PX)))
                    .flex_none()
                    .text_color(fill(p.muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(p.sizes.ui(QUERY_PX)))
                    .child(
                        Input::new(&self.input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(p.sizes.ui(SMALL_PX)))
                    .text_color(fill(p.muted))
                    .child(self.status.clone()),
            );
        let small = px(p.sizes.ui(SMALL_PX));
        let hints = div()
            .flex()
            // One line, and a hint with no room in it goes away.
            .flex_wrap()
            .h((small * LINE).round())
            .line_height((small * LINE).round())
            .overflow_hidden()
            .gap_x(px(18.0))
            .text_size(small)
            .text_color(fill(p.muted))
            .child(format!("{} opens", spell("enter", cx)))
            .child(format!("{} opens in a split", spell("secondary-enter", cx)))
            .child(format!("{} inserts a link", spell("secondary-l", cx)))
            .child("Up and down move")
            .child(div().ml_auto().child("Type > for commands only"));
        let hints = div()
            .px(px(20.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(fill(p.line))
            .child(hints);
        let shadow = BoxShadow {
            color: hsla(215.0 / 360.0, 0.2, 0.1, 0.25),
            offset: point(px(0.0), px(24.0)),
            blur_radius: px(60.0),
            spread_radius: px(0.0),
            inset: false,
        };
        let drawn = self.drawn.as_ref().map(|(drawn, _)| drawn.clone());
        let paper = drawn.and_then(|drawn| Paper::new("search", &drawn, cx));
        let lines = p.sizes.ui(QUERY_PX + SMALL_PX) * LINE;
        let around = AROUND_LIST + lines + paper.as_ref().map_or(0.0, Paper::height_around);
        let room = crate::frame::inside(window).size.height.as_f32() - TOP - around;
        let body = v_flex()
            .child(query_row)
            .child(
                div()
                    .flex()
                    .h(px(room.clamp(LIST_MIN_H, LIST_H)))
                    .child(self.render_list(&p, cx))
                    .child(self.render_preview(&p)),
            )
            .child(hints);
        let panel = div()
            .id("finder-box")
            .debug_selector(|| "finder-box".into())
            .w_full()
            .max_w(px(BOX_MAX_W))
            .when(paper.is_none(), |d| {
                d.bg(fill(p.page))
                    .rounded(px(p.sizes.corner(10.0)))
                    .border_1()
                    .border_color(tint(p.text, 0.08))
                    .overflow_hidden()
                    .shadow(vec![shadow.clone()])
            })
            .flex()
            .flex_col()
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui(ROW_PX)))
            .text_color(fill(p.text))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(FinderEvent::Dismiss)))
            .child(match &paper {
                Some(paper) => {
                    let me = cx.weak_entity();
                    let close = move |_: &mut Window, cx: &mut App| {
                        me.update(cx, |_, cx| cx.emit(FinderEvent::Dismiss)).ok();
                    };
                    paper.around(body, p, shadow, close, cx)
                }
                None => body,
            });
        div()
            .key_context(FINDER)
            .capture_action(cx.listener(Self::on_up))
            .capture_action(cx.listener(Self::on_down))
            .capture_action(cx.listener(Self::on_enter))
            .capture_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_insert_link))
            .absolute()
            .inset_0()
            .bg(hsla(0.0, 0.0, 0.0, DIM))
            .map(|d| crate::frame::round(d, crate::frame::ALL, window, cx))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(TOP))
            .px(px(BOX_PAD_X))
            .child(panel)
    }
}
