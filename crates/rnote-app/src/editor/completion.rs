//! The completion popup: links, tags, papers and slash commands at the caret.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{Context, CursorStyle, MouseButton, MouseDownEvent, div, px, relative};

use super::markdown_edit::{Trigger, TriggerKind};
use super::papers::{PaperItem, paper_completions};
use super::{
    COMPLETION_MAX, EditorEvent, EditorView, blocks, lower, markdown_edit, note_title, subpath_text,
};
use rnote_client::script::theme::SkinPart;

use crate::dress::Dress;
use crate::style::{FIND_GAP, FIND_PAD_X};
use crate::theme;

/// The completion popup's width, row height and gap under the caret, in px.
const COMPLETION_W: f32 = 280.0;
/// The popup of papers, whose titles are long.
const COMPLETION_CITE_W: f32 = 460.0;
/// The most of a row that its detail takes, so a long citation key leaves room for the title.
const COMPLETION_DETAIL: f32 = 0.55;
const COMPLETION_ROW: f32 = 22.0;
const COMPLETION_GAP: f32 = 4.0;
const COMPLETION_BAR: f32 = 2.0;

/// One line of the completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CompletionItem {
    pub(super) label: String,
    /// What replaces the trigger and the query when the item is taken.
    pub(super) insert: String,
    pub(super) detail: Option<String>,
    /// How many bytes before the end of `insert` the caret goes.
    pub(super) caret_back: usize,
    /// The `slash` command to run once the trigger is gone.
    pub(super) run: Option<String>,
}

/// The open `[[` or `#` completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CompletionState {
    pub(super) trigger: Trigger,
    /// The line of the trigger, from 0.
    pub(super) line: usize,
    pub(super) items: Vec<CompletionItem>,
    pub(super) selected: usize,
}

/// The first `COMPLETION_MAX` of `names` that `query` matches without regard to case:
/// those that start with it, then those that hold it. `key` gives the text to match and
/// the text to start with.
fn rank<'a, T>(
    names: &'a [T],
    query: &str,
    key: impl Fn(&'a T) -> (&'a str, &'a str),
) -> Vec<&'a T> {
    let q = lower(query);
    let (mut head, mut rest) = (Vec::new(), Vec::new());
    for n in names {
        let (whole, lead) = key(n);
        if lower(lead).starts_with(&*q) || lower(whole).starts_with(&*q) {
            head.push(n);
            if head.len() == COMPLETION_MAX {
                break;
            }
        } else if rest.len() < COMPLETION_MAX && lower(whole).contains(&*q) {
            rest.push(n);
        }
    }
    head.extend(rest);
    head.truncate(COMPLETION_MAX);
    head
}

pub(crate) struct NoteChoice {
    pub path: String,
    shared: bool,
}

impl NoteChoice {
    pub fn list<'a>(paths: impl Iterator<Item = &'a str>) -> Rc<[Self]> {
        let mut first = std::collections::HashMap::new();
        let mut seen = std::collections::HashSet::new();
        let mut notes: Vec<Self> = Vec::new();
        for path in paths {
            let bare = rnote_core::strip_md(path);
            if bare.is_empty() || rnote_core::is_sealed_path(path) || !seen.insert(bare) {
                continue;
            }
            let offer = crate::workspace::is_note_path(path) || rnote_core::is_board_path(path);
            let index = *first
                .entry(note_title(path))
                .or_insert(offer.then_some(notes.len()));
            if let Some(i) = index
                && i < notes.len()
            {
                notes[i].shared = true;
            }
            if offer {
                notes.push(Self {
                    path: path.into(),
                    shared: index != Some(notes.len()),
                });
            }
        }
        notes.retain(|n| {
            let target = n.target(note_title(&n.path));
            target.trim() == target
                && !target.contains(['|', '#', '\n', '\r'])
                && !target.contains("[[")
                && !target.contains("]]")
        });
        notes.into()
    }

    fn target<'a>(&'a self, title: &'a str) -> &'a str {
        let mut target = if self.shared {
            rnote_core::strip_md(&self.path)
        } else {
            title
        };
        if target.is_empty()
            || target.trim() != target
            || rnote_core::strip_md(target) != target
            || rnote_core::is_sealed_path(target)
            || target.ends_with(']')
        {
            target = &self.path;
        }
        target
    }
}

