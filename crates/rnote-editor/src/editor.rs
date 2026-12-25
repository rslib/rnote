use std::ops::Range;
use std::time::{Duration, Instant};

use crate::motion::{self, Motion};
use crate::remote::{self, Replace};
use crate::{Buffer, Selection, Selections};

/// Edits within this long of each other join one undo step.
pub const GROUP_PAUSE: Duration = Duration::from_secs(1);

/// One replace of `removed` by `inserted` at byte `at`, in the text as it stood when applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub at: usize,
    pub removed: String,
    pub inserted: String,
}

/// An undo step: its edits in the order applied and the selections around them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub edits: Vec<Edit>,
    pub before: Selections,
    pub after: Selections,
}

/// A buffer with its selections and an undo history.
#[derive(Debug, Clone)]
pub struct Editor {
    buffer: Buffer,
    selections: Selections,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    open: Option<(Transaction, Instant)>,
}

impl Editor {
    pub fn new(text: &str) -> Self {
        Editor {
            buffer: Buffer::new(text),
            selections: Selections::new(Vec::new()),
            undo: Vec::new(),
            redo: Vec::new(),
            open: None,
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn text(&self) -> String {
        self.buffer.text()
    }

    pub fn selections(&self) -> &Selections {
        &self.selections
    }

    /// Replaces the selections, clamped to the text and moved onto char boundaries.
    /// This ends the open undo step.
    pub fn set_selections(&mut self, selections: Selections) {
        self.commit();
        let fix = |o: usize| {
            let mut o = o.min(self.buffer.len());
            while !self.buffer.is_char_boundary(o) {
                o -= 1;
            }
            o
        };
        let list = selections
            .iter()
            .map(|s| Selection::new(fix(s.anchor), fix(s.head)))
            .collect();
        self.selections = Selections::new(list);
    }

    pub fn move_by(&mut self, m: Motion) {
        self.step(m, false);
    }

    pub fn extend_by(&mut self, m: Motion) {
        self.step(m, true);
    }

    fn step(&mut self, m: Motion, extend: bool) {
        self.commit();
        let list = self
            .selections
            .iter()
            .map(|s| motion::apply(&self.buffer, *s, m, extend))
            .collect();
        self.selections = Selections::new(list);
    }

    pub fn select_all(&mut self) {
        self.commit();
        self.selections = Selections::new(vec![Selection::new(0, self.buffer.len())]);
    }

    /// The selected text, one piece per non-empty selection, joined by `\n`.
    pub fn copy(&self) -> String {
        let pieces: Vec<String> = self
            .selections
            .iter()
            .filter(|s| !s.is_empty())
            .filter_map(|s| self.buffer.slice(s.range()))
            .collect();
        pieces.join("\n")
    }

    /// Returns what `copy` returns and deletes it.
    pub fn cut(&mut self, now: Instant) -> String {
        let text = self.copy();
        let edits = self
            .selections
            .iter()
            .map(|s| (s.range(), String::new()))
            .collect();
        self.change(edits, now);
        text
    }

    /// Replaces `range` with `text` as an undo step of its own and keeps the selections,
    /// mapped through the edit, so undo and redo leave them where they were. Gives false
    /// when nothing changed, such as for a range out of the text, and then the open
    /// undo step stays open.
    pub fn replace(&mut self, range: Range<usize>, text: &str, now: Instant) -> bool {
        let Some(removed) = self.buffer.slice(range.clone()) else {
            return false;
        };
        if removed == text {
            return false;
        }
        self.commit();
        if self.buffer.edit(range.clone(), text).is_err() {
            return false;
        }
        let before = self.selections.clone();
        self.selections.map_edit(range.clone(), text.len());
        let edit = Edit {
            at: range.start,
            removed,
            inserted: text.to_string(),
        };
        self.record(vec![edit], before, now);
        self.commit();
        true
    }

    /// Replaces each selection with `text`. Gives false when nothing changed.
    pub fn insert(&mut self, text: &str, now: Instant) -> bool {
        let edits = self
            .selections
            .iter()
            .map(|s| (s.range(), text.to_string()))
            .collect();
        self.change(edits, now)
    }

    pub fn newline(&mut self, now: Instant) -> bool {
        self.insert("\n", now)
    }

    pub fn backspace(&mut self, now: Instant) -> bool {
        self.delete_by(Motion::CharLeft, now)
    }

    pub fn delete_forward(&mut self, now: Instant) -> bool {
        self.delete_by(Motion::CharRight, now)
    }

    pub fn backspace_word(&mut self, now: Instant) -> bool {
        self.delete_by(Motion::WordLeft, now)
    }

    pub fn delete_word_forward(&mut self, now: Instant) -> bool {
        self.delete_by(Motion::WordRight, now)
    }

    /// Deletes each selection, or the text a cursor would cross by `m`.
    fn delete_by(&mut self, m: Motion, now: Instant) -> bool {
        let edits = self
            .selections
            .iter()
            .map(|s| {
                let range = if s.is_empty() {
                    let to = motion::apply(&self.buffer, *s, m, false).head;
                    to.min(s.head)..to.max(s.head)
                } else {
                    s.range()
                };
                (range, String::new())
            })
            .collect();
        self.change(edits, now)
    }

    /// Applies arbitrary non-overlapping `(range, text)` edits in one undo step,
    /// recording the current selections as `before` and `after` (when given) as the
    /// resulting selections for both undo and redo.
    pub fn apply_edits(
        &mut self,
        edits: Vec<(Range<usize>, String)>,
        after: Option<Selections>,
        now: Instant,
    ) -> bool {
        self.commit();
        let done = self.change_with_after(edits, after, now);
        self.commit();
        done
    }

    /// Applies one replace per selection. Overlapping ranges merge first.
    /// The cursors end after the new text. Gives false when no text changed.
    fn change(&mut self, edits: Vec<(Range<usize>, String)>, now: Instant) -> bool {
        self.change_with_after(edits, None, now)
    }

    fn change_with_after(
        &mut self,
        mut edits: Vec<(Range<usize>, String)>,
        after: Option<Selections>,
        now: Instant,
    ) -> bool {
        edits.sort_by_key(|(r, _)| (r.start, r.end));
        let mut merged: Vec<(Range<usize>, String)> = Vec::with_capacity(edits.len());
        for (r, t) in edits {
            match merged.last_mut() {
                Some((prev, text)) if r.start < prev.end => {
                    prev.end = prev.end.max(r.end);
                    text.push_str(&t);
                }
                _ => merged.push((r, t)),
            }
        }
        if merged.iter().all(|(r, t)| r.is_empty() && t.is_empty()) {
            return false;
        }

        let before = self.selections.clone();
        let mut cursors = Vec::with_capacity(merged.len());
        let mut shift = 0isize;
        for (r, t) in &merged {
            let at = (r.start as isize + shift) as usize + t.len();
            cursors.push(Selection::cursor(at));
            shift += t.len() as isize - r.len() as isize;
        }

        let mut done = Vec::new();
        for (r, t) in merged.into_iter().rev() {
            if r.is_empty() && t.is_empty() {
                continue;
            }
            let Some(removed) = self.buffer.slice(r.clone()) else {
                continue;
            };
            if self.buffer.edit(r.clone(), &t).is_ok() {
                done.push(Edit {
                    at: r.start,
                    removed,
                    inserted: t,
                });
            }
        }
        if done.is_empty() {
            return false;
        }
        self.selections = match after {
            Some(sel) => {
                let fix = |o: usize| {
                    let mut o = o.min(self.buffer.len());
                    while !self.buffer.is_char_boundary(o) {
                        o -= 1;
                    }
                    o
                };
                Selections::new(
                    sel.iter()
                        .map(|s| Selection::new(fix(s.anchor), fix(s.head)))
                        .collect(),
                )
            }
            None => Selections::new(cursors),
        };
        self.record(done, before, now);
        true
    }

    fn record(&mut self, edits: Vec<Edit>, before: Selections, now: Instant) {
        self.redo.clear();
        let stale = matches!(&self.open, Some((_, last))
            if now.saturating_duration_since(*last) >= GROUP_PAUSE);
        if stale {
            self.commit();
        }
        let after = self.selections.clone();
        match &mut self.open {
            Some((tx, last)) => {
                tx.edits.extend(edits);
                tx.after = after;
                *last = now;
            }
            None => {
                let tx = Transaction {
                    edits,
                    before,
                    after,
                };
                self.open = Some((tx, now));
            }
        }
    }

    /// Ends the open undo step, so the next edit starts a new one.
    pub fn commit(&mut self) {
        if let Some((tx, _)) = self.open.take() {
            self.undo.push(tx);
        }
    }

    /// Takes `new` as another writer's change of the text: it is no undo step. It ends
    /// the open step, moves the selections and rebases the undo and redo steps over the
    /// change; a step the change touches goes, with every older one on its stack. Gives
    /// the replaces it made, sorted, in the text before them.
    pub fn apply_remote(&mut self, new: &str) -> Vec<Replace> {
        self.apply_remote_touching(new, &[])
    }

    /// `apply_remote` for the result of a merge of this text (mine) with `theirs` over
    /// `base`: a step that touches what `theirs` changed goes too, even where the
    /// merged text kept the bytes because both sides made the same change.
    pub fn apply_merge(&mut self, merged: &str, base: &str, theirs: &str) -> Vec<Replace> {
        let touched = remote::touched(base, &self.buffer.text(), theirs);
        self.apply_remote_touching(merged, &touched)
    }

    fn apply_remote_touching(&mut self, new: &str, touched: &[Range<usize>]) -> Vec<Replace> {
        self.commit();
        let old = self.buffer.text();
        let hunks = remote::hunks(&old, new);
        for (o, n) in hunks.iter().rev() {
            if self.buffer.edit(o.clone(), &new[n.clone()]).is_err() {
                self.buffer = Buffer::new(new);
                break;
            }
        }
        let replaces: Vec<Replace> = hunks.into_iter().map(|(o, n)| (o, n.len())).collect();
        remote::map_selections(&mut self.selections, &replaces);
        remote::rebase_stack(&mut self.undo, &replaces, touched, false);
        remote::rebase_stack(&mut self.redo, &replaces, touched, true);
        replaces
    }

    /// The step the last `undo` took back, until another edit.
    pub fn last_undone(&self) -> Option<&Transaction> {
        self.redo.last()
    }

    /// The step the last `redo` applied again; also the newest undo step.
    pub fn last_redone(&self) -> Option<&Transaction> {
        self.undo.last()
    }

    pub fn can_undo(&self) -> bool {
        self.open.is_some() || !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.commit();
        let Some(tx) = self.undo.pop() else {
            return false;
        };
        for e in tx.edits.iter().rev() {
            let end = e.at + e.inserted.len();
            let _ = self.buffer.edit(e.at..end, &e.removed);
        }
        self.selections = tx.before.clone();
        self.redo.push(tx);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.commit();
        let Some(tx) = self.redo.pop() else {
            return false;
        };
        for e in &tx.edits {
            let end = e.at + e.removed.len();
            let _ = self.buffer.edit(e.at..end, &e.inserted);
        }
        self.selections = tx.after.clone();
        self.undo.push(tx);
        true
    }
}
