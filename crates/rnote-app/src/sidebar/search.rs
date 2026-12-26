//! The Search tab: a vault search box with the matches grouped under their notes.

use std::time::Duration;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Entity, Subscription, Task, WeakEntity, Window, div, px,
};
use rnote_client::proto::Op;

use super::{Sidebar, View};
use crate::engine::EngineError;
use crate::finder::{EngineCall, Hit};
use crate::style::{MEDIUM, SIDEBAR_PAD_X};
use crate::theme::{Skin, fill, tint};
use crate::vault::{EngineHandle, Vault};

/// A pause in typing this long sends the search.
pub const PAUSE: Duration = Duration::from_millis(120);
/// The most matches one query lists, so a huge result never slows the list.
pub const MAX_MATCHES: usize = 200;
/// A snippet longer than this many characters is cut.
const SNIPPET_CHARS: usize = 160;
/// The least width of the line or page number column, in px.
const NUMBER_W: f32 = 28.0;

pub const PLACEHOLDER: &str = "Search vault (tag:, prop:, path:)";

/// One matching line of a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// 1-based, when the engine gives one.
    pub line: Option<usize>,
    /// The page of a match in a PDF (1-based).
    pub page: Option<usize>,
    pub text: String,
}

impl Line {
    /// What the left column shows: the page of a PDF match, else the line number.
    pub fn label(&self) -> String {
        match (self.page, self.line) {
            (Some(n), _) => format!("p. {n}"),
            (None, Some(n)) => n.to_string(),
            (None, None) => String::new(),
        }
    }
}

/// All matches in one note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub path: String,
    pub title: String,
    pub folder: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Idle,
    Searching,
    Done {
        matches: usize,
        notes: usize,
    },
    Failed(String),
}

/// The query last sent, its reply and which reply is still wanted.
#[derive(Debug, Default)]
pub struct Results {
    generation: u64,
    query: String,
    status: Status,
    groups: Vec<Group>,
}

impl Results {
    /// Starts a search for `query`; the reply of any earlier one no longer counts.
    /// The earlier matches stay listed until the reply comes, unless `query` is empty.
    /// Returns the generation that its reply must carry.
    pub fn begin(&mut self, query: &str) -> u64 {
        self.generation += 1;
        self.query = query.to_string();
        self.status = if query.is_empty() {
            self.groups.clear();
            Status::Idle
        } else {
            Status::Searching
        };
        self.generation
    }

    /// Takes the reply of search `generation`. Returns false, and changes nothing,
    /// when a newer search began meanwhile.
    pub fn finish(&mut self, generation: u64, reply: Result<Vec<Hit>, String>) -> bool {
        if generation != self.generation {
            return false;
        }
        match reply {
            Ok(hits) => {
                self.groups = group(&hits);
                let matches = hits.len().min(MAX_MATCHES);
                self.status = Status::Done {
                    matches,
                    notes: self.groups.len(),
                };
            }
            Err(message) => {
                self.groups.clear();
                self.status = Status::Failed(message);
            }
        }
        true
    }

    #[cfg(test)]
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn summary(&self) -> String {
        match &self.status {
            Status::Idle => String::new(),
            Status::Searching => "Searching...".to_string(),
            Status::Failed(message) => message.clone(),
            Status::Done { matches: 0, .. } => "No matches.".to_string(),
            Status::Done { matches, notes } => {
                let more = if *matches >= MAX_MATCHES { "+" } else { "" };
                let n = if *notes == 1 { "note" } else { "notes" };
                if matches == notes {
                    format!("{notes}{more} {n}")
                } else {
                    let m = if *matches == 1 { "match" } else { "matches" };
                    format!("{matches}{more} {m} in {notes} {n}")
                }
            }
        }
    }
}

/// A line of a note as one short row: its white space folded and cut to size.
pub fn snippet(raw: &str) -> String {
    let flat = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(SNIPPET_CHARS) {
        Some((end, _)) => format!("{}...", flat[..end].trim_end()),
        None => flat,
    }
}

