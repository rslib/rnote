//! The `@history/<note>` tab: a note's change records and the line diff of one.

use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, div, px};
use rnote_client::proto::ChangeRecord;

use crate::sidebar::{recent, tree};
use crate::style::{MEDIUM, SEARCH_FILL, TITLE_LINE};
use crate::theme::{Color, Skin, fill, tint};

pub const HISTORY_PREFIX: &str = "@history/";

/// The most cells of the LCS table; a larger change shows as one removed and one
/// added block.
const DIFF_CELLS_MAX: usize = 250_000;
/// Unchanged lines shown on each side of a change.
const CONTEXT: usize = 3;
/// The most diff rows and characters of a line that one frame draws.
const ROWS_MAX: usize = 1000;
const LINE_CHARS_MAX: usize = 2000;
/// A pane at least this wide puts the change list left of the diff, else above it.
const SIDE_LIST_MIN: f32 = 720.0;
const LIST_W: f32 = 240.0;
const LIST_H: f32 = 180.0;
const GUTTER_W: f32 = 40.0;
/// The green of added lines, from the UI rules' ink set.
const ADDED: Color = Color(0x1F7A63);
const LINE_TINT: f32 = 0.10;

pub fn is_history_tab(path: &str) -> bool {
    note_path_of(path).is_some()
}

/// The tab path of the history of `note_path`.
pub fn history_path(note_path: &str) -> String {
    format!("{HISTORY_PREFIX}{note_path}")
}

/// The note whose history the tab `tab_path` shows.
pub fn note_path_of(tab_path: &str) -> Option<&str> {
    tab_path
        .strip_prefix(HISTORY_PREFIX)
        .filter(|p| !p.is_empty())
}

pub fn tab_label(path: &str) -> Option<String> {
    note_path_of(path).map(|n| format!("History \u{b7} {}", tree::title(n)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Context,
    Added,
    Removed,
}

/// One line of a diff, with its 1-based number on each side that has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine<T = String> {
    pub kind: DiffKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: T,
}

struct Lines<'a> {
    out: Vec<DiffLine<&'a str>>,
    old: usize,
    new: usize,
}

impl<'a> Lines<'a> {
    fn push(&mut self, kind: DiffKind, text: &'a str) {
        let old = (kind != DiffKind::Added).then(|| {
            self.old += 1;
            self.old
        });
        let new = (kind != DiffKind::Removed).then(|| {
            self.new += 1;
            self.new
        });
        self.out.push(DiffLine {
            kind,
            old,
            new,
            text,
        });
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static OWNED_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl DiffLine<&str> {
    pub fn into_owned(self) -> DiffLine {
        #[cfg(test)]
        OWNED_LINES.set(OWNED_LINES.get() + 1);
        DiffLine {
            kind: self.kind,
            old: self.old,
            new: self.new,
            text: self.text.to_string(),
        }
    }
}

/// The line diff from `before` to `after`. Line endings are not compared.
pub fn line_diff(before: &str, after: &str) -> Vec<DiffLine> {
    line_steps(before, after)
        .into_iter()
        .map(DiffLine::into_owned)
        .collect()
}

/// [`line_diff`] with the text of each line still in its side.
pub fn line_steps<'a>(before: &'a str, after: &'a str) -> Vec<DiffLine<&'a str>> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut d = Lines {
        out: Vec::new(),
        old: 0,
        new: 0,
    };
    a[..head].iter().for_each(|l| d.push(DiffKind::Context, l));
    if am.len().saturating_mul(bm.len()) <= DIFF_CELLS_MAX {
        lcs(am, bm, &mut d);
    } else {
        am.iter().for_each(|l| d.push(DiffKind::Removed, l));
        bm.iter().for_each(|l| d.push(DiffKind::Added, l));
    }
    a[a.len() - tail..]
        .iter()
        .for_each(|l| d.push(DiffKind::Context, l));
    d.out
}

fn lcs<'a>(a: &[&'a str], b: &[&'a str], d: &mut Lines<'a>) {
    let w = b.len() + 1;
    // `len[i * w + j]` is the length of the LCS of `a[i..]` and `b[j..]`.
    let mut len = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i * w + j] = if a[i] == b[j] {
                len[(i + 1) * w + j + 1] + 1
            } else {
                len[(i + 1) * w + j].max(len[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            d.push(DiffKind::Context, a[i]);
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || len[(i + 1) * w + j] >= len[i * w + j + 1]) {
            d.push(DiffKind::Removed, a[i]);
            i += 1;
        } else {
            d.push(DiffKind::Added, b[j]);
            j += 1;
        }
    }
}

