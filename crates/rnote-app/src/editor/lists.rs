//! The keys of a list: they change an item together with the ones under it.

use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::{Bounds, Pixels, Point, Window, fill, point, px, size};

use rnote_editor::{Replace, Selection, Selections, changed_range};

use super::layout::{self, Place, Show};
use super::markdown_edit::{is_list_line, parse_line_prefix};
use super::outline::{Changed, Outline};
use super::{EditorView, FrameLine, Guide};
use crate::theme::ListLines;

/// The px from one level of a list to the next.
pub(super) const LEVEL_W: u32 = 24;

/// From the left of an item to the middle of its dot, in px.
pub(super) const DOT_X: f32 = 3.0;
/// The room around the line of an item that takes a click, in px.
const GUIDE_HIT: f32 = 13.0;

type Edits = Option<Vec<Replace>>;

impl EditorView {
    /// The white space in front of the block of code or math that holds line `ix`.
    fn code_indent(&self, ix: usize) -> Option<String> {
        let block = self.verbatim_range(ix).or_else(|| self.math_block(ix))?;
        Some(layout::block_lead(block.start, |ix| self.line_text(ix)))
    }

    /// The first line with text of the code that holds line `ix`, or `ix`. An empty line of code
    /// is where its block is.
    fn code_start(&self, ix: usize) -> usize {
        let Some(code) = self.verbatim_range(ix) else {
            return ix;
        };
        let mut lines = code.start..code.end.min(self.editor.buffer().line_count());
        lines
            .find(|ix| !self.line_text(*ix).trim().is_empty())
            .unwrap_or(ix)
    }

    /// Whether line `ix` starts as an item and is not in code or math.
    pub(super) fn is_list_item(&self, ix: usize) -> bool {
        is_list_line(&self.line_text(ix)) && !self.is_verbatim(ix) && self.math_block(ix).is_none()
    }

    /// The lines around `line` that are in one list, and the list itself.
    fn outline_at(&self, line: usize) -> Option<(usize, Outline)> {
        let note = self.first_line()..self.editor.buffer().line_count();
        Outline::around(
            line,
            note,
            |ix| self.line_text(ix),
            |ix| self.code_indent(ix),
        )
    }

    /// The list that line `ix` is in, with its first line. It keeps the list until the text
    /// changes.
    pub(super) fn list_of(&self, ix: usize) -> Option<(usize, Rc<Outline>)> {
        let holds =
            |(first, list): &&(usize, Rc<Outline>)| (*first..first + list.len()).contains(&ix);
        if let Some(known) = self.lists.borrow().iter().find(holds) {
            return Some(known.clone());
        }
        let (first, list) = self.outline_at(ix)?;
        let list = (first, Rc::new(list));
        self.lists.borrow_mut().push(list.clone());
        Some(list)
    }

    /// The byte after the hidden white space in front of line `ix`, when it is under an item.
    fn lead_end(&self, ix: usize) -> Option<usize> {
        let start = self.editor.buffer().line_to_byte(ix);
        if self.source_mode {
            return None;
        }
        let text = self.line_text(ix);
        if self.is_zoomed_item(ix) {
            return Some(start + parse_line_prefix(&text)?.len);
        }
        if !text.starts_with([' ', '\t']) {
            return None;
        }
        let (first, list) = self.list_of(ix)?;
        list.parent(ix - first)?;
        Some(start + list.lead(ix - first))
    }

    /// Puts each caret that is in hidden white space after it.
    pub(super) fn settle_in_lists(&mut self) {
        let buf = self.editor.buffer();
        let settle = |s: &Selection| {
            let end = s
                .is_empty()
                .then(|| self.lead_end(buf.byte_to_line(s.head)))??;
            (s.head < end).then_some(Selection::cursor(end))
        };
        let sels = self.editor.selections();
        if sels.iter().any(|s| settle(s).is_some()) {
            let list = sels.iter().map(|s| settle(s).unwrap_or(*s)).collect();
            self.editor.set_selections(Selections::new(list));
        }
    }

