//! How the rows of the Appearance page look.

use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnchoredPositionMode, AnyElement, App, Bounds, Context, Div, Focusable, FontWeight,
    Point, SharedString, Stateful, Window, anchored, deferred, div, point, px, relative, size,
};
use rnote_client::script::theme::{
    BASES, Base, COLOR_COUNT, ColorName, FontName, LIST_LINES, Mode, Part,
};

use super::super::SettingsView;
use super::super::draw::{Cards, OPEN, press};
use super::super::rows::{Act, Item, Link};
use super::Popup;
use super::rows::{PartRow, PartValue, Side};
use crate::fonts;
use crate::style::MEDIUM;
use crate::theme::{Skin, fill, tint};

/// The page is wider than the others, as the sample needs the room.
pub const PAGE_W: f32 = 960.0;
const ROW_H: f32 = 44.0;
const BUTTON_H: f32 = 28.0;
const SWATCH: f32 = 26.0;
const HEX_W: f32 = 82.0;
const FONT_W: f32 = 168.0;
const TILE_W: f32 = 92.0;
const TILE_H: f32 = 50.0;
const OTHER_COLORS: usize = COLOR_COUNT - 4;

impl SettingsView {
    /// The sample over the rows. It stays while they scroll.
    pub(in super::super) fn sample(&self, width: f32, is_drawn: bool) -> Option<Div> {
        let controls = self.look.controls.as_ref()?;
        let shows = self.items.iter().any(Item::is_theme);
        shows.then(|| {
            h_flex()
                .flex_none()
                .w_full()
                .map(|d| match is_drawn {
                    true => d.pb(px(24.)),
                    false => d.justify_center().px(px(20.)).pt(px(16.)),
                })
                .child(
                    div()
                        .w_full()
                        .max_w(px(width))
                        .child(controls.sample.clone()),
                )
        })
    }

    pub(in super::super) fn theme_item(
        &self,
        i: usize,
        p: Skin,
        tones: &Cards,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        match &self.items[i] {
            Item::Head(title, side) => self.head(i, title, side, p, tones, cx),
            Item::Skins => self.skin_cards_el(i, p, window, cx),
            Item::SkinOption(row) => self.skin_option(row, p, tones, cx),
            Item::Themes(link) => self.themes(link.as_ref(), i, p, window, cx),
            Item::Part(row) => self.part(i, row, p, tones, cx),
            Item::More => self.more(i, p, tones, cx),
            Item::Share => self.share(i, p, tones, cx),
            _ => div(),
        }
    }

