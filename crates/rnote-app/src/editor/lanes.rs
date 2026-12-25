//! The board of a query: its rows as cards, in one lane for each value of a property.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, CursorStyle, EntityId, MouseButton, Render, Window, div, px,
};
use rnote_core::{
    LaneSpec, NewRow, PREVIEW_COLUMN, QueryFilter, QueryNote, QueryRow, QuerySpec,
    evaluate_query_counted, is_property_column, new_row,
};

use super::custom_blocks::{
    BlockStyle, CELL_PAD, FOOT_H, HEAD_H, OpenRow, ROW_H, TABLE_ROWS, TableAction, TableUi, Unread,
    cell_input, foot_line, foot_row, foot_text, one_line, shown_rows, small,
};
use crate::theme::{Skin, fill, tint};

/// The most lanes a board draws.
const MAX_LANES: usize = 20;
const LANE_MIN_W: f32 = 150.0;
const LANE_GAP: f32 = 12.0;
const CARD_GAP: f32 = 4.0;
const CARD_LINE: f32 = 18.0;
const CARD_PAD: f32 = 5.0;

#[derive(Debug)]
pub struct LaneBoard {
    /// The property that a move writes.
    key: String,
    lanes: Vec<Lane>,
    card_h: f32,
    total: usize,
    truncated_vault: Unread,
}

#[derive(Debug)]
struct Lane {
    value: String,
    cards: Vec<Card>,
    new_row: Option<Rc<NewRow>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Card {
    path: String,
    title: String,
    /// The other columns that are not empty.
    detail: String,
    /// The property as the note has it.
    value: String,
    moves: bool,
}

/// The payload of a drag.
#[derive(Debug, Clone)]
struct DraggedCard {
    /// The board it comes from.
    from: (EntityId, usize),
    lane: String,
    card: Card,
    p: Skin,
}

impl Render for DraggedCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(CELL_PAD))
            .py(px(CARD_PAD))
            .max_w(px(LANE_MIN_W * 1.5))
            .truncate()
            .bg(fill(self.p.page))
            .border_1()
            .border_color(fill(self.p.line))
            .text_size(px(self.p.sizes.small()))
            .text_color(fill(self.p.text))
            .child(one_line(&self.card.title))
    }
}

impl LaneBoard {
    /// The board of `spec`, or why there is none. `adds` gives each lane its "New note" line.
    pub fn new(
        spec: &QuerySpec,
        by: &LaneSpec,
        notes: &[Arc<QueryNote>],
        truncated_vault: Unread,
        adds: bool,
    ) -> Result<Self, String> {
        // `type`, `size` and `modified` are properties of a note but not of a file.
        if !is_property_column(&by.key, false) {
            return Err(format!(
                "board: \"{}\" is not a property. Use one such as status.",
                by.key
            ));
        }
        let mut spec = spec.clone();
        spec.columns.push(by.key.clone());
        let (rows, total) = evaluate_query_counted(&spec, notes);
        let value = |row: &QueryRow| row.cells.last().cloned().unwrap_or_default();
        let values: Vec<String> = rows.iter().map(value).collect();
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let mut lanes = rnote_core::lanes(by, &values);
        // With `prop:stage=idea` and no note yet, a new note goes in the lane `idea`.
        if rows.is_empty() && lanes[0].value.is_empty() {
            let asked = spec.filters.iter().find_map(|f| match f {
                QueryFilter::PropEq(key, value, false) if key.eq_ignore_ascii_case(&by.key) => {
                    Some(value)
                }
                _ => None,
            });
            lanes[0].value = asked.cloned().unwrap_or_default();
        }
        if lanes.len() > MAX_LANES {
            return Err(format!(
                "board: \"{}\" has {} values, and a board shows at most {MAX_LANES}.",
                by.key,
                lanes.len()
            ));
        }
        let detail = |column: &String| {
            !column.eq_ignore_ascii_case(&by.key) && !column.eq_ignore_ascii_case(PREVIEW_COLUMN)
        };
        spec.columns.pop();
        let has_detail = spec.columns.iter().skip(1).any(detail);
        let card = |row: &QueryRow| {
            let cells = spec.columns.iter().zip(&row.cells).skip(1);
            let cells = cells.filter(|(column, cell)| detail(column) && !cell.trim().is_empty());
            let cells = cells.map(|(column, cell)| {
                // A number alone does not say what it is.
                match cell.parse::<f64>().is_ok() || cell == "true" || cell == "false" {
                    true => format!("{column} {cell}"),
                    false => cell.clone(),
                }
            });
            let title = row.cells.first().filter(|c| !c.trim().is_empty());
            Card {
                path: row.path.clone(),
                title: title.unwrap_or(&row.path).clone(),
                detail: cells.collect::<Vec<_>>().join(" \u{b7} "),
                value: value(row),
                moves: is_property_column(&by.key, row.file.is_some()),
            }
        };
        let lanes = lanes.into_iter().map(|lane| Lane {
            cards: lane.rows.iter().map(|&i| card(&rows[i])).collect(),
            new_row: adds
                .then(|| {
                    let mut spec = spec.clone();
                    // The filter `prop:status=doing` already fits the lane `in-progress`.
                    let fits = spec.filters.iter().any(|f| {
                        matches!(f, QueryFilter::PropEq(key, value, false)
                            if key.eq_ignore_ascii_case(&by.key) && by.same_lane(value, &lane.value))
                    });
                    if !lane.value.is_empty() && !fits {
                        let is = QueryFilter::PropEq(by.key.clone(), lane.value.clone(), false);
                        spec.filters.push(is);
                    }
                    new_row(&spec, notes).map(Rc::new)
                })
                .flatten(),
            value: lane.value,
        });
        Ok(Self {
            key: by.key.clone(),
            lanes: lanes.collect(),
            card_h: 2.0 * CARD_PAD + CARD_LINE * if has_detail { 2.0 } else { 1.0 },
            total,
            truncated_vault,
        })
    }