/// The hits under their notes, in the order each note first appears, at most
/// `MAX_MATCHES` hits in all.
pub fn group(hits: &[Hit]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for hit in hits.iter().take(MAX_MATCHES) {
        let at = match groups.iter().position(|g| g.path == hit.path) {
            Some(at) => at,
            None => {
                let (folder, name) = hit.path.rsplit_once('/').unwrap_or(("", &hit.path));
                groups.push(Group {
                    path: hit.path.clone(),
                    title: name.strip_suffix(".md").unwrap_or(name).to_string(),
                    folder: folder.to_string(),
                    lines: Vec::new(),
                });
                groups.len() - 1
            }
        };
        let text = hit.snippet.as_deref().map(snippet).unwrap_or_default();
        if hit.line.is_some() || hit.page.is_some() || !text.is_empty() {
            groups[at].lines.push(Line {
                line: hit.line,
                page: hit.page,
                text,
            });
        }
    }
    groups
}

/// The Search tab's state: the query field, the results and the search on its way.
pub struct Search {
    pub(super) input: Entity<InputState>,
    pub(super) results: Results,
    /// The engine to ask; none means the app's engine.
    pub(super) call: Option<EngineCall>,
    task: Option<Task<()>>,
    _sub: Subscription,
}

fn engine_call(vault: &Entity<Vault>, cx: &gpui_kit::App) -> EngineCall {
    let name = vault.read(cx).name.clone();
    let engine = cx.global::<EngineHandle>().0.clone();
    std::rc::Rc::new(move |op| Box::pin(engine.call::<serde_json::Value>(name.as_deref(), op)))
}