    fn head(
        &self,
        i: usize,
        title: &SharedString,
        side: &Side,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Div {
        let control = match side {
            Side::None => None,
            Side::Skins => {
                let link = quiet_button("open-skins", "Open skins folder", p);
                let link = press(link, cx, |this, _, cx| this.open_skins(cx));
                Some(link.into_any_element())
            }
            Side::Mode(Some(link)) => Some(self.link_el("mode", link, p, cx).into_any_element()),
            Side::Mode(None) => {
                let now = self.look.now.values.mode;
                let modes = [
                    ("System", "system", Mode::System),
                    ("Light", "light", Mode::Light),
                    ("Dark", "dark", Mode::Dark),
                ];
                let modes = modes.map(|(name, value, mode)| {
                    let id = move || format!("mode-{value}");
                    let button = tones.segment(name, id, mode == now, p);
                    press(button, cx, move |this, window, cx| {
                        this.pick_mode(value, window, cx);
                    })
                });
                Some(tones.segments(p).children(modes).into_any_element())
            }
            Side::Colors => {
                let sets = [("Light", "light", false), ("Dark", "dark", true)];
                let sets = sets.map(|(name, id, dark)| {
                    let is_on = dark == self.look.dark;
                    let button = tones.segment(name, move || format!("colors-{id}"), is_on, p);
                    press(button, cx, move |this, window, cx| {
                        this.show_mode(dark, window, cx);
                    })
                });
                Some(tones.segments(p).children(sets).into_any_element())
            }
            Side::Code => {
                let text = match self.look.code {
                    Some(_) => "Hide code",
                    None => "Show code",
                };
                let link = quiet_button("show-code", text, p);
                let link = press(link, cx, |this, window, cx| {
                    let code = this.shown_code();
                    this.look.code = this.look.code.is_none().then_some(code);
                    this.show(window, cx);
                });
                Some(link.into_any_element())
            }
        };
        if tones.has_title_in() {
            let side = control.map(|side| tones.title_ground(p).child(side));
            let row = h_flex().justify_between();
            return tones.title_in(row.child(tones.title_words(title, p)).children(side), p);
        }
        h_flex()
            .when(i > 0, |d| d.mt(px(20.)))
            .mb(px(8.))
            .min_h(px(if control.is_some() { BUTTON_H } else { 20. }))
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|d| tones.title.plain(d, p.text))
                    .child(title.clone()),
            )
            .children(control)
    }

    /// The built-in themes as small pages.
    fn themes(
        &self,
        link: Option<&Link>,
        i: usize,
        p: Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(controls) = &self.look.controls else {
            return div();
        };
        let tiles = BASES.iter().enumerate().map(|(at, base)| {
            let is_on = base == self.look.now.values.base();
            let handle = &controls.bases[at];
            let is_focused = handle.is_focused(window) && window.last_input_was_keyboard();
            let ring = match (is_on, is_focused) {
                (_, true) => p.text,
                (true, _) => p.accent,
                _ => p.line,
            };
            let tile = v_flex()
                .id(base.name)
                .debug_selector(move || format!("base-{}", base.name))
                .flex_1()
                .min_w(px(TILE_W))
                .mb(px(10.))
                .gap(px(5.))
                .child(
                    div()
                        // Both widths take the same room, so a tile does not move.
                        .p(px(if is_on || is_focused { 0. } else { 1. }))
                        .child(
                            self.tile(base, p)
                                .map(|d| match is_on || is_focused {
                                    true => d.h(px(TILE_H + 2.)).border_2(),
                                    false => d.h(px(TILE_H)).border_1(),
                                })
                                .border_color(fill(ring)),
                        ),
                )
                .child(
                    div()
                        .px(px(1.))
                        .text_size(px(p.sizes.ui(12.)))
                        .child(base.name),
                );
            match link {
                Some(_) => tile.opacity(0.6),
                None => press(tile.track_focus(handle), cx, move |this, window, cx| {
                    this.pick_base(at, window, cx);
                }),
            }
        });
        // Empty tiles keep the last row in the columns of the others.
        let fill_up = (0..3).map(|_| div().flex_1().min_w(px(TILE_W)));
        v_flex()
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x(px(10.))
                    .mb(px(-10.))
                    .children(tiles)
                    .children(fill_up),
            )
            .children(link.map(|link| {
                h_flex().child(
                    self.link_el("base", link, p, cx)
                        .track_focus(&self.handles[i]),
                )
            }))
    }

    fn tile(&self, base: &Base, p: Skin) -> Div {
        let [page, text, accent] = base.main(self.look.dark);
        let line = |width: f32, color| div().h(px(4.)).w(relative(width)).rounded(px(2.)).bg(color);
        h_flex()
            .items_stretch()
            .rounded(px(p.sizes.corner(7.)))
            .overflow_hidden()
            .bg(fill(page))
            .child(
                div()
                    .w(relative(0.26))
                    .h_full()
                    .border_r_1()
                    .border_color(tint(text, 0.12)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .px(px(8.))
                    .py(px(9.))
                    .gap(px(5.))
                    .child(line(0.8, fill(text)))
                    .child(line(0.6, tint(text, 0.4)))
                    .child(line(0.3, fill(accent))),
            )
    }

    /// The box of a row in a card.
    pub(super) fn card(
        &self,
        id: impl FnOnce() -> String + 'static,
        first: bool,
        last: bool,
        p: Skin,
        tones: &Cards,
    ) -> Div {
        h_flex()
            .debug_selector(id)
            .w_full()
            .min_h(px(tones.height(ROW_H)))
            .px(px(12.))
            .py(px(4.))
            .gap(px(12.))
            .map(|d| tones.row(d, first, last, p))
            .map(|d| tones.hover(d))
    }

    fn words(&self, row: &PartRow, p: Skin) -> Div {
        let small = div()
            .min_w_0()
            .text_size(px(p.sizes.ui(12.)))
            .line_height(relative(1.25));
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(7.))
            .when(row.is_own, |d| {
                d.child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(fill(p.accent)),
                )
            })
            .child(div().flex_none().child(row.name))
            .child(match row.problem {
                Some(problem) => small.text_color(fill(p.error)).child(problem),
                None => small.truncate().text_color(fill(p.muted)).child(row.help),
            })
    }

    fn part(&self, i: usize, row: &PartRow, p: Skin, tones: &Cards, cx: &mut Context<Self>) -> Div {
        let id = row.part.setting().name;
        let is_marked =
            matches!(row.part, Part::Color { name, .. } if self.look.marked == Some(name));
        let card = self
            .card(move || format!("part-{id}"), row.first, row.last, p, tones)
            .when(is_marked, |d| d.bg(fill(tones.on)))
            .child(self.words(row, p));
        if let Some(link) = &row.link {
            let link = self.link_el(id, link, p, cx);
            return card.child(link.track_focus(&self.handles[i]));
        }
        let part = row.part;
        let mut reset = || {
            let reset =
                quiet_button("reset", "Reset", p).debug_selector(move || format!("reset-{id}"));
            press(reset, cx, move |this, window, cx| {
                this.reset_part(part, window, cx);
            })
        };
        match (&row.value, part) {
            (PartValue::Color { color, hard }, Part::Color { name, .. }) => {
                let before = match (hard, row.is_own) {
                    (true, _) => {
                        let fix = div()
                            .id("fix")
                            .debug_selector(move || format!("fix-{id}"))
                            .tab_stop(true)
                            .focusable()
                            .flex_none();
                        let fix = press(fix, cx, move |this, window, cx| {
                            this.fix_color(name, window, cx);
                        });
                        Some(tones.button(fix, &"Fix".into(), SWATCH, p))
                    }
                    (false, true) => Some(reset()),
                    _ => None,
                };
                card.children(before)
                    .children(self.swatch(name, fill(*color), p, cx))
                    .children(self.hex(name, p, tones, cx))
            }
            (PartValue::Font(label), Part::Font(name)) => card
                .when(row.is_own, |d| d.child(reset()))
                .child(self.font_button(i, name, label, p, tones, cx)),
            (_, Part::Size(name)) => card
                .when(row.is_own, |d| d.child(reset()))
                .children(self.look.slider(name).cloned()),
            (PartValue::ListLines(now), _) => {
                let reset = row.is_own.then(&mut reset);
                let all = LIST_LINES.map(|(value, label, lines)| {
                    let id = move || format!("list-lines-{value}");
                    let button = tones.segment(label, id, lines == *now, p);
                    press(button, cx, move |this, window, cx| {
                        this.set_part(part, value.into(), window, cx);
                    })
                });
                card.children(reset).child(tones.segments(p).children(all))
            }
            _ => card,
        }
    }

    fn swatch(
        &self,
        name: ColorName,
        color: gpui_kit::Hsla,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let field = self.look.color_field(name)?;
        let id = Part::Color { dark: false, name }.setting().name;
        let popup = match &self.look.popup {
            Some((Popup::Color(open, picker), _)) if *open == name => {
                Some(beside(picker.clone().into_any_element(), SWATCH, SWATCH))
            }
            _ => None,
        };
        let swatch = div()
            .id("swatch")
            .debug_selector(move || format!("swatch-{id}"))
            .track_focus(&field.swatch)
            .relative()
            .flex_none()
            .size(px(SWATCH))
            .rounded(px(p.sizes.corner(6.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(color)
            .focus_visible(|d| d.border_2().border_color(fill(p.text)));
        let swatch = press(swatch, cx, move |this, window, cx| {
            if !this.look.has_popup() {
                this.open_picker(name, window, cx);
            }
        });
        Some(swatch.children(popup))
    }

    fn hex(&self, name: ColorName, p: Skin, tones: &Cards, cx: &App) -> Option<Div> {
        let field = self.look.color_field(name)?;
        let id = Part::Color { dark: false, name }.setting().name;
        let is_wrong = self.look.wrong.contains(&name);
        let focused = tones.is_typing(&field.input.focus_handle(cx));
        let input = tones.input(&field.input, p.sizes.ui(12.), None, focused, p);
        Some(
            h_flex()
                .debug_selector(move || format!("hex-{id}"))
                .flex_none()
                .w(px(HEX_W))
                .px(px(8.))
                .rounded(px(p.sizes.corner(6.)))
                .border_1()
                .border_color(fill(if is_wrong { p.error } else { p.line }))
                .bg(fill(p.page))
                .map(|d| tones.field(d, BUTTON_H, focused, p))
                .when(is_wrong, |d| d.border_color(fill(p.error)))
                .child(input.font_family(fonts::MONO)),
        )
    }

    fn font_button(
        &self,
        i: usize,
        name: FontName,
        label: &SharedString,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = Part::Font(name).setting().name;
        let popup = match &self.look.popup {
            Some((Popup::Font(open, list), _)) if *open == name => {
                let list = tones.list(div(), p, cx).child(list.clone());
                let height = tones.field_height(BUTTON_H);
                Some(beside(list.into_any_element(), FONT_W, height))
            }
            _ => None,
        };
        let button = div()
            .id("font")
            .debug_selector(move || format!("control-{id}"))
            .track_focus(&self.handles[i].clone().tab_stop(true))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .w(px(FONT_W))
            .px(px(8.))
            .rounded(px(p.sizes.corner(7.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.page))
            .hover(|d| d.border_color(fill(p.muted)))
            .map(|d| tones.opener(d, BUTTON_H, popup.is_some(), p));
        press(button, cx, move |this, window, cx| {
            if !this.look.has_popup() {
                this.open_fonts(name, window, cx);
            }
        })
        .child(div().min_w_0().truncate().child(label.clone()))
        .child(
            Icon::default()
                .data(OPEN.as_bytes())
                .size(px(12.))
                .text_color(fill(p.muted)),
        )
        .children(popup)
    }

    fn more(&self, i: usize, p: Skin, tones: &Cards, cx: &mut Context<Self>) -> Div {
        let is_open = self.look.all_colors;
        let help = if is_open {
            ""
        } else {
            "They follow the four above"
        };
        let text = match is_open {
            true => "Hide".to_string(),
            false => format!("Show {OTHER_COLORS}"),
        };
        let toggle =
            quiet_button("more", text, p).track_focus(&self.handles[i].clone().tab_stop(true));
        let toggle = press(toggle, cx, |this, window, cx| {
            this.look.all_colors = !this.look.all_colors;
            this.show(window, cx);
        });
        self.card(|| "all-colors".into(), false, true, p, tones)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(7.))
                    .child(div().flex_none().child("All other colors"))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(p.sizes.ui(12.)))
                            .text_color(fill(p.muted))
                            .child(help),
                    ),
            )
            .child(toggle)
    }

    fn share(&self, i: usize, p: Skin, tones: &Cards, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .tab_stop(true)
                .focusable()
                .flex_none()
        };
        let small = |d: Stateful<Div>, text: &'static str| {
            tones.button(d, &SharedString::new_static(text), BUTTON_H, p)
        };
        let copy = button("copy-theme").track_focus(&self.handles[i].clone().tab_stop(true));
        let copy = press(copy, cx, |this, _, cx| this.copy_theme(cx));
        let paste = press(button("paste-theme"), cx, |this, window, cx| {
            this.paste_theme(window, cx);
        });
        let reset = press(button("reset-theme"), cx, |this, window, cx| {
            this.reset_theme(window, cx);
        });
        let code = self.look.code.clone().map(|code| {
            div()
                .debug_selector(|| "theme-code".into())
                .w_full()
                .px(px(14.))
                .py(px(12.))
                .rounded(px(p.sizes.corner(9.)))
                .border_1()
                .border_color(fill(p.line))
                .bg(tones.ground())
                .font_family(fonts::MONO)
                .text_size(px(p.sizes.ui(12.)))
                .line_height(px(p.sizes.ui(19.)))
                .child(code)
        });
        v_flex().gap(px(10.)).children(code).child(
            h_flex()
                .flex_wrap()
                .gap(px(8.))
                .child(small(copy, "Copy theme"))
                .child(small(paste, "Paste theme"))
                .child(small(reset, "Reset everything")),
        )
    }

    /// "Set by code", which a click follows into the file.
    pub(super) fn link_el(
        &self,
        id: &'static str,
        (text, scope, line): &Link,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (scope, line) = (*scope, *line);
        let link = div()
            .id("code-link")
            .debug_selector(move || format!("code-{id}"))
            .tab_stop(true)
            .focusable()
            .flex_none()
            .text_size(px(p.sizes.ui(12.)))
            .text_color(fill(p.muted))
            .border_b_1()
            .border_color(fill(p.line))
            .hover(|d| d.text_color(fill(p.text)))
            .focus_visible(|d| d.text_color(fill(p.text)).border_color(fill(p.text)))
            .child(text.clone());
        press(link, cx, move |this, window, cx| {
            this.act(&Act::Code(scope, line), window, cx);
        })
    }
}

/// Quiet text that does something.
fn quiet_button(id: &'static str, text: impl Into<SharedString>, p: Skin) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .tab_stop(true)
        .focusable()
        .flex_none()
        .text_size(px(p.sizes.ui(12.)))
        .text_color(fill(p.muted))
        .hover(|d| d.text_color(fill(p.text)))
        .focus_visible(|d| d.text_color(fill(p.text)).font_weight(MEDIUM).underline())
        .child(text.into())
}

/// `list` over the page, under the end of a control, or over it where the window ends.
fn beside(list: AnyElement, width: f32, height: f32) -> Div {
    let control = Bounds::new(Point::default(), size(px(width), px(height)));
    let list = anchored()
        .attach(control, Anchor::BottomRight)
        .position_mode(AnchoredPositionMode::Local)
        .anchor(Anchor::TopRight)
        .offset(point(px(0.), px(4.)))
        .snap_to_window_with_margin(px(8.))
        // A click in the list is no click on the control.
        .child(
            div()
                .id("popup")
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(list),
        );
    div()
        .absolute()
        .top(px(-1.))
        .left(px(-1.))
        .child(deferred(list).with_priority(1))
}
