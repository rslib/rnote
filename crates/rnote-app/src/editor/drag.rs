//! An item of a list that the mouse takes to another place, with all under it.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, DragMoveEvent, Pixels, Point, SharedString, Task,
    WeakEntity, Window, div, fill, point, px, size,
};
use rnote_editor::Replace;

use super::EditorView;
use super::lists::{DOT_X, LEVEL_W};
use crate::theme::{Skin, fill as ink, tint};

/// How near the top or the bottom of the note the pointer scrolls it, in px.
const EDGE: f32 = 32.0;
/// The most px that one step of this scroll takes.
const EDGE_STEP: f32 = 14.0;
/// From the mouse to the box with the words, which must not hide the new place.
const CHIP_AT: Point<Pixels> = point(px(14.0), px(12.0));
const EDGE_TIME: Duration = Duration::from_millis(16);
/// The dot at the start of the line that shows the new place, in px.
const PLACE_DOT: f32 = 7.0;

/// How much of the page covers the item that the mouse took.
const DRAGGED_VEIL: f32 = 0.6;

/// What the mouse holds while it drags an item.
#[derive(Clone)]
pub struct DraggedItem {
    pub source: WeakEntity<EditorView>,
    /// The note that it is in.
    pub note: SharedString,
    /// The text that `line` is a line of.
    pub(super) edit_gen: u64,
    pub(super) line: usize,
    pub words: SharedString,
    /// How many items come along.
    count: usize,
    /// It is in a secret note or part, which nothing leaves.
    pub stays: bool,
    /// Where the mouse took it, from the top left of its dot.
    at: Point<Pixels>,
    p: Skin,
}

impl Render for DraggedItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let more = (self.count > 0).then(|| format!("+{}", self.count).into());
        chip(self.words.clone(), more, self.at, self.p)
    }
}

/// What the mouse holds, as words in a small box.
/// `at` goes from the
/// top left of the thing that the mouse took to the mouse.
pub(crate) fn chip(
    words: SharedString,
    more: Option<SharedString>,
    at: Point<Pixels>,
    p: Skin,
) -> Div {
    let more = more.map(|more| div().flex_none().text_color(ink(p.muted)).child(more));
    let chip = div()
        .flex()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(5.0))
        .max_w(px(320.0))
        .bg(ink(p.page))
        .border_1()
        .border_color(ink(p.line))
        .rounded(px(p.sizes.radius))
        .text_size(px(p.sizes.small()))
        .text_color(ink(p.text))
        .child(div().min_w_0().truncate().child(words))
        .children(more);
    let at = at + CHIP_AT;
    div().flex().pl(at.x).pt(at.y).child(chip)
}

/// Where the item goes when the mouse lets go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DropPlace {
    /// It goes in front of this line.
    pub(super) gap: usize,
    pub(super) level: usize,
    /// The place is in the list that the item is in now.
    in_list: bool,
    /// The top left of the line that shows the place, from the top left of the text.
    pub(super) at: Point<Pixels>,
}

impl EditorView {
    /// The part of the window over the dot under the pointer, which takes the item along.
    pub(super) fn drag_handle(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let line = self.pressed_dot.or(self.hover_dot).or(self.hover_box)?;
        let rect = self.handle_of(line)?;
        let (first, list) = self.list_of(line)?;
        let held = DraggedItem {
            source: cx.weak_entity(),
            note: self.embed.note_path.clone().into(),
            stays: self.is_secret(),
            edit_gen: self.edit_gen,
            line,
            words: self.words_shown(line),
            count: list.count_under(line - first),
            at: Point::default(),
            p: Self::skin(cx),
        };
        let at = rect.origin - self.frame.bounds.origin;
        let handle = div()
            .id(("rnote-dot", line))
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(rect.size.width)
            .h(rect.size.height)
            .on_drag(held, |held, at, _, cx| {
                cx.new(|_| DraggedItem { at, ..held.clone() })
            });
        Some(handle.into_any_element())
    }

    /// The dot, the number or the box of the item on `line` in the window.
    pub(crate) fn handle_of(&self, line: usize) -> Option<Bounds<Pixels>> {
        let mut dots = self.dot_rects();
        let dot = dots.find(|(_, ix)| *ix == line).map(|(rect, _)| rect);
        dot.or_else(|| {
            let mut boxes = self.task_rects();
            boxes
                .find(|(_, of, _)| of.ix == line)
                .map(|(rect, ..)| rect)
        })
    }