/// Wiki-link items for the notes that `query` matches by title or path.
fn note_items(notes: &[NoteChoice], query: &str) -> Vec<CompletionItem> {
    if query.contains(['|', '#', '^']) {
        return Vec::new();
    }
    rank(notes, query, |n| {
        (rnote_core::strip_md(&n.path), note_title(&n.path))
    })
    .into_iter()
    .map(|choice| {
        let path = &choice.path;
        let title = note_title(path);
        let target = choice.target(title);
        CompletionItem {
            label: title.to_string(),
            insert: format!("[[{target}]]"),
            detail: path.rsplit_once('/').map(|(dir, _)| dir.to_string()),
            caret_back: 0,
            run: None,
        }
    })
    .collect()
}

/// Citation items; `before` is the line up to the `@`. Outside an open `[` an item
/// brings its own brackets and leaves the caret inside them.
fn cite_items(papers: &[PaperItem], before: &str, query: &str) -> Vec<CompletionItem> {
    let open = before.chars().fold(0usize, |depth, c| match c {
        '[' => depth + 1,
        ']' => depth.saturating_sub(1),
        _ => depth,
    });
    let mut items = paper_completions(papers, query);
    if open == 0 {
        for item in &mut items {
            item.insert = format!("[{}]", item.insert);
            item.caret_back = 1;
        }
    }
    items
}

