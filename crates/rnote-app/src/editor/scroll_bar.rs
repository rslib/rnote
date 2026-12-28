//! The part of a scroll bar that moves, for a skin that draws the rest.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Entity, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, canvas,
    div, point, px, size,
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
    let round = px(style.look.corner().unwrap_or(0.0));
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let measured = bounds.clone();
    let thumb = canvas(
        move |b, _, _| measured.set(b),
        move |b, (), window, _| {
            if shown < 1.0 {
                let (top, height) = thumb_in(b.size.height.as_f32(), above, shown);
                let origin = b.origin + point(px(0.0), px(top));
                let thumb = Bounds::new(origin, size(b.size.width, px(height)));
                window.paint_quad(gpui_kit::fill(thumb, fill(color)).corner_radii(round));
            }
        },
    );
    let go = {
        let editor = editor.clone();
        move |y: Pixels, cx: &mut App| {
            let b = bounds.get();
            let track = b.size.height.as_f32();
            let (_, height) = thumb_in(track, above, shown);
            // The pointer holds the middle of the thumb.
            let part = ((y - b.top()).as_f32() - height / 2.0) / (track - height).max(1.0);
            editor.update(cx, |ed, cx| ed.scroll_to_part(part * (1.0 - shown), cx));
        }
    };
    let drag = go.clone();
    let (pressed, moved, left, left_out) = (editor.clone(), editor.clone(), editor.clone(), editor);
    div()
        .size_full()
        .relative()
        .child(thumb.size_full())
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
                    pressed.update(cx, |ed, _| ed.holds_bar = true);
                    go(e.position.y, cx);
                })
                .on_mouse_move(move |e: &MouseMoveEvent, _, cx| {
                    // A drag that began in the text only passes over the bar.
                    if e.dragging() && moved.read(cx).holds_bar {
                        drag(e.position.y, cx);
                    }
                })
                .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                    left.update(cx, |ed, _| ed.holds_bar = false);
                })
                .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                    left_out.update(cx, |ed, _| ed.holds_bar = false);
                }),
        )
        .into_any_element()
}

/// The top and the height of the thumb in a bar of `track` px.
fn thumb_in(track: f32, above: f32, shown: f32) -> (f32, f32) {
    let height = (track * shown).max(LEAST).min(track);
    let part = above / (1.0 - shown).max(f32::EPSILON);
    ((track - height) * part.clamp(0.0, 1.0), height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_stays_in_its_bar() {
        assert_eq!(thumb_in(400.0, 0.25, 0.5), (100.0, 200.0));
        assert_eq!(thumb_in(400.0, 0.99, 0.01), (376.0, 24.0));
        assert_eq!(thumb_in(10.0, 0.5, 0.01).1, 10.0);
    }
}