    fn step(&self) -> f32 {
        self.card_h + CARD_GAP
    }

    /// Where the "New note" line of `lane` is, in px from the top of the block.
    fn new_row_span(&self, lane: &Lane, expanded: bool) -> Range<f32> {
        let shown = shown_rows(lane.cards.len(), expanded);
        let top = HEAD_H + CARD_GAP + shown as f32 * self.step();
        top..top + ROW_H
    }

    /// What the "New note" line of each lane makes, and where it is.
    pub fn new_rows(&self, expanded: bool) -> Vec<Option<(Rc<NewRow>, Range<f32>)>> {
        let lanes = self.lanes.iter();
        lanes
            .map(|lane| Some((lane.new_row.clone()?, self.new_row_span(lane, expanded))))
            .collect()
    }

    fn lanes_height(&self, expanded: bool) -> f32 {
        let ends = self.lanes.iter().map(|lane| {
            let line = self.new_row_span(lane, expanded);
            if lane.new_row.is_some() {
                line.end
            } else {
                line.start
            }
        });
        // An empty lane still has room for a drop.
        ends.fold(HEAD_H + CARD_GAP + self.step(), f32::max)
    }

    fn foot(&self, expanded: bool) -> Option<String> {
        let lanes = self.lanes.iter();
        let shown = lanes.map(|l| shown_rows(l.cards.len(), expanded)).sum();
        let counts = shown < self.total || self.is_long();
        foot_text(shown, self.total, self.truncated_vault, counts)
    }

    /// True when a lane has more cards than it shows at first.
    fn is_long(&self) -> bool {
        self.lanes.iter().any(|l| l.cards.len() > TABLE_ROWS)
    }

    pub fn height(&self, expanded: bool) -> f32 {
        let foot = self.foot(expanded).map_or(0.0, |_| FOOT_H);
        self.lanes_height(expanded) + foot
    }

    /// The cards of each lane in order, by title.
    #[cfg(test)]
    pub fn titles(&self) -> Vec<(&str, Vec<&str>)> {
        let mut out = Vec::new();
        for lane in &self.lanes {
            let titles = lane.cards.iter().map(|c| c.title.as_str());
            out.push((lane.value.as_str(), titles.collect()));
        }
        out
    }

    /// Without a `ui` the cards only open their notes.
    pub fn element(
        &self,
        frame: gpui_kit::Stateful<gpui_kit::Div>,
        expanded: bool,
        st: &BlockStyle,
        ui: Option<TableUi>,
        open: OpenRow,
    ) -> AnyElement {
        let foot = self.foot(expanded).map(|text| match &ui {
            Some(ui) => foot_line(st, text, self.is_long(), expanded, &ui.act),
            None => foot_row(st, text),
        });
        let frame = frame
            .font_family(st.ui.clone())
            .text_size(px(st.p.sizes.small()));
        let n = self.lanes.len() as f32;
        let each = (f32::from(st.width) - LANE_GAP * (n - 1.0)) / n;
        let lane_w = each.max(LANE_MIN_W);
        let lanes = self.lanes.iter().enumerate().map(|(i, lane)| {
            self.lane_el(i, lane, expanded, st, ui.as_ref(), &open)
                .w(px(lane_w))
        });
        let strip = div()
            .id(("rnote-lanes", st.id))
            .flex()
            .gap(px(LANE_GAP))
            .h(px(self.lanes_height(expanded)))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .children(lanes);
        frame.child(strip).children(foot).into_any_element()
    }