/// Tag items for the tags that `query` matches.
fn tag_items(tags: &[String], query: &str) -> Vec<CompletionItem> {
    fn bare(t: &str) -> &str {
        t.strip_prefix('#').unwrap_or(t)
    }
    let q = query.strip_prefix('#').unwrap_or(query);
    rank(tags, q, |t| (bare(t), bare(t)))
        .into_iter()
        .map(|t| CompletionItem {
            label: format!("#{}", bare(t)),
            insert: format!("#{} ", bare(t)),
            detail: None,
            caret_back: 0,
            run: None,
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Subpaths {
    target: String,
    resolved: Option<String>,
    generation: u64,
    headings: Vec<String>,
    ids: Vec<String>,
    read: Option<gpui_kit::Task<()>>,
}

impl Subpaths {
    fn parse(text: &str) -> Self {
        let parsed = rnote_core::parse(text);
        Self {
            headings: parsed
                .headings
                .iter()
                .map(|h| subpath_text(&h.text))
                .collect(),
            ids: parsed.block_ids.into_iter().map(|(id, _)| id).collect(),
            ..Self::default()
        }
    }
}

impl EditorView {
    pub(crate) fn check_subpaths(
        &mut self,
        vault: &crate::vault::Vault,
        changed: &[String],
    ) -> bool {
        let new_list = self.subpath_files.as_ptr() != Arc::as_ptr(&vault.files);
        if !new_list && changed.is_empty() {
            return false;
        }
        let old = std::mem::replace(&mut self.subpath_files, Arc::downgrade(&vault.files));
        let Some(s) = &mut self.subpaths else {
            return false;
        };
        if !new_list {
            if let Some(path) = &s.resolved {
                return changed.contains(path);
            }
            let key = rnote_core::link_key(&s.target);
            if !changed
                .iter()
                .any(|path| rnote_core::link_matches(&key, path))
            {
                return false;
            }
        }
        // Resolve only on invalidation so the first read searches the vault once.
        let now = vault.resolve_link(&s.target);
        if new_list {
            if s.resolved.is_none() {
                let Some(files) = old.upgrade() else {
                    return true;
                };
                s.resolved = crate::vault::resolve_in(&files, &s.target);
            }
            if s.resolved != now {
                return true;
            }
        }
        s.resolved = now;
        s.resolved
            .as_ref()
            .is_some_and(|path| changed.contains(path))
    }

    pub(crate) fn reload_subpaths(&mut self, peek: super::PeekNote, cx: &mut Context<Self>) {
        let reopen =
            self.completion.is_some() || self.subpaths.as_ref().is_some_and(|s| s.read.is_some());
        self.clear_subpaths();
        if reopen {
            let previous = self.embed.peek.replace(peek);
            self.refresh_completion(true, cx);
            self.embed.peek = previous;
            cx.notify();
        }
    }

    pub(crate) fn clear_subpaths(&mut self) {
        if self.subpaths.take().is_some() {
            self.completion = None;
        }
    }

    /// Replaces the popup's state from the caret: a `[[` or `#` trigger before it. With
    /// `open` false an open popup only follows its own trigger.
    pub(super) fn refresh_completion(&mut self, open: bool, cx: &mut Context<Self>) {
        let can_open = open && self.active;
        let state = self.completion_at(can_open, cx);
        if !state.as_ref().is_some_and(|c| {
            c.trigger.kind == TriggerKind::WikiLink && c.trigger.query.contains('#')
        }) {
            self.subpaths = None;
        }
        let state = state.filter(|c| {
            !c.items.is_empty()
                && (can_open
                    || self.completion.as_ref().is_some_and(|old| {
                        old.line == c.line
                            && old.trigger.kind == c.trigger.kind
                            && old.trigger.start_col == c.trigger.start_col
                    }))
        });
        self.completion = match (state, self.completion.take()) {
            (Some(mut c), Some(old)) if old.trigger == c.trigger && old.line == c.line => {
                c.selected = old.selected.min(c.items.len() - 1);
                Some(c)
            }
            (state, _) => state,
        };
    }

    fn completion_at(&mut self, open: bool, cx: &mut Context<Self>) -> Option<CompletionState> {
        let (at, ix, start, line) = self.caret_in_prose()?;
        let trigger = markdown_edit::detect_trigger(&line[..at - start])?;
        // A block has more than one line, and a cell has only one.
        if trigger.kind == TriggerKind::Slash && self.is_grid_line(ix) {
            return None;
        }
        let items = match trigger.kind {
            TriggerKind::WikiLink => {
                let mut items = note_items(&self.notes, &trigger.query);
                if items.is_empty() {
                    items = self.subpath_items(&trigger.query, open, cx);
                }
                items
            }
            TriggerKind::Tag => tag_items(&self.tags, &trigger.query),
            TriggerKind::Cite => {
                cite_items(&self.papers, &line[..trigger.start_col], &trigger.query)
            }
            TriggerKind::Callout => blocks::callout_items(&trigger.query)
                .into_iter()
                .map(|(name, label)| CompletionItem {
                    label: label.to_string(),
                    insert: format!("[!{name}] "),
                    detail: None,
                    caret_back: 0,
                    run: None,
                })
                .collect(),
            TriggerKind::Slash => {
                let today = crate::tasks_view::today_ymd();
                let mut items: Vec<CompletionItem> = blocks::slash_items(&trigger.query, &today)
                    .into_iter()
                    .map(|i| CompletionItem {
                        label: i.label.to_string(),
                        insert: i.insert,
                        detail: Some(format!("/{}", i.name)),
                        caret_back: i.caret_back,
                        run: None,
                    })
                    .collect();
                let q = trigger.query.to_lowercase();
                if self.can_make_part && "secret".contains(&q) {
                    items.push(CompletionItem {
                        label: "Secret".into(),
                        insert: String::new(),
                        detail: Some("/secret".into()),
                        caret_back: 0,
                        run: Some("secret".into()),
                    });
                }
                items.extend(
                    self.ext_slashes
                        .iter()
                        .filter(|name| {
                            !name.eq_ignore_ascii_case("secret") && name.to_lowercase().contains(&q)
                        })
                        .map(|name| CompletionItem {
                            label: name.clone(),
                            insert: String::new(),
                            detail: Some(format!("/{name}")),
                            caret_back: 0,
                            run: Some(name.clone()),
                        }),
                );
                if !q.is_empty() {
                    items.sort_by_key(|i| {
                        let name = i.detail.as_deref().and_then(|d| d.strip_prefix('/'));
                        !(name.is_some_and(|n| n.to_lowercase().starts_with(&q))
                            || i.label.to_lowercase().starts_with(&q))
                    });
                }
                items
            }
        };
        Some(CompletionState {
            trigger,
            line: ix,
            items,
            selected: 0,
        })
    }

    /// Items for the headings or block IDs of a note: the current one for `#` and `^`, or
    /// the one that `Note#` names when `peek_note` can read it.
    fn subpath_items(
        &mut self,
        query: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Vec<CompletionItem> {
        let (note, rest) = match query.split_once('#') {
            Some(parts) => parts,
            None if query.starts_with('^') => ("", query),
            None => return Vec::new(),
        };
        if rest.contains('|') || note.contains(['|', '^']) {
            self.subpaths = None;
            return Vec::new();
        }
        let local;
        let paths = if note.is_empty() {
            self.subpaths = None;
            local = Subpaths::parse(&self.text());
            &local
        } else {
            if self.subpaths.as_ref().is_none_or(|s| s.target != note) {
                self.subpaths = None;
                let Some(peek) = self.embed.peek.clone().filter(|_| open) else {
                    return Vec::new();
                };
                let target = note.to_string();
                let read = cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            peek(&target)
                                .map(|s| Subpaths::parse(&s))
                                .map(|s| (s.headings, s.ids))
                                .unwrap_or_default()
                        })
                        .await;
                    this.update(cx, |view, cx| {
                        let Some(paths) = &mut view.subpaths else {
                            return;
                        };
                        if paths.generation != view.edit_gen {
                            view.subpaths = None;
                            return;
                        }
                        (paths.headings, paths.ids) = result;
                        paths.read = None;
                        view.refresh_completion(true, cx);
                        cx.notify();
                    })
                    .ok();
                });
                self.subpaths = Some(Subpaths {
                    target: note.into(),
                    read: Some(read),
                    ..Subpaths::default()
                });
            }
            let Some(paths) = self.subpaths.as_mut() else {
                return Vec::new();
            };
            if !open && paths.read.is_some() {
                self.subpaths = None;
                return Vec::new();
            }
            paths.generation = self.edit_gen;
            paths
        };
        let (names, mark, filter) = match rest.strip_prefix('^') {
            Some(q) => (&paths.ids, "^", q),
            None => (&paths.headings, "", rest),
        };
        rank(names, filter, |n| (n, n))
            .into_iter()
            .map(|n| CompletionItem {
                label: format!("{note}#{mark}{n}"),
                insert: format!("[[{note}#{mark}{n}]]"),
                detail: None,
                caret_back: 0,
                run: None,
            })
            .collect()
    }

    pub(super) fn step_completion(&mut self, down: bool) {
        if let Some(c) = &mut self.completion {
            let n = c.items.len();
            c.selected = if down {
                (c.selected + 1) % n
            } else {
                (c.selected + n - 1) % n
            };
        }
    }

    /// Takes the selected item of the popup in place of the trigger and its query.
    pub(super) fn accept_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.completion.take() else {
            return false;
        };
        let (Some(at), Some(item)) = (self.single_caret(), c.items.get(c.selected)) else {
            return false;
        };
        let buf = self.editor.buffer();
        let from = buf.line_to_byte(c.line) + c.trigger.start_col;
        let expected_prefix = match c.trigger.kind {
            TriggerKind::WikiLink => "[[",
            TriggerKind::Tag => "#",
            TriggerKind::Slash => "/",
            TriggerKind::Callout => "[!",
            TriggerKind::Cite => "@",
        };
        if at < from
            || !buf
                .slice(from..at)
                .is_some_and(|s| s.starts_with(expected_prefix))
        {
            return false;
        }
        let mut to = at;
        if c.trigger.kind == TriggerKind::WikiLink
            && item.insert.ends_with("]]")
            && buf.slice(at..at + 2).as_deref() == Some("]]")
        {
            to += 2;
        }
        if c.trigger.kind == TriggerKind::Callout && buf.slice(at..at + 1).as_deref() == Some("]") {
            to += 1;
        }
        let mut insert = item.insert.clone();
        let mut from = from;
        // A new group: the `]` that auto-close left goes, and a `-` moves inside.
        if c.trigger.kind == TriggerKind::Cite && insert.starts_with('[') {
            if buf.slice(at..at + 1).as_deref() == Some("]") {
                to += 1;
            }
            if from > 0 && buf.slice(from - 1..from).as_deref() == Some("-") {
                from -= 1;
                insert.insert(1, '-');
            }
        }
        let now = self.now(cx);
        let run = item.run.clone();
        let caret = from + insert.len() - item.caret_back.min(insert.len());
        let line = self.editor.buffer().byte_to_line(from);
        if insert.starts_with('|') && self.grid_at(line + 1).is_some() {
            insert.push('\n');
        }
        if let Some(edits) = self.replace_select(from..to, &insert, caret..caret, now) {
            self.after_edit(&edits, cx);
            self.composition_ended(cx);
            if run.as_deref() == Some("secret") {
                self.new_part = Some(caret);
            } else if let Some(name) = run {
                cx.emit(EditorEvent::RunExtSlash(name));
            }
        }
        cx.notify();
        true
    }

    /// Hands the popup the `slash` commands to offer.
    pub fn set_ext_slashes(&mut self, slashes: Arc<[String]>) {
        self.ext_slashes = slashes;
    }

    /// Hands the popup the papers that `@` offers; the list is shared.
    pub fn set_papers(&mut self, papers: Rc<[PaperItem]>) {
        self.papers = papers;
    }

    /// Hands the popup the note paths and tags to offer; the lists are shared.
    pub fn set_completions(&mut self, notes: Rc<[NoteChoice]>, tags: Rc<[String]>) {
        self.notes = notes;
        self.tags = tags;
    }

    /// The completion popup under the caret: a hairline box of rows, the picked one
    /// marked by a bar on its left.
    pub(super) fn render_completion(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let c = self.completion.as_ref()?;
        let caret = self.caret_rect(self.head(), self.upstream)?;
        let o = self.frame.bounds.origin;
        let dress = Dress::new(SkinPart::Menu, cx);
        let is_plain = dress.is_none();
        let height = |p: theme::Skin| match is_plain {
            true => p.sizes.ui(COMPLETION_ROW),
            false => dress.height(p.sizes.ui(COMPLETION_ROW)),
        };
        let w = match c.trigger.kind {
            TriggerKind::Cite => px(COMPLETION_CITE_W).min(self.frame.bounds.size.width),
            _ => px(COMPLETION_W),
        };
        let x = (caret.origin.x - o.x)
            .min(self.frame.bounds.size.width - w)
            .max(px(0.0));
        let y = caret.origin.y - o.y + caret.size.height + px(COMPLETION_GAP);
        let rows = c.items.iter().enumerate().map(|(i, item)| {
            let picked = i == c.selected;
            let p = dress.inside(picked);
            // The bar shows the picked row only while no skin marks it.
            let bar = if picked && is_plain { p.text } else { p.page };
            dress
                .row(div())
                .id(("rnote-completion-row", i))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(FIND_GAP))
                .h(px(height(p)))
                .px(px(FIND_PAD_X))
                .when(is_plain, |d| {
                    d.border_l(px(COMPLETION_BAR))
                        .border_color(theme::fill(bar))
                })
                .text_color(theme::fill(if picked { p.text } else { p.muted }))
                .when(picked && !is_plain, |d| {
                    dress.lit(d, theme::tint(p.text, 0.09))
                })
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if let Some(c) = &mut this.completion {
                            c.selected = i;
                        }
                        this.accept_completion(cx);
                        cx.stop_propagation();
                    }),
                )
                .child(div().min_w_0().truncate().child(item.label.clone()))
                .children(item.detail.clone().map(|d| {
                    div()
                        .flex_none()
                        .max_w(relative(COMPLETION_DETAIL))
                        .truncate()
                        .text_color(theme::fill(p.muted))
                        .child(d)
                }))
        });
        let p = dress.inside(false);
        Some(
            div()
                .id("rnote-completion")
                .absolute()
                .occlude()
                .top(y)
                .left(x)
                .w(w)
                .flex()
                .flex_col()
                .bg(theme::fill(p.page))
                .border_1()
                .border_color(theme::fill(p.line))
                .font_family(self.style.ui_family.clone())
                .text_size(px(p.sizes.small()))
                .cursor(CursorStyle::Arrow)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .map(|d| dress.frame(d))
                .when(!is_plain, |d| d.p(px(4.)))
                .children(rows),
        )
    }
}

