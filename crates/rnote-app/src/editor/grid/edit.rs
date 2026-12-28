//! The caret in a table: the keys that move it from cell to cell, and the edits that keep
//! what is typed in its cell.

use std::borrow::Cow;
use std::ops::Range;
use std::time::Instant;

use gpui_kit::Context;
use rnote_editor::motion::{self, Motion};
use rnote_editor::{Replace, Selection, Selections};

use super::source::{self, Change, Side, as_words, cells};
use super::{Grid, Spot};
use crate::context_menu::Items;
use crate::editor::{EditorView, blocks};

/// What a key did: `None` when it is not one for a table, else the edits it made.
type Done = Option<Option<Vec<Replace>>>;

impl EditorView {
    fn put_caret(&mut self, at: usize) {
        let caret = Selections::new(vec![Selection::cursor(at)]);
        self.editor.set_selections(caret);
    }

    /// The words of the cell at `line` and `column`, or of the last one that the row has.
    fn cell_words(&self, line: usize, column: usize) -> Range<usize> {
        let start = self.editor.buffer().line_to_byte(line);
        let cells = cells(&self.line_text(line));
        let cell = cells.get(column).or(cells.last());
        let words = cell.map_or(0..0, |cell| cell.text.clone());
        start + words.start..start + words.end
    }

    /// Where the caret goes from the side of a cell: into the row at `line`, or out of the
    /// table when that is not one of its lines.
    fn beside_row(&self, grid: &Grid, line: Option<usize>, forward: bool) -> usize {
        let (first, last) = (grid.lines.start, grid.lines.end - 1);
        match line {
            Some(line) if forward => self.cell_words(line, 0).start,
            Some(line) => self.cell_words(line, usize::MAX).end,
            None if forward && grid.lines.end < self.editor.buffer().line_count() => {
                self.editor.buffer().line_to_byte(grid.lines.end)
            }
            None if forward => {
                let row = if last == grid.separator() {
                    first
                } else {
                    last
                };
                self.cell_words(row, usize::MAX).end
            }
            None if first > self.first_visible_line() => {
                self.editor.buffer().line_to_byte(first - 1) + self.line_text(first - 1).len()
            }
            None => self.cell_words(first, 0).start,
        }
    }

    /// `at`, or the closest byte in the words of a cell on the way when `at` is on the marks
    /// between two cells.
    fn settled(&self, at: usize, forward: bool) -> usize {
        let line = self.editor.buffer().byte_to_line(at);
        let Some(grid) = self.drawn_grid(line) else {
            return at;
        };
        let Some(spot) = self.spot(at) else {
            return self.beside_row(&grid, grid.next_row(line, forward), forward);
        };
        let local = at - spot.start;
        let is_pipe = spot.is_in_pipe(at);
        let local = match (is_pipe, forward) {
            (true, true) => local + 1,
            (true, false) => local - 1,
            _ => local,
        };
        let mut texts = spot.cells.iter().map(|cell| &cell.text);
        let found = if texts.any(|text| (text.start..=text.end).contains(&local)) {
            Some(local)
        } else if forward {
            let mut texts = spot.cells.iter().map(|cell| cell.text.start);
            texts.find(|start| *start >= local)
        } else {
            let mut texts = spot.cells.iter().rev().map(|cell| cell.text.end);
            texts.find(|end| *end <= local)
        };
        match found {
            Some(local) => spot.start + local,
            None => self.beside_row(&grid, grid.next_row(line, forward), forward),
        }
    }

    /// Puts a caret that is on the marks of a table in the cell beside it, and ends the
    /// Markdown of a table that the caret left.
    pub(in crate::editor) fn settle_carets(&mut self) {
        let buf = self.editor.buffer();
        let head = buf.byte_to_line(self.head());
        if let Some(raw) = self.grids.raw {
            let grid = self.grid_at(buf.byte_to_line(raw.min(buf.len())));
            if !grid.is_some_and(|grid| grid.lines.contains(&head)) {
                self.grids.raw = None;
            }
        }
        let settle = |s: &Selection| {
            let spot = self.spot(s.head).filter(|_| s.is_empty())?;
            let words = spot.words();
            let end = spot.start + spot.cells[spot.column].zone.end;
            let to = if s.head > end {
                words.end
            } else if spot.is_in_pipe(s.head) {
                s.head - 1
            } else {
                s.head.max(words.start)
            };
            (to != s.head).then_some(Selection::cursor(to))
        };
        let sels: Vec<Selection> = self.editor.selections().iter().copied().collect();
        let new: Vec<Option<Selection>> = sels.iter().map(settle).collect();
        if new.iter().any(Option::is_some) {
            let list = new.iter().zip(sels).map(|(new, old)| new.unwrap_or(old));
            self.editor.set_selections(Selections::new(list.collect()));
        }
    }

