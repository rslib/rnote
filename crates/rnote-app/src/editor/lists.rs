//! The keys of a list: they change an item together with the ones under it.

use std::ops::Range;
use std::time::Instant;

use rnote_editor::{Replace, Selection, Selections, changed_range};

use super::EditorView;
use super::markdown_edit::{PrefixKind, is_list_line, parse_line_prefix};
use super::outline::{Changed, Outline};

type Edits = Option<Vec<Replace>>;

impl EditorView {
    /// The column of the code block that holds line `ix`.
    fn code_column(&self, ix: usize) -> Option<usize> {
        let code = self.verbatim_range(ix)?;
        Some(Outline::column(&self.line_text(code.start)))
    }

    /// The lines around `line` that are in one list, and the list itself.
    fn outline_at(&self, line: usize) -> Option<(usize, Outline)> {
        let read = |ix: usize| {
            let (text, code) = (self.line_text(ix), self.code_column(ix));
            let is_in = match code {
                Some(column) => column > 0,
                None => text.trim().is_empty() || Outline::column(&text) > 0 || is_list_line(&text),
            };
            is_in.then_some((text, code))
        };
        let middle = read(line)?;
        let mut lines: Vec<_> = (self.first_visible_line()..line)
            .rev()
            .map_while(read)
            .collect();
        let first = line - lines.len();
        lines.reverse();
        lines.push(middle);
        lines.extend((line + 1..self.editor.buffer().line_count()).map_while(read));
        Some((first, Outline::new(lines)))
    }

    /// Moves the items of `lines` one level in or out.
    pub(super) fn level_edit(&mut self, lines: &[usize], outdent: bool, now: Instant) -> Edits {
        let mut edits = Vec::new();
        let mut rest = lines;
        while let Some(&line) = rest.first() {
            let (first, list) = self.outline_at(line)?;
            let end = first + list.len();
            let (here, after) = rest.split_at(rest.partition_point(|&l| l < end));
            rest = after;
            let picked: Vec<usize> = here.iter().map(|l| l - first).collect();
            let changed = match outdent {
                true => list.outdented(&picked),
                false => list.indented(&picked),
            };
            edits.extend(changed.map_or(Vec::new(), |c| self.line_changes(first, &c)));
        }
        if edits.is_empty() {
            return None;
        }
        self.apply_line_edits(edits, now)
    }

    /// The edits that give each line from `first` on its new text.
    fn line_changes(&self, first: usize, changed: &Changed) -> Vec<(Range<usize>, String)> {
        let mut edits = Vec::new();
        for (n, new) in changed.lines.iter().enumerate() {
            let old = self.line_text(first + n);
            if old != *new {
                let start = self.editor.buffer().line_to_byte(first + n);
                let (at, len) = changed_range(&old, new);
                let text = new[at.start..at.start + len].to_string();
                edits.push((start + at.start..start + at.end, text));
            }
        }
        edits
    }

    /// Enter in line `ix` of a list, which starts at `start` and has its caret at `at`.
    /// `None` leaves the key to the other lines.
    pub(super) fn enter_in_list(
        &mut self,
        (at, ix, start, line): &(usize, usize, usize, String),
        now: Instant,
    ) -> Option<Edits> {
        let (at, ix, start) = (*at, *ix, *start);
        let prefix = parse_line_prefix(line).filter(|_| is_list_line(line))?;
        if at - start < prefix.len {
            return None;
        }
        let is_empty = line[prefix.len..].trim().is_empty();
        let under = (at == start + line.len() && !is_empty && !self.is_verbatim(ix + 1))
            .then(|| self.line_text(ix + 1))
            .filter(|next| is_list_line(next) && Outline::column(next) > Outline::column(line));
        if under.is_none() && !is_empty && !matches!(prefix.kind, PrefixKind::Ordered { .. }) {
            return None;
        }
        let (first, list) = self.outline_at(ix)?;
        if is_empty {
            let changed = list.left(ix - first)?;
            let edits = self.line_changes(first, &changed);
            return Some(self.apply_line_edits(edits, now));
        }
        // An item with others under it gets a new first one, else it would lose them.
        let (prefix, next) = match &under {
            Some(next) => (parse_line_prefix(next)?, ix + 1),
            None => (prefix, first + list.end(ix - first)),
        };
        // The first item takes the number of the one that was first.
        let number = match prefix.kind {
            PrefixKind::Ordered { next } if under.is_some() => Some(next.saturating_sub(1)),
            PrefixKind::Ordered { next } => Some(next),
            _ => None,
        };
        let prefix = prefix.again(number);
        let counted = number.and_then(|number| list.counted_on(next - first, number));
        let mut edits = vec![(at..at, format!("\n{prefix}"))];
        edits.extend(counted.map_or(Vec::new(), |c| self.line_changes(first, &c)));
        if edits.len() == 1 && under.is_none() {
            return None;
        }
        Some(self.apply_line_edits(edits, now))
    }

    /// Moves the items of the selection over the item before or after them.
    pub(super) fn move_items(&mut self, down: bool, now: Instant) -> Edits {
        let lines = self.spanned_lines();
        let (&line, &last) = (lines.first()?, lines.last()?);
        let (first, list) = self.outline_at(line)?;
        if last >= first + list.len() {
            return None;
        }
        let changed = list.moved(line - first..last + 1 - first, down)?;
        let buf = self.editor.buffer();
        let old = |n: usize| self.line_text(first + n);
        let is_same = |&n: &usize| changed.from[n] == n && changed.lines[n] == old(n);
        let count = changed.lines.len();
        let top = (0..count).take_while(is_same).count();
        let bottom = count - (top..count).rev().take_while(is_same).count();
        let start = buf.line_to_byte(first + top);
        let mut text = String::new();
        // Where each new line starts.
        let mut starts = Vec::with_capacity(bottom - top);
        let mut end = start;
        for n in top..bottom {
            starts.push(start + text.len());
            text.push_str(&changed.lines[n]);
            end = buf.line_to_byte(first + n) + old(n).len();
            if n + 1 < bottom {
                // Each place keeps its own line end.
                let next = buf.line_to_byte(first + n + 1);
                text.push_str(&buf.slice(end..next)?);
            }
        }
        // The new place of a byte in line `n` of the list, as far from the end of the line.
        let place = |n: usize, at: usize| {
            let to = changed.from.iter().position(|&from| from == n)?;
            let tail = (buf.line_to_byte(first + n) + old(n).len()).saturating_sub(at);
            let new = &changed.lines[to];
            Some(*starts.get(to.checked_sub(top)?)? + new.len().saturating_sub(tail))
        };
        let moved = |at: usize| {
            let line = buf.byte_to_line(at);
            match at < start || at > end {
                true => at
                    .checked_sub(end)
                    .map_or(at, |past| start + text.len() + past),
                false => place(line - first, at).unwrap_or(at),
            }
        };
        let after = self.editor.selections().iter().map(|s| {
            let end = s.end();
            let is_whole = !s.is_empty() && buf.line_to_byte(buf.byte_to_line(end)) == end;
            // A selection of whole lines ends in front of the next one.
            let (new_start, new_end) = match is_whole {
                true => (moved(s.start()), moved(end - 1) + 1),
                false => (moved(s.start()), moved(end)),
            };
            match s.head >= s.anchor {
                true => Selection::new(new_start, new_end),
                false => Selection::new(new_end, new_start),
            }
        });
        let after = Selections::new(after.collect());
        let plan = vec![(start..end, text.len())];
        self.edit_with(plan, |ed| {
            ed.apply_edits(vec![(start..end, text)], Some(after), now)
        })
    }
}