#[test]
fn wiki_rows_resolve_among_all_vault_files() {
    let mut paths = [
        ".md",
        "notes/x.pdf.md",
        "Papers/x.pdf",
        "A/README.md",
        "README",
        "A/Plan.md",
        "A/Plan",
        "B/Board.rboard",
        "C/Board.rboard.md",
        "D/One.md.enc",
        "Settings.json",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut seed = 11u64;
    for i in 0..250 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let suffix =
            [".md", ".MD", ".rboard", ".md.enc", "", ".pdf", ".pdf.md"][(seed >> 32) as usize % 7];
        paths.push(format!("R{}/N{}{suffix}", i % 8, seed % 13));
    }
    paths.sort();
    paths.dedup();
    let files: crate::paths::Paths = paths.iter().collect();
    let notes = NoteChoice::list(files.iter());
    for path in [
        "notes/x.pdf.md",
        "A/README.md",
        "B/Board.rboard",
        "C/Board.rboard.md",
    ] {
        assert!(notes.iter().any(|n| n.path == path), "{path}");
    }
    for choice in notes.iter() {
        let path = &choice.path;
        assert!(
            crate::workspace::is_note_path(path) || rnote_core::is_board_path(path),
            "{path}"
        );
        let items = note_items(std::slice::from_ref(choice), "");
        let parsed = rnote_core::parse(&items[0].insert);
        assert_eq!(parsed.links.len(), 1, "{path}");
        assert_eq!(
            crate::vault::resolve_in(&files, &parsed.links[0].target).as_ref(),
            Some(path),
            "{path}"
        );
    }
}