    pub(super) fn drag_over(
        &mut self,
        e: &DragMoveEvent<DraggedItem>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The button comes up over the new place, which is no click.
        (self.pressed_dot, self.pressed_box) = (None, None);
        let at = e.event.position;
        let is_in = e.bounds.contains(&at);
        let held = e.drag(cx).clone();
        self.hover_list(None, cx);
        let is_own = held.source.entity_id() == cx.entity_id() && held.edit_gen == self.edit_gen;
        let list = is_own.then(|| self.list_of(held.line)).flatten();
        self.dragged = list.map(|(first, list)| held.line..first + list.end(held.line - first));
        // Each open note gets each move of the mouse, also far from it.
        if is_in || self.drag_at.is_some() {
            cx.notify();
        }
        self.drag_at = is_in.then_some((held, at));
        let (above, below) = (at.y - e.bounds.top(), e.bounds.bottom() - at.y);
        let near = |far: Pixels| ((EDGE - f32::from(far)) / EDGE).clamp(0.0, 1.0) * EDGE_STEP;
        let step = if is_in {
            near(below) - near(above)
        } else {
            0.0
        };
        self.edge_step = step;
        if step != 0.0 && self.edge_task.is_none() {
            self.edge_task = Some(self.scroll_at_edge(cx));
        }
    }