/// What the diff shows: a line, or a run of unchanged lines left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Line(usize),
    Skipped(usize),
}

/// The changed lines of `lines` with `around` lines of context on each side.
pub fn hunks(lines: &[DiffLine], around: usize) -> Vec<Row> {
    let mut keep = vec![false; lines.len()];
    for (i, l) in lines.iter().enumerate() {
        if l.kind != DiffKind::Context {
            let end = (i + around + 1).min(lines.len());
            keep[i.saturating_sub(around)..end].fill(true);
        }
    }
    let mut out = Vec::new();
    for (i, keep) in keep.into_iter().enumerate() {
        match out.last_mut() {
            _ if keep => out.push(Row::Line(i)),
            Some(Row::Skipped(n)) => *n += 1,
            _ => out.push(Row::Skipped(1)),
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub struct Diff {
    lines: Vec<DiffLine>,
    rows: Vec<Row>,
}

/// What shows for the picked record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    Diff(Rc<Diff>),
    /// Why there is no diff.
    Note(String),
}

pub(crate) const UNVERIFIED: &str = "Could not verify the move. Check the vault and Trash.";

/// The text of a record that has no diff when a snapshot is unavailable.
const NO_TEXT: &str = "No diff for this change. One of its versions is not in the snapshot store.";

/// The pick and the last diff of one note's history tabs.
#[derive(Debug, Default)]
pub struct ViewState {
    /// The picked record's id.
    pub pick: Option<i64>,
    diff: Option<(i64, Rc<Diff>)>,
}

impl ViewState {
    /// The picked record, else the newest. With no pick the newest becomes it, so a
    /// later change does not move the Rollback button to another record.
    pub fn selected<'a>(&mut self, rows: &'a [ChangeRecord]) -> Option<&'a ChangeRecord> {
        let newest = rows.first()?;
        let pick = *self.pick.get_or_insert(newest.id);
        Some(rows.iter().find(|r| r.id == pick).unwrap_or(newest))
    }

    /// The diff of `r`, from the texts that `text` has by hash.
    pub fn show(&mut self, r: &ChangeRecord, text: impl Fn(&str) -> Option<SharedString>) -> Shown {
        if r.kind == "delete" && r.state == "kept" {
            return Shown::Note(UNVERIFIED.into());
        }
        if rnote_core::is_sealed_path(&r.path) {
            return Shown::Note(
                if r.kind == "delete" && r.state == "done" && r.parent.is_some() {
                    "Undo delete restores the encrypted file. It stays locked."
                } else if r.new.is_some() {
                    "Restore this version with its password."
                } else {
                    "This version is unavailable."
                }
                .into(),
            );
        }
        if r.kind == "move" {
            let to = r.path2.as_deref().unwrap_or("?");
            return Shown::Note(format!("Moved from {} to {to}.", r.path));
        }
        if let Some((id, d)) = &self.diff
            && *id == r.id
        {
            return Shown::Diff(d.clone());
        }
        // No hash means an empty side only where the file was not there.
        let side = |hash: &Option<String>, absent: bool| match hash {
            Some(h) => text(h),
            None => absent.then(SharedString::default),
        };
        let (Some(before), Some(after)) = (
            side(&r.parent, r.kind == "create"),
            side(&r.new, r.kind == "delete"),
        ) else {
            return Shown::Note(NO_TEXT.into());
        };
        let lines = line_diff(&before, &after);
        if lines.iter().all(|l| l.kind == DiffKind::Context) {
            return Shown::Note("No line changed.".into());
        }
        let rows = hunks(&lines, CONTEXT);
        let d = Rc::new(Diff { lines, rows });
        self.diff = Some((r.id, d.clone()));
        Shown::Diff(d)
    }
}

