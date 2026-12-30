//! A slider with its number.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Subscription, Window, div,
    px, relative,
};
use rnote_client::script::theme::{Kind, Part, SizeName, SkinPart};

use super::drag::{Drag, Pick, drag_area};
use crate::dress::Dress;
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
    /// The step after `max` is the whole pane.
    has_full: bool,
    value: f32,
    /// The value from before the move that goes on now.
    before: Option<f32>,
    dragging: bool,
    /// No skin changes how it looks.
    is_plain: Rc<Cell<bool>>,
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
    pub fn new(
        name: SizeName,
        is_plain: Rc<Cell<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            has_full: name == SizeName::LineWidth,
            value: default,
            before: None,
            dragging: false,
            is_plain,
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
        ((value - self.min) / self.step).round().min(self.last())
    }

    /// The number of steps to the end.
    fn last(&self) -> f32 {
        ((self.max - self.min) / self.step).round() + f32::from(u8::from(self.has_full))
    }

    fn go_to(&mut self, steps: f32, cx: &mut Context<Self>) {
        let steps = steps.clamp(0., self.last());
        let value = match self.has_full && steps == self.last() {
            true => f32::INFINITY,
            false => self.min + steps * self.step,
        };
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
                self.go_to((at.x * self.last()).round(), cx);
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
        let part = (self.steps(self.value) / self.last()).clamp(0., 1.);
        let id = self.id;
        let dress = |part| match self.is_plain.get() {
            true => Dress::none(part, cx),
            false => Dress::new(part, cx),
        };
        let line = dress(SkinPart::ControlSlider);
        let grip = dress(SkinPart::ControlKnob);
        let (knob_w, knob_h) = (grip.style().width, grip.style().height);
        let (knob_w, knob_h) = (knob_w.unwrap_or(KNOB), knob_h.unwrap_or(KNOB));
        let done = line.style().plain.color.map_or(p.accent, |ink| p.ink(ink));
        let own = &line.style().plain;
        let has_line = own.border.is_some() && own.sides.is_none();
        let hit_h = HIT_H.max(knob_h);
        let shows_focus = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let track = div()
            .relative()
            .w_full()
            .h(px(TRACK_H))
            .when(has_line, |d| d.border_1())
            .rounded_full()
            .bg(fill(p.line))
            .map(|d| line.again_plain(d))
            .child(
                div()
                    .h_full()
                    .w(relative(part))
                    .rounded_full()
                    .map(|d| line.corners(d))
                    .bg(fill(done)),
            );
        let knob = div()
            .absolute()
            .top(px((hit_h - knob_h) / 2.))
            .left(px((TRACK_W - knob_w) * part))
            .w(px(knob_w))
            .h(px(knob_h))
            .rounded_full()
            .border_1()
            .border_color(fill(if shows_focus { p.text } else { p.line }))
            .bg(fill(Color(0xFF_FFFF)))
            .map(|d| grip.again_plain(d))
            .when(shows_focus, |d| grip.ring(d))
            .shadow_sm();
        let number = match self.unit {
            _ if self.value.is_infinite() => "Full".into(),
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
                    .h(px(hit_h))
                    .cursor_pointer()
                    .child(track)
                    .child(knob)
                    .child(drag_area(
                        px(knob_w / 2.),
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
