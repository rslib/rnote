//! A slider with its number.

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Subscription, Window, div,
    px, relative,
};
use rnote_client::script::theme::{Kind, Part, SizeName};

use super::drag::{Drag, Pick, drag_area};
use crate::theme::{Color, Look, fill};

const TRACK_W: f32 = 150.0;
const TRACK_H: f32 = 4.0;
const KNOB: f32 = 14.0;
const HIT_H: f32 = 28.0;
const NUMBER_W: f32 = 44.0;
/// Shift with an arrow key moves this many steps.
const BIG: f32 = 5.0;

pub struct Slider {
    id: &'static str,
    min: f32,
    max: f32,
    step: f32,
    unit: &'static str,
    value: f32,
    /// The value from before the move that goes on now.
    before: Option<f32>,
    dragging: bool,
    focus: FocusHandle,
    _blur: Subscription,
}

impl EventEmitter<Pick<f32>> for Slider {}

impl Focusable for Slider {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Slider {
    pub fn new(name: SizeName, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let setting = Part::Size(name).setting();
        let Kind::Size {
            min,
            max,
            default,
            step,
            unit,
            ..
        } = setting.kind
        else {
            unreachable!("a size is a size in the table");
        };
        let focus = cx.focus_handle().tab_stop(true);
        Self {
            id: setting.name,
            min,
            max,
            step,
            unit,
            value: default,
            before: None,
            dragging: false,
            _blur: cx.on_blur(&focus, window, |this, _, cx| this.release(cx)),
            focus,
        }
    }

    /// Shows the value of the config, unless the user moves the slider now.
    pub fn show(&mut self, value: f32, cx: &mut Context<Self>) {
        if self.before.is_none() && self.value != value {
            self.value = value;
            cx.notify();
        }
    }

    pub fn is_moving(&self) -> bool {
        self.before.is_some()
    }

    /// The number of steps from the start to `value`, to the next whole one.
    fn steps(&self, value: f32) -> f32 {
        ((value - self.min) / self.step).round()
    }

    fn go_to(&mut self, steps: f32, cx: &mut Context<Self>) {
        let last = self.steps(self.max);
        let value = self.min + steps.clamp(0., last) * self.step;
        // Steps of 0.05 leave a rest far behind the comma.
        let value = (value * 100.).round() / 100.;
        if value != self.value {
            self.before.get_or_insert(self.value);
            self.value = value;
            cx.emit(Pick::Try(value));
            cx.notify();
        }
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        self.dragging = false;
        if let Some(before) = self.before.take() {
            cx.emit(match before == self.value {
                true => Pick::Leave,
                false => Pick::Take(self.value),
            });
        }
        cx.notify();
    }

    /// Puts back the value from before the move.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.dragging = false;
        if let Some(before) = self.before.take() {
            self.value = before;
            cx.emit(Pick::Leave);
        }
        cx.notify();
    }

    fn on_drag(&mut self, drag: Drag, window: &mut Window, cx: &mut Context<Self>) {
        match drag {
            Drag::To(at) => {
                if !self.dragging {
                    self.dragging = true;
                    window.focus(&self.focus, cx);
                    cx.notify();
                }
                self.go_to((at.x * self.steps(self.max)).round(), cx);
            }
            Drag::End => self.release(cx),
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let mods = ev.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        let by = if mods.shift { BIG } else { 1. };
        let now = self.steps(self.value);
        let steps = match ev.keystroke.key.as_str() {
            "left" => now - by,
            "right" => now + by,
            "home" => 0.,
            "end" => f32::INFINITY,
            _ => return,
        };
        self.go_to(steps, cx);
        cx.stop_propagation();
    }
}

impl Render for Slider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().skin();
        let part = ((self.value - self.min) / (self.max - self.min)).clamp(0., 1.);
        let id = self.id;
        let shows_focus = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let track = div()
            .relative()
            .w_full()
            .h(px(TRACK_H))
            .rounded_full()
            .bg(fill(p.line))
            .child(
                div()
                    .h_full()
                    .w(relative(part))
                    .rounded_full()
                    .bg(fill(p.accent)),
            );
        let knob = div()
            .absolute()
            .top(px((HIT_H - KNOB) / 2.))
            .left(px((TRACK_W - KNOB) * part))
            .size(px(KNOB))
            .rounded_full()
            .border_1()
            .border_color(fill(if shows_focus { p.text } else { p.line }))
            .bg(fill(Color(0xFF_FFFF)))
            .shadow_sm();
        let number = match self.unit {
            "" => self.value.to_string(),
            unit => format!("{} {unit}", self.value),
        };
        div()
            .id(id)
            .debug_selector(move || format!("slider-{id}"))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(|this, _, _, cx| {
                if !this.dragging {
                    this.release(cx);
                }
            }))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .debug_selector(move || format!("track-{id}"))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(px(TRACK_W))
                    .h(px(HIT_H))
                    .cursor_pointer()
                    .child(track)
                    .child(knob)
                    .child(drag_area(
                        px(KNOB / 2.),
                        |s: &Self| s.dragging,
                        cx,
                        Self::on_drag,
                    )),
            )
            .child(
                div()
                    .w(px(NUMBER_W))
                    .text_right()
                    .text_color(fill(p.muted))
                    .child(number),
            )
    }
}