/// How the history names a writer: `you`, `outside` or `agent:<id>`.
fn writer_label(writer: &str) -> String {
    if let Some(agent) = writer.strip_prefix("agent:") {
        return format!("agent:{}", crate::sidebar::agent_name(agent));
    }
    if writer == "app" {
        "you".into()
    } else {
        writer.into()
    }
}

fn when(time_ms: i64) -> String {
    let now = recent::now_ms();
    let offset = recent::local_offset(time_ms);
    let day = recent::day_of(time_ms, offset);
    let today = recent::day_of(now, recent::local_offset(now));
    format!(
        "{} {}",
        recent::day_label(day, today),
        recent::clock(time_ms, offset)
    )
}

type Act = Rc<dyn Fn(&mut App)>;
type ActOn = Rc<dyn Fn(i64, &mut App)>;

/// One history tab as a frame draws it.
pub struct Page<'a> {
    /// Sets the element ids of two panes apart.
    pub pane: usize,
    pub note: &'a str,
    /// None until the engine sent the history.
    pub records: Option<&'a [ChangeRecord]>,
    /// The picked record and what shows for it.
    pub picked: Option<(&'a ChangeRecord, Shown)>,
    pub width: f32,
    pub p: Skin,
    pub mono: SharedString,
    pub pick: ActOn,
    pub open: Act,
    pub rollback: ActOn,
}

/// A button as underlined text.
fn link(id: (&'static str, usize), label: &'static str, act: Act) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || label.into())
        .flex_none()
        .underline()
        .cursor_pointer()
        .child(label)
        .on_click(move |_, _, cx| act(cx))
        .into_any_element()
}

fn hint(text: impl Into<SharedString>, p: Skin) -> AnyElement {
    div()
        .p(px(16.0))
        .text_color(fill(p.muted))
        .child(text.into())
        .into_any_element()
}

pub fn render(page: Page<'_>) -> AnyElement {
    let p = page.p;
    let side = page.width >= SIDE_LIST_MIN;
    let header = h_flex()
        .w_full()
        .flex_none()
        .items_end()
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(fill(p.line))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(p.sizes.ui_size * 1.5))
                        .line_height(gpui_kit::relative(TITLE_LINE))
                        .font_weight(MEDIUM)
                        .child(tree::title(page.note).to_string()),
                )
                .child(
                    div()
                        .text_size(px(p.sizes.small()))
                        .text_color(fill(p.muted))
                        .child("History"),
                ),
        )
        .child(link(
            ("history-open", page.pane),
            "Open note",
            page.open.clone(),
        ));
    let body = match page.records {
        None => hint("No history read yet.", p),
        Some([]) => hint("No changes recorded for this note.", p),
        Some(records) => {
            let list = list(&page, records);
            let list = div()
                .id(("history-list", page.pane))
                .debug_selector(|| "history-list".into())
                .flex_none()
                .overflow_y_scroll()
                .border_color(fill(p.line))
                .map(|d| {
                    if side {
                        d.w(px(LIST_W)).h_full().border_r_1()
                    } else {
                        d.w_full().max_h(px(LIST_H)).border_b_1()
                    }
                })
                .child(list);
            let detail = div()
                .debug_selector(|| "history-detail".into())
                .flex_1()
                .min_w_0()
                .min_h_0()
                .when(side, |d| d.h_full())
                .child(self::detail(&page));
            let split = if side { h_flex() } else { v_flex() };
            split
                .size_full()
                .child(list)
                .child(detail)
                .into_any_element()
        }
    };
    v_flex()
        .size_full()
        .overflow_hidden()
        .child(header)
        .child(div().flex_1().min_h_0().child(body))
        // The UI rules ask the history view to say what it can miss.
        .child(
            div()
                .flex_none()
                .px(px(16.0))
                .py(px(4.0))
                .border_t_1()
                .border_color(fill(p.line))
                .text_size(px(p.sizes.small()))
                .text_color(fill(p.muted))
                .child("Fast outside writes and changes while the engine was off can be missing."),
        )
        .into_any_element()
}

