//! What an item of a list becomes when it leaves its list: it goes to another list, to the text
//! of a note or to a note of its own.

use std::ops::Range;
use std::time::Instant;

use gpui_kit::Context;
use rnote_editor::{Buffer, Selection, Selections};

use super::drag::{DraggedItem, DropPlace};
use super::layout::{math_lines, verbatim_lines};
use super::markdown_edit::{is_list_line, parse_line_prefix};
use super::outline::{Changed, Outline};
use super::{EditorEvent, EditorView, blocks};

type Edit = (Range<usize>, String);

/// An item with all under it, as text that starts at the left edge.
#[derive(Debug, Clone)]
pub struct Carried {
    pub lines: Vec<String>,
    /// The folded ones of `lines`.
    folded: Vec<usize>,
}

/// The line break of `text`.
fn line_break(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if text[..at].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

/// `text` with the item `item` at the end of its last list, or as a new list at its end.
pub fn with_item_at_end(text: &str, item: &[String]) -> String {
    let nl = line_break(text);
    let buf = Buffer::new(text);
    let blocks = verbatim_lines(&buf);
    let math = math_lines(&buf, &blocks);
    let lines: Vec<&str> = text.split('\n').collect();
    let line = |ix: usize| lines[ix].trim_end_matches('\r').to_string();
    let block_of = |ix: usize| blocks.iter().find(|block| block.contains(&ix));
    let code_indent = |ix: usize| {
        let fence = line(block_of(ix)?.start);
        Some(fence[..fence.len() - fence.trim_start().len()].to_string())
    };
    let is_math = |ix: &usize| math.iter().any(|block| block.contains(ix));
    let is_item = |ix: &usize| block_of(*ix).is_none() && !is_math(ix) && is_list_line(lines[*ix]);
    let last = (0..lines.len()).rev().find(is_item);
    let list = last.and_then(|ix| Outline::around(ix, 0..lines.len(), line, code_indent));
    let added = list.and_then(|(first, list)| {
        let new = list.put_new(item, list.len(), 0)?;
        let end = first + list.len();
        Some(
            (0..first)
                .map(line)
                .chain(new.lines)
                .chain((end..lines.len()).map(line))
                .collect::<Vec<_>>()
                .join(nl),
        )
    });
    added.unwrap_or_else(|| {
        let above = text.trim_end();
        let gap = if above.is_empty() { "" } else { nl };
        let first = if above.is_empty() { "" } else { nl };
        format!("{above}{first}{gap}{}{nl}", item.join(nl))
    })
}

/// The text of a note named `name` that takes the place of an item: the lines under it, after its
/// words when they are not the name.
pub fn as_note(item: &[String], name: &str) -> String {
    let rest = Outline::of_text(&item.join("\n")).text_under(0).join("\n");
    let rest = rest.trim_matches('\n');
    let words = Some(words_of(&item[0])).filter(|words| *words != name);
    let parts = words
        .into_iter()
        .chain(Some(rest).filter(|rest| !rest.is_empty()));
    let text = parts.collect::<Vec<_>>().join("\n\n");
    let end = if text.is_empty() { "" } else { "\n" };
    format!("{text}{end}")
}

/// The line of an item without its mark.
pub fn words_of(line: &str) -> &str {
    let mark = parse_line_prefix(line).map_or(0, |mark| mark.len);
    line[mark..].trim()
}

impl EditorView {
    /// The item that `held` says, or nothing after an edit of its note.
    pub fn carried(&self, held: &DraggedItem) -> Option<Carried> {
        if held.edit_gen != self.edit_gen {
            return None;
        }
        let (first, list) = self.list_of(held.line)?;
        let item = held.line - first;
        let own = held.line..first + list.end(item);
        Some(Carried {
            lines: list.taken(item),
            folded: own
                .clone()
                .filter(|ix| self.is_folded(*ix))
                .map(|ix| ix - own.start)
                .collect(),
        })
    }

    /// Takes the item that `held` says out of the note. Gives false after an edit of the note.
    pub fn take_away(&mut self, held: &DraggedItem, cx: &mut Context<Self>) -> bool {
        if held.edit_gen != self.edit_gen {
            return false;
        }
        let Some(edit) = self.removal(held.line) else {
            return false;
        };
        let now = self.now(cx);
        let scroll = self.autoscroll;
        let edits = self.apply_line_edits(vec![edit], now);
        let is_out = edits.is_some();
        self.edited(edits, cx);
        self.autoscroll = scroll;
        is_out
    }

    /// Leaves only a link to `target` of the item that `held` says. Gives false after an edit of
    /// the note.
    pub fn leave_link(&mut self, held: &DraggedItem, target: &str, cx: &mut Context<Self>) -> bool {
        let Some((first, list)) = self
            .list_of(held.line)
            .filter(|_| held.edit_gen == self.edit_gen)
        else {
            return false;
        };
        let last = first + list.end(held.line - first) - 1;
        let buf = self.editor.buffer();
        let mark = parse_line_prefix(&self.line_text(held.line)).map_or(0, |mark| mark.len);
        let start = buf.line_to_byte(held.line) + mark;
        let end = buf.line_to_byte(last) + self.line_text(last).len();
        let now = self.now(cx);
        let scroll = self.autoscroll;
        let edits = self.apply_line_edits(vec![(start..end, format!("[[{target}]]"))], now);
        let is_out = edits.is_some();
        self.edited(edits, cx);
        self.autoscroll = scroll;
        is_out
    }

    /// The edit that takes the item on `line` out.
    fn removal(&self, line: usize) -> Option<Edit> {
        let (first, list) = self.list_of(line)?;
        let changed = list.removed(line - first)?;
        Some(self.list_edit(first, list.len(), &changed))
    }

    /// Puts `item` at `place`. Gives its new line.
    pub(super) fn put_carried(
        &mut self,
        item: &Carried,
        place: &DropPlace,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let (edit, line) = self.addition(&item.lines, place)?;
        let now = self.now(cx);
        let edits = self.apply_line_edits(vec![edit], now)?;
        self.edited(Some(edits), cx);
        for at in &item.folded {
            let fold = self.fold_of(line + at);
            self.folded.push(fold);
        }
        if !item.folded.is_empty() {
            self.folds = None;
            cx.emit(EditorEvent::Folded);
        }
        Some(line)
    }

    /// Moves the item on `line` to `place`, which is not in its list. Gives its new line.
    pub(super) fn move_out(
        &mut self,
        line: usize,
        place: &DropPlace,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let (first, list) = self.list_of(line)?;
        let own = line..first + list.end(line - first);
        let buf = self.editor.buffer();
        let is_caret_in =
            (self.single_caret()).is_some_and(|at| own.contains(&buf.byte_to_line(at)));
        let away = self.removal(line)?;
        let (add, mut new) = self.addition(&list.taken(line - first), place)?;
        if away.0.start < add.0.start {
            let breaks = |text: &str| text.matches('\n').count();
            new -= breaks(&buf.slice(away.0.clone())?) - breaks(&away.1);
        }
        if away.0.start < add.0.end && add.0.start < away.0.end {
            return None;
        }
        let mut edits = vec![away, add];
        edits.sort_by_key(|(at, _)| at.start);
        let edits = self.apply_line_edits(edits, now)?;
        if is_caret_in {
            let end = self.editor.buffer().line_to_byte(new) + self.line_text(new).len();
            let caret = Selections::new(vec![Selection::cursor(end)]);
            self.editor.set_selections(caret);
        }
        self.edited(Some(edits), cx);
        Some(new)
    }

    /// The edit that puts the lines `item` at `place`, and the line where they start after it.
    fn addition(&self, item: &[String], place: &DropPlace) -> Option<(Edit, usize)> {
        if let Some((first, list)) = self.list_near(place.gap) {
            let changed = list.put_new(item, place.gap - first, place.level)?;
            let new = changed.from.iter().position(|&from| from == list.len())?;
            return Some((self.list_edit(first, list.len(), &changed), first + new));
        }
        let is_text = |ix: usize| !self.line_text(ix).trim().is_empty();
        let mut lines = item.to_vec();
        let mut line = place.gap;
        let above = place
            .gap
            .checked_sub(1)
            .filter(|ix| *ix >= self.first_line());
        let is_heading = |ix: &usize| blocks::heading_level(&self.line_text(*ix)).is_some();
        if above.is_some_and(|ix| is_text(ix) && !is_heading(&ix)) {
            lines.insert(0, String::new());
            line += 1;
        }
        if is_text(place.gap) {
            lines.push(String::new());
        }
        Some((self.put_lines(place.gap..place.gap, &lines), line))
    }

    /// The list around the place in front of line `gap`, with its first line.
    pub(super) fn list_near(&self, gap: usize) -> Option<(usize, std::rc::Rc<Outline>)> {
        let shown = self.first_line()..self.editor.buffer().line_count();
        let near = [gap.checked_sub(1), Some(gap)].into_iter().flatten();
        near.filter(|ix| shown.contains(ix) && self.math_range(*ix, &self.line_text(*ix)).is_none())
            .filter_map(|ix| self.list_of(ix))
            .find(|(_, list)| (0..list.len()).any(|i| list.is_item(i)))
    }

    /// The edit that gives the `old` lines of a list from `first` on the text of `changed`.
    fn list_edit(&self, first: usize, old: usize, changed: &Changed) -> Edit {
        let new = &changed.lines;
        let is_same =
            |n: usize, i: usize| changed.from[n] == i && new[n] == self.line_text(first + i);
        let most = old.min(new.len());
        let top = (0..most).take_while(|&n| is_same(n, n)).count();
        let bottom = (1..=most - top)
            .take_while(|k| is_same(new.len() - k, old - k))
            .count();
        self.put_lines(
            first + top..first + old - bottom,
            &new[top..new.len() - bottom],
        )
    }

    /// The edit that puts `new` in the place of `lines`.
    fn put_lines(&self, lines: Range<usize>, new: &[String]) -> Edit {
        let buf = self.editor.buffer();
        let count = buf.line_count();
        let nl = line_break(
            &buf.slice(0..buf.line_to_byte(1.min(count - 1)))
                .unwrap_or_default(),
        );
        let end_of = |ix: usize| buf.line_to_byte(ix) + self.line_text(ix).len();
        let text = new.join(nl);
        if !new.is_empty() && !lines.is_empty() {
            return (buf.line_to_byte(lines.start)..end_of(lines.end - 1), text);
        }
        // The line breaks go or come with the lines.
        let text = if new.is_empty() { text } else { text + nl };
        let start = buf.line_to_byte(lines.start.min(count - 1));
        // Nothing can touch a secret part, so the lines go to the end of the line above it.
        let is_part = self.part_ranges().iter().any(|part| part.start == start);
        if lines.end < count && !(is_part && lines.is_empty() && lines.start > 0) {
            return (start..buf.line_to_byte(lines.end), text);
        }
        let start = lines.start.checked_sub(1).map_or(0, end_of);
        let text = text.strip_suffix(nl).unwrap_or(&text);
        let gap = if text.is_empty() { "" } else { nl };
        let end = if lines.end < count { start } else { buf.len() };
        (start..end, format!("{gap}{text}"))
    }

    /// The first place at or after `gap` that cuts no paragraph, table or block in two.
    pub(super) fn text_gap(&self, mut gap: usize) -> usize {
        let count = self.editor.buffer().line_count();
        loop {
            if gap == 0 || gap >= count {
                return gap.min(count);
            }
            let (above, below) = (gap - 1, gap);
            let text = self.line_text(above);
            let blocks = [
                self.verbatim_range(above),
                self.math_range(above, &text),
                self.grid_at(above).map(|grid| grid.lines.clone()),
            ];
            let around = blocks.into_iter().flatten().find(|r| r.contains(&below));
            if let Some(block) = around {
                gap = block.end;
                continue;
            }
            let is_prose = |ix: usize| {
                let text = self.line_text(ix);
                !text.trim().is_empty()
                    && blocks::heading_level(&text).is_none()
                    && !is_list_line(&text)
                    && !self.is_verbatim(ix)
            };
            if !is_prose(above) || !is_prose(below) {
                return gap;
            }
            gap += 1;
        }
    }
}
