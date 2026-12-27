//! What a flamegraph of two runs has more than one of one run.

use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, Entity, FontWeight, HoverListenerMode, MouseButton, Stateful, Window, div,
    px, relative,
};
use rnote_core::plot::flame::{Change, FLAME_FOOT, FLAME_HEAD, FLAME_ROW, Run, Versus};

use super::full::Column;
use super::{FlamePlot, WHOLE};
use crate::editor::canvas::plot_look;
use crate::editor::custom_blocks::{EditSource, Press};
use crate::settings_view::{Tones, segment, segments};
use crate::theme::{Color, Skin, fill, tint};

/// The width of a tip with the bars of two runs.
pub(super) const CHANGE_W: f32 = 230.0;

impl FlamePlot {
    pub(super) fn show_as(&mut self, versus: Versus) {
        let old = self.tree.clone();
        if !old.compares() || old.versus() == versus {
            return;
        }
        let tree = Rc::new(old.seen_as(versus));
        let on = self.picked.filter(|i| old.is_range(*i, self.range));
        let [from, to] = match on {
            _ if self.range == WHOLE => WHOLE,
            Some(i) => tree.range(tree.seen(i)),
            None => tree.follow(&old, self.range),
        };
        if let Some(full) = &mut self.full {
            full.see_as(&tree);
        }
        self.tree = tree;
        self.drag = None;
        self.set_range(from, to - from);
        // This run can have fewer rows here than the other one.
        let rows = self.tree.rows_in(self.range) as f32 * FLAME_ROW;
        let over = (rows - self.size[1] + FLAME_FOOT).max(0.0);
        self.set_top(self.top.min(over));
        self.search();
        self.refresh_functions();
    }

    pub(super) fn show_run(&mut self, run: Run) {
        let versus = self.tree.versus();
        self.show_as(Versus { run, ..versus });
    }

    pub(super) fn flip_run(&mut self) {
        self.show_run(match self.tree.versus().run {
            Run::Before => Run::After,
            Run::After => Run::Before,
        });
    }

    /// Shows the other run when this one does not have box `i`.
    pub(super) fn show_run_of(&mut self, i: u32) {
        if self.tree.compares() && self.tree.seen(i) != i {
            self.flip_run();
        }
    }

    /// The switch between what is an amount and what is a part of its run.
    pub(super) fn units_el(&self, p: Skin, tones: Tones, cx: &mut Context<Self>) -> Div {
        let now = self.tree.versus();
        let both = [("Amount", false), ("Share", true)].map(|(name, by_share)| {
            segment(
                name,
                move || format!("flame-{name}"),
                now.by_share == by_share,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let versus = this.tree.versus();
                this.show_as(Versus { by_share, ..versus });
                cx.notify();
            }))
        });
        segments(p, tones).occlude().children(both)
    }

    /// The switch between a function and all that it calls.
    pub(super) fn totals_el(&self, p: Skin, tones: Tones, cx: &mut Context<Self>) -> Div {
        let now = self.full.as_ref().is_some_and(|f| f.of_total);
        let both = [("Own", false), ("Total", true)].map(|(name, of_total)| {
            segment(name, move || format!("flame-{name}"), now == of_total, p).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(full) = &mut this.full {
                        full.of_total = of_total;
                    }
                    this.refresh_functions();
                    this.show_chosen();
                    cx.notify();
                }),
            )
        });
        segments(p, tones).occlude().children(both)
    }

    /// The columns of the list that this plot has.
    pub(super) fn columns(&self) -> &'static [(&'static str, Column, f32)] {
        match self.tree.compares() {
            true => &[
                ("Before", Column::Before, 82.),
                ("After", Column::After, 82.),
                ("Change", Column::Change, 100.),
            ],
            false => &[("Own", Column::Own, 104.), ("Total", Column::Total, 104.)],
        }
    }
}

/// Red for more and blue for less, dark or light enough to read.
pub(super) fn change_ink(change: &Change, p: Skin) -> Color {
    if change.is_same() {
        return p.muted;
    }
    let series = plot_look(p).series;
    let end = if change.delta() < 0.0 {
        series.first()
    } else {
        series.last()
    };
    end.map_or(p.text, |c| Color(*c).over(p.text, 78))
}

/// A bar for each run, and how much it changed.
pub(super) fn change_el(change: &Change, unit: &str, p: Skin) -> Div {
    let most = change.before.max(change.after);
    let row = |name: &'static str, v: f64, color: Color| {
        let part = if most > 0.0 { v / most } else { 0.0 };
        h_flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .w(px(42.))
                    .text_color(fill(p.muted))
                    .child(name),
            )
            .child(
                div().flex_1().min_w(px(40.)).child(
                    div()
                        .h(px(6.))
                        .min_w(px(1.))
                        .w(relative(part as f32))
                        .rounded(px(p.sizes.corner(2.)))
                        .bg(fill(color)),
                ),
            )
            .child(div().flex_none().child(change.text(v)))
    };
    let words = match (change.is_same(), change.ratio()) {
        (true, _) => "No change".into(),
        (_, ratio) => {
            let unit = if change.is_share() { "" } else { unit };
            let text = format!("{} {unit}", change.delta_text());
            match ratio.is_empty() {
                true => text.trim_end().into(),
                false => format!("{} ({ratio})", text.trim_end()),
            }
        }
    };
    v_flex()
        .gap(px(3.))
        .child(row("Before", change.before, p.muted))
        .child(row("After", change.after, p.text))
        .child(
            div()
                .debug_selector(|| "flame-change".into())
                .font_weight(FontWeight::MEDIUM)
                .text_color(fill(change_ink(change, p)))
                .child(words),
        )
}

