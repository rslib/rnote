//! One item of a list in place of the whole note, with a path back to the note.

use std::ops::Range;

use gpui_kit::{Bounds, Context, Pixels, Point, SharedString, Window, point, px, size};
use rnote_editor::{Selection, Selections};

use super::folds::Search;
use super::layout::{self, Place, Show};
use super::lists::LEVEL_W;
use super::markdown_edit::parse_line_prefix;
use super::{Decor, EditorView};
use crate::note_view::zoom_head;

/// The room around a dot that takes a click, in px.
const DOT_HIT: f32 = 18.0;

impl EditorView {
    /// The lines that show while the note is zoomed in: the item and all under it, with the empty
    /// lines after it.
    pub(super) fn zoomed(&self) -> Option<Range<usize>> {
        let zoom = self.zoom.as_ref().filter(|_| !self.source_mode)?;
        let ix = self.line_of_fold(zoom)?;
        let (first, list) = self.list_of(ix)?;
        if !list.is_item(ix - first) {
            return None;
        }
        let count = self.editor.buffer().line_count();
        let mut end = first + list.end(ix - first);
        while end < count && self.line_text(end).trim().is_empty() {
            end += 1;
        }
        Some(ix..end)
    }

    /// The line after the last one that shows.
    pub(super) fn end_visible_line(&self) -> usize {
        let count = self.editor.buffer().line_count();
        self.zoomed().map_or(count, |lines| lines.end)
    }

    /// The first byte that a selection can take: the words of the item in view.
    pub(super) fn first_shown_byte(&self) -> usize {
        let line = self.first_visible_line();
        let mark = match self.is_zoomed_item(line) {
            true => parse_line_prefix(&self.line_text(line)).map_or(0, |mark| mark.len),
            false => 0,
        };
        self.editor.buffer().line_to_byte(line) + mark
    }

    /// The byte at the end of the last line that shows.
    pub(super) fn end_visible_byte(&self) -> usize {
        let buf = self.editor.buffer();
        match self.zoomed() {
            Some(lines) => buf.line_to_byte(lines.end - 1) + self.line_text(lines.end - 1).len(),
            None => buf.len(),
        }
    }

    /// Finds the item again after an edit wrote it anew. The whole note shows when it is gone.
    pub(super) fn settle_zoom(&mut self) {
        if let Some(mut zoom) = self.zoom.take() {
            self.find_fold(&mut zoom, &mut Search::default());
            self.zoom = Some(zoom);
            if self.zoomed().is_none() && !self.source_mode {
                self.zoom = None;
                self.cache.clear();
            }
        }
    }

    /// Shows only the item on line `ix` and what is under it, or the whole note with `None`.
    pub fn zoom_to(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        let old = self.zoomed().map(|lines| lines.start);
        self.zoom = ix.map(|ix| self.fold_of(ix));
        let new = self.zoomed();
        if new.is_none() {
            self.zoom = None;
        }
        self.folds = None;
        self.cache.clear();
        self.frame.stale = true;
        let buf = self.editor.buffer();
        let head = buf.byte_to_line(self.head());
        let caret = match (&new, old) {
            (Some(lines), _) if !lines.contains(&head) => {
                Some(buf.line_to_byte(lines.start) + self.line_text(lines.start).len())
            }
            // The item that it came from is in view.
            (lines, Some(old)) if lines.as_ref().is_none_or(|lines| lines.contains(&old)) => {
                Some(buf.line_to_byte(old) + self.line_text(old).len())
            }
            _ => None,
        };
        if let Some(caret) = caret {
            let caret = Selections::new(vec![Selection::cursor(caret)]);
            self.editor.set_selections(caret);
        }
        (self.top_line, self.offset) = (self.first_visible_line(), -self.head_h);
        self.after_move(cx);
        cx.notify();
    }

    /// Zooms in to the item at the caret, or out to the item that holds the one in view.
    pub(super) fn zoom_step(&mut self, is_in: bool, cx: &mut Context<Self>) {
        let line = self.editor.buffer().byte_to_line(self.head());
        let zoomed = self.zoomed().map(|lines| lines.start);
        if is_in {
            let item = self.list_of(line).and_then(|(first, list)| {
                let i = line - first;
                let own = Some(i).filter(|i| list.is_item(*i));
                Some(first + own.or_else(|| list.parent(i))?)
            });
            if item.is_some() && item != zoomed {
                self.zoom_to(item, cx);
            }
        } else if let Some(at) = zoomed {
            let list = self.list_of(at);
            let up = list.and_then(|(first, list)| Some(first + list.parent(at - first)?));
            self.zoom_to(up, cx);
        }
    }

