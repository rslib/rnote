//! What a fold hides: the lines under a heading or a list item.

use std::collections::HashMap;
use std::ops::Range;

use gpui_kit::Context;
use rnote_editor::{Replace, Selection, Selections, motion::Motion};

use super::{EditorEvent, EditorView, blocks, markdown_edit};

/// A heading or a list item whose lines are folded away. It stays on its line through edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// The byte at the end of the line.
    at: usize,
    /// The line without its white space and its mark, to find a line that an edit wrote anew.
    words: String,
    /// The edit took the line away, so only `words` can find it.
    is_lost: bool,
}

impl Fold {
    /// The line will end at the byte `at`, where an edit breaks it.
    pub(super) fn end_at(&mut self, at: usize) {
        self.at = at;
    }
}

/// The lines that no fold shows.
#[derive(Debug, Default)]
pub(super) struct Hidden {
    /// Each folded line, in order.
    heads: Vec<usize>,
    /// The hidden lines, in order and apart from each other.
    lines: Vec<Range<usize>>,
}

/// The lines, in order, that have the same words.
pub(super) type LinesByWords = HashMap<String, Vec<usize>>;

/// The line without what an edit of a list changes.
fn words_of(line: &str) -> &str {
    let mark = markdown_edit::parse_line_prefix(line).map_or(0, |mark| mark.len);
    line[mark..].trim()
}

impl EditorView {
    /// The lines under the heading or the list item on line `ix`.
    pub(super) fn lines_under(&self, ix: usize) -> Option<Range<usize>> {
        if self.is_verbatim(ix) {
            return None;
        }
        let line = self.line_text(ix);
        if blocks::heading_level(&line).is_some() {
            let text = self.editor.text();
            let lines: Vec<&str> = text.split('\n').collect();
            return blocks::heading_fold_range(&lines, ix, self.verbatim_or_scan());
        }
        if self.source_mode || !markdown_edit::is_list_line(&line) {
            return None;
        }
        let (first, list) = self.list_of(ix)?;
        let end = first + list.end(ix - first);
        (end > ix + 1).then_some(ix + 1..end)
    }

    /// Each folded line with its words, to fold it again when the note opens later.
    pub fn kept_folds(&self) -> Vec<(usize, String)> {
        let buf = self.editor.buffer();
        let kept = |fold: &Fold| (buf.byte_to_line(fold.at.min(buf.len())), fold.words.clone());
        self.folded.iter().map(kept).collect()
    }

    /// Folds the lines of `kept` that the note still has.
    pub fn fold_again(&mut self, kept: &[(usize, String)]) {
        let buf = self.editor.buffer();
        let last = buf.line_count() - 1;
        let fold = |(line, words): &(usize, String)| Fold {
            at: buf.line_to_byte((*line).min(last)),
            words: words.clone(),
            is_lost: true,
        };
        self.folded = kept.iter().map(fold).collect();
        self.folds = None;
        self.frame.stale = true;
    }

    /// Finds the lines that the folds hide. A fold with nothing under it any more ends.
    pub(super) fn ensure_folds(&mut self) {
        if self.folds.is_some() {
            return;
        }
        let mut hidden = Hidden::default();
        let mut folded = std::mem::take(&mut self.folded);
        let mut lines = None;
        for fold in &mut folded {
            self.find_fold(fold, &mut lines);
        }
        self.settle_zoom();
        folded.sort_by_key(|fold| fold.at);
        folded.dedup_by_key(|fold| fold.at);
        folded.retain(|fold| {
            let ix = self.editor.buffer().byte_to_line(fold.at);
            let Some(under) = self.lines_under(ix).filter(|_| !fold.is_lost) else {
                return false;
            };
            // The item in view shows all that is under it.
            if self.is_zoomed_item(ix) {
                return true;
            }
            hidden.heads.push(ix);
            match hidden.lines.last_mut() {
                Some(last) if last.end >= under.start => last.end = last.end.max(under.end),
                _ => hidden.lines.push(under),
            }
            true
        });
        self.folded = folded;
        self.folds = Some(hidden);
    }

