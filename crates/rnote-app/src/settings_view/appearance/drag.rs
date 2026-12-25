//! A press on a control and the moves after it, also past the edges of the control.

use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Window, canvas,
};

/// What a control says while the user looks for a value.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick<T> {
    /// Only the sample shows it.
    Try(T),
    /// The user let go, so it is written.
    Take(T),
    /// The value from before is back.
    Leave,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    /// The place in the control, each from 0 to 1. A press gives it too.
    To(Point<f32>),
    End,
}

/// Covers its parent and tells `run` about the left button. `inset` is how far the ends of the
/// values are from the edges.
pub fn drag_area<V: 'static>(
    inset: Pixels,
    is_dragging: fn(&V) -> bool,
    cx: &mut Context<V>,
    run: fn(&mut V, Drag, &mut Window, &mut Context<V>),
) -> impl IntoElement {
    let place = move |bounds: Bounds<Pixels>, at: Point<Pixels>| {
        let part = |at: Pixels, start: Pixels, len: Pixels| {
            let len = (len - inset * 2.).as_f32().max(1.);
            ((at - start - inset).as_f32() / len).clamp(0., 1.)
        };
        Drag::To(Point {
            x: part(at.x, bounds.origin.x, bounds.size.width),
            y: part(at.y, bounds.origin.y, bounds.size.height),
        })
    };
    let view = cx.entity().downgrade();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let me = view.clone();
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                let is_mine = phase == DispatchPhase::Bubble
                    && ev.button == MouseButton::Left
                    && hitbox.is_hovered(window);
                if is_mine {
                    let at = place(bounds, ev.position);
                    me.update(cx, |this, cx| run(this, at, window, cx)).ok();
                }
            });
            // Always there, as a fast click can end before the next frame.
            let me = view.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    let to = match ev.pressed_button {
                        Some(MouseButton::Left) => place(bounds, ev.position),
                        // The release was outside of the window.
                        _ => Drag::End,
                    };
                    me.update(cx, |this, cx| {
                        if is_dragging(this) {
                            run(this, to, window, cx);
                        }
                    })
                    .ok();
                }
            });
            let me = view.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                    me.update(cx, |this, cx| {
                        if is_dragging(this) {
                            run(this, Drag::End, window, cx);
                        }
                    })
                    .ok();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}