    fn lane_el(
        &self,
        i: usize,
        lane: &Lane,
        expanded: bool,
        st: &BlockStyle,
        ui: Option<&TableUi>,
        open: &OpenRow,
    ) -> gpui_kit::Div {
        let p = st.p;
        let name = match lane.value.as_str() {
            "" => format!("No {}", self.key),
            value => one_line(value),
        };
        let head = small(st)
            .flex_none()
            .h(px(HEAD_H))
            .flex()
            .items_center()
            .gap(px(CELL_PAD))
            .px(px(CELL_PAD))
            .border_b_1()
            .border_color(fill(p.line))
            .child(div().truncate().text_color(fill(p.text)).child(name))
            .child(lane.cards.len().to_string());
        let shown = shown_rows(lane.cards.len(), expanded);
        let at = |y: f32| ((y - HEAD_H - CARD_GAP) / self.step()).max(0.0) as usize;
        let in_view = match ui {
            Some(ui) if ui.view.end <= 0.0 => 0..0,
            Some(ui) => {
                let last = (at(ui.view.end) + 1).min(shown);
                at(ui.view.start).min(last)..last
            }
            None => 0..shown,
        };
        let space = |cards: usize| {
            let h = cards as f32 * self.step();
            div().flex_none().h(px(h))
        };
        let (first, last) = (in_view.start, in_view.end);
        let cards = lane.cards[in_view].iter().enumerate();
        let cards = cards.map(|(j, card)| self.card_el((i, first + j), lane, card, st, ui, open));
        let new_row = ui.filter(|_| lane.new_row.is_some()).map(|ui| {
            let line = small(st)
                .flex_none()
                .h(px(ROW_H))
                .flex()
                .items_center()
                .px(px(CELL_PAD))
                .debug_selector(move || format!("lane-new-{i}"));
            let act = ui.act.clone();
            match &ui.naming {
                Some((at, input)) if *at == i => cell_input(line, input, act, p),
                _ => line
                    .child("+ New note")
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |d| d.text_color(fill(p.text)))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        act(TableAction::NewRow { lane: i }, window, cx);
                        cx.stop_propagation();
                    })
                    .into_any_element(),
            }
        });
        let el = div()
            .debug_selector(move || format!("lane-{i}"))
            .flex_none()
            .flex()
            .flex_col()
            .child(head)
            .child(div().flex_none().h(px(CARD_GAP)))
            .child(space(first))
            .children(cards)
            .child(space(shown - last))
            .children(new_row);
        let Some(ui) = ui else {
            return el;
        };
        let (from, value) = (ui.id, lane.value.clone());
        let (act, column, typed) = (ui.act.clone(), self.key.clone(), lane.value.clone());
        el.can_drop(move |drag, _, _| {
            let drag = drag.downcast_ref::<DraggedCard>();
            drag.is_some_and(|d| d.from == from && d.lane != value)
        })
        .drag_over::<DraggedCard>(move |style, _, _, _| style.bg(tint(p.text, 0.06)))
        .on_drop(move |drag: &DraggedCard, window, cx| {
            let action = TableAction::Move {
                path: drag.card.path.clone(),
                column: column.clone(),
                was: drag.card.value.clone(),
                typed: typed.clone(),
            };
            act(action, window, cx);
        })
    }

    fn card_el(
        &self,
        (i, j): (usize, usize),
        lane: &Lane,
        card: &Card,
        st: &BlockStyle,
        ui: Option<&TableUi>,
        open: &OpenRow,
    ) -> AnyElement {
        let p = st.p;
        let line = |text: &str| {
            div()
                .h(px(CARD_LINE))
                .line_height(px(CARD_LINE))
                .truncate()
                .child(one_line(text))
        };
        let (open, path) = (open.clone(), card.path.clone());
        let id = format!("rnote-card-{}-{i}-{j}", st.id);
        let el = div()
            .id(gpui_kit::SharedString::from(id))
            .debug_selector(move || format!("card-{i}-{j}"))
            .flex_none()
            .h(px(self.card_h))
            .mb(px(CARD_GAP))
            .px(px(CELL_PAD))
            .py(px(CARD_PAD - 1.0))
            .border_1()
            .border_color(fill(p.line))
            .cursor(CursorStyle::PointingHand)
            .hover(move |d| d.bg(tint(p.text, 0.04)))
            .text_color(fill(p.text))
            .child(line(&card.title))
            .when(!card.detail.is_empty(), |d| {
                d.child(line(&card.detail).text_color(fill(p.muted)))
            })
            // The block below would show its source.
            .on_mouse_down(MouseButton::Left, |_, _, cx: &mut App| {
                cx.stop_propagation()
            })
            .on_click(move |e, _, cx| open(path.clone(), e.modifiers().platform, cx));
        let Some(ui) = ui.filter(|_| card.moves) else {
            return el.into_any_element();
        };
        let dragged = DraggedCard {
            from: ui.id,
            lane: lane.value.clone(),
            card: card.clone(),
            p,
        };
        el.on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
            .into_any_element()
    }
}
