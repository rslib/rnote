//! The part of a scroll bar that moves, for a skin that draws the rest.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, canvas,
    div, px, relative,
};
use rnote_client::script::theme::NodeStyle;

use super::EditorView;
use crate::theme::{Skin, fill};

/// The least height of the thumb.
const LEAST: f32 = 24.0;
/// How far from the thumb a click still counts, in px.
const REACH: f32 = 6.0;

/// The thumb of `editor`, as wide as its box. It takes the color and the corners of `style`.
pub fn scroll_bar(editor: Entity<EditorView>, style: &NodeStyle, p: Skin, cx: &App) -> AnyElement {
    let (above, shown) = editor.read(cx).shown_part();
    let color = style.look.color.map_or(p.muted, |ink| p.ink(ink));
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let measured = bounds.clone();
    let measure = canvas(move |b, _, _| measured.set(b), |_, (), _, _| {});
    let go = move |y: Pixels, cx: &mut App| {
        let b = bounds.get();
        let part = (y - b.top()).as_f32() / b.size.height.as_f32().max(1.0);
        // The pointer holds the middle of the thumb.
        editor.update(cx, |ed, cx| ed.scroll_to_part(part - shown / 2.0, cx));
    };
    let drag = go.clone();
    div()
        .size_full()
        .relative()
        .when(shown < 1.0, |d| {
            d.child(
                div()
                    .absolute()
                    .top(relative(above))
                    .left_0()
                    .w_full()
                    .h(relative(shown))
                    .min_h(px(LEAST))
                    .rounded(px(style.look.round.unwrap_or(0.0)))
                    .bg(fill(color)),
            )
        })
        .child(
            div()
                .id("skin-scroll")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(-REACH))
                .right(px(-REACH))
                .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    go(e.position.y, cx);
                })
                .on_mouse_move(move |e: &MouseMoveEvent, _, cx| {
                    if e.dragging() {
                        drag(e.position.y, cx);
                    }
                })
                .child(measure.size_full()),
        )
        .into_any_element()
}
