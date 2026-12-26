//! Edits and suggestions of agents over an open note: the marks in the margin.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{Context, Entity, SharedString};
use rnote_client::proto::SuggestedAct;

use super::{Workspace, asks};
use crate::editor::{EditorView, MarginKind, MarginMark, author_letters};
use crate::history_view::{DiffKind, DiffLine, line_steps};
use crate::sidebar;
use crate::vault::Vault;

/// How long after the last keystroke the typing counts as stopped.
const TYPING_IDLE: Duration = Duration::from_secs(2);

pub(super) struct Collab {
    /// The note, the vault's margin revision and the editor's edit count it came from.
    pub(super) key: (String, (u64, u64), u64),
    /// The first changed lines of the oldest suggestion.
    pub(super) preview: asks::Preview,
    pub(super) changed: Changed,
}

/// The lines that each unseen edit changed in its own new text, by its id.
pub(super) type Changed = HashMap<i64, Option<(usize, usize)>>;

/// How the banner names the writer of a change: an agent by its id, any other
/// writer as another app.
pub(super) fn writer_name(writer: Option<&str>) -> String {
    match writer.and_then(|w| w.strip_prefix("agent:")) {
        Some(id) if !id.is_empty() => sidebar::agent_name(id),
        _ => "Another app".to_string(),
    }
}

/// The margin marks of `path` over the text of `ed`, and the first changed lines of
/// its oldest suggestion. `known` saves the diff of an edit, which never changes.
fn collab_of(
    vault: &Vault,
    path: &str,
    ed: &EditorView,
    known: Option<&Changed>,
) -> (Vec<MarginMark>, asks::Preview, Changed) {
    let mut changed = Changed::new();
    let mark = |(line, end_line), name: &str, kind, change_id| {
        let author = name.strip_prefix("agent:").unwrap_or(name);
        MarginMark {
            line,
            end_line,
            author: sidebar::agent_name(author),
            letters: author_letters(author),
            kind,
            change_id,
        }
    };
    let mut marks: Vec<MarginMark> = vault
        .presence_for(path)
        .into_iter()
        .map(|p| {
            let at = p.line.unwrap_or(0);
            mark((at, at), &p.agent, MarginKind::Presence, None)
        })
        .collect();
    let pending = vault.suggestions_for(path);
    let mut edits = vault.unseen_edits(path).peekable();
    if pending.is_empty() && edits.peek().is_none() {
        return (marks, asks::Preview::default(), changed);
    }
    let text = ed.text();
    for s in pending.iter().filter(|s| s.held) {
        let at = changed_lines(&s.text, &text).map_or(0, |r| r.0);
        marks.push(mark((at, at), &s.agent, MarginKind::Held, None));
    }
    for e in edits {
        let before = match &e.parent {
            Some(h) => vault.text_of(h),
            None => (e.kind == "create").then(SharedString::default),
        };
        let after = e.new.as_deref().and_then(|h| vault.text_of(h));
        let (Some(before), Some(after)) = (before, after) else {
            continue;
        };
        let known = known.and_then(|k| k.get(&e.id)).copied();
        let lines = known.unwrap_or_else(|| changed_lines(&before, &after));
        changed.insert(e.id, lines);
        let now = lines.and_then(|r| lines_now(&line_steps(&after, &text), r));
        if let Some(lines) = now {
            marks.push(mark(lines, &e.writer, MarginKind::Change, Some(e.id)));
        }
    }
    let preview = pending
        .first()
        .filter(|s| s.act == SuggestedAct::Edit)
        .map_or_else(asks::Preview::default, |s| asks::preview(&text, &s.text));
    (marks, preview, changed)
}

/// The 0-based first and last line of `after` that differ from `before`; lines that
/// only went away count as the line that now stands there.
fn changed_lines(before: &str, after: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    let mut range: Option<(usize, usize)> = None;
    for l in line_steps(before, after) {
        if l.kind != DiffKind::Context {
            range = Some((range.map_or(at, |r| r.0), at));
        }
        if l.kind != DiffKind::Removed {
            at += 1;
        }
    }
    let last = after.lines().count().saturating_sub(1);
    range.map(|(a, b)| (a.min(last), b.min(last)))
}

/// Where lines `a..=b` of the old side of `diff` are on its new side; none once one of
/// them changed or a line went in between them.
fn lines_now(diff: &[DiffLine<&str>], (a, b): (usize, usize)) -> Option<(usize, usize)> {
    let new: Vec<usize> = diff
        .iter()
        .filter(|l| l.old.is_some_and(|n| n > a && n <= b + 1))
        .map_while(|l| l.new)
        .collect();
    let (first, last) = (*new.first()?, *new.last()?);
    (new.len() == b - a + 1 && last - first == b - a).then_some((first - 1, last - 1))
}

/// The first line of `text` with text on it, or a mark for an empty side.
pub(super) fn one_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(nothing)")
}

impl Workspace {
    /// Tells the vault where the user types, and after `TYPING_IDLE` that they stopped.
    pub(super) fn report_typing(&mut self, view: &Entity<EditorView>, cx: &mut Context<Self>) {
        let ed = view.read(cx);
        let at = (view.entity_id(), ed.edit_gen());
        // A text taken from disk counts as an edit too, but leaves no draft.
        if self.typed == Some(at) || !ed.is_dirty() || self.focused_editor().as_ref() != Some(view)
        {
            return;
        }
        let line = ed.caret_line();
        let Some(path) = self.current().map(str::to_string) else {
            return;
        };
        self.typed = Some(at);
        self.vault
            .update(cx, |v, cx| v.report_caret(Some(path), Some(line), cx));
        self.typing_idle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_IDLE).await;
            this.update(cx, |w, cx| {
                w.vault.update(cx, |v, cx| v.report_caret(None, None, cx));
            })
            .ok();
        }));
    }

    /// When the vault or the text of `view` changed: works out its margin marks and
    /// suggestion preview again, and sets the marks only when they differ.
    pub(super) fn sync_collab(
        &mut self,
        view: &Entity<EditorView>,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        let id = view.entity_id();
        let key = (
            path.to_string(),
            self.vault.read(cx).margin_rev(),
            view.read(cx).edit_gen(),
        );
        if self.collab.get(&id).is_some_and(|c| c.key == key) {
            return;
        }
        let vault = self.vault.read(cx);
        let missing: Vec<String> = vault
            .unseen_edits(path)
            .flat_map(|e| e.parent.iter().chain(&e.new))
            .filter(|h| vault.text_of(h).is_none())
            .cloned()
            .collect();
        for hash in &missing {
            self.vault.update(cx, |v, cx| v.ensure_snapshot(hash, cx));
        }
        let ed = view.read(cx);
        let known = self.collab.get(&id).map(|c| &c.changed);
        let (marks, preview, changed) = collab_of(self.vault.read(cx), path, ed, known);
        if marks != ed.margin_marks() {
            view.update(cx, |e, cx| e.set_margin_marks(marks, cx));
        }
        let collab = Collab {
            key,
            preview,
            changed,
        };
        self.collab.insert(id, collab);
    }
}
