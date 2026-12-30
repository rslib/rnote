//! What a fold hides: the lines under a heading or a list item.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui_kit::Context;
use rnote_editor::motion::{self, Motion};
use rnote_editor::{Replace, Selection, Selections};

use super::outline::Outline;
use super::{EditorEvent, EditorView, blocks, markdown_edit};

/// How many lines with the same words a search for a lost fold compares, up and down.
const LOOK: usize = 16;

/// A heading or a list item whose lines are folded away. It stays on its line through edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// The byte at the end of the line.
    at: usize,
    /// The line without its white space and its mark, to find a line that an edit wrote anew.
    words: String,
    /// The words of the line below, to tell it from other lines with the same words.
    below: String,
    /// The edit took the line away, so only `words` can find it.
    is_lost: bool,
}

impl Fold {
    /// Whether the two lines and the lines below them have the same words.
    fn is_like(&self, other: &Fold) -> bool {
        self.words == other.words && (other.below.is_empty() || self.below == other.below)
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
type LinesByWords = HashMap<String, Vec<usize>>;

/// What one search for lost folds knows.
#[derive(Default)]
pub(super) struct Search {
    /// Filled when a fold needs it.
    lines: Option<LinesByWords>,
    /// The lines that have their fold.
    taken: HashSet<usize>,
}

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
            let count = self.editor.buffer().line_count();
            return blocks::heading_fold_range(count, ix, |ix| {
                blocks::heading_level(&self.line_text(ix)).filter(|_| !self.is_verbatim(ix))
            });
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
            below: String::new(),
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
        // A fold that still has its line keeps it from the lost ones.
        folded.sort_by_key(|fold| fold.is_lost);
        let mut search = Search::default();
        for fold in &mut folded {
            self.find_fold(fold, &mut search);
        }
        self.settle_zoom();
        folded.sort_by_key(|fold| fold.at);
        folded.dedup_by_key(|fold| fold.at);
        folded.retain(|fold| {
            let ix = self.editor.buffer().byte_to_line(fold.at);
            let Some(under) = self.lines_under(ix).filter(|_| !fold.is_lost) else {
                // A list shows as its raw text for now.
                return self.source_mode && !fold.is_lost;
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

    /// Puts `fold` at the end of its line, which can have new words or a new place.
    pub(super) fn find_fold(&self, fold: &mut Fold, search: &mut Search) {
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(fold.at.min(buf.len()));
        let mut found = ix;
        let is_it = |ix: usize| self.fold_of(ix).is_like(fold);
        let Search { lines, taken } = search;
        if fold.is_lost && (!is_it(ix) || taken.contains(&ix)) {
            let lines = lines.get_or_insert_with(|| self.lines_by_words());
            let Some(same) = lines.get(&fold.words) else {
                return;
            };
            let next = same.partition_point(|at| *at < ix);
            let (above, below) = same.split_at(next);
            let is_free = |at: &&usize| !taken.contains(*at);
            let above = || above.iter().rev().filter(is_free);
            let below = || below.iter().filter(is_free);
            let near = |ends: [Option<&usize>; 2]| {
                let ends = ends.into_iter().flatten();
                ends.min_by_key(|at| at.abs_diff(ix)).copied()
            };
            let alike = near([
                above().take(LOOK).find(|at| is_it(**at)),
                below().take(LOOK).find(|at| is_it(**at)),
            ]);
            let Some(nearest) = alike.or_else(|| near([above().next(), below().next()])) else {
                return;
            };
            found = nearest;
        }
        taken.insert(found);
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
        let count = self.editor.buffer().line_count();
        let below = (ix + 1 < count).then(|| words_of(&self.line_text(ix + 1)).to_string());
        Fold {
            at: self.editor.buffer().line_to_byte(ix) + line.len(),
            words: words_of(&line).to_string(),
            below: below.unwrap_or_default(),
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
        let title = self.zoom.as_ref().map(|zoom| zoom.at);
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
                // The words before a break of the title stay in view.
                if r.is_empty() && r.start < fold.at && title == Some(fold.at) {
                    let is_in_line = buf.line_to_byte(buf.byte_to_line(start)) < start;
                    let rest = buf.slice(start..start + len + fold.at - r.start);
                    let breaks = rest.map_or(0, |rest| rest.matches('\n').count());
                    let typed = buf.slice(start..start + len);
                    if is_in_line && breaks == 1 && typed.is_some_and(|t| t.starts_with('\n')) {
                        fold.at = start;
                        shift = 0;
                        break;
                    }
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

    /// Unfolds each of the lines `picked`, in order, of the list from `first` that takes new lines when it
    /// goes a level up: the ones after it under the same item.
    pub(super) fn unfold_for_new(&mut self, first: usize, list: &Outline, picked: &[usize]) {
        if self.folded.is_empty() {
            return;
        }
        let is_picked = |i: usize| picked.binary_search(&i).is_ok();
        let takes = |i: usize| {
            let up = list.parent(i).filter(|up| is_picked(i) && !is_picked(*up));
            up.is_some_and(|up| {
                let mut after = list.end(i)..list.end(up);
                let next = after.find(|n| list.parent(*n) == Some(up));
                next.is_some_and(|next| !is_picked(next))
            })
        };
        let in_list = first..first + list.len();
        let mut folded = std::mem::take(&mut self.folded);
        folded.retain(|fold| {
            let ix = self.line_of_fold(fold).filter(|ix| in_list.contains(ix));
            ix.is_none_or(|ix| !takes(ix - first))
        });
        self.folded = folded;
        self.folds = None;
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

    /// The end of a selection on a hidden line unfolds it, but not when the selection holds all
    /// that the fold hides.
    pub(super) fn reveal_caret(&mut self) {
        if let Some(at) = self.single_caret() {
            self.reveal_line(self.editor.buffer().byte_to_line(at));
            return;
        }
        if self.folded.is_empty() {
            return;
        }
        for s in self.editor.selections().clone().iter() {
            self.ensure_folds();
            let buf = self.editor.buffer();
            let (start, end) = (buf.byte_to_line(s.start()), buf.byte_to_line(s.end()));
            let end_of = |ix: usize| buf.line_to_byte(ix) + self.line_text(ix).len();
            let holds = self
                .hidden_at(end)
                .is_some_and(|r| start < r.start && s.end() == end_of(r.end - 1));
            for ix in [Some(start), (!holds).then_some(end)].into_iter().flatten() {
                self.ensure_folds();
                if self.is_hidden(ix) {
                    self.reveal_line(ix);
                }
            }
        }
    }

    /// Before a key that deletes the text from a caret to where `by` goes: that text can be
    /// hidden, so the key only shows it. Text out of the zoom stays. Gives true when nothing is
    /// left to delete.
    pub(super) fn keeps_hidden(&mut self, by: Motion) -> bool {
        if self.folded.is_empty() && self.zoom.is_none() {
            return false;
        }
        self.ensure_folds();
        let (buf, max) = (self.editor.buffer(), self.end_visible_byte());
        let mut rest = Vec::new();
        for s in self.editor.selections().iter() {
            let to = motion::apply(buf, *s, by, false).head;
            if !s.is_empty() || to <= max {
                rest.push(*s);
            } else if s.head < max {
                rest.push(Selection::new(s.head, max));
            }
            let ix = buf.byte_to_line(to.min(max));
            if s.is_empty() && self.is_hidden(ix) {
                self.reveal_line(ix);
                return true;
            }
        }
        if rest.is_empty() {
            return true;
        }
        if rest.len() < self.editor.selections().len() || rest.iter().any(|s| !s.is_empty()) {
            self.editor.set_selections(Selections::new(rest));
        }
        false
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
            let shown = self.first_visible_line()..=line;
            if let Some(ix) = shown.rev().find(|ix| self.is_folded(*ix)) {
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
            .filter(|ix| *ix >= self.first_visible_line())
            .filter(|ix| !self.is_folded(*ix) && !self.is_zoomed_item(*ix));
        let found = around.find_map(|ix| Some((ix, self.lines_under(ix)?)));
        if let Some((ix, under)) = found {
            self.fold(ix, under, cx);
        }
    }

    /// Takes the caret, or the end of the selection that `motion` moved, past a fold.
    pub(super) fn step_over_fold(&mut self, motion: Motion) {
        self.ensure_folds();
        let sels = self.editor.selections();
        let Some(moved) = sels.iter().next().filter(|_| sels.len() == 1).copied() else {
            return;
        };
        let at = moved.head;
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
        let anchor = if moved.is_empty() { to } else { moved.anchor };
        let moved = Selections::new(vec![Selection::new(anchor, to)]);
        self.editor.set_selections(moved);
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