    /// `s` with each end that is in a table, while the other is not, at the edge of that
    /// table: a part of a table with the text beside it is no table.
    pub(in crate::editor) fn fitted(&self, s: &Selection) -> Selection {
        if s.is_empty() {
            return *s;
        }
        let buf = self.editor.buffer();
        let (mut start, mut end) = (s.start(), s.end());
        let (first, last) = (buf.byte_to_line(start), buf.byte_to_line(end));
        let from = self.drawn_grid(first);
        if from.as_ref().is_some_and(|g| !g.lines.contains(&last)) {
            let table = self.lines_bytes(&from.as_ref().expect("a table").lines);
            if start <= table.end {
                start = table.start;
            }
        } else if let Some(grid) = &from
            && self.lines_bytes(&grid.lines) != (start..end)
        {
            // The separator does not show, so an end on it goes to the row beside it.
            if last == grid.separator() {
                end = self.cell_words(grid.lines.start, usize::MAX).end.max(start);
            }
            if first == grid.separator() {
                start = self.cell_words(first + 1, 0).start;
                end = end.max(start);
            }
        }
        if let Some(to) = self.drawn_grid(last).filter(|g| !g.lines.contains(&first)) {
            let table = self.lines_bytes(&to.lines);
            if end > table.start {
                end = table.end;
            }
        }
        for (at, by) in [(&mut start, -1), (&mut end, 1)] {
            if self.spot(*at).is_some_and(|spot| spot.is_in_pipe(*at)) {
                *at = at.saturating_add_signed(by);
            }
        }
        // The pipes of a cell are no part of its words.
        if let (Some(from), Some(to)) = (self.spot(start), self.spot(end))
            && from.is_same_cell(&to)
        {
            let zone = &from.cells[from.column].zone;
            let (first, last) = (from.start + zone.start, from.start + zone.end);
            (start, end) = (start.clamp(first, last), end.clamp(first, last));
        }
        match s.head < s.anchor {
            true => Selection::new(end, start),
            false => Selection::new(start, end),
        }
    }

    pub(in crate::editor) fn fit_selections(&mut self) {
        let sels: Vec<Selection> = self.editor.selections().iter().copied().collect();
        let new: Vec<Selection> = sels.iter().map(|s| self.fitted(s)).collect();
        let is_same = |(a, b): (&Selection, &Selection)| a.range() == b.range();
        if !sels.iter().zip(&new).all(is_same) {
            self.editor.set_selections(Selections::new(new));
        }
    }

    /// Moves each selection by `motion`, from cell to cell in a table. False when no caret is
    /// in one or goes into one, and then nothing moved.
    pub(in crate::editor) fn move_in_grid(&mut self, motion: Motion, extend: bool) -> bool {
        let buf = self.editor.buffer();
        let is_in = |at: usize| self.drawn_grid(buf.byte_to_line(at)).is_some();
        let mut moves = Vec::new();
        let mut any = false;
        for s in self.editor.selections().iter() {
            let to = motion::apply(buf, *s, motion, extend);
            if !is_in(s.head) && !is_in(to.head) {
                moves.push(to);
                continue;
            }
            any = true;
            let head = self.step_in_grid(s.head, to.head, motion);
            moves.push(match extend {
                true => Selection::new(s.anchor, head),
                false => Selection::cursor(head),
            });
        }
        if any {
            self.editor.set_selections(Selections::new(moves));
        }
        any
    }

