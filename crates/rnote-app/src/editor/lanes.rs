//! The board of a query: its rows as cards, in one lane for each value of a property.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, CursorStyle, EntityId, MouseButton, Render, Window, div, px,
};
use rnote_core::{
    LaneSpec, NewRow, PREVIEW_COLUMN, QueryFilter, QueryNote, QuerySpec, is_property_column,
    new_row, query_matches,
};

use super::custom_blocks::{
    BlockContext, BlockStyle, CELL_PAD, FOOT_H, HEAD_H, OpenRow, ROW_H, TableAction, TableUi,
    cell_input, foot_row, one_line, small,
};
use super::paging::{Page, foot_line, foot_text, grouped};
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
    /// What each lane shows of its cards.
    page: Page,
    /// The cards of all lanes and pages.
    total: usize,
    reading: bool,
}

#[derive(Debug)]
struct Lane {
    value: String,
    /// The cards of the page.
    cards: Vec<Card>,
    /// How many cards all pages have.
    len: usize,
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
    /// The board of `spec`, or why there is none.
    pub fn new(spec: &QuerySpec, by: &LaneSpec, ctx: &BlockContext) -> Result<Self, String> {
        // `type`, `size` and `modified` are properties of a note but not of a file.
        if !is_property_column(&by.key, false) {
            return Err(format!(
                "board: \"{}\" is not a property. Use one such as status.",
                by.key
            ));
        }
        let found = query_matches(spec, ctx.notes);
        let values: Vec<String> = found.iter().map(|note| note.cell(&by.key)).collect();
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let mut lanes = rnote_core::lanes(by, &values);
        // With `prop:stage=idea` and no note yet, a new note goes in the lane `idea`.
        if found.is_empty() && lanes[0].value.is_empty() {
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
        let has_detail = spec.columns.iter().skip(1).any(detail);
        let card = |note: &QueryNote| {
            let row = spec.row(note);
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
                path: note.path.clone(),
                title: title.unwrap_or(&note.path).clone(),
                detail: cells.collect::<Vec<_>>().join(" \u{b7} "),
                value: note.cell(&by.key),
                moves: is_property_column(&by.key, note.file.is_some()),
            }
        };
        let made = ctx.shown.row.as_ref().and_then(|path| {
            let mut lanes = lanes.iter();
            lanes.find_map(|lane| lane.rows.iter().position(|&i| found[i].path == *path))
        });
        let longest = lanes.iter().map(|lane| lane.rows.len()).max();
        let page = Page::new(
            &ctx.shown,
            made,
            spec.page_size(),
            longest.unwrap_or_default(),
        );
        let lanes = lanes.into_iter().map(|lane| Lane {
            cards: lane.rows[page.rows(lane.rows.len())]
                .iter()
                .map(|&i| card(found[i]))
                .collect(),
            len: lane.rows.len(),
            new_row: ctx
                .adds_notes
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
                    new_row(&spec, ctx.notes).map(Rc::new)
                })
                .flatten(),
            value: lane.value,
        });
        Ok(Self {
            key: by.key.clone(),
            lanes: lanes.collect(),
            card_h: 2.0 * CARD_PAD + CARD_LINE * if has_detail { 2.0 } else { 1.0 },
            page,
            total: found.len(),
            reading: ctx.reading,
        })
    }

    fn step(&self) -> f32 {
        self.card_h + CARD_GAP
    }

    /// Where the "New note" line of `lane` is, in px from the top of the block.
    fn new_row_span(&self, lane: &Lane) -> Range<f32> {
        let top = HEAD_H + CARD_GAP + lane.cards.len() as f32 * self.step();
        top..top + ROW_H
    }

    /// What the "New note" line of each lane makes, and where it is.
    pub fn new_rows(&self) -> Vec<Option<(Rc<NewRow>, Range<f32>)>> {
        let lanes = self.lanes.iter();
        lanes
            .map(|lane| Some((lane.new_row.clone()?, self.new_row_span(lane))))
            .collect()
    }

    fn lanes_height(&self) -> f32 {
        let ends = self.lanes.iter().map(|lane| {
            let line = self.new_row_span(lane);
            if lane.new_row.is_some() {
                line.end
            } else {
                line.start
            }
        });
        // An empty lane still has room for a drop.
        ends.fold(HEAD_H + CARD_GAP + self.step(), f32::max)
    }

    fn foot(&self) -> Option<String> {
        let count = self.page.is_long().then(|| {
            let (shown, total) = (self.page.range(), grouped(self.total));
            format!("{shown} of each lane, {total} cards")
        });
        foot_text(count, self.reading)
    }

    fn lane_name(&self, lane: &Lane) -> String {
        match lane.value.as_str() {
            "" => format!("No {}", self.key),
            value => one_line(value),
        }
    }

    /// The lanes as the columns of a table, and the line under it.
    pub fn as_table(&self) -> (Vec<String>, Vec<Vec<String>>, Option<String>) {
        let head = self
            .lanes
            .iter()
            .map(|lane| format!("{} ({})", self.lane_name(lane), lane.len));
        let longest = self.lanes.iter().map(|lane| lane.cards.len()).max();
        let text = |card: &Card| match card.detail.is_empty() {
            true => card.title.clone(),
            false => format!("{} \u{b7} {}", card.title, card.detail),
        };
        let row = |i: usize| {
            let cards = self.lanes.iter().map(|lane| lane.cards.get(i));
            cards.map(|c| c.map_or(String::new(), text)).collect()
        };
        let rows = (0..longest.unwrap_or_default()).map(row).collect();
        let is_cut = self.lanes.iter().any(|lane| lane.cards.len() < lane.len);
        (head.collect(), rows, self.foot().filter(|_| is_cut))
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    /// True when the note at `path` shows.
    pub fn has(&self, path: &str) -> bool {
        let mut cards = self.lanes.iter().flat_map(|lane| &lane.cards);
        cards.any(|card| card.path == path)
    }

    pub fn height(&self) -> f32 {
        self.lanes_height() + self.foot().map_or(0.0, |_| FOOT_H)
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
        st: &BlockStyle,
        ui: Option<TableUi>,
        open: OpenRow,
    ) -> AnyElement {
        let foot = self.foot().map(|text| match &ui {
            Some(ui) => foot_line(st, text, &self.page, &ui.act),
            None => foot_row(st, text),
        });
        let frame = frame
            .font_family(st.ui.clone())
            .text_size(px(st.p.sizes.small()));
        let n = self.lanes.len() as f32;
        let each = (f32::from(st.width) - LANE_GAP * (n - 1.0)) / n;
        let lane_w = each.max(LANE_MIN_W);
        let lanes = self
            .lanes
            .iter()
            .enumerate()
            .map(|(i, lane)| self.lane_el(i, lane, st, ui.as_ref(), &open).w(px(lane_w)));
        let strip = div()
            .id(("rnote-lanes", st.id))
            .flex()
            .gap(px(LANE_GAP))
            .h(px(self.lanes_height()))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .children(lanes);
        frame.child(strip).children(foot).into_any_element()
    }

    fn lane_el(
        &self,
        i: usize,
        lane: &Lane,
        st: &BlockStyle,
        ui: Option<&TableUi>,
        open: &OpenRow,
    ) -> gpui_kit::Div {
        let p = st.p;
        let name = self.lane_name(lane);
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
            .child(grouped(lane.len));
        let shown = lane.cards.len();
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
            .on_click(move |e, _, cx| {
                // A second click was meant for the "Next" that was here.
                if e.click_count() < 2 {
                    open(path.clone(), e.modifiers().secondary(cx), cx);
                }
            });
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