    /// The line of the caret when it is right after the hidden white space.
    fn line_led(&self) -> Option<usize> {
        let at = self.single_caret()?;
        let ix = self.editor.buffer().byte_to_line(at);
        (self.lead_end(ix)? == at).then_some(ix)
    }

    /// Left from the start of the words of a line under an item goes to the line above.
    pub(super) fn left_in_list(&mut self) -> bool {
        let Some(ix) = self.line_led().filter(|ix| *ix > self.first_visible_line()) else {
            return false;
        };
        let above = self.editor.buffer().line_to_byte(ix - 1) + self.line_text(ix - 1).len();
        let above = Selections::new(vec![Selection::cursor(above)]);
        self.editor.set_selections(above);
        true
    }

    /// Backspace in front of an item under another one puts it one level up. After
    /// the mark of an item with no words it takes the item away.
    pub(super) fn backspace_in_list(&mut self, now: Instant) -> Option<Edits> {
        if let Some((at, ix, start, line)) = self.caret_in_prose()
            && at == start + line.len()
            && parse_line_prefix(&line).is_some_and(|mark| mark.len == line.len())
            && ix > self.first_visible_line()
            && let Some((first, list)) = self.list_of(ix)
            && ix > first
            && list.is_item(ix - first)
            && list.end(ix - first) == ix - first + 1
        {
            let above = start - 1;
            return Some(self.replace_select(above..at, "", above..above, now));
        }
        let ix = self.line_led()?;
        let (first, list) = self.list_of(ix)?;
        if !list.is_item(ix - first) {
            return None;
        }
        if let Some(zoomed) = self.zoomed() {
            if zoomed.start == ix {
                return Some(None);
            }
            if list.parent(ix - first) == Some(zoomed.start - first) {
                // One level up is out of view, so its words go to the line above.
                let buf = self.editor.buffer();
                let above = buf.line_to_byte(ix - 1) + self.line_text(ix - 1).len();
                let words = buf.line_to_byte(ix) + parse_line_prefix(&self.line_text(ix))?.len;
                return Some(self.replace_select(above..words, "", above..above, now));
            }
        }
        Some(self.level_edit(&[ix], true, now))
    }

    /// The line of each item that holds other ones, along `lines`, which are in view.
    pub(super) fn guides_for(&self, lines: &[FrameLine]) -> Vec<Guide> {
        let mut guides: Vec<Guide> = Vec::new();
        if self.source_mode || self.style.list_lines == ListLines::None {
            return guides;
        }
        // The end of the last row at the left edge, such as a table, which no line crosses.
        let mut cut = px(f32::MIN);
        for line in lines {
            let start = self.code_start(line.ix);
            // A line at the left edge that is no item is in no list.
            if line.laid.left == px(0.0) {
                if !self.line_text(line.ix).trim().is_empty() {
                    cut = line.y + line.laid.height();
                }
                continue;
            }
            let Some((first, list)) = self.list_of(start) else {
                continue;
            };
            let above = self.levels_above();
            let mut holder = list.parent(start - first);
            while let Some(i) = holder {
                holder = list.parent(i);
                let level = list.level(i);
                if level < above {
                    break;
                }
                let bottom = line.y + line.laid.height() - line.laid.extra;
                let item = first + i;
                let mut same = guides.iter_mut();
                if let Some(guide) = same.find(|g| g.item == item && g.bottom > cut) {
                    guide.bottom = bottom;
                } else if list.has_items(i) {
                    guides.push(Guide {
                        item,
                        x: px((level - above) as f32 * LEVEL_W as f32 + DOT_X),
                        top: line.y,
                        bottom,
                    });
                }
            }
            if line.laid.extra > px(0.0) {
                cut = line.y + line.laid.height();
            }
        }
        guides
    }