    /// Zooms out when the caret is on a line that does not show.
    pub(super) fn follow_caret(&mut self) {
        let line = self.editor.buffer().byte_to_line(self.head());
        self.leave_zoom_for(line);
    }

    /// Shows the whole note when line `ix` is not in view of the zoom.
    pub(super) fn leave_zoom_for(&mut self, ix: usize) {
        if self.zoomed().is_some_and(|lines| !lines.contains(&ix)) {
            self.zoom = None;
            self.folds = None;
            self.cache.clear();
            self.frame.stale = true;
        }
    }

    /// The items above the one in view and the item itself, by line.
    fn zoom_path(&self) -> Vec<(usize, SharedString)> {
        let Some(at) = self.zoomed().map(|lines| lines.start) else {
            return Vec::new();
        };
        let Some((first, list)) = self.list_of(at) else {
            return Vec::new();
        };
        let up = std::iter::successors(Some(at - first), |i| list.parent(*i));
        let mut path: Vec<_> = up
            .map(|i| (first + i, self.words_shown(first + i)))
            .collect();
        path.reverse();
        path
    }

    /// The words of an item with no marks.
    pub(super) fn words_shown(&self, ix: usize) -> SharedString {
        self.without_marks(self.line_text(ix))
    }

    /// The line `text` with no marks.
    pub(super) fn without_marks(&self, text: String) -> SharedString {
        let marks = layout::line_marks(&text, &Show::Preview);
        let place = Place {
            lead: parse_line_prefix(&text).map_or(0, |mark| mark.len),
            is_title: true,
            left: 0,
        };
        let styled = layout::runs(
            &text,
            false,
            &marks,
            None,
            &Show::Preview,
            place,
            &self.style,
        );
        styled.shown.map_or(text, |shown| shown.text).into()
    }

    /// The path to the item in view, in place of the title of the note.
    pub(super) fn zoom_decor(&self, cx: &Context<Self>) -> Option<Decor> {
        let path = self.zoom_path();
        if path.is_empty() {
            return None;
        }
        let note = self.embed.note_path.rsplit('/').next().unwrap_or_default();
        let note = note.strip_suffix(".md").unwrap_or(note);
        let view = cx.weak_entity();
        let go = move |to: Option<usize>, cx: &mut gpui_kit::App| {
            view.update(cx, |view, cx| view.zoom_to(to, cx)).ok();
        };
        let p = Self::skin(cx);
        Some(zoom_head(note.to_string().into(), path, p, go))
    }

    /// Whether line `ix` is the item in view, whose words are the title.
    pub(super) fn is_zoomed_item(&self, ix: usize) -> bool {
        self.zoom.is_some() && self.zoomed().is_some_and(|lines| lines.start == ix)
    }

    /// How many levels of the list are out of view above the items.
    pub(super) fn levels_above(&self) -> usize {
        let Some(at) = self.zoomed().map(|lines| lines.start) else {
            return 0;
        };
        let list = self.list_of(at);
        list.map_or(0, |(first, list)| list.level(at - first) + 1)
    }

    /// The dot or the number of each item in view, with the line of the item.
    pub(super) fn dot_rects(&self) -> impl Iterator<Item = (Bounds<Pixels>, usize)> {
        let o = self.frame.bounds.origin;
        let is_dot = |line: &&super::FrameLine| {
            line.laid.hang > px(0.0) && line.laid.task.is_none() && !self.source_mode
        };
        self.frame.lines.iter().filter(is_dot).map(move |line| {
            let laid = &line.laid;
            let row = point(o.x + laid.left, o.y + line.y + laid.pad_top);
            let over = px((DOT_HIT - f32::from(laid.hang)).max(0.0) / 2.0);
            let at = point(row.x - over, row.y);
            let width = laid.hang.max(px(DOT_HIT)).min(px(LEVEL_W as f32 * 1.5));
            (Bounds::new(at, size(width - over, laid.row_h)), line.ix)
        })
    }

    /// The round ground of the dot under the pointer.
    pub(super) fn paint_dot(&self, window: &mut Window) {
        let mut dots = self.dot_rects().filter(|_| self.hover_dot.is_some());
        let Some((rect, _)) = dots.find(|(_, ix)| self.hover_dot == Some(*ix)) else {
            return;
        };
        let side = rect.size.height.min(px(DOT_HIT));
        let at = point(rect.center().x - side / 2.0, rect.center().y - side / 2.0);
        let ground = gpui_kit::fill(Bounds::new(at, size(side, side)), self.style.list_inks[0]);
        window.paint_quad(ground.corner_radii(side / 2.0));
    }

    pub(super) fn dot_at(&self, at: Point<Pixels>) -> Option<usize> {
        let mut dots = self.dot_rects();
        dots.find(|(rect, _)| rect.contains(&at)).map(|(_, ix)| ix)
    }
}