    /// Where the caret goes from `from`, when `motion` in plain text gives `to`.
    fn step_in_grid(&self, from: usize, to: usize, motion: Motion) -> usize {
        let spot = self.spot(from);
        match (motion, spot) {
            (Motion::LineStart, Some(spot)) => spot.words().start,
            (Motion::LineEnd, Some(spot)) => spot.words().end,
            (Motion::LineUp | Motion::LineDown, Some(spot)) => {
                let is_down = motion == Motion::LineDown;
                let Some(line) = spot.grid.next_row(spot.line, is_down) else {
                    return self.beside_row(&spot.grid, None, is_down);
                };
                let words = self.cell_words(line, spot.column);
                let before = &spot.text[..from - spot.start];
                let skip = spot.words().start.min(from) - spot.start;
                let column = before[skip..].chars().count();
                let text = self.editor.buffer().slice(words.clone());
                let text = text.unwrap_or_default();
                let at = text.char_indices().nth(column).map_or(text.len(), |c| c.0);
                self.settled(words.start + at, false)
            }
            (Motion::LineUp | Motion::LineDown, None) => {
                let line = self.editor.buffer().byte_to_line(to);
                let Some(grid) = self.drawn_grid(line) else {
                    return to;
                };
                let row = match line == grid.separator() {
                    true => grid.lines.start,
                    false => line,
                };
                self.cell_words(row, self.column_over(&grid, from)).start
            }
            _ => {
                let forward = matches!(
                    motion,
                    Motion::CharRight | Motion::WordRight | Motion::LineEnd | Motion::DocStart
                );
                self.settled(to, forward)
            }
        }
    }

    /// The column of `grid` over or under the caret at `at`.
    fn column_over(&self, grid: &Grid, at: usize) -> usize {
        let Some(caret) = self.caret_bounds(at) else {
            return 0;
        };
        let x = caret.origin.x - self.frame.bounds.origin.x + self.offset_of(grid);
        let mut right = 0.0;
        let widths = grid.widths.get().into_iter().flat_map(|w| w.iter());
        let left_of = widths.take_while(|w| {
            right += **w as f32;
            right <= f32::from(x)
        });
        left_of.count().min(grid.columns.saturating_sub(1))
    }

    /// Down in the last row at the end of the note, or up in the head at its start, makes the
    /// line that the caret goes to.
    pub(in crate::editor) fn leave_grid(&mut self, is_down: bool, now: Instant) -> Done {
        let spot = self.spot(self.single_caret()?)?;
        let grid = &spot.grid;
        if grid.next_row(spot.line, is_down).is_some() {
            return None;
        }
        let bytes = self.lines_bytes(&grid.lines);
        if is_down && grid.lines.end == self.editor.buffer().line_count() {
            let (end, caret) = (bytes.end, bytes.end + 1);
            return Some(self.replace_select(end..end, "\n", caret..caret, now));
        }
        if !is_down && grid.lines.start == self.first_visible_line() {
            let at = bytes.start;
            return Some(self.replace_select(at..at, "\n", at..at, now));
        }
        None
    }

    /// Escape: draws a table that shows its Markdown, else puts the caret under the table.
    pub(in crate::editor) fn escape_grid(&mut self, now: Instant) -> Done {
        if self.grids.raw.take().is_some() {
            return Some(None);
        }
        let spot = self.spot(self.head())?;
        self.put_caret(spot.at);
        if spot.grid.lines.end == self.editor.buffer().line_count() {
            let end = self.lines_bytes(&spot.grid.lines).end;
            return Some(self.replace_select(end..end, "\n", end + 1..end + 1, now));
        }
        self.put_caret(self.beside_row(&spot.grid, None, true));
        Some(None)
    }

    /// The table edit `change`, with the caret after it in the cell at row and column `to`.
    fn change_grid(
        &mut self,
        grid: &Grid,
        change: Change,
        to: (usize, usize),
        now: Instant,
    ) -> Option<Vec<Replace>> {
        let bytes = self.lines_bytes(&grid.lines);
        let table = self.editor.buffer().slice(bytes.clone())?;
        let mut edits = source::edits(&table, change)?;
        edits.sort_by_key(|(range, _)| range.start);
        let new = source::applied(&table, &edits);
        let mut at = bytes.start;
        let mut lines = new.split('\n');
        at += lines
            .by_ref()
            .take(to.0)
            .map(|l| l.len() + 1)
            .sum::<usize>();
        let cells = cells(lines.next().unwrap_or_default());
        let cell = cells.get(to.1).or(cells.last());
        at += cell.map_or(0, |cell| cell.text.end);
        let after = Selections::new(vec![Selection::cursor(at)]);
        for (range, _) in &mut edits {
            *range = bytes.start + range.start..bytes.start + range.end;
        }
        let plan: Vec<Replace> = edits.iter().map(|(r, t)| (r.clone(), t.len())).collect();
        if plan.is_empty() {
            self.editor.set_selections(after);
            return None;
        }
        self.edit_with(plan, |ed| ed.apply_edits(edits, Some(after), now))
    }