/// A small word after the name of a function that only one run has.
pub(super) fn tag_el(change: &Change, p: Skin) -> Option<Div> {
    let word = match (change.is_new(), change.is_gone()) {
        (true, _) => "new",
        (_, true) => "gone",
        _ => return None,
    };
    let color = change_ink(change, p);
    Some(
        div()
            .flex_none()
            .ml(px(6.))
            .px(px(4.))
            .rounded(px(p.sizes.corner(4.)))
            .border_1()
            .border_color(tint(color, 0.6))
            .text_size(px(p.sizes.ui(10.5)))
            .text_color(fill(color))
            .child(word),
    )
}

/// The switch of the runs and what they add up to, over the boxes. `edit` is what a press beside
/// the buttons does, and if the plot is on a board.
pub(super) fn head_el(
    this: &Entity<FlamePlot>,
    edit: Option<(EditSource, bool)>,
    zoom: f32,
    p: Skin,
    dark: bool,
    cx: &App,
) -> Option<Stateful<Div>> {
    let v = this.read(cx);
    let (sum, change) = v.tree.sums()?;
    let by_share = v.tree.versus().by_share;
    // The keys of a board stay with the board.
    let is_board = edit.as_ref().is_some_and(|(_, is_board)| *is_board);
    let focus = (!is_board).then(|| v.focus.clone());
    let run = v.tree.versus().run;
    let tones = Tones::new(p, dark);
    let z = move |v: f32| px(v * zoom);
    let button = |id: &'static str, to: Run| {
        let (view, focus) = (this.clone(), focus.clone());
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_none()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                view.update(cx, |v, _| v.show_run(to));
                if let Some(focus) = &focus {
                    window.focus(focus, cx);
                }
                window.refresh();
            })
    };
    let runs = [
        ("Before", "flame-before", Run::Before),
        ("After", "flame-after", Run::After),
    ];
    let runs = runs.map(|(name, id, to)| {
        let on = to == run;
        button(id, to)
            .px(z(10.))
            .h(z(21.))
            .flex()
            .items_center()
            .rounded(z(p.sizes.corner(5.)))
            .text_color(fill(if on { p.text } else { p.muted }))
            .when(on, |d| d.bg(fill(p.page)))
            .hover(move |d| d.text_color(fill(p.text)))
            .child(name)
    });
    let runs = h_flex()
        .flex_none()
        .p(z(2.))
        .rounded(z(p.sizes.corner(7.)))
        .bg(fill(tones.on))
        .children(runs);
    // What only the other run has is not in the widths of this one.
    let [new, gone] = v.tree.new_and_gone();
    let (hidden, word, other) = match run {
        Run::After => (gone, "gone", Run::Before),
        Run::Before => (new, "new", Run::After),
    };
    let hidden = (hidden > 0).then(|| {
        button("flame-hidden", other)
            .underline()
            .text_color(fill(p.muted))
            .hover(move |d| d.text_color(fill(p.text)))
            .child(format!("{hidden} {word}"))
    });
    let ratio_text = match change.ratio() {
        same if same.is_empty() => "about the same".into(),
        ratio => ratio,
    };
    let over = this.clone();
    let head = h_flex()
        .id("flame-head")
        .debug_selector(|| "flame-head".into())
        .flex_none()
        .w_full()
        .h(z(FLAME_HEAD))
        .overflow_hidden()
        .whitespace_nowrap()
        .gap(z(12.))
        .text_size(z(p.sizes.ui(12.)))
        .text_color(fill(p.text))
        .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
        .on_hover(move |is_over, window, cx| {
            over.update(cx, |v, _| v.over[2] = *is_over);
            window.refresh();
        })
        .child(runs)
        // The buttons can cover the end, so what a click is for comes first.
        .children(hidden)
        .child(div().flex_none().child(sum))
        .when(!by_share, |d| {
            let ratio = div().flex_none().font_weight(FontWeight::MEDIUM);
            d.child(
                ratio
                    .text_color(fill(change_ink(&change, p)))
                    .child(ratio_text),
            )
        });
    Some(match edit {
        Some((edit, _)) => head.on_mouse_down(
            MouseButton::Left,
            move |_, window: &mut Window, cx: &mut App| {
                edit(Press::Source, window, cx);
                cx.stop_propagation();
            },
        ),
        None => head,
    })
}
