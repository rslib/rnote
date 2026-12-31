//! The mouse in a note: clicks, drags and the link under the pointer.

use std::ops::Range;

use gpui_kit::{
    Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, Window, point, px,
};
use rnote_editor::{Selection, Selections};

use super::layout::{LinkTarget, TaskBox};
use super::{EditorEvent, EditorView, FrameLine, layout};

/// How far left of a character the pointer still counts as on it, in px.
const HOVER_SLACK: f32 = 4.0;

impl EditorView {
    /// The task boxes in view, in window coordinates, with the line each is on.
    pub(super) fn task_rects(
        &self,
    ) -> impl Iterator<Item = (Bounds<Pixels>, &FrameLine, &TaskBox)> {
        let o = self.frame.bounds.origin;
        self.frame.lines.iter().filter_map(move |l| {
            let t = l.laid.task.as_ref()?;
            let b = Bounds::new(point(o.x, o.y + l.y) + t.bounds.origin, t.bounds.size);
            Some((b, l, t))
        })
    }

    /// The source byte between the brackets of the task box under a window point, as the
    /// frame drew it. On a frame older than the text, that byte can belong to other text.
    fn task_at(&self, p: Point<Pixels>) -> Option<usize> {
        let (_, l, t) = self.task_rects().find(|(b, ..)| b.contains(&p))?;
        Some(l.start + t.at)
    }

    /// Whether the task whose bracket byte is `at` is checked, or None when `at` is not
    /// the bracket byte of a task line outside a fence or front matter.
    fn task_checked(&self, at: usize) -> Option<bool> {
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(at);
        let mark = at.checked_sub(buf.line_to_byte(ix))?;
        let line = self.line_text(ix);
        if self.is_verbatim(ix) || layout::task_mark(&line) != Some(mark) {
            return None;
        }
        Some(matches!(line.as_bytes()[mark], b'x' | b'X'))
    }

    /// Checks or unchecks the task whose bracket byte is `at`, as one edit that undo,
    /// autosave and the save hash see. The caret, the selections and the view stay where
    /// they are, also through undo and redo. A byte that is no task's changes nothing.
    pub(super) fn toggle_task(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(checked) = self.task_checked(at) else {
            return;
        };
        let now = self.now(cx);
        if !self
            .editor
            .replace(at..at + 1, if checked { " " } else { "x" }, now)
        {
            return;
        }
        self.after_edit(&[(at..at + 1, 1)], cx);
        self.autoscroll = false;
        self.composition_ended(cx);
    }