    /// Makes `change` in the table of line `line`.
    pub(in crate::editor) fn run_change(
        &mut self,
        line: usize,
        change: Change,
        to: (usize, usize),
        cx: &mut Context<Self>,
    ) {
        if let Some(grid) = self.drawn_grid(line) {
            let now = self.now(cx);
            let edits = self.change_grid(&grid, change, to, now);
            self.edited(edits, cx);
        }
    }

    /// Tab and Shift+Tab in a table: the next or the last cell. Tab in the last cell makes a
    /// row.
    pub(in crate::editor) fn tab_in_grid(&mut self, back: bool, now: Instant) -> Done {
        self.single_selection()?;
        let spot = self.spot(self.head())?;
        let (line, column) = (spot.line, spot.column);
        if back {
            let to = match column.checked_sub(1) {
                Some(column) => Some(self.cell_words(line, column)),
                None => {
                    let row = spot.grid.next_row(line, false);
                    row.map(|row| self.cell_words(row, usize::MAX))
                }
            };
            if let Some(words) = to {
                self.put_caret(words.end);
            }
            return Some(None);
        }
        if column + 1 < spot.cells.len().max(spot.grid.columns) {
            let to = (spot.row(), column + 1);
            return Some(self.change_grid(&spot.grid, Change::Fill(to.0, to.1), to, now));
        }
        Some(self.go_down(&spot, 0, now))
    }

    /// Puts the caret in `column` of the next row, which it makes when there is none.
    fn go_down(&mut self, spot: &Spot, column: usize, now: Instant) -> Option<Vec<Replace>> {
        if let Some(line) = spot.grid.next_row(spot.line, true) {
            let to = (line - spot.grid.lines.start, column);
            return self.change_grid(&spot.grid, Change::Fill(to.0, to.1), to, now);
        }
        let row = spot.grid.lines.len();
        self.change_grid(&spot.grid, Change::AddRow(row), (row, 0), now)
    }

    /// Return in a table: the cell under this one. At the end of a separator that was typed
    /// it goes to the first row.
    pub(in crate::editor) fn enter_in_grid(&mut self, now: Instant) -> Done {
        if let Some(done) = self.over_cells("", now) {
            return Some(done);
        }
        self.single_selection()?;
        let at = self.head();
        if let Some(spot) = self.spot(at) {
            return Some(self.go_down(&spot, spot.column, now));
        }
        let (line, start, text) = self.line_at(at);
        let grid = self.grid_at(line).filter(|g| g.separator() == line)?;
        if self.source_mode || self.grids.raw.is_some() || at < start + text.trim_end().len() {
            return None;
        }
        let change = match grid.lines.len() {
            2 => Change::AddRow(2),
            _ => Change::Fill(2, 0),
        };
        Some(self.change_grid(&grid, change, (2, 0), now))
    }

    /// A selection that goes over cells of one table, but not over all of it, and its ends.
    fn cells_selected(&self) -> Option<(Range<usize>, Spot, Spot)> {
        let sel = self.single_selection().filter(|r| !r.is_empty())?;
        let (from, to) = (self.spot(sel.start)?, self.spot(sel.end)?);
        let table = self.lines_bytes(&from.grid.lines);
        let is_over = !from.is_same_cell(&to) && from.grid.lines == to.grid.lines && sel != table;
        is_over.then_some((sel, from, to))
    }

    /// The Markdown that a cut of such a selection copies.
    pub(in crate::editor) fn over_cells_text(&self) -> Option<String> {
        self.cells_selected().map(|_| self.editor.copy())
    }