fn list(page: &Page<'_>, records: &[ChangeRecord]) -> AnyElement {
    let p = page.p;
    let picked = page.picked.as_ref().map(|(r, _)| r.id);
    v_flex()
        .w_full()
        .children(records.iter().map(|r| {
            let (id, pick) = (r.id, page.pick.clone());
            let what = match &r.reason {
                _ if r.kind == "delete" && r.state == "kept" => UNVERIFIED.into(),
                Some(reason) => format!("{} \u{b7} {reason}", r.kind),
                None => r.kind.clone(),
            };
            v_flex()
                .id(("history-row", id as usize))
                .w_full()
                .px(px(16.0))
                .py(px(8.0))
                .gap(px(2.0))
                .border_b_1()
                .border_color(fill(p.line))
                .cursor_pointer()
                .hover(|d| d.bg(tint(p.text, SEARCH_FILL)))
                .when(picked == Some(id), |d| d.bg(tint(p.text, SEARCH_FILL)))
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(picked == Some(id), |d| d.font_weight(MEDIUM))
                                .when(r.writer.starts_with("agent:"), |d| {
                                    d.text_color(fill(p.agent))
                                })
                                .child(writer_label(&r.writer)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(p.sizes.small()))
                                .text_color(fill(p.muted))
                                .child(when(r.time_ms)),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(p.sizes.small()))
                        .text_color(fill(p.muted))
                        .child(what),
                )
                .on_click(move |_, _, cx| pick(id, cx))
        }))
        .into_any_element()
}

fn detail(page: &Page<'_>) -> AnyElement {
    let p = page.p;
    let Some((r, shown)) = &page.picked else {
        return div().into_any_element();
    };
    let id = r.id;
    let rollback = page.rollback.clone();
    let secret = rnote_core::is_sealed_path(page.note);
    let deleted = r.kind == "delete" && r.parent.is_some();
    let label = if secret && deleted {
        "Undo delete"
    } else if secret {
        "Restore"
    } else if r.group.is_some() && r.kind == "delete" {
        "Rollback delete"
    } else if r.group.is_some() && r.kind == "move" {
        "Rollback rename"
    } else {
        "Rollback"
    };
    let bar = h_flex()
        .w_full()
        .flex_none()
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(fill(p.line))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(fill(p.muted))
                .child(format!(
                    "{} by {}, {}",
                    r.kind,
                    writer_label(&r.writer),
                    when(r.time_ms)
                )),
        )
        .map(|d| {
            // The engine refuses to roll back a record that is not done.
            if r.state == "done" && (!secret || deleted || r.new.is_some()) {
                let act: Act = Rc::new(move |cx| rollback(id, cx));
                d.child(link(("history-rollback", page.pane), label, act))
            } else {
                d.child(div().flex_none().child(r.state.clone()))
            }
        });
    let content = match shown {
        Shown::Note(text) => hint(text.clone(), p),
        Shown::Diff(d) => diff(d, p, page.mono.clone()),
    };
    v_flex()
        .size_full()
        .child(bar)
        .child(
            div()
                .id(("history-diff", id as usize))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(content),
        )
        .into_any_element()
}