    /// Puts `fold` at the end of its line, which can have new words or a new place. `lines` is
    /// filled when a search needs it, and one text has one.
    pub(super) fn find_fold(&self, fold: &mut Fold, lines: &mut Option<LinesByWords>) {
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(fold.at.min(buf.len()));
        let mut found = ix;
        if fold.is_lost && words_of(&self.line_text(ix)) != fold.words {
            let lines = lines.get_or_insert_with(|| self.lines_by_words());
            let Some(same) = lines.get(&fold.words) else {
                return;
            };
            let next = same.partition_point(|at| *at < ix);
            let near = &same[next.saturating_sub(1)..same.len().min(next + 1)];
            let Some(nearest) = near.iter().min_by_key(|at| at.abs_diff(ix)) else {
                return;
            };
            found = *nearest;
        }
        *fold = self.fold_of(found);
    }

    fn lines_by_words(&self) -> LinesByWords {
        let mut lines = LinesByWords::new();
        for ix in 0..self.editor.buffer().line_count() {
            let line = self.line_text(ix);
            lines
                .entry(words_of(&line).to_string())
                .or_default()
                .push(ix);
        }
        lines
    }

    pub(super) fn fold_of(&self, ix: usize) -> Fold {
        let line = self.line_text(ix);
        Fold {
            at: self.editor.buffer().line_to_byte(ix) + line.len(),
            words: words_of(&line).to_string(),
            is_lost: false,
        }
    }

    /// The line of `fold` until an edit takes it away.
    pub(super) fn line_of_fold(&self, fold: &Fold) -> Option<usize> {
        let buf = self.editor.buffer();
        (!fold.is_lost).then(|| buf.byte_to_line(fold.at.min(buf.len())))
    }

    /// Moves each fold and the zoom through `edits`, which are in the text before them and in order.
    pub(super) fn map_folds(&mut self, edits: &[Replace]) {
        let buf = self.editor.buffer();
        for fold in self.folded.iter_mut().chain(&mut self.zoom) {
            let mut shift = 0isize;
            for (r, len) in edits {
                let start = r.start.saturating_add_signed(shift);
                if r.start < fold.at && fold.at < r.end {
                    fold.is_lost = true;
                    fold.at = start;
                    shift = 0;
                    break;
                }
                if r.end > fold.at
                    || (r.start == fold.at && r.end == fold.at && {
                        // A line break at the end of the line starts a line under it.
                        let typed = buf.slice(start..(start + len).min(buf.len()));
                        typed.is_some_and(|typed| typed.contains('\n'))
                    })
                {
                    break;
                }
                shift += *len as isize - r.len() as isize;
            }
            fold.at = fold.at.saturating_add_signed(shift);
        }
    }

    /// The hidden lines that hold line `ix`.
    pub(super) fn hidden_at(&self, ix: usize) -> Option<Range<usize>> {
        let lines = &self.folds.as_ref()?.lines;
        let hidden = lines.get(lines.partition_point(|r| r.end <= ix))?;
        hidden.contains(&ix).then(|| hidden.clone())
    }

    pub(super) fn is_hidden(&self, ix: usize) -> bool {
        self.hidden_at(ix).is_some()
    }

    pub(super) fn is_folded(&self, ix: usize) -> bool {
        let heads = self.folds.as_ref().map(|folds| &folds.heads);
        heads.is_some_and(|heads| heads.binary_search(&ix).is_ok())
    }

    /// Unfolds each line whose folded lines hold line `ix`.
    pub(super) fn reveal_line(&mut self, ix: usize) {
        self.leave_zoom_for(ix);
        if self.folded.is_empty() {
            return;
        }
        self.ensure_folds();
        if !self.is_hidden(ix) {
            return;
        }
        let folded = std::mem::take(&mut self.folded);
        let holds = |fold: &Fold| {
            let head = self.editor.buffer().byte_to_line(fold.at);
            self.lines_under(head)
                .is_some_and(|under| under.contains(&ix))
        };
        self.folded = folded.into_iter().filter(|fold| !holds(fold)).collect();
        self.folds = None;
        self.frame.stale = true;
    }

    /// A caret that a move put on a folded line unfolds it.
    pub(super) fn reveal_caret(&mut self) {
        if let Some(at) = self.single_caret() {
            self.reveal_line(self.editor.buffer().byte_to_line(at));
        }
    }