    /// Puts `text` in place of a selection that goes over cells of one table: their words go
    /// and the cells stay. `None` for any other selection.
    pub(in crate::editor) fn over_cells(&mut self, text: &str, now: Instant) -> Done {
        let (sel, from, to) = self.cells_selected()?;
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        let mut caret = sel.start;
        for line in (from.line..=to.line).filter(|line| *line != from.grid.separator()) {
            let start = self.editor.buffer().line_to_byte(line);
            let row = self.line_text(line);
            for (column, cell) in cells(&row).into_iter().enumerate() {
                let a = (start + cell.text.start).max(sel.start);
                let b = (start + cell.text.end).min(sel.end);
                let is_first = (line, column) == (from.line, from.column);
                if a < b || is_first && !text.is_empty() {
                    let b = b.max(a);
                    let mut new = String::new();
                    if is_first {
                        new.push_str(text);
                        caret = a + text.len();
                    }
                    new.push_str(source::guard(&row, &(a - start..b - start), &new));
                    edits.push((a..b, new));
                }
            }
        }
        if edits.is_empty() {
            return Some(None);
        }
        let caret = Selections::new(vec![Selection::cursor(caret)]);
        let plan = edits.iter().map(|(r, t)| (r.clone(), t.len())).collect();
        Some(self.edit_with(plan, |ed| ed.apply_edits(edits, Some(caret), now)))
    }

    /// A delete by `motion` that must not reach over the side of a cell or into a table.
    /// `None` when the plain delete does.
    pub(in crate::editor) fn delete_in_grid(&mut self, motion: Motion, now: Instant) -> Done {
        if self.trim_to_grids(true) {
            return Some(None);
        }
        if let Some(done) = self.over_cells("", now) {
            return Some(done);
        }
        if motion == Motion::LineStart
            && let Some(sel) = self.single_selection().filter(|sel| !sel.is_empty())
            && let (Some(from), Some(to)) = (self.spot(sel.start), self.spot(sel.end))
            && from.is_same_cell(&to)
        {
            let start = from.words().start.min(sel.start);
            let all = Selections::new(vec![Selection::new(start, sel.end)]);
            self.editor.set_selections(all);
            let fixed = self.over_words("", now);
            return fixed
                .or_else(|| Some(self.replace_select(start..sel.end, "", start..start, now)));
        }
        if let Some(done) = self.over_words("", now) {
            return Some(done);
        }
        let at = self.single_caret()?;
        let buf = self.editor.buffer();
        let go = |by| motion::apply(buf, Selection::cursor(at), by, false).head;
        // At the start of a line this delete takes the line break.
        let to = match go(motion) {
            to if to == at && motion == Motion::LineStart => go(Motion::CharLeft),
            to => to,
        };
        let (a, b) = (to.min(at), to.max(at));
        if let Some(spot) = self.spot(at) {
            let words = spot.words();
            let mut from = a.max(words.start).min(at);
            let mut end = b.min(words.end.max(at));
            // The backslash of a pipe goes with it.
            if from < end && spot.is_in_pipe(from) {
                from -= 1;
            }
            if from < end && spot.is_in_pipe(end) {
                end += 1;
            }
            if from == end {
                return Some(None);
            }
            let guard = source::guard(&spot.text, &(from - spot.start..end - spot.start), "");
            if (from, end) == (a, b) && guard.is_empty() {
                return None;
            }
            return Some(self.replace_select(from..end, guard, from..from, now));
        }
        self.delete_beside_grid(at, to, now)
    }