    /// The part of the window around each line of an item that takes a click.
    pub(super) fn guide_rects(&self) -> impl Iterator<Item = Bounds<Pixels>> {
        let o = self.frame.bounds.origin;
        self.frame.guides.iter().map(move |guide| {
            let at = point(o.x + guide.x - px(GUIDE_HIT / 2.0), o.y + guide.top);
            Bounds::new(at, size(px(GUIDE_HIT), guide.bottom - guide.top))
        })
    }

    /// The item whose line is under the window point `at`.
    pub(super) fn guide_at(&self, at: Point<Pixels>) -> Option<usize> {
        let hit = self.guide_rects().position(|rect| rect.contains(&at))?;
        Some(self.frame.guides[hit].item)
    }

    pub(super) fn paint_guides(&self, window: &mut Window) {
        let o = self.frame.bounds.origin;
        let [soft, near, on] = self.style.list_inks;
        // The innermost item around the pointer, which the lines have last.
        let around = self.hover_line.and_then(|ix| {
            let y = self.frame.lines.iter().find(|line| line.ix == ix)?.y;
            let is_around = |guide: &&Guide| {
                guide.item == ix || guide.item < ix && guide.top <= y && y < guide.bottom
            };
            let around = self.frame.guides.iter().filter(is_around);
            around.map(|guide| guide.item).max()
        });
        for guide in &self.frame.guides {
            let is_on = self.hover_guide == Some(guide.item);
            let ink = if is_on {
                on
            } else if around == Some(guide.item) {
                near
            } else if self.style.list_lines == ListLines::Soft {
                soft
            } else {
                continue;
            };
            let at = point(o.x + guide.x, o.y + guide.top);
            let line = Bounds::new(
                at,
                size(px(if is_on { 2.0 } else { 1.0 }), guide.bottom - guide.top),
            );
            window.paint_quad(fill(line, ink));
        }
    }

