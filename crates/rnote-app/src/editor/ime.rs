//! Text input from the system: typed text, dictation and input methods.

use std::ops::Range;

use gpui_kit::{
    Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, point, px,
};
use rnote_editor::{Selection, Selections};

use super::EditorView;

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range_from_utf16(&range);
        *adjusted = Some(self.range_to_utf16(&r));
        self.editor.buffer().slice(r)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let s = *self.editor.selections().iter().next_back()?;
        Some(UTF16Selection {
            range: self.range_to_utf16(&s.range()),
            reversed: s.head < s.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
        self.composition_ended(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = range.map(|r| self.range_from_utf16(&r));
        if target.is_none()
            && self.marked.is_none()
            && self.completion.is_some()
            && matches!(text, "\n" | "\r")
            && self.accept_completion(cx)
        {
            return;
        }
        if target.is_none()
            && self.marked.is_none()
            && text.len() == 1
            && self.part_edge().is_none()
        {
            self.clamp_selections();
            if self.type_pair(text, cx) {
                return;
            }
        }
        self.insert_over(target, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .map(|r| self.range_from_utf16(&r))
            .or(self.marked.clone())
            .unwrap_or_else(|| {
                self.editor
                    .selections()
                    .iter()
                    .next_back()
                    .map_or(0..0, |s| s.range())
            });
        self.editor
            .set_selections(Selections::new(vec![Selection::new(r.start, r.end)]));
        self.clamp_selections();
        let r = self
            .editor
            .selections()
            .iter()
            .next_back()
            .map_or(0..0, |s| s.range());
        let now = self.now(cx);
        self.marked = None;
        let fitted = self.fitted_text(new_text);
        // The line break that keeps it off a table is not marked.
        let added = fitted.starts_with('\n') && !new_text.starts_with('\n');
        let len = fitted.len() - usize::from(added);
        let edits = self.type_text(new_text, now);
        // The words end at the caret, wherever a table made them go.
        let mark = match &edits {
            Some(_) => self.head().saturating_sub(len)..self.head(),
            None => r.start..r.start + len,
        };
        if let Some(edits) = &edits {
            self.after_edit(edits, cx);
        }
        if let Some(sel) = new_selected {
            let local = |u: usize| {
                new_text
                    .char_indices()
                    .scan(0usize, |acc, (i, c)| {
                        let at = *acc;
                        *acc += c.len_utf16();
                        Some((at, i))
                    })
                    .find(|(at, _)| *at >= u)
                    .map_or(new_text.len(), |(_, i)| i)
            };
            let (a, b) = (mark.start + local(sel.start), mark.start + local(sel.end));
            self.editor
                .set_selections(Selections::new(vec![Selection::new(a, b)]));
        }
        self.marked = (!new_text.is_empty()).then_some(mark);
        if edits.is_none() {
            self.autoscroll = true;
            cx.notify();
        }
        self.composition_ended(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.range_from_utf16(&range_utf16);
        let a = self.caret_bounds(r.start)?;
        let b = self.caret_bounds(r.end).unwrap_or(a);
        let right = if b.origin.y == a.origin.y {
            b.origin.x
        } else {
            a.origin.x
        };
        Some(Bounds::from_corners(
            a.origin,
            point(right.max(a.origin.x + px(1.0)), a.origin.y + a.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.byte_to_utf16(self.hit(p, false)))
    }
}

impl EditorView {
    fn utf16_to_byte(&self, u: usize) -> usize {
        let rope = self.editor.buffer().rope();
        let c = rope.utf16_cu_to_char(u.min(rope.len_utf16_cu()));
        rope.char_to_byte(c)
    }

    fn byte_to_utf16(&self, b: usize) -> usize {
        let rope = self.editor.buffer().rope();
        rope.char_to_utf16_cu(rope.byte_to_char(b.min(rope.len_bytes())))
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let (a, b) = (self.utf16_to_byte(r.start), self.utf16_to_byte(r.end));
        a.min(b)..a.max(b)
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.byte_to_utf16(r.start)..self.byte_to_utf16(r.end)
    }

    /// Inserts `text` over `range` (bytes), else over the marked IME text, else over
    /// the selection, and ends any composition.
    pub(super) fn insert_over(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = range.or(self.marked.take()) {
            self.editor
                .set_selections(Selections::new(vec![Selection::new(r.start, r.end)]));
        }
        self.clamp_selections();
        self.marked = None;
        let now = self.now(cx);
        match self.type_text(text, now) {
            Some(edits) => self.after_edit(&edits, cx),
            None => self.after_move(cx),
        }
        self.composition_ended(cx);
    }
}