fn diff(d: &Diff, p: Skin, mono: SharedString) -> AnyElement {
    let gutter = |n: Option<usize>| {
        div()
            .flex_none()
            .w(px(GUTTER_W))
            .text_color(fill(p.muted))
            .child(n.map(|n| n.to_string()).unwrap_or_default())
    };
    let gap = |text: String| {
        div()
            .w_full()
            .px(px(16.0))
            .text_color(fill(p.muted))
            .child(text)
            .into_any_element()
    };
    let rows = d.rows.iter().take(ROWS_MAX).map(|row| match *row {
        Row::Skipped(n) => gap(format!("\u{2026} {n} unchanged")),
        Row::Line(i) => {
            let l = &d.lines[i];
            let (mark, back) = match l.kind {
                DiffKind::Context => (" ", None),
                DiffKind::Added => ("+", Some(tint(ADDED, LINE_TINT))),
                DiffKind::Removed => ("-", Some(tint(p.error, LINE_TINT))),
            };
            let text: String = l.text.chars().take(LINE_CHARS_MAX).collect();
            h_flex()
                .w_full()
                .items_start()
                .px(px(16.0))
                .when_some(back, |d, back| d.bg(back))
                .child(gutter(l.old))
                .child(gutter(l.new))
                .child(div().flex_none().w(px(16.0)).child(mark))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(l.kind == DiffKind::Context, |d| d.text_color(fill(p.muted)))
                        // An empty child has no height.
                        .child(if text.is_empty() {
                            " ".to_string()
                        } else {
                            text.replace('\t', "    ")
                        }),
                )
                .into_any_element()
        }
    });
    let cut = d.rows.len().saturating_sub(ROWS_MAX);
    v_flex()
        .w_full()
        .py(px(8.0))
        .font_family(mono)
        .text_size(px(p.sizes.ui_size))
        .children(rows)
        .when(cut > 0, |v| {
            v.child(gap(format!("{cut} more rows not shown")))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use DiffKind::{Added, Context, Removed};

    fn marks(lines: &[DiffLine]) -> Vec<(DiffKind, &str)> {
        lines.iter().map(|l| (l.kind, l.text.as_str())).collect()
    }

    fn side(lines: &[DiffLine], skip: DiffKind) -> Vec<&str> {
        lines
            .iter()
            .filter(|l| l.kind != skip)
            .map(|l| l.text.as_str())
            .collect()
    }

    #[test]
    fn a_history_path_round_trips() {
        let tab = history_path("Docs/C.md");
        assert_eq!(tab, "@history/Docs/C.md");
        assert!(is_history_tab(&tab));
        assert_eq!(note_path_of(&tab), Some("Docs/C.md"));
        for other in ["Docs/C.md", "@tasks/today", "@history/", "a/@history/b.md"] {
            assert!(!is_history_tab(other), "{other}");
            assert_eq!(note_path_of(other), None, "{other}");
        }
    }

    #[test]
    fn identical_text_is_all_context() {
        let d = line_diff("a\nb\n", "a\nb\n");
        assert_eq!(marks(&d), [(Context, "a"), (Context, "b")]);
        assert_eq!((d[1].old, d[1].new), (Some(2), Some(2)));
        assert!(line_diff("", "").is_empty());
    }

    #[test]
    fn additions_and_removals_are_numbered_on_their_side() {
        let d = line_diff("a\nc", "a\nb\nc");
        assert_eq!(marks(&d), [(Context, "a"), (Added, "b"), (Context, "c")]);
        assert_eq!((d[1].old, d[1].new), (None, Some(2)));
        assert_eq!((d[2].old, d[2].new), (Some(2), Some(3)));
        let d = line_diff("a\nb\nc", "a\nc");
        assert_eq!(marks(&d), [(Context, "a"), (Removed, "b"), (Context, "c")]);
        assert_eq!((d[1].old, d[1].new), (Some(2), None));
        assert_eq!(marks(&line_diff("", "x")), [(Added, "x")]);
        assert_eq!(marks(&line_diff("x", "")), [(Removed, "x")]);
    }

    #[test]
    fn a_mixed_edit_keeps_the_common_lines() {
        let d = line_diff("a\nb\nc\nd\ne", "a\nx\nc\ne\nf");
        assert_eq!(
            marks(&d),
            [
                (Context, "a"),
                (Removed, "b"),
                (Added, "x"),
                (Context, "c"),
                (Removed, "d"),
                (Context, "e"),
                (Added, "f"),
            ]
        );
    }

    #[test]
    fn utf8_lines_compare_whole() {
        let d = line_diff("héllo\n日本\n🙂", "héllo\n日本語\n🙂");
        assert_eq!(
            marks(&d),
            [
                (Context, "héllo"),
                (Removed, "日本"),
                (Added, "日本語"),
                (Context, "🙂"),
            ]
        );
    }

    #[test]
    fn a_huge_change_falls_back_to_blocks() {
        let body = |tag: &str| {
            (0..20_000)
                .map(|i| format!("{tag}{i}\n"))
                .collect::<String>()
        };
        let before = format!("head\n{}same\n{}tail\n", body("a"), body("b"));
        let after = format!("head\n{}same\n{}tail\n", body("c"), body("d"));
        let d = line_diff(&before, &after);
        assert_eq!(side(&d, Added), before.lines().collect::<Vec<_>>());
        assert_eq!(side(&d, Removed), after.lines().collect::<Vec<_>>());
        let context: Vec<_> = d.iter().filter(|l| l.kind == Context).collect();
        assert_eq!(context.len(), 2, "only the ends: the middle is one block");
    }

    #[test]
    fn a_long_note_with_one_edit_still_diffs_by_line() {
        let before: String = (0..50_000).map(|i| format!("{i}\n")).collect();
        let after = before.replace("\n25000\n", "\nnew\n");
        let d = line_diff(&before, &after);
        let changed: Vec<_> = marks(&d).into_iter().filter(|m| m.0 != Context).collect();
        assert_eq!(changed, [(Removed, "25000"), (Added, "new")]);
    }

    #[test]
    fn hunks_keep_the_context_around_each_change() {
        let d = line_diff("1\n2\n3\n4\n5\n6\n7\n8\n9", "1\n2\n3\n4\nX\n6\n7\n8\n9");
        assert_eq!(
            hunks(&d, 1),
            [
                Row::Skipped(3),
                Row::Line(3),
                Row::Line(4),
                Row::Line(5),
                Row::Line(6),
                Row::Skipped(3),
            ]
        );
        assert_eq!(hunks(&line_diff("a\nb", "a\nb"), 1), [Row::Skipped(2)]);
        assert!(hunks(&[], 1).is_empty());
    }

    fn record(id: i64, kind: &str, parent: Option<&str>, new: Option<&str>) -> ChangeRecord {
        ChangeRecord {
            id,
            group: None,
            kind: kind.into(),
            path: "a.md".into(),
            path2: (kind == "move").then(|| "b.md".into()),
            parent: parent.map(str::to_string),
            new: new.map(str::to_string),
            writer: "agent:x".into(),
            reason: None,
            time_ms: 0,
            state: "done".into(),
            seq: Some(id),
        }
    }

    #[test]
    fn a_kept_delete_shows_a_warning_without_reading_the_diff() {
        for path in ["a.md", "a.md.enc"] {
            let mut r = record(1, "delete", Some("a"), None);
            r.state = "kept".into();
            r.path = path.into();
            assert_eq!(
                ViewState::default().show(&r, |_| panic!("read a diff")),
                Shown::Note("Could not verify the move. Check the vault and Trash.".into())
            );
        }
    }

    #[test]
    fn a_secret_version_never_requests_a_text_diff() {
        let mut r = record(1, "write", Some("a"), Some("b"));
        r.path = "Diary.md.enc".into();
        assert!(matches!(
            ViewState::default().show(&r, |_| panic!("read a diff")),
            Shown::Note(_)
        ));
    }

    #[test]
    fn the_newest_record_stays_picked_when_a_newer_one_comes() {
        let mut v = ViewState::default();
        assert!(v.selected(&[]).is_none());
        let old = record(1, "write", None, None);
        let new = record(2, "write", None, None);
        assert_eq!(
            v.selected(std::slice::from_ref(&old)).map(|r| r.id),
            Some(1)
        );
        assert_eq!(
            v.selected(&[new.clone(), old.clone()]).map(|r| r.id),
            Some(1)
        );
        v.pick = Some(9);
        assert_eq!(v.selected(&[new, old]).map(|r| r.id), Some(2));
        assert_eq!(v.pick, Some(9), "a pick that is not read yet stays");
    }

    #[test]
    fn a_diff_shows_only_when_both_texts_are_known() {
        let text = |h: &str| match h {
            "1" => Some(SharedString::from("a")),
            "2" => Some(SharedString::from("b")),
            _ => None,
        };
        let shown = |r: &ChangeRecord| ViewState::default().show(r, text);
        let lines = |r: &ChangeRecord| match shown(r) {
            Shown::Diff(d) => d.lines.iter().map(|l| l.kind).collect::<Vec<_>>(),
            Shown::Note(n) => panic!("{n}"),
        };
        assert_eq!(
            lines(&record(1, "write", Some("1"), Some("2"))),
            [Removed, Added]
        );
        assert_eq!(lines(&record(1, "create", None, Some("2"))), [Added]);
        assert_eq!(lines(&record(1, "delete", Some("1"), None)), [Removed]);
        for r in [
            record(1, "write", Some("9"), Some("2")),
            record(1, "write", None, Some("2")),
            record(1, "write", Some("1"), None),
        ] {
            assert_eq!(shown(&r), Shown::Note(NO_TEXT.into()), "{r:?}");
        }
        assert_eq!(
            shown(&record(1, "move", Some("1"), Some("1"))),
            Shown::Note("Moved from a.md to b.md.".into())
        );
    }
}
