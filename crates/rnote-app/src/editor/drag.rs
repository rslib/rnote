//! An item of a list that the mouse takes to another place, with all under it.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, DragMoveEvent, EntityId, Pixels, Point, SharedString, Task,
    Window, div, fill, point, px, size,
};
use rnote_editor::Replace;

use super::EditorView;
use super::lists::{DOT_X, LEVEL_W};
use crate::theme::{Skin, fill as ink};

/// How near the top or the bottom of the note the pointer scrolls it, in px.
const EDGE: f32 = 32.0;
/// The most px that one step of this scroll takes.
const EDGE_STEP: f32 = 14.0;
const EDGE_TIME: Duration = Duration::from_millis(16);
/// The dot at the start of the line that shows the new place, in px.
const PLACE_DOT: f32 = 7.0;

/// What the mouse holds while it drags an item.
#[derive(Clone)]
pub struct DraggedItem {
    from: EntityId,
    /// The text that `line` is a line of.
    edit_gen: u64,
    line: usize,
    words: SharedString,
    /// How many items come along.
    count: usize,
    p: Skin,
}

impl Render for DraggedItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let more = (self.count > 0).then(|| {
            div()
                .flex_none()
                .text_color(ink(p.muted))
                .child(format!("+{}", self.count))
        });
        div()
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
            .child(div().min_w_0().truncate().child(self.words.clone()))
            .children(more)
    }
}

/// Where the item goes when the mouse lets go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DropPlace {
    /// It goes in front of this line.
    pub(super) gap: usize,
    pub(super) level: usize,
    /// The top left of the line that shows the place, from the top left of the text.
    pub(super) at: Point<Pixels>,
}

impl EditorView {
    /// The part of the window over the dot under the pointer, which takes the item along.
    pub(super) fn drag_handle(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let line = self.pressed_dot.or(self.hover_dot)?;
        let (rect, _) = self.dot_rects().find(|(_, ix)| *ix == line)?;
        let (first, list) = self.list_of(line)?;
        let held = DraggedItem {
            from: cx.entity_id(),
            edit_gen: self.edit_gen,
            line,
            words: self.words_shown(line),
            count: list.count_under(line - first),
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
            .on_drag(held, |held, _, _, cx| cx.new(|_| held.clone()));
        Some(handle.into_any_element())
    }

    pub(super) fn drag_over(
        &mut self,
        e: &DragMoveEvent<DraggedItem>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The button comes up over the new place, which is no click.
        self.pressed_dot = None;
        let at = e.event.position;
        let is_in = e.bounds.contains(&at);
        let held = e.drag(cx).clone();
        let place = is_in.then(|| self.place_at(&held, at, cx)).flatten();
        if place != self.drop_place {
            self.drop_place = place;
            cx.notify();
        }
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
                    // The rows moved under the pointer, so the next move finds the place.
                    this.drop_place = None;
                    cx.notify();
                    true
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        })
    }

    /// Where the item goes with the pointer at `at`: the row says between which lines, and how far
    /// right the pointer is says under which item.
    fn place_at(
        &self,
        held: &DraggedItem,
        at: Point<Pixels>,
        cx: &Context<Self>,
    ) -> Option<DropPlace> {
        if held.from != cx.entity_id() || held.edit_gen != self.edit_gen || self.frame.stale {
            return None;
        }
        let (first, list) = self.list_of(held.line)?;
        let item = held.line - first;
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
        gap = gap.max(title.map_or(first, |title| title + 1));
        if gap > first + list.len() || gap < first {
            return None;
        }
        // The text of an item stays with it.
        gap = (gap..first + list.len())
            .find(|ix| list.is_item(ix - first))
            .unwrap_or(first + list.len());
        if title.is_some() {
            gap = gap.min(self.end_visible_line());
        }
        let (levels, above) = list.levels_at(item, gap - first)?;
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
            at: point(x, y),
        })
    }

    pub(super) fn drop_item(&mut self, held: &DraggedItem, _: &mut Window, cx: &mut Context<Self>) {
        self.edge_step = 0.0;
        let Some(place) = self.drop_place.take() else {
            return;
        };
        cx.notify();
        if held.from != cx.entity_id() || held.edit_gen != self.edit_gen {
            return;
        }
        let now = self.now(cx);
        let Some((edits, line)) = self.put_item(held.line, &place, now) else {
            return;
        };
        let scroll = self.autoscroll;
        self.edited(Some(edits), cx);
        self.reveal_line(line);
        self.autoscroll = scroll;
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
        let Some(place) = self.drop_place.filter(|_| cx.has_active_drag()) else {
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