    /// A delete from `at`, which is in no table, to `to`, that goes into a table or takes the
    /// empty line that keeps text off one. The caret goes there and the lines stay apart.
    fn delete_beside_grid(&mut self, at: usize, to: usize, now: Instant) -> Done {
        let (line, start, text) = self.line_at(at);
        let buf = self.editor.buffer();
        let (back, far) = (to < at, buf.byte_to_line(to));
        if far == line {
            return None;
        }
        let holder = if back { far } else { line };
        if self.holds_grid_off(holder) && (!back || far + 1 == line) {
            let beside = if back { far } else { line + 1 };
            self.put_caret(buf.line_to_byte(beside));
            return Some(None);
        }
        let (grid, gap) = if back {
            let grid = (far..line).rev().find_map(|ix| self.drawn_grid(ix))?;
            let gap = line - grid.lines.end;
            (grid, gap)
        } else {
            let grid = (line + 1..=far).find_map(|ix| self.drawn_grid(ix))?;
            let gap = grid.lines.start - line - 1;
            (grid, gap)
        };
        if gap > 0 {
            // One empty line stays under the table, and the line break over it.
            let (from, end) = match back {
                true => (buf.line_to_byte(grid.lines.end + 1), at),
                false => (at, self.lines_bytes(&(line..grid.lines.start)).end),
            };
            if from == start && back {
                self.put_caret(buf.line_to_byte(line - 1));
                return Some(None);
            }
            return Some(self.replace_select(from..end, "", from..from, now));
        }
        let row = match back && grid.lines.len() > 2 {
            true => grid.lines.end - 1,
            false => grid.lines.start,
        };
        let beside = self.beside_row(&grid, Some(row), !back);
        if text.is_empty() && !self.holds_grid_off(line) {
            let (a, b) = match back {
                true => (self.lines_bytes(&(line - 1..line)).end, start),
                false => (start, buf.line_to_byte(line + 1)),
            };
            let caret = if back { beside } else { a };
            return Some(self.replace_select(a..b, "", caret..caret, now));
        }
        self.put_caret(beside);
        Some(None)
    }