    /// Where line `ix` goes, whose text is `text`: each level of a list is as wide as the others.
    pub(super) fn place_in_list(
        &mut self,
        ix: usize,
        text: &str,
        show: &Show,
        window: &Window,
    ) -> Place {
        let is_code = matches!(show, Show::Code(_));
        let is_text = show.parses();
        if is_text && self.is_zoomed_item(ix) {
            return Place {
                lead: parse_line_prefix(text).map_or(0, |mark| mark.len),
                is_title: true,
                left: 0,
            };
        }
        let is_led = text.starts_with([' ', '\t']) || is_code;
        if !is_led || self.source_mode || !(is_code || is_text) {
            return Place::default();
        }
        let start = self.code_start(ix);
        let Some((first, list)) = self.list_of(start) else {
            return Place::default();
        };
        let Some(parent) = list.parent(start - first) else {
            return Place::default();
        };
        let lead = list.lead(ix - first).min(text.len());
        if list.is_item(ix - first) {
            let level = list.level(ix - first).saturating_sub(self.levels_above());
            return Place {
                left: LEVEL_W * level as u32,
                lead,
                is_title: false,
            };
        }
        let holder = self.laid(first + parent, window);
        let left = f32::from(holder.indent + holder.hang).round() as u32;
        Place {
            left,
            lead,
            is_title: false,
        }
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
            let zoomed = self.zoomed().map(|lines| lines.start - first);
            let stays = |i: &usize| {
                zoomed.is_some_and(|z| *i == z || outdent && list.parent(*i) == Some(z))
            };
            let picked = here.iter().map(|l| l - first).filter(|i| !stays(i));
            let picked: Vec<usize> = picked.collect();
            let changed = match outdent {
                true => list.outdented(&picked),
                false => list.indented(&picked),
            };
            if outdent && changed.is_some() {
                self.unfold_for_new(first, &list, &picked);
            }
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
        let (at, column) = (*at, at - start);
        let prefix = parse_line_prefix(line).filter(|_| is_list_line(line))?;
        if column < prefix.len {
            return None;
        }
        let (first, list) = self.outline_at(*ix)?;
        let item = ix - first;
        let zoomed = self.zoomed().map(|lines| lines.start - first);
        if zoomed == Some(item) {
            let mut changed = list.opened(item, column)?;
            let mut new = changed.lines.remove(item + 1);
            new.truncate(new.len() - (line.len() - column));
            changed.lines[item].push_str(&line[column..]);
            let mut edits = vec![(at..at, format!("\n{new}"))];
            edits.extend(self.line_changes(first, &changed));
            edits.sort_by_key(|(at, _)| at.start);
            return Some(self.apply_line_edits(edits, now));
        }
        if line[prefix.len..].trim().is_empty() {
            if zoomed.is_some_and(|z| list.parent(item) == Some(z)) {
                return Some(None);
            }
            let edits = self.line_changes(first, &list.left(item)?);
            self.unfold_for_new(first, &list, &[item]);
            return Some(self.apply_line_edits(edits, now));
        }
        if line[column..].trim().is_empty()
            && let Some(last) = self.fold_end(*ix)
        {
            // What the fold hides stays under its item.
            let mut changed = list.followed(item)?;
            let new = changed.lines.remove(last - first + 1);
            let end = self.editor.buffer().line_to_byte(last) + self.line_text(last).len();
            let mut edits = vec![(end..end, format!("\n{new}"))];
            edits.extend(self.line_changes(first, &changed));
            edits.sort_by_key(|(at, _)| at.start);
            let plan: Vec<Replace> = edits.iter().map(|(r, t)| (r.clone(), t.len())).collect();
            let mut caret = Selections::new(vec![Selection::cursor(end)]);
            for (at, len) in plan.iter().rev() {
                caret.map_edit(at.clone(), *len);
            }
            return Some(self.edit_with(plan, |ed| ed.apply_edits(edits, Some(caret), now)));
        }
        let mut changed = list.broken(item, column)?;
        let mut new = changed.lines.remove(item + 1);
        changed.from.remove(item + 1);
        new.truncate(new.len() - (line.len() - column));
        changed.lines[item].push_str(&line[column..]);
        let mut edits = vec![(at..at, format!("\n{new}"))];
        edits.extend(self.line_changes(first, &changed));
        if edits.len() == 1 {
            // Typed text and the new line are one step of undo.
            let text = format!("\n{new}");
            let plan = self.planned_edits(None, text.len());
            return Some(self.edit_with(plan, |ed| ed.insert(&text, now)));
        }
        // The caret goes to the new place only when the edits are in order.
        edits.sort_by_key(|(at, _)| at.start);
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
        let picked: Vec<usize> = lines.iter().map(|l| l - first).collect();
        // The item in view and its own text stay.
        if let Some(zoomed) = self.zoomed().map(|lines| lines.start - first)
            && picked
                .iter()
                .any(|&i| i == zoomed || !list.is_item(i) && list.parent(i) == Some(zoomed))
        {
            return None;
        }
        let changed = list.moved(&picked, down)?;
        self.reorder(first, &changed, now)
    }

    /// Gives the list from line `first` the lines of `changed`, which are the old ones in another
    /// order. The selections stay on their words.
    pub(super) fn reorder(&mut self, first: usize, changed: &Changed, now: Instant) -> Edits {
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
        for (n, line) in changed.lines.iter().enumerate().take(bottom).skip(top) {
            starts.push(start + text.len());
            text.push_str(line);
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
            let (new_start, end) = (moved(s.start()), s.end());
            let line = buf.byte_to_line(end);
            let new_end = if !s.is_empty() && buf.line_to_byte(line) == end {
                // A selection of whole lines ends in front of the next one.
                let last = buf.line_to_byte(line - 1) + self.line_text(line - 1).len();
                (moved(last) + end - last).min(buf.len())
            } else {
                moved(end)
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