    pub(super) fn on_mouse_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.hover_at(None, false, cx);
        (self.pressed_dot, self.pressed_box) = (None, None);
        if !e.modifiers.shift
            && let Some(at) = self.task_at(e.position)
        {
            // A box on a frame older than the text can sit on other text, and the second
            // press of a double click toggles nothing more.
            if !self.frame.stale && e.click_count <= 1 {
                self.pressed_box = Some(at);
            }
            return;
        }
        if !e.modifiers.shift
            && let Some(item) = self.dot_at(e.position)
        {
            if !self.frame.stale && e.click_count <= 1 {
                self.pressed_dot = Some(item);
            }
            return;
        }
        if !e.modifiers.shift
            && let Some(item) = self.guide_at(e.position)
        {
            if !self.frame.stale && e.click_count <= 1 {
                self.toggle_fold(item, cx);
            }
            return;
        }
        // A click opens the link that the hover names, and no link off the text.
        if e.modifiers.secondary(cx)
            && let Some(target) = self.link_under(e.position)
        {
            match target {
                LinkTarget::Wiki(target) => cx.emit(EditorEvent::OpenLink {
                    target,
                    split: e.modifiers.alt,
                }),
                LinkTarget::Cite(key) => cx.emit(EditorEvent::OpenCitation {
                    key,
                    split: e.modifiers.alt,
                }),
                LinkTarget::External(url) if layout::is_http_url(&url) => cx.open_url(&url),
                LinkTarget::External(_) => {}
            }
            return;
        }
        let (at, up) = self.hit_at(e.position, false);
        let sel = match e.click_count {
            0 | 1 if e.modifiers.shift => {
                let anchor = self
                    .editor
                    .selections()
                    .iter()
                    .next_back()
                    .map_or(at, |s| s.anchor);
                Selection::new(anchor, at)
            }
            0 | 1 => Selection::cursor(at),
            2 => {
                let r = self.word_at(at);
                Selection::new(r.start, r.end)
            }
            _ if let Some(spot) = self.spot(at) => {
                let words = spot.words();
                Selection::new(words.start, words.end)
            }
            _ => {
                let buf = self.editor.buffer();
                let ix = buf.byte_to_line(at);
                Selection::new(buf.line_to_byte(ix), buf.line_to_byte(ix + 1))
            }
        };
        self.editor.set_selections(Selections::new(vec![sel]));
        self.dragging = true;
        self.after_move(cx);
        self.upstream = up && e.click_count <= 1;
    }

    /// The wiki link under the pointer while Cmd is held, and where the pointer is.
    pub fn hover_link(&self) -> Option<(String, Point<Pixels>)> {
        self.hover.clone()
    }

    /// Notes the link under `at` when `cmd` is held, and says so when that changes.
    pub(super) fn hover_at(
        &mut self,
        at: Option<Point<Pixels>>,
        cmd: bool,
        cx: &mut Context<Self>,
    ) {
        let under = at
            .filter(|_| cmd)
            .and_then(|at| Some((self.link_under(at)?, at)));
        if under.is_some() != self.link_hot {
            self.link_hot = under.is_some();
            cx.notify();
        }
        // Only a wiki link names a note to peek at.
        let now = under.and_then(|(t, at)| match t {
            LinkTarget::Wiki(target) => {
                let note = target.split('#').next().unwrap_or_default().to_string();
                Some((note, at))
            }
            LinkTarget::Cite(_) | LinkTarget::External(_) => None,
        });
        if now.as_ref().map(|h| &h.0) != self.hover.as_ref().map(|h| &h.0) {
            self.hover = now;
            cx.emit(EditorEvent::HoverLink);
        }
    }

    /// The link drawn under `at`, not one that a hit past the text clamps to.
    pub(super) fn link_under(&self, at: Point<Pixels>) -> Option<LinkTarget> {
        // A row cut by the top or bottom edge reaches past the bounds.
        if !self.frame.bounds.contains(&at) {
            return None;
        }
        let byte = self.hit(at, true);
        let c = self.caret_bounds(byte)?;
        let on_row = at.y >= c.origin.y && at.y < c.origin.y + c.size.height;
        // A point left of the text hits the line's first byte, whose caret is right of it.
        let in_text = at.x + px(HOVER_SLACK) >= c.origin.x;
        // Past a wrapped row's end the hit is its last glyph, whose right edge is left
        // of the point; that edge draws at the end of the row, as an upstream caret.
        let buf = self.editor.buffer();
        let mut next = (byte + 1).min(buf.len());
        while !buf.is_char_boundary(next) {
            next += 1;
        }
        let right = self.caret_rect(next, true)?.origin.x;
        let in_glyph = at.x <= right + px(HOVER_SLACK);
        (on_row && in_text && in_glyph)
            .then(|| self.link_at(byte))
            .flatten()
    }

    pub(super) fn on_mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.dragging || e.pressed_button != Some(MouseButton::Left) {
            // The hover did not end at the back, so it does not start again on the move.
            self.pointer_in = true;
            self.hover_at(Some(e.position), e.modifiers.secondary(cx), cx);
            self.hover_grid(Some(e.position), cx);
            self.hover_list(Some(e.position), cx);
            return;
        }
        let (at, up) = self.hit_at(e.position, false);
        let anchor = self
            .editor
            .selections()
            .iter()
            .next_back()
            .map_or(at, |s| s.anchor);
        self.editor
            .set_selections(Selections::new(vec![Selection::new(anchor, at)]));
        self.after_move(cx);
        self.upstream = up;
    }

    /// Notes the line and the line of a list under the pointer.
    pub(super) fn hover_list(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let at = at.filter(|_| !cx.has_active_drag());
        let line = at.and_then(|at| {
            let y = at.y - self.frame.bounds.origin.y;
            let mut lines = self.frame.lines.iter();
            let line = lines.find(|l| l.y <= y && y < l.y + l.laid.height())?;
            Some(line.ix)
        });
        let guide = at.and_then(|at| self.guide_at(at));
        let dot = at.and_then(|at| self.dot_at(at));
        let task = at.and_then(|at| self.task_at(at));
        let boxed = task.map(|at| self.editor.buffer().byte_to_line(at));
        if boxed != self.hover_box {
            self.hover_box = boxed;
            cx.notify();
        }
        let new = (line, guide.filter(|_| dot.is_none()), dot);
        if new != (self.hover_line, self.hover_guide, self.hover_dot) {
            (self.hover_line, self.hover_guide, self.hover_dot) = new;
            cx.notify();
        }
    }

    pub(super) fn on_mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        if let Some(at) = self.pressed_box.take()
            && !self.frame.stale
            && self.task_at(e.position) == Some(at)
        {
            self.toggle_task(at, cx);
        }
        let pressed = self.pressed_dot.take();
        if pressed.is_some() && !self.frame.stale && self.dot_at(e.position) == pressed {
            self.hover_list(None, cx);
            self.zoom_to(pressed, cx);
        }
    }

    pub(super) fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.inside_part {
            return;
        }
        let d = e.delta.pixel_delta(self.style.body_line_height());
        let is_across = d.x.abs() > d.y.abs();
        if !(is_across && self.scroll_grid(e.position, d.x)) {
            self.offset -= d.y;
        }
        self.hover_at(None, false, cx);
        cx.notify();
    }

    /// The word around `at`, or the char at it when it is not in a word.
    pub(super) fn word_at(&self, at: usize) -> Range<usize> {
        let at = self.snap(at);
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(at);
        let start = buf.line_to_byte(ix);
        let text = self.line_text(ix);
        let mut o = (at - start).min(text.len());
        while !text.is_char_boundary(o) {
            o -= 1;
        }
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut a = o;
        for (i, c) in text[..o].char_indices().rev() {
            if !word(c) {
                break;
            }
            a = i;
        }
        let mut b = o;
        for (i, c) in text[o..].char_indices() {
            if !word(c) {
                break;
            }
            b = o + i + c.len_utf8();
        }
        if a == b {
            b = text[o..].chars().next().map_or(o, |c| o + c.len_utf8());
        }
        start + a..start + b
    }
}