fn parse(reply: Result<serde_json::Value, EngineError>) -> Result<Vec<Hit>, String> {
    reply
        .map_err(|e| e.to_string())
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

impl Sidebar {
    /// The Search state, made on first use: its field needs a window.
    pub(super) fn ensure_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> &mut Search {
        if self.search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(PLACEHOLDER));
            let sub = cx.subscribe_in(
                &input,
                window,
                |this, input, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => {
                        let q = input.read(cx).value().trim().to_string();
                        if this.search.as_ref().is_some_and(|s| s.results.query != q) {
                            this.run_search(false, cx);
                        }
                    }
                    InputEvent::PressEnter { .. } => this.run_search(true, cx),
                    _ => {}
                },
            );
            self.search = Some(Search {
                input,
                results: Results::default(),
                call: None,
                task: None,
                _sub: sub,
            });
        }
        self.search.as_mut().expect("made above")
    }

    /// Discards old snippets and any pending reply when a note becomes secret.
    pub(crate) fn clear_search_results(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.task = None;
            search.results.begin("");
            cx.notify();
        }
    }

    /// Searches for the text in the field: at once with `now`, else after a pause in typing.
    fn run_search(&mut self, now: bool, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let query = s.input.read(cx).value().trim().to_string();
        let generation = s.results.begin(&query);
        s.task = None;
        cx.notify();
        if query.is_empty() {
            return;
        }
        let call = s
            .call
            .clone()
            .unwrap_or_else(|| engine_call(&self.vault, cx));
        s.task = Some(cx.spawn(async move |this: WeakEntity<Sidebar>, cx| {
            if !now {
                cx.background_executor().timer(PAUSE).await;
            }
            let reply = call(Op::Search {
                query,
                limit: MAX_MATCHES,
            })
            .await;
            this.update(cx, |this, cx| {
                let applied = this
                    .search
                    .as_mut()
                    .is_some_and(|s| s.results.finish(generation, parse(reply)));
                if applied {
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Shows the Search tab. With `query`, puts it in the field and searches for it.
    /// The field gets the keyboard.
    pub fn open_search(
        &mut self,
        query: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view = View::Search;
        let input = self.ensure_search(window, cx).input.clone();
        if let Some(q) = query {
            input.update(cx, |i, cx| i.set_value(q, window, cx));
            self.run_search(true, cx);
        }
        self.focus_search(window, cx);
        cx.notify();
    }

    /// Gives the keyboard to the shown tab: the Search field, else the tree.
    pub fn focus_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view == View::Search {
            self.focus_search(window, cx);
        } else {
            self.workspace.update(cx, |w, _| w.focus_note = false);
            window.focus(&self.focus, cx);
        }
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.ensure_search(window, cx).input.clone();
        self.workspace.update(cx, |w, _| w.focus_note = false);
        input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Opens `path`, at `line` or PDF `page` (both 1-based) when given.
    pub(super) fn open_hit(
        &mut self,
        path: &str,
        line: Option<usize>,
        page: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.workspace
            .update(cx, |w, cx| w.open_hit(path, line, page, false, cx));
    }

    /// The tab body: the field over a summary line over the matches.
    pub(super) fn search_view(
        &mut self,
        p: Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (input, summary, groups) = {
            let s = self.ensure_search(window, cx);
            (
                s.input.clone(),
                s.results.summary(),
                s.results.groups.clone(),
            )
        };
        let mut at = 0usize;
        let mut list = Vec::with_capacity(groups.len());
        for (gi, g) in groups.into_iter().enumerate() {
            let path = g.path.clone();
            let head = v_flex()
                .id(gpui_kit::SharedString::from(format!("search-note-{path}")))
                .debug_selector(move || format!("search-note-{gi}"))
                .px(px(SIDEBAR_PAD_X))
                .pt(px(8.0))
                .pb(px(2.0))
                .border_t_1()
                .border_color(fill(p.line))
                .cursor_pointer()
                .hover(|d| d.bg(tint(p.text, 0.04)))
                .child(div().truncate().font_weight(MEDIUM).child(g.title.clone()))
                .when(!g.folder.is_empty(), |d| {
                    d.child(
                        div()
                            .truncate()
                            .text_size(px(p.sizes.small()))
                            .text_color(fill(p.muted))
                            .child(g.folder.clone()),
                    )
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_hit(&path, None, None, cx);
                }));
            let mut col = v_flex().child(head);
            for l in g.lines {
                let (path, line, page) = (g.path.clone(), l.line, l.page);
                col = col.child(
                    h_flex()
                        .id((
                            gpui_kit::SharedString::from(format!(
                                "search-line-{path}-{line:?}-{page:?}"
                            )),
                            at,
                        ))
                        .debug_selector(move || format!("search-line-{at}"))
                        .px(px(SIDEBAR_PAD_X))
                        .py(px(2.0))
                        .gap(px(6.0))
                        .items_baseline()
                        .cursor_pointer()
                        .hover(|d| d.bg(tint(p.text, 0.04)))
                        .child(
                            div()
                                .flex_none()
                                .min_w(px(NUMBER_W))
                                .whitespace_nowrap()
                                .text_size(px(p.sizes.small()))
                                .text_color(fill(p.muted))
                                .child(l.label()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(fill(p.muted))
                                .child(l.text),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.open_hit(&path, line, page, cx);
                        })),
                );
                at += 1;
            }
            list.push(col);
        }
        v_flex()
            .id("search")
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex_none()
                    .mx(px(SIDEBAR_PAD_X))
                    .border_b_1()
                    .border_color(fill(p.accent))
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full()
                            .h(px(p.sizes.row_height)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(SIDEBAR_PAD_X))
                    .pt(px(6.0))
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.muted))
                    .truncate()
                    .child(summary),
            )
            .child(
                v_flex()
                    .id("search-results")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(list),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, line: usize, text: &str) -> Hit {
        Hit {
            path: path.into(),
            line: Some(line),
            page: None,
            snippet: Some(text.into()),
        }
    }

    #[test]
    fn hits_group_under_their_note_in_the_order_notes_first_appear() {
        let hits = [
            hit("Projects/a.md", 3, "one"),
            hit("b.md", 1, "two"),
            hit("Projects/a.md", 9, "three"),
        ];
        let g = group(&hits);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].path, "Projects/a.md");
        assert_eq!(g[0].title, "a");
        assert_eq!(g[0].folder, "Projects");
        assert_eq!(
            g[0].lines,
            vec![
                Line {
                    line: Some(3),
                    page: None,
                    text: "one".into()
                },
                Line {
                    line: Some(9),
                    page: None,
                    text: "three".into()
                }
            ]
        );
        assert_eq!((g[1].title.as_str(), g[1].folder.as_str()), ("b", ""));
    }

    #[test]
    fn a_hit_without_a_line_or_text_still_lists_its_note() {
        let g = group(&[Hit {
            path: "n.md".into(),
            line: None,
            page: None,
            snippet: None,
        }]);
        assert_eq!(g.len(), 1);
        assert!(g[0].lines.is_empty());
    }

    #[test]
    fn a_pdf_hit_keeps_its_page_and_shows_it_where_a_line_number_goes() {
        let pdf = Hit {
            path: "papers/foo.pdf".into(),
            line: None,
            page: Some(2),
            snippet: None,
        };
        let g = group(&[pdf, hit("a.md", 7, "x")]);
        assert_eq!(g[0].title, "foo.pdf");
        assert_eq!(g[0].lines.len(), 1, "a page alone is a match to list");
        assert_eq!(g[0].lines[0].label(), "p. 2");
        assert_eq!(g[1].lines[0].label(), "7");
    }

    #[test]
    fn no_more_than_the_cap_of_hits_is_listed() {
        let hits: Vec<Hit> = (0..MAX_MATCHES + 50)
            .map(|i| hit(&format!("n{i}.md"), 1, "x"))
            .collect();
        assert_eq!(group(&hits).len(), MAX_MATCHES);
    }

    #[test]
    fn a_snippet_loses_edge_and_inner_white_space() {
        assert_eq!(snippet("  \t- a   b\n c  "), "- a b c");
    }

    #[test]
    fn a_long_snippet_is_cut_with_dots() {
        let long = "é".repeat(SNIPPET_CHARS + 20);
        let s = snippet(&long);
        assert_eq!(s.chars().count(), SNIPPET_CHARS + 3);
        assert!(s.ends_with("..."));
        assert_eq!(
            snippet(&"x".repeat(SNIPPET_CHARS)),
            "x".repeat(SNIPPET_CHARS)
        );
    }

    #[test]
    fn a_reply_of_an_older_search_is_dropped() {
        let mut r = Results::default();
        let old = r.begin("ab");
        let new = r.begin("abc");
        assert!(!r.finish(old, Ok(vec![hit("a.md", 1, "x")])));
        assert_eq!(r.summary(), "Searching...");
        assert!(r.finish(new, Ok(vec![hit("b.md", 2, "y")])));
        assert_eq!(r.groups()[0].path, "b.md");
        assert!(!r.finish(old, Err("late".into())));
        assert_eq!(r.summary(), "1 note");
    }

    #[test]
    fn earlier_matches_stay_listed_until_the_next_reply_or_an_empty_query() {
        let mut r = Results::default();
        let g = r.begin("ab");
        r.finish(g, Ok(vec![hit("a.md", 1, "x")]));
        r.begin("abc");
        assert_eq!(r.groups().len(), 1, "kept during the pause");
        assert_eq!(r.summary(), "Searching...");
        r.begin("");
        assert!(r.groups().is_empty());
    }

    #[test]
    fn the_summary_counts_matches_and_notes_or_says_why_not() {
        let mut r = Results::default();
        assert_eq!(r.summary(), "");
        let g = r.begin("q");
        r.finish(
            g,
            Ok(vec![
                hit("a.md", 1, "x"),
                hit("a.md", 2, "x"),
                hit("b.md", 1, "x"),
            ]),
        );
        assert_eq!(r.summary(), "3 matches in 2 notes");
        let g = r.begin("q2");
        r.finish(g, Ok(vec![hit("a.md", 1, "x"), hit("b.md", 1, "x")]));
        assert_eq!(r.summary(), "2 notes");
        let g = r.begin("none");
        r.finish(g, Ok(vec![]));
        assert_eq!(r.summary(), "No matches.");
        let g = r.begin("bad:");
        r.finish(g, Err("bad query".into()));
        assert_eq!(r.summary(), "bad query");
        assert_eq!(r.begin(""), g + 1);
        assert_eq!(r.summary(), "");
    }
}
