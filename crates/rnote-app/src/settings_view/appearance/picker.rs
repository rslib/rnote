//! A small color picker: a field for saturation and brightness over a bar for the hue.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Window, div, hsla,
    linear_color_stop, linear_gradient, px, relative,
};

use super::drag::{Drag, Pick, drag_area};
use crate::fonts;
use crate::theme::{Color, Look, fill};

pub const PICKER_W: f32 = 224.0;
const PAD: f32 = 10.0;
const FIELD_H: f32 = 132.0;
const BAR_H: f32 = 14.0;
const KNOB: f32 = 14.0;
/// About what the picker takes, with its edges.
pub const HEIGHT: f32 = FIELD_H + BAR_H + 64.0;
/// How far an arrow key goes, alone and with Shift.
const STEPS: (f32, f32) = (0.01, 0.1);

/// Hue, saturation and brightness, each from 0 to 1. A gray keeps the hue it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}

impl Hsv {
    fn new(color: Color) -> Self {
        let part = |shift: u32| ((color.0 >> shift) & 0xFF) as f32 / 255.;
        let (r, g, b) = (part(16), part(8), part(0));
        let v = r.max(g).max(b);
        let range = v - r.min(g).min(b);
        let h = if range == 0. {
            0.
        } else if v == r {
            ((g - b) / range).rem_euclid(6.)
        } else if v == g {
            (b - r) / range + 2.
        } else {
            (r - g) / range + 4.
        };
        let s = if v == 0. { 0. } else { range / v };
        Self { h: h / 6., s, v }
    }

    fn color(self) -> Color {
        let part = |n: f32| {
            let k = (n + self.h * 6.).rem_euclid(6.);
            let x = self.v - self.v * self.s * k.min(4. - k).clamp(0., 1.);
            (x * 255.).round() as u32
        };
        Color(part(5.) << 16 | part(3.) << 8 | part(1.))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Area {
    Field,
    Hue,
}

pub struct Picker {
    at: Hsv,
    /// The color from before the move that goes on now.
    before: Option<Hsv>,
    dragging: Option<Area>,
    field: FocusHandle,
    hue: FocusHandle,
}

impl EventEmitter<Pick<Color>> for Picker {}

impl Focusable for Picker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.field.clone()
    }
}

impl Picker {
    pub fn new(color: Color, cx: &mut Context<Self>) -> Self {
        Self {
            at: Hsv::new(color),
            before: None,
            dragging: None,
            field: cx.focus_handle(),
            hue: cx.focus_handle(),
        }
    }

    /// Goes to the other of the two controls.
    pub fn next(&self, window: &mut Window, cx: &mut App) {
        let next = match self.hue.is_focused(window) {
            true => &self.field,
            false => &self.hue,
        };
        window.focus(next, cx);
    }

    fn go_to(&mut self, to: Hsv, cx: &mut Context<Self>) {
        if to == self.at {
            return;
        }
        self.before.get_or_insert(self.at);
        self.at = to;
        cx.emit(Pick::Try(to.color()));
        cx.notify();
    }

    /// The user let go.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        self.dragging = None;
        if let Some(before) = self.before.take() {
            cx.emit(match before.color() == self.at.color() {
                true => Pick::Leave,
                false => Pick::Take(self.at.color()),
            });
        }
        cx.notify();
    }

    /// Puts back the color from before the move.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.dragging = None;
        if let Some(before) = self.before.take() {
            self.at = before;
            cx.emit(Pick::Leave);
        }
        cx.notify();
    }

    fn on_drag(&mut self, area: Area, drag: Drag, window: &mut Window, cx: &mut Context<Self>) {
        let Drag::To(at) = drag else {
            return self.release(cx);
        };
        if self.dragging != Some(area) {
            self.dragging = Some(area);
            let focus = match area {
                Area::Field => &self.field,
                Area::Hue => &self.hue,
            };
            window.focus(focus, cx);
            cx.notify();
        }
        let to = match area {
            Area::Field => Hsv {
                s: at.x,
                v: 1. - at.y,
                ..self.at
            },
            Area::Hue => Hsv { h: at.x, ..self.at },
        };
        self.go_to(to, cx);
    }

    /// True when the key moves the focused control.
    pub fn on_key(&mut self, ev: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let by = match ev.keystroke.modifiers.shift {
            true => STEPS.1,
            false => STEPS.0,
        };
        let (x, y) = match ev.keystroke.key.as_str() {
            "left" => (-by, 0.),
            "right" => (by, 0.),
            "up" => (0., by),
            "down" => (0., -by),
            _ => return false,
        };
        let move_by = |from: f32, by: f32| (from + by).clamp(0., 1.);
        let to = match self.hue.is_focused(window) {
            true => Hsv {
                h: move_by(self.at.h, x + y),
                ..self.at
            },
            false => Hsv {
                s: move_by(self.at.s, x),
                v: move_by(self.at.v, y),
                ..self.at
            },
        };
        self.go_to(to, cx);
        true
    }
}