    fn scroll_at_edge(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EDGE_TIME).await;
                let goes_on = this.update(cx, |this, cx| {
                    if this.edge_step == 0.0 || !cx.has_active_drag() {
                        this.edge_task = None;
                        return false;
                    }
                    this.offset += px(this.edge_step);
                    cx.notify();
                    true
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        })
    }

    /// Whether `held` is an item of this text. A note can be open two times.
    fn holds(&self, held: &DraggedItem, cx: &Context<Self>) -> bool {
        if held.source.entity_id() == cx.entity_id() {
            return held.edit_gen == self.edit_gen;
        }
        self.is_note_of(held)
            && held.source.upgrade().is_some_and(|source| {
                let source = source.read(cx);
                source.edit_gen == held.edit_gen && source.text() == self.text()
            })
    }

    /// Whether the item can come into this note from another one.
    pub fn may_take(&self, held: &DraggedItem, cx: &App) -> bool {
        !held.stays && !(self.is_secret() && self.has_secret_part(held, cx))
    }

    pub(super) fn is_secret(&self) -> bool {
        self.secret || self.inside_part
    }

    /// Whether a secret part, which can not be in another one, is under the item.
    fn has_secret_part(&self, held: &DraggedItem, cx: &App) -> bool {
        let source = held.source.upgrade();
        let item = source.and_then(|source| source.read(cx).carried(held));
        item.is_some_and(|item| {
            let text = item.lines.join("\n");
            rnote_core::without_secret_parts(&text).len() != text.len()
        })
    }

    fn is_note_of(&self, held: &DraggedItem) -> bool {
        !held.note.is_empty() && *held.note == *self.embed.note_path
    }

    /// Where the item goes with the pointer at `at`: the row says between which lines, and how far
    /// right the pointer is says under which item.
    fn place_at(
        &self,
        held: &DraggedItem,
        at: Point<Pixels>,
        cx: &Context<Self>,
    ) -> Option<DropPlace> {
        let is_own = self.holds(held, cx);
        let is_closed = self.source_mode || self.stopped || self.paused || self.frame.stale;
        // The other text of the same note does not have the item at this line.
        let is_other = !self.is_note_of(held) && held.source.entity_id() != cx.entity_id();
        if is_closed || !is_own && !(is_other && self.may_take(held, cx)) {
            return None;
        }
        let own = is_own.then(|| self.list_of(held.line)).flatten();
        let y = at.y - self.frame.bounds.origin.y;
        let rows = &self.frame.lines;
        let row = rows.iter().rfind(|row| row.y <= y).or(rows.first())?;
        let is_above = y < row.y + row.laid.height() / 2.0;
        let mut gap = match self.lines_under(row.ix).filter(|_| self.is_folded(row.ix)) {
            _ if is_above => row.ix,
            Some(under) => under.end,
            None => row.ix + 1,
        };
        let title = self.zoomed().map(|lines| lines.start);
        gap = gap.max(title.map_or(self.first_line(), |title| title + 1));
        let list_at = |gap: usize| {
            let own = own.clone();
            let own = own.filter(|(first, list)| (*first..=first + list.len()).contains(&gap));
            let item = own.as_ref().map(|(first, _)| held.line - first);
            Some((item, own.or_else(|| self.list_near(gap))?))
        };
        let near = list_at(gap).or_else(|| {
            gap = self.text_gap(gap);
            list_at(gap)
        });
        // Nothing can touch the end of a secret part, also with no line after it.
        let text = self.editor.buffer();
        let parts = self.part_ranges();
        let is_at_part = parts.last().is_some_and(|part| part.end == text.len());
        if gap >= text.line_count() && is_at_part {
            return None;
        }
        let Some((item, (first, list))) = near else {
            let above = rows.iter().rfind(|row| row.ix < gap);
            let y = above.map_or(px(0.0), |row| row.y + row.laid.height());
            return Some(DropPlace {
                gap,
                level: 0,
                in_list: false,
                at: point(px(DOT_X), y),
            });
        };
        // The text of an item stays with it.
        gap = (gap..first + list.len())
            .find(|ix| list.is_item(ix - first))
            .unwrap_or(first + list.len());
        if title.is_some() {
            gap = gap.min(self.end_visible_line());
        }
        let (levels, above) = match item {
            Some(item) => list.levels_at(item, gap - first)?,
            None => list.levels_for_new(gap - first)?,
        };
        let (mut least, mut most) = levels.into_inner();
        let hidden = self.levels_above();
        least = least.max(hidden);
        // Under a folded item only the item itself shows.
        let above = above.map(|i| first + i);
        let shown = above.map(|ix| self.hidden_at(ix).map_or(ix, |lines| lines.start - 1));
        if let Some(head) = shown.filter(|ix| above != Some(*ix)) {
            most = most.min(list.level(head - first) + 1);
        }
        if least > most {
            return None;
        }
        let x = f32::from(at.x - self.frame.bounds.origin.x) - DOT_X;
        let level = hidden + (x / LEVEL_W as f32).round().max(0.0) as usize;
        let level = level.clamp(least, most);
        let bottom = |ix: usize| {
            let row = rows.iter().rfind(|row| row.ix <= ix);
            row.map_or(px(0.0), |row| row.y + row.laid.height())
        };
        let top = || rows.iter().find(|row| row.ix >= gap).map(|row| row.y);
        let y = match shown {
            Some(ix) => bottom(ix),
            None => top()?,
        };
        let x = px((level - hidden) as f32 * LEVEL_W as f32 + DOT_X);
        Some(DropPlace {
            gap,
            level,
            in_list: item.is_some(),
            at: point(x, y),
        })
    }

    pub(super) fn drop_item(
        &mut self,
        held: &DraggedItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edge_step = 0.0;
        self.drag_at = None;
        // The note can have scrolled under the mouse since its last move.
        let Some(place) = self.place_at(held, window.mouse_position(), cx) else {
            return;
        };
        cx.notify();
        let now = self.now(cx);
        let scroll = self.autoscroll;
        let line = if !self.holds(held, cx) {
            self.take_from_other(held, &place, cx)
        } else if place.in_list {
            self.put_item(held.line, &place, now).map(|(edits, line)| {
                self.edited(Some(edits), cx);
                line
            })
        } else {
            self.move_out(held.line, &place, now, cx)
        };
        if let Some(line) = line {
            self.reveal_line(line);
        }
        self.autoscroll = scroll;
    }

    /// Adds the item of another note first and then takes it out there, so no words get lost.
    fn take_from_other(
        &mut self,
        held: &DraggedItem,
        place: &DropPlace,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let source = held.source.upgrade()?;
        if source.entity_id() == cx.entity_id() || self.is_note_of(held) {
            return None;
        }
        let item = source.read(cx).carried(held)?;
        let line = self.put_carried(&item, place, cx)?;
        source.update(cx, |source, cx| source.take_away(held, cx));
        Some(line)
    }

    /// Gives the edits and the new line of the item.
    fn put_item(
        &mut self,
        line: usize,
        place: &DropPlace,
        now: Instant,
    ) -> Option<(Vec<Replace>, usize)> {
        let (first, list) = self.list_of(line)?;
        let item = line - first;
        let changed = list.put(item, place.gap.checked_sub(first)?, place.level)?;
        let new = changed.from.iter().position(|&from| from == item)?;
        let edits = self.reorder(first, &changed, now)?;
        Some((edits, first + new))
    }

    pub(super) fn paint_place(&self, window: &mut Window, cx: &Context<Self>) {
        if !cx.has_active_drag() {
            return;
        }
        if let Some(own) = &self.dragged {
            let rows = self.frame.lines.iter().filter(|row| own.contains(&row.ix));
            let veil = tint(Self::skin(cx).page, DRAGGED_VEIL);
            for row in rows {
                let at = self.frame.bounds.origin + point(px(-DOT_X * 2.0), row.y);
                let area = size(self.laid_width + px(DOT_X * 2.0), row.laid.height());
                window.paint_quad(fill(Bounds::new(at, area), veil));
            }
        }
        let place = self.drag_at.as_ref();
        let Some(place) = place.and_then(|(held, at)| self.place_at(held, *at, cx)) else {
            return;
        };
        let color = self.style.list_inks[2];
        let at = self.frame.bounds.origin + place.at;
        let width = (self.laid_width - place.at.x).max(px(PLACE_DOT));
        let line = Bounds::new(point(at.x, at.y - px(1.0)), size(width, px(2.0)));
        window.paint_quad(fill(line, color));
        let half = px(PLACE_DOT / 2.0);
        let dot = Bounds::new(
            point(at.x - half, at.y - half),
            size(px(PLACE_DOT), px(PLACE_DOT)),
        );
        window.paint_quad(fill(dot, color).corner_radii(half));
    }
}