    /// `text` as it goes in at the selection: on one line with its pipes escaped in a cell,
    /// and with an empty line in front under a table, or the table would take it as a row.
    pub(in crate::editor) fn fitted_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let Some(sel) = self.single_selection() else {
            return Cow::Borrowed(text);
        };
        if self.is_under_grid(&sel) && !text.starts_with(['\n', '\r', '|']) && !text.is_empty() {
            return Cow::Owned(format!("\n{text}"));
        }
        let (Some(from), Some(to)) = (self.spot(sel.start), self.spot(sel.end)) else {
            return Cow::Borrowed(text);
        };
        let is_all = sel == self.lines_bytes(&from.grid.lines);
        if from.grid.lines != to.grid.lines || is_all && !sel.is_empty() {
            return Cow::Borrowed(text);
        }
        let before = &from.text[..sel.start - from.start];
        Cow::Owned(as_words(text.trim_end_matches(['\n', '\r']), before))
    }

    /// What must go in behind `text`, put over the bytes `range` of a cell.
    pub(in crate::editor) fn cell_guard(&self, range: &Range<usize>, text: &str) -> &'static str {
        let Some(spot) = self.spot(range.start) else {
            return "";
        };
        let cut = range.start - spot.start..range.end - spot.start;
        match cut.end <= spot.text.len() {
            true => source::guard(&spot.text, &cut, text),
            false => "",
        }
    }

    /// Puts `text` over the selection in one row when the pipe after it needs a guard, which
    /// goes behind the caret.
    pub(in crate::editor) fn over_words(&mut self, text: &str, now: Instant) -> Done {
        let sel = self.single_selection()?;
        if sel.is_empty() && text.is_empty() {
            return None;
        }
        let guard = self.cell_guard(&sel, text);
        let caret = sel.start + text.len();
        let words = format!("{text}{guard}");
        (!guard.is_empty()).then(|| self.replace_select(sel, &words, caret..caret, now))
    }

    /// True for an empty line that keeps the text under it from being a row of the table over it.
    fn holds_grid_off(&self, line: usize) -> bool {
        let is_empty = |ix: usize| self.line_text(ix).trim().is_empty();
        line > 0
            && line + 1 < self.editor.buffer().line_count()
            && is_empty(line)
            && !is_empty(line + 1)
            && self.drawn_grid(line - 1).is_some()
    }

    /// Takes the line break beside a table out of a selection when its text goes but text
    /// stays or comes on that line, which would join the table. True when nothing is left.
    pub(in crate::editor) fn trim_to_grids(&mut self, is_delete: bool) -> bool {
        let Some(sel) = self.single_selection().filter(|sel| !sel.is_empty()) else {
            return false;
        };
        let (mut start, mut end) = (sel.start, sel.end);
        let (first, first_start, _) = self.line_at(start);
        let (last, last_start, last_text) = self.line_at(end);
        if first == last {
            return false;
        }
        let stays_over = !is_delete || start > first_start;
        if stays_over && end == last_start && self.drawn_grid(last).is_some() {
            end = self.lines_bytes(&(first..last)).end.max(start);
        }
        let stays_under = !is_delete || !last_text[end.max(last_start) - last_start..].is_empty();
        let is_under = start == first_start && first > 0 && self.drawn_grid(first - 1).is_some();
        if stays_under && is_under {
            if self.line_text(first).trim().is_empty() {
                start = self.editor.buffer().line_to_byte(first + 1).min(end);
            } else if end == last_start {
                end = self.lines_bytes(&(first..last)).end;
            }
        }
        if (start, end) != (sel.start, sel.end) {
            let sel = Selection::new(start, end);
            self.editor.set_selections(Selections::new(vec![sel]));
        }
        start == end
    }

    /// True for a caret on an empty line right under a table.
    pub(in crate::editor) fn is_under_grid(&self, sel: &Range<usize>) -> bool {
        let (line, _, text) = self.line_at(sel.start);
        sel.is_empty() && text.is_empty() && line > 0 && self.drawn_grid(line - 1).is_some()
    }

    /// Shows the Markdown of the table that holds the caret, until the caret leaves it.
    pub(in crate::editor) fn show_markdown(&mut self, cx: &mut Context<Self>) {
        self.grids.raw = Some(self.head());
        self.autoscroll = true;
        cx.notify();
    }

    /// The items for the cell `spot` in the menu of a right click.
    pub(in crate::editor) fn grid_items(
        &self,
        items: Items,
        spot: &Spot,
        cx: &mut Context<Self>,
    ) -> Items {
        let (line, row, column) = (spot.line, spot.row(), spot.column);
        let (rows, columns) = (spot.grid.lines.len(), spot.grid.columns);
        let view = cx.entity();
        let change = |change: Change, to: (usize, usize)| {
            let view = view.clone();
            move |_: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
                view.update(cx, |this, cx| this.run_change(line, change, to, cx));
            }
        };
        let side = |side| change(Change::Align(column, side), (row, column));
        let is_body = row > 1;
        let under = row.max(1) + 1;
        let in_head = column < columns;
        // The last row that is left after a delete, or the head.
        let left = match (row + 1 < rows, row > 2) {
            (true, _) => row,
            (false, true) => row - 1,
            _ => 0,
        };
        let raw = view.clone();
        items
            .item_if(in_head, "Align left", side(Side::Left))
            .item_if(in_head, "Align center", side(Side::Center))
            .item_if(in_head, "Align right", side(Side::Right))
            .line()
            .item_if(
                is_body,
                "Add row above",
                change(Change::AddRow(row.max(2)), (row, 0)),
            )
            .item("Add row below", change(Change::AddRow(under), (under, 0)))
            .item(
                "Add column left",
                change(Change::AddColumn(column), (0, column)),
            )
            .item(
                "Add column right",
                change(Change::AddColumn(column + 1), (0, column + 1)),
            )
            .line()
            .item_if(
                row > 2,
                "Move row up",
                change(Change::SwapRows(row.max(1) - 1), (row.max(1) - 1, column)),
            )
            .item_if(
                is_body && row + 1 < rows,
                "Move row down",
                change(Change::SwapRows(row), (row + 1, column)),
            )
            .item_if(
                column > 0 && in_head,
                "Move column left",
                change(
                    Change::SwapColumns(column.max(1) - 1),
                    (row, column.max(1) - 1),
                ),
            )
            .item_if(
                column + 1 < columns,
                "Move column right",
                change(Change::SwapColumns(column), (row, column + 1)),
            )
            .line()
            .item_if(
                is_body,
                "Delete row",
                change(Change::DeleteRow(row), (left, column)),
            )
            .item_if(
                columns > 1,
                "Delete column",
                change(Change::DeleteColumn(column), (row, column.max(1) - 1)),
            )
            .line()
            .item("Show Markdown", move |_, cx| {
                raw.update(cx, |this, cx| this.show_markdown(cx));
            })
    }

    /// True when line `ix` is a row of a table, drawn or not.
    pub(in crate::editor) fn is_grid_line(&self, ix: usize) -> bool {
        blocks::is_table_row(&self.line_text(ix)) && self.grid_at(ix).is_some()
    }
}