/// A round mark at a place of its parent, which `room` insets by half of it.
fn knob(x: f32, y: f32, color: Color, ring: Color) -> Div {
    div().absolute().inset_0().pr(px(KNOB)).pb(px(KNOB)).child(
        div().relative().size_full().child(
            div()
                .absolute()
                .left(relative(x))
                .top(relative(y))
                .size(px(KNOB))
                .rounded_full()
                .border_2()
                .border_color(fill(Color(0xFF_FFFF)))
                .bg(fill(color))
                .shadow_sm()
                .child(
                    div()
                        .absolute()
                        .inset(px(-3.))
                        .rounded_full()
                        .border_1()
                        .border_color(fill(ring)),
                ),
        ),
    )
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().skin();
        let color = self.at.color();
        let pure = Hsv {
            s: 1.,
            v: 1.,
            ..self.at
        };
        let corner = px(p.sizes.corner(6.));
        let ring = |focus: &FocusHandle| match focus.is_focused(window) {
            true => p.text,
            false => p.muted,
        };
        let (field_ring, hue_ring) = (ring(&self.field), ring(&self.hue));
        let clear = |l: f32| hsla(0., 0., l, 0.);
        let shade = |angle: f32, l: f32| {
            let full = linear_color_stop(hsla(0., 0., l, 1.), 0.);
            let ground = linear_gradient(angle, full, linear_color_stop(clear(l), 1.));
            div().absolute().inset_0().rounded(corner).bg(ground)
        };
        let field = div()
            .debug_selector(|| "picker-field".into())
            .track_focus(&self.field)
            .relative()
            .h(px(FIELD_H))
            .rounded(corner)
            .bg(fill(pure.color()))
            .child(shade(90., 1.))
            .child(shade(0., 0.))
            .child(knob(self.at.s, 1. - self.at.v, color, field_ring))
            .child(drag_area(
                px(KNOB / 2.),
                |p: &Self| p.dragging == Some(Area::Field),
                cx,
                |this, drag, window, cx| this.on_drag(Area::Field, drag, window, cx),
            ));
        let parts = (0..6).map(|i| {
            let hue = |i: i32| hsla(i as f32 / 6., 1., 0.5, 1.);
            let (from, to) = (hue(i), hue(i + 1));
            div()
                .flex_1()
                .h_full()
                .when(i == 0, |d| d.rounded_l_full())
                .when(i == 5, |d| d.rounded_r_full())
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(from, 0.),
                    linear_color_stop(to, 1.),
                ))
        });
        let hue = div()
            .debug_selector(|| "picker-hue".into())
            .track_focus(&self.hue)
            .relative()
            .h(px(BAR_H))
            .child(div().flex().size_full().children(parts))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(knob(self.at.h, 0., pure.color(), hue_ring)),
            )
            .child(drag_area(
                px(KNOB / 2.),
                |p: &Self| p.dragging == Some(Area::Hue),
                cx,
                |this, drag, window, cx| this.on_drag(Area::Hue, drag, window, cx),
            ));
        v_flex()
            .debug_selector(|| "picker".into())
            .on_key_up(cx.listener(|this, _, _, cx| {
                if this.dragging.is_none() {
                    this.release(cx);
                }
            }))
            .w(px(PICKER_W))
            .p(px(PAD))
            .gap(px(PAD))
            .rounded(px(p.sizes.corner(9.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.page))
            .shadow_md()
            .occlude()
            .child(field)
            .child(hue)
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(20.))
                            .rounded(px(p.sizes.corner(5.)))
                            .border_1()
                            .border_color(fill(p.line))
                            .bg(fill(color)),
                    )
                    .child(
                        div()
                            .font_family(fonts::MONO)
                            .text_size(px(p.sizes.ui(12.)))
                            .child(color.hex()),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_color_comes_back_from_its_hue() {
        for color in [
            0x000000, 0xFFFFFF, 0x808080, 0xFF0000, 0x00FF00, 0x0000FF, 0xD64545, 0x1B6CA8,
            0x2F7D4F, 0xE8A935, 0xC39BD8, 0x010203,
        ] {
            assert_eq!(Hsv::new(Color(color)).color(), Color(color), "{color:06x}");
        }
        let gray = Hsv {
            h: 0.6,
            s: 0.,
            v: 0.5,
        };
        assert_eq!(gray.color(), Color(0x80_8080));
    }
}