    /// Folds the lines under the heading or the list item on line `ix` (from 0) or, when they
    /// are folded, shows them again. Another line, or one with nothing under it, changes
    /// nothing.
    pub fn toggle_fold(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.ensure_folds();
        if self.is_folded(ix) {
            let buf = self.editor.buffer();
            self.folded.retain(|fold| buf.byte_to_line(fold.at) != ix);
            self.folds = None;
            self.frame.stale = true;
            cx.emit(EditorEvent::Folded);
            cx.notify();
        } else if let Some(under) = self.lines_under(ix) {
            self.fold(ix, under, cx);
        }
    }

    fn fold(&mut self, ix: usize, under: Range<usize>, cx: &mut Context<Self>) {
        let fold = self.fold_of(ix);
        let (buf, at) = (self.editor.buffer(), fold.at);
        let is_in = |s: &Selection| {
            buf.byte_to_line(s.start()) < under.end && buf.byte_to_line(s.end()) >= under.start
        };
        if self.editor.selections().iter().any(is_in) {
            let caret = Selections::new(vec![Selection::cursor(at)]);
            self.editor.set_selections(caret);
            self.autoscroll = true;
        }
        self.folded.push(fold);
        self.folds = None;
        self.frame.stale = true;
        cx.emit(EditorEvent::Folded);
        cx.notify();
    }

    /// Cmd+Alt+[ folds the nearest list item or heading around the caret that has lines under
    /// it and is not folded; Cmd+Alt+] unfolds the nearest folded one.
    pub(super) fn fold_at_caret(&mut self, fold: bool, cx: &mut Context<Self>) {
        self.ensure_folds();
        let line = self.editor.buffer().byte_to_line(self.head());
        if !fold {
            if let Some(ix) = (0..=line).rev().find(|ix| self.is_folded(*ix)) {
                self.toggle_fold(ix, cx);
            }
            return;
        }
        let list = self.list_of(line);
        let items = list.into_iter().flat_map(|(first, list)| {
            let own = Some(line - first).filter(|i| list.is_item(*i));
            let mut next = own.or_else(|| list.parent(line - first));
            std::iter::from_fn(move || {
                let i = next?;
                next = list.parent(i);
                Some(first + i)
            })
        });
        let is_heading = |ix: &usize| blocks::heading_level(&self.line_text(*ix)).is_some();
        let heads = (self.first_visible_line()..=line).rev().filter(is_heading);
        let mut around = items
            .chain(heads)
            .filter(|ix| !self.is_folded(*ix) && !self.is_zoomed_item(*ix));
        let found = around.find_map(|ix| Some((ix, self.lines_under(ix)?)));
        if let Some((ix, under)) = found {
            self.fold(ix, under, cx);
        }
    }

    /// Takes a caret that `motion` put on a hidden line past the fold.
    pub(super) fn step_over_fold(&mut self, motion: Motion) {
        self.ensure_folds();
        let Some(at) = self.single_caret() else {
            return;
        };
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(at);
        let Some(hidden) = self.hidden_at(ix) else {
            return;
        };
        let head = hidden.start - 1;
        let end_of = |ix: usize| buf.line_to_byte(ix) + self.line_text(ix).len();
        let column = at - buf.line_to_byte(ix);
        let in_line = |ix: usize| buf.caret((buf.line_to_byte(ix) + column).min(end_of(ix)));
        let is_last = hidden.end >= self.end_visible_line();
        let to = match motion {
            Motion::LineUp => in_line(head),
            Motion::LineDown if !is_last => in_line(hidden.end),
            Motion::CharRight | Motion::WordRight if !is_last => buf.line_to_byte(hidden.end),
            Motion::CharLeft
            | Motion::WordLeft
            | Motion::CharRight
            | Motion::WordRight
            | Motion::LineDown => end_of(head),
            _ => return,
        };
        let caret = Selections::new(vec![Selection::cursor(to)]);
        self.editor.set_selections(caret);
    }

    /// Where a new item after the folded one on line `ix` goes: the last line under it.
    pub(super) fn fold_end(&mut self, ix: usize) -> Option<usize> {
        self.ensure_folds();
        let is_folded = self.is_folded(ix);
        self.lines_under(ix)
            .filter(|_| is_folded)
            .map(|under| under.end - 1)
    }
}
