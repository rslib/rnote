//! How the settings look.

use std::ops::Deref;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputState, Search, Undo};
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    Hsla, MouseButton, MouseDownEvent, Pixels, SharedString, Stateful, Styled, Window, anchored,
    deferred, div, px, relative, size, transparent_black,
};
use rnote_client::script::ConfigScope;
use rnote_client::script::settings::Page;
use rnote_client::script::theme::{NodeStyle, PartState, SkinNode, SkinPart, StyleLook};

use super::appearance::PAGE_W;
use super::rows::{Act, Control, Item, Row};
use super::{SettingsEvent, SettingsView};
use crate::drawn::{Drawn, GROUP, Painter, Paper, Part, shadow};
use crate::dress::{Dress, MOST_SLICE_ROUND};
use crate::frame;
use crate::style::{HEADER_H, LIGHTS_END, MEDIUM};
use crate::theme::{Color, Look, Skin, fill, line_of, tint, window_font};
use crate::updates;
use crate::workspace::bare;

const NAV_W: f32 = 196.0;
/// The nav with icons only, in a window narrower than `NARROW`.
const NAV_ICONS_W: f32 = 54.0;
const NARROW: f32 = 700.0;
/// A skin hears of a narrow window earlier, as its list shows the names of the pages.
const NARROW_SKIN: f32 = 1000.0;
const BAR_H: f32 = 44.0;
/// A window of at least this size shows the settings in a panel over the note.
const PANEL_FROM: (f32, f32) = (820.0, 520.0);
/// What stays free around the panel, both sides together.
const PANEL_FREE: (f32, f32) = (96.0, 80.0);
const PANEL_MOST: (f32, f32) = (1040.0, 760.0);
/// A skin has pictures beside its pages.
const PANEL_MOST_SKIN: (f32, f32) = (1200.0, 800.0);
const PANEL_CORNER: f32 = 12.0;
const COLUMN_W: f32 = 640.0;
const FIELD_W: f32 = 168.0;
/// True when the settings take all of a window that is too small for the panel.
pub(crate) fn fills(window: &Window) -> bool {
    let room = frame::inside(window).size;
    room.width < px(PANEL_FROM.0) || room.height < px(PANEL_FROM.1)
}

/// The place of the panel in the window, or all of a small window.
fn area(window: &Window, has_skin: bool) -> Bounds<Pixels> {
    let room = frame::inside(window);
    if fills(window) {
        return room;
    }
    let most = if has_skin {
        PANEL_MOST_SKIN
    } else {
        PANEL_MOST
    };
    let size = size(
        (room.size.width - px(PANEL_FREE.0)).min(px(most.0)),
        (room.size.height - px(PANEL_FREE.1)).min(px(most.1)),
    );
    Bounds::centered_at(room.center(), size)
}

/// The group of a row, so Reset shows under the pointer.
const ROW: &str = "settings-row";

macro_rules! icon {
    ($shape:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round">"#,
            $shape,
            "</svg>"
        )
    };
}

const BACK: &str = icon!(r#"<path d="M9.5 3.5 5 8l4.5 4.5"/>"#);

pub(super) const OPEN: &str = icon!(r#"<path fill="black" stroke="none" d="M3.5 5.8h9L8 10.8z"/>"#);

fn page_icon(page: Page) -> &'static str {
    match page {
        Page::Appearance => icon!(
            r#"<circle cx="8" cy="8" r="5.5"/><path fill="black" stroke="none" d="M8 2.5a5.5 5.5 0 0 1 0 11z"/>"#
        ),
        Page::Notes => icon!(r#"<path d="M4 2.5h5.5L12 5v8.5H4z"/><path d="M6 8h4M6 10.5h4"/>"#),
        Page::Secret => icon!(
            r#"<path d="M5 7V5a3 3 0 0 1 6 0v2"/><rect x="3.2" y="7" width="9.6" height="6.6" rx="1.6"/>"#
        ),
        Page::Agents => icon!(
            r#"<rect x="3" y="5" width="10" height="7.5" rx="2"/><path d="M8 5V2.5M6 8.5v.8M10 8.5v.8"/>"#
        ),
        Page::Keyboard => icon!(
            r#"<rect x="1.8" y="4" width="12.4" height="8" rx="1.6"/><path d="M4.5 7h.1M7 7h.1M9.5 7h.1M12 7h.1M5.5 9.6h5"/>"#
        ),
        Page::Scripts => icon!(r#"<path d="M6 4.5 2.5 8 6 11.5M10 4.5 13.5 8 10 11.5"/>"#),
        Page::Code => icon!(r#"<path d="M3 13l.6-2.8L10.8 3l2.2 2.2-7.2 7.2z"/>"#),
        Page::About => {
            icon!(r#"<circle cx="8" cy="8" r="5.5"/><path d="M8 7.4v3.4M8 5.2v.1"/>"#)
        }
    }
}

/// The colors that the theme has no name for.
#[derive(Clone, Copy)]
pub(crate) struct Tones {
    /// The ground of the search and of the open page.
    pub on: Color,
    pub card: Color,
    /// The knob of a switch that is on.
    knob: Color,
}

impl Tones {
    /// The box of a field or of buttons that belong together.
    fn field<E: Styled>(self, el: E, p: Skin) -> E {
        el.border_1().border_color(fill(p.line))
    }

    pub fn new(p: Skin, dark: bool) -> Self {
        let white = Color(0xFF_FFFF);
        Self {
            on: p.text.over(p.page, 6),
            card: if dark { p.text.over(p.page, 3) } else { p.page },
            knob: if is_light(p.accent) { p.page } else { white },
        }
    }
}

/// How the rows of the settings look.
pub(super) struct Cards {
    pub tones: Tones,
    dress: Dress,
    /// The look of the title of a group.
    pub title: Dress,
    group: Dress,
    button: Dress,
    field: Dress,
    switch: Dress,
    /// What has the keyboard.
    keyboard: Option<FocusHandle>,
    /// A skin drew what is behind the rows.
    is_drawn: bool,
}

impl Cards {
    /// A button of the settings.
    pub fn button(
        &self,
        el: Stateful<Div>,
        text: &SharedString,
        height: f32,
        p: Skin,
    ) -> Stateful<Div> {
        let el = button_box(el, text, p).h(px(self.button.height(height)));
        if self.button.is_none() {
            return el.hover(|d| d.border_color(fill(p.muted)));
        }
        self.pressable(self.button.plain(el, p.text), false, p)
    }

    /// The looks of a button under the mouse. `on` is the one that is picked.
    fn pressable(&self, el: Stateful<Div>, on: bool, p: Skin) -> Stateful<Div> {
        let button = &self.button;
        let plain = &button.style().plain;
        let (words, under) = (plain.color, plain.fill);
        let words = words.map_or(p.text, |ink| p.ink(ink));
        let picked = words.over(under.map_or(p.page, |ink| p.ink(ink)), 18);
        // A skin with no look for the one that is on still has to show which one it is.
        let is_silent = on && !button.has(PartState::Selected);
        let on = on.then_some(PartState::Selected);
        let el = button.keep(el, [on]);
        el.when(is_silent, |d| {
            let d = d.bg(fill(picked)).border_1().border_color(fill(words));
            d.when(!button.has_weight(), |d| d.font_weight(FontWeight::BOLD))
        })
        .hover(|d| match is_silent {
            true => d,
            false => button.keep(button.again(d, PartState::Hover), [on]),
        })
        .focus_visible(|d| button.ring(d).underline())
        .when(button.has(PartState::Pressed), |d| {
            d.active(|d| button.again(d, PartState::Pressed))
        })
    }

    /// The box around buttons of which one is on.
    pub fn segments(&self, p: Skin) -> Div {
        match self.button.is_none() {
            true => segments(p, self.tones),
            false => h_flex().flex_none().gap(px(4.)),
        }
    }

    pub fn segment(
        &self,
        name: impl Into<SharedString>,
        id: impl FnOnce() -> String + 'static,
        on: bool,
        p: Skin,
    ) -> Stateful<Div> {
        let name = name.into();
        if self.button.is_none() {
            return segment(name, id, on, p);
        }
        let el = div().id(name.clone()).debug_selector(id);
        let el = button_box(el.tab_stop(true).focusable(), &name, p);
        let el = el.h(px(self.button.height(26.)));
        self.pressable(self.button.plain(el, p.text), on, p)
    }

    /// Puts the look of a skin on a box to type in or to choose from.
    pub fn field<E: Styled>(&self, el: E, height: f32, focused: bool, p: Skin) -> E {
        let el = el.h(px(self.field.height(height)));
        if self.field.is_none() {
            return el;
        }
        let el = self.field.plain(el, p.text);
        match focused {
            true => self.field_ring(el),
            false => el,
        }
    }

    fn field_ring<E: Styled>(&self, el: E) -> E {
        self.field.again(self.field.ring(el), PartState::Focus)
    }

    /// The box of a list that opens on a click, with what it does under the mouse and the keys.
    pub fn opener(&self, el: Stateful<Div>, height: f32, is_open: bool, p: Skin) -> Stateful<Div> {
        let el = self.field(el, height, is_open, p);
        match self.field.is_none() {
            true => el.focus_visible(|d| d.border_color(fill(p.text))),
            false => el.focus(|d| self.field_ring(d)),
        }
    }

    /// The height of a box to type in, for a list that opens under it.
    pub fn field_height(&self, height: f32) -> f32 {
        self.field.height(height)
    }

    /// An open list has the ground of rnote, so its words are those of rnote too.
    pub fn list<E: Styled>(&self, el: E, p: Skin, cx: &App) -> E {
        if self.field.is_none() && self.dress.is_none() {
            return el;
        }
        el.text_color(fill(p.text))
            .text_size(px(p.sizes.ui_size))
            .font_family(window_font(cx))
            .font_weight(FontWeight::NORMAL)
            .not_italic()
    }

    /// The words that someone types in a field of `size`. `own` is what the skin says about
    /// this one alone.
    pub fn input(
        &self,
        input: &Entity<InputState>,
        size: f32,
        own: Option<&StyleLook>,
        focused: bool,
        p: Skin,
    ) -> Input {
        let style = self.field.style();
        let focus = focused.then(|| style.state(PartState::Focus));
        let looks = || own.into_iter().chain(focus).chain([&style.plain]);
        let color = looks().find_map(|look| look.color);
        let el = match looks().find_map(|look| look.size) {
            Some(size) => {
                // Some fonts reach below the line of rnote.
                let line = px(line_of(size));
                Styled::h(bare(input, size).line_height(line), line)
            }
            None => bare(input, size),
        };
        let el = el.text_color(fill(color.map_or(p.text, |ink| p.ink(ink))));
        match looks().find_map(|look| look.font.as_ref()) {
            Some(font) => el.font_family(crate::theme::family(font)),
            None => el,
        }
    }

    /// A field that finds something, with its box.
    pub fn finder(
        &self,
        input: &Entity<InputState>,
        own: Option<&StyleLook>,
        p: Skin,
        cx: &App,
    ) -> Div {
        let focused = self.is_typing(&input.focus_handle(cx));
        let size = p.sizes.ui(13.);
        let most = own.and_then(|own| own.size).unwrap_or(size);
        h_flex()
            .px(px(10.))
            .rounded(px(p.sizes.corner(6.)))
            .map(|d| self.tones.field(d, p))
            .map(|d| self.field(d, 28_f32.max(line_of(most) + 6.), focused, p))
            .child(self.input(input, size, own, focused, p))
    }

    /// The skin says how heavy the names in the rows are.
    pub fn has_row_weight(&self) -> bool {
        self.dress.has_weight()
    }

    /// True when the keyboard is in the field with `handle`.
    pub fn is_typing(&self, handle: &FocusHandle) -> bool {
        self.keyboard.as_ref() == Some(handle)
    }

    /// The knob of a switch, or its check mark, in the box of the switch.
    pub fn switch(&self, el: Stateful<Div>, on: bool, p: Skin) -> Stateful<Div> {
        let dress = &self.switch;
        let look = &dress.style().plain;
        let state = on.then_some(PartState::Selected);
        let color = match dress.style().state(PartState::Selected).color {
            Some(ink) if on => Some(ink),
            _ => look.color,
        };
        let color = color.map(|ink| p.ink(ink));
        // With a ground of the skin and no color for the mark, the mark has to show on it.
        let ground = dress.style().state(PartState::Selected).fill;
        let ground = ground.filter(|_| on).or(look.fill).map(|ink| p.ink(ink));
        let color = color.or(ground.map(|ground| match is_light(ground) {
            true => Color(0),
            false => Color(0xFF_FFFF),
        }));
        let el = el.flex().items_center().border_1().p(px(1.));
        if dress.style().is_check {
            let size = look.size.unwrap_or(16.);
            let mark = Icon::new(IconName::Check).size(px(size - 4.));
            let mark = mark.text_color(fill(color.unwrap_or(p.accent)));
            let el = el
                .size(px(size))
                .justify_center()
                .border_color(fill(p.line))
                .rounded(px(p.sizes.corner(3.)))
                .bg(fill(p.page));
            return dress
                .keep(dress.plain(el, p.text), [state])
                .focus_visible(|d| dress.ring(d))
                .when(on, |d| d.child(mark));
        }
        let own = if on {
            self.tones.knob
        } else {
            Color(0xFF_FFFF)
        };
        let knob = div()
            .size(px(16.))
            .rounded_full()
            .bg(fill(color.unwrap_or(own)))
            .shadow_sm();
        let el = el
            .w(px(34.))
            .h(px(20.))
            .border_color(tint(p.line, 0.))
            .rounded_full()
            .bg(fill(if on { p.accent } else { p.line }))
            .when(on, |d| d.justify_end());
        let el = match dress.is_none() {
            true => el,
            false => dress.keep(dress.plain(el, p.text), [state]),
        };
        el.focus_visible(|d| dress.ring(d)).child(knob)
    }

    pub fn has_group(&self) -> bool {
        !self.group.is_none()
    }

    /// The title of a group sits on the line around it.
    pub fn has_title_in(&self) -> bool {
        self.group.style().has_title_in
    }

    /// `title` as the top end of the box of its group.
    pub fn title_in(&self, title: Div, p: Skin) -> Div {
        const LINE_H: f32 = 26.;
        let line_h = self.title.height(self.button.height(LINE_H));
        // A box has no corner that is rounder than half of its height, so it goes on under
        // the next row.
        let [left, right, ..] = self.group.style().plain.round.unwrap_or_default();
        let round = left.max(right).min(MOST_SLICE_ROUND);
        let under = (2. * round - line_h / 2.).max(0.);
        let top = div().absolute().left_0().right_0().bottom(px(-under));
        let top = self.group.slice(top.top(px(line_h / 2.)), true, false);
        let title = title.size_full().px(px(12.));
        let row = div().relative().w_full().h(px(line_h));
        row.child(top)
            .child(div().size_full().relative().child(title))
            .text_color(fill(p.text))
    }

    /// Covers the line of a group behind a thing in its title.
    pub fn title_ground(&self, p: Skin) -> Div {
        let ground = self.group.style().plain.fill.map(|ink| p.ink(ink));
        div().px(px(6.)).bg(fill(ground.unwrap_or(p.page)))
    }

    /// The words of a title, which cover the line of the box behind them.
    pub fn title_words(&self, title: &SharedString, p: Skin) -> Div {
        let words = self.title_ground(p);
        self.title.plain(words, p.text).child(title.clone())
    }

    /// The ground of a box with rows.
    pub fn ground(&self) -> Hsla {
        match self.is_drawn || self.group.style().plain.fill.is_some() {
            true => transparent_black(),
            false => fill(self.tones.card),
        }
    }

    pub fn height(&self, height: f32) -> f32 {
        self.dress.height(height)
    }

    /// The box of a row, with a line around all of them when the skin has no border for it.
    pub fn row<E: Styled + FluentBuilder>(&self, el: E, first: bool, last: bool, p: Skin) -> E {
        let corner = px(p.sizes.corner(9.));
        let has_line = !self.dress.has_border() && !self.has_group();
        let el = el
            .bg(self.ground())
            .when(has_line, |d| {
                d.border_x_1().border_t_1().border_color(fill(p.line))
            })
            .when(has_line && first, |d| d.rounded_t(corner))
            .when(has_line && last, |d| d.rounded_b(corner).border_b_1());
        self.dress.plain(el, p.text)
    }

    /// What the skin says about a row under the mouse.
    pub fn hover<E: InteractiveElement + FluentBuilder>(&self, el: E) -> E {
        el.when(self.dress.has(PartState::Hover), |d| {
            d.hover(|d| self.dress.again(d, PartState::Hover))
        })
    }
}

impl Deref for Cards {
    type Target = Tones;

    fn deref(&self) -> &Tones {
        &self.tones
    }
}

fn is_light(color: Color) -> bool {
    let part = |shift: u32, weight: u32| ((color.0 >> shift) & 0xFF) * weight;
    part(16, 299) + part(8, 587) + part(0, 114) > 180_000
}

/// Runs `run` on a click, and on Space and Return.
pub(super) fn press(
    el: Stateful<Div>,
    cx: &mut Context<SettingsView>,
    run: impl Fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>) + 'static,
) -> Stateful<Div> {
    el.cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
}

impl SettingsView {
    fn nav(
        &self,
        narrow: bool,
        fills: bool,
        p: Skin,
        tones: &Cards,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_styled = !Dress::new(SkinPart::SettingsPage, cx).is_none()
            || (self.drawn(cx)).is_some_and(|d| d.read(cx).draws(Part::SettingsPage, cx));
        let own = is_styled && !narrow && !self.is_asking();
        let rows = own.then(|| self.page_rows(None, p, cx));
        let all: &[Page] = if own { &[] } else { &Page::ALL };
        let has_news = updates::newer(cx).is_some();
        let pages = all.iter().map(|&page| {
            let on = page == self.page && self.query.is_empty();
            let item = nav_item(page.title(), page_icon(page), on, narrow, p, tones.tones);
            let item = item.when(page == Page::Code, |d| d.mt(px(14.)));
            let item = item.when(page == Page::About && has_news, |d| {
                d.relative().child(news(p).left(px(25.)).top(px(6.)))
            });
            press(item, cx, move |this, window, cx| {
                this.go_to(page, window, cx);
            })
        });
        let pages: Vec<_> = pages.collect();
        let back = nav_item("Back to notes", BACK, false, narrow, p, tones.tones);
        let back = press(back, cx, |_, _, cx| cx.emit(SettingsEvent::Close));
        let find = narrow.then(|| {
            let icon = Icon::new(IconName::Search).size(px(15.));
            let item = nav_box("Search settings", false, true, p, tones.tones).child(icon);
            press(item, cx, |this, window, cx| this.focus_search(window, cx))
        });
        v_flex()
            .id("settings-nav")
            .flex_none()
            .h_full()
            .w(px(if narrow { NAV_ICONS_W } else { NAV_W }))
            .bg(fill(p.sidebar))
            .border_r_1()
            .border_color(fill(p.line))
            .map(|d| match fills {
                true => frame::round(d, frame::LEFT, window, cx),
                false => d.rounded_l(px(PANEL_CORNER - 1.)).pt(px(10.)),
            })
            .px(px(8.))
            .pb(px(10.))
            .when(fills, |d| {
                d.child(frame::drag_row(div().h(px(BAR_H)).flex_none(), window))
            })
            .when(!narrow, |d| {
                d.child(self.search_field(None, p, tones, cx).w_full().mb(px(10.)))
            })
            .children(find)
            .children(rows)
            .children(pages)
            .child(div().flex_1())
            .when(fills, |d| d.child(back))
    }

    /// `own` is what the skin says about this field alone.
    fn search_field(&self, own: Option<&StyleLook>, p: Skin, tones: &Cards, cx: &App) -> Div {
        let field = tones.finder(&self.search, own, p, cx);
        field
            .debug_selector(|| "settings-search".into())
            .flex_none()
    }

    fn heading(&self) -> &'static str {
        match self.query.is_empty() {
            true => self.page.title(),
            false => "Results",
        }
    }

    /// This vault or all vaults, on the pages that have both.
    fn scopes(&self, p: Skin, tones: &Cards, cx: &mut Context<Self>) -> Option<Div> {
        // The rows of the other pages are the same in both.
        let has_both = !self.query.is_empty()
            || matches!(
                self.page,
                Page::Appearance
                    | Page::Notes
                    | Page::Secret
                    | Page::Agents
                    | Page::Keyboard
                    | Page::Code
            );
        let scopes = [
            ("This vault", ConfigScope::Vault, self.open.is_some()),
            ("All vaults", ConfigScope::Global, true),
        ];
        let scopes = scopes.into_iter().filter(|s| s.2).map(|(name, scope, _)| {
            let on = scope == self.scope;
            let button = tones.segment(name, move || format!("settings-{name}"), on, p);
            press(button, cx, move |this, window, cx| {
                this.set_scope(scope, window, cx)
            })
        });
        has_both.then(|| tones.segments(p).children(scopes))
    }

    /// Something here asks for a password or an answer, so no skin draws around it.
    fn is_asking(&self) -> bool {
        self.password.is_some()
            || self.facts.waits
            || self.look.has_offer()
            || self.shows_code() && self.asks_code()
    }

    fn drawn(&self, cx: &App) -> Option<Entity<Drawn>> {
        let open = self.open.as_ref()?;
        Some(open.workspace.read(cx).drawn.clone())
    }

    /// The drawing of a skin that shows now, as far as the last frame knew it.
    pub fn front<'a>(&self, cx: &'a App) -> Option<&'a SkinNode> {
        let open = self.open.as_ref().filter(|_| !self.is_asking())?;
        let drawn = &open.workspace.read(cx).drawn;
        drawn.read(cx).last(Part::Settings, cx)
    }

    /// The settings as a skin draws them.
    fn tree(&self, width: f32, fills: bool, cx: &mut Context<Self>) -> Option<Rc<SkinNode>> {
        let drawn = self.drawn(cx).filter(|_| !self.is_asking())?;
        // The notes read `drawn`, so an update draws them again.
        if !drawn.read(cx).draws(Part::Settings, cx) {
            return None;
        }
        let vault = self.open.as_ref()?.vault.read(cx).title();
        let data = serde_json::json!({
            "vault": vault, "title": self.heading(),
            "isNarrow": width < NARROW_SKIN, "isWide": width >= crate::shell::WIDE,
            "isPanel": !fills,
        });
        drawn.update(cx, |d, cx| d.tree(Part::Settings, "", data, cx))
    }

    /// The list of the pages in the look of the skin. With no `style` it is where rnote
    /// has its own.
    fn page_rows(&self, style: Option<&NodeStyle>, p: Skin, cx: &mut Context<Self>) -> Div {
        let dress = Dress::new(SkinPart::SettingsPage, cx);
        let in_nav = style.is_none();
        let is_row = style.is_some_and(|style| style.is_flow_row);
        let has_news = updates::newer(cx).is_some();
        let rows: Vec<_> = Page::ALL
            .into_iter()
            .enumerate()
            .map(|(index, page)| {
                let (name, on) = (page.title(), page == self.page && self.query.is_empty());
                let tree = self.drawn(cx).and_then(|drawn| {
                    let data = serde_json::json!({ "title": name, "index": index, "isOpen": on });
                    let tree =
                        drawn.update(cx, |d, cx| d.tree(Part::SettingsPage, name, data, cx))?;
                    let mut own = Some(name);
                    let mut piece = |_: &str, _: &NodeStyle, _, _: &mut App| {
                        own.take().map(IntoElement::into_any_element)
                    };
                    let mut painter = Painter::new(p, drawn.downgrade(), &[], &mut piece);
                    let own_height = is_row && tree.style.height.is_some();
                    let tree = painter.paint(&tree, cx);
                    let tree = tree.when(!own_height, |d| d.h_full());
                    Some((tree.when(!is_row, |d| d.w_full()), own_height))
                });
                let (tree, own_height) = tree.unzip();
                let row = h_flex()
                    .id(name)
                    .debug_selector(move || format!("nav-{name}"))
                    .group(GROUP)
                    .tab_stop(true)
                    .focusable()
                    .flex_none()
                    .when(!is_row, |d| d.w_full())
                    .when(own_height != Some(true), |d| d.h(px(dress.height(30.))));
                let row = dress
                    .plain(row, p.text)
                    .when(on, |d| match tree.is_some() {
                        true => dress.again(d, PartState::Selected),
                        false => dress.state(d, PartState::Selected, 0.09, None),
                    })
                    .hover(|d| {
                        let d = dress.again(d, PartState::Hover);
                        dress.keep(d, [on.then_some(PartState::Selected)])
                    })
                    .when(dress.has(PartState::Pressed), |d| {
                        d.active(|d| dress.again(d, PartState::Pressed))
                    })
                    .focus_visible(|d| d.underline())
                    .child(match tree {
                        Some(tree) => tree,
                        None => h_flex()
                            .gap(px(9.))
                            .when(in_nav, |d| {
                                let icon = page_icon(page).as_bytes();
                                d.px(px(9.)).child(Icon::default().data(icon).size(px(15.)))
                            })
                            .child(name),
                    })
                    .when(page == Page::About && has_news, |d| {
                        d.relative().child(news(p).right(px(9.)).top(px(12.)))
                    });
                press(row, cx, move |this, window, cx| {
                    this.go_to(page, window, cx)
                })
            })
            .collect();
        let gap = px(style.map_or(0., |style| style.gap));
        match is_row {
            true => h_flex().flex_wrap().items_end(),
            false => v_flex().w_full(),
        }
        .gap(gap)
        .children(rows)
    }

    /// The tree of the skin with the native parts in it. `body` is the page, or all that
    /// rnote draws for a tree with `before`.
    fn skinned(
        &self,
        tree: &SkinNode,
        body: AnyElement,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let has_all = tree.has_piece("before");
        let style = tree.piece("pages").map(|pages| &*pages.style);
        let mut pages = style.map(|style| self.page_rows(Some(style), p, cx));
        let mut has_search = true;
        let mut scopes = self.scopes(p, tones, cx);
        let back = h_flex()
            .id("skin-back")
            .debug_selector(|| "nav-Back to notes".into())
            .flex_grow(1.);
        let back = press(back.tab_stop(true).focusable(), cx, |_, _, cx| {
            cx.emit(SettingsEvent::Close)
        });
        let (mut back, mut body) = (Some(back), Some(body));
        let mut piece = |name: &str, style: &NodeStyle, own: Vec<AnyElement>, cx: &mut App| {
            let el = match name {
                "pages" if style.is_flow_row => pages.take()?.into_any_element(),
                "pages" => div()
                    .id("skin-pages")
                    .size_full()
                    .overflow_y_scroll()
                    .child(pages.take()?)
                    .into_any_element(),
                "search" if std::mem::take(&mut has_search) => self
                    .search_field(Some(&style.look), p, tones, cx)
                    .w_full()
                    .into_any_element(),
                "scopes" => scopes.take()?.into_any_element(),
                "back" => {
                    let has_own = !own.is_empty();
                    let back = back.take()?.hover(|d| d.opacity(0.7)).children(own);
                    let back = back.when(!has_own, |d| d.child("Back to notes"));
                    back.into_any_element()
                }
                "page" if !has_all => body.take()?,
                "before" => body.take()?,
                _ => return None,
            };
            Some(el)
        };
        let drawn = self.drawn(cx)?.downgrade();
        let mut painter = Painter::new(p, drawn, &["page", "before"], &mut piece);
        Some(painter.paint(tree, cx).size_full())
    }

    fn bar(
        &self,
        narrow: bool,
        fills: bool,
        p: Skin,
        tones: &Cards,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let searching = !self.query.is_empty();
        let title = self.heading();
        let finds = narrow && (searching || self.search.focus_handle(cx).is_focused(window));
        let scopes = self.scopes(p, tones, cx).map(frame::takes_press);
        let room = frame::room(window, cx);
        let close = (!fills).then(|| {
            let close = div()
                .id("settings-close")
                .debug_selector(|| "settings-close".into())
                .tab_stop(true)
                .focusable()
                .flex_none()
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(p.sizes.corner(6.)))
                .border_1()
                .border_color(tint(p.line, 0.))
                .text_color(fill(p.muted))
                .hover(|d| d.bg(fill(tones.on)).text_color(fill(p.text)))
                .focus_visible(|d| d.border_color(fill(p.text)))
                .tooltip(|window, cx| crate::dress::hint("Close settings", window, cx))
                .child(Icon::new(IconName::Close).size(px(14.)));
            press(close, cx, |_, _, cx| cx.emit(SettingsEvent::Close))
        });
        h_flex()
            .flex_none()
            .h(px(BAR_H))
            .w_full()
            .items_center()
            .gap(px(12.))
            .pr(px(if fills { room.right.max(20.) } else { 10. }))
            .pl(px(if narrow && fills {
                (LIGHTS_END.max(room.left) + 16. - NAV_ICONS_W).max(20.)
            } else {
                self.column_x(narrow)
            }))
            .border_b_1()
            .border_color(fill(p.line))
            .when(fills, |d| frame::drag_row(d, window))
            .child(if finds {
                let field = self
                    .search_field(None, p, tones, cx)
                    .flex_1()
                    .max_w(px(260.));
                frame::takes_press(field).into_any_element()
            } else {
                let title = div().font_weight(FontWeight::SEMIBOLD).child(title);
                title.into_any_element()
            })
            .child(div().flex_1())
            .children(scopes)
            .children(close)
    }

    fn row(
        &self,
        i: usize,
        row: &Row,
        p: Skin,
        tones: &Cards,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let handle = self.handle(i, cx);
        let focused = handle.as_ref().is_some_and(|h| h.is_focused(window));
        let plain = row.help.is_empty();
        let reset = row.reset.map(|setting| {
            let reset = div()
                .id("reset")
                .debug_selector(move || format!("reset-{}", setting.path))
                .tab_stop(true)
                .focusable()
                .flex_none()
                .text_size(px(p.sizes.ui(11.)))
                .text_color(fill(p.muted))
                .opacity(if focused { 1. } else { 0. })
                .group_hover(ROW, |d| d.opacity(1.))
                .focus(|d| d.opacity(1.).underline())
                .hover(|d| d.text_color(fill(p.text)))
                .child("Reset");
            press(reset, cx, move |this, window, cx| {
                this.act(&Act::Set(setting, None), window, cx);
            })
        });
        let name = h_flex()
            .gap(px(7.))
            .when(!tones.dress.has_weight(), |d| d.font_weight(MEDIUM))
            .map(|d| match tones.dress.has_size() {
                true => d.line_height(relative(1.25)),
                false => d.line_height(px(p.sizes.ui(19.))),
            })
            .when(row.changed, |d| {
                d.child(div().size(px(6.)).rounded_full().bg(fill(p.accent)))
            })
            .child(row.name.clone());
        let words = v_flex().flex_1().min_w_0().child(name).when(!plain, |d| {
            let help = div()
                .text_size(px(p.sizes.ui(12.)))
                .line_height(px(p.sizes.ui(19.)))
                .text_color(fill(p.muted))
                .child(row.help.clone());
            d.child(help)
        });
        h_flex()
            .id(("row", i))
            .debug_selector(|| format!("setting-{}", row.id))
            .group(ROW)
            .flex_none()
            .w_full()
            .max_w(px(COLUMN_W))
            .min_h(px(tones.height(if plain { 46. } else { 58. })))
            .px(px(14.))
            .py(px(if plain { 8. } else { 12. }))
            .gap(px(20.))
            .map(|d| tones.row(d, row.first, row.last, p))
            .map(|d| tones.hover(d))
            .when(!row.has_control(), |d| match &handle {
                Some(handle) => d
                    .track_focus(handle)
                    .focus_visible(|d| d.bg(fill(tones.on))),
                None => d,
            })
            .child(words)
            .children(reset)
            .children(self.control(i, row, handle, focused, p, tones, cx))
    }

    #[allow(clippy::too_many_arguments)]
    fn control(
        &self,
        i: usize,
        row: &Row,
        handle: Option<FocusHandle>,
        focused: bool,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = row.id;
        let control = |cx: &mut Context<Self>| {
            let control = div()
                .id("control")
                .debug_selector(move || format!("control-{id}"))
                .flex_none()
                .when_some(handle.as_ref(), |d, handle| d.track_focus(handle));
            press(control, cx, move |this, window, cx| {
                this.press(i, window, cx)
            })
        };
        let quiet = |text: &SharedString| {
            div()
                .flex_none()
                .max_w(px(280.))
                .text_size(px(p.sizes.ui(12.)))
                .text_color(fill(p.muted))
                .child(text.clone())
        };
        Some(match &row.control {
            Control::None => return None,
            Control::Switch { on, act } => control(cx)
                .when(matches!(act, Act::Disabled), |d| {
                    d.opacity(0.5).cursor_default()
                })
                .map(|d| tones.switch(d, *on, p))
                .into_any_element(),
            Control::Password | Control::Field(_) => {
                let input = match &row.control {
                    Control::Field(setting) => {
                        &self
                            .fields
                            .iter()
                            .find(|f| f.setting.path == setting.path)?
                            .input
                    }
                    _ => &self.password.as_ref()?.input,
                };
                h_flex()
                    .debug_selector(move || format!("control-{id}"))
                    .flex_none()
                    .w(px(FIELD_W))
                    .px(px(10.))
                    .rounded(px(p.sizes.corner(7.)))
                    .border_1()
                    .border_color(fill(if focused { p.text } else { p.line }))
                    .bg(fill(p.page))
                    .map(|d| tones.field(d, 30., focused, p))
                    .when(matches!(row.control, Control::Password), |d| {
                        crate::editor::password_clipboard(d, input)
                    })
                    .child(tones.input(input, p.sizes.ui(13.), None, focused, p))
                    .into_any_element()
            }
            Control::Choice { value, .. } => control(cx)
                .relative()
                .w(px(FIELD_W))
                .px(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .rounded(px(p.sizes.corner(7.)))
                .border_1()
                .border_color(fill(p.line))
                .bg(fill(p.page))
                .map(|d| tones.opener(d, 30., self.menu.as_ref().is_some_and(|m| m.item == i), p))
                .child(value.clone())
                .child(
                    Icon::default()
                        .data(OPEN.as_bytes())
                        .size(px(12.))
                        .text_color(fill(p.muted)),
                )
                .children(self.menu(i, p, tones, cx))
                .into_any_element(),
            Control::Button(text, _) => tones.button(control(cx), text, 30., p).into_any_element(),
            Control::State(state, text, _) => h_flex()
                .flex_none()
                .gap(px(12.))
                .child(quiet(state))
                .child(tones.button(control(cx), text, 30., p))
                .into_any_element(),
            Control::Link(text, _) => control(cx)
                .text_size(px(p.sizes.ui(12.)))
                .text_color(fill(p.muted))
                .border_b_1()
                .border_color(fill(p.line))
                .hover(|d| d.text_color(fill(p.text)))
                .focus_visible(|d| d.text_color(fill(p.text)).border_color(fill(p.text)))
                .child(text.clone())
                .into_any_element(),
            Control::Text(text) => quiet(text).into_any_element(),
        })
    }

    /// The open list of the choice in row `i`, over the control.
    fn menu(&self, i: usize, p: Skin, tones: &Cards, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref().filter(|menu| menu.item == i)?;
        let Item::Row(row) = &self.items[i] else {
            return None;
        };
        let (what, values) = row.choice()?;
        let dress = Dress::new(SkinPart::Menu, cx);
        let on = fill(tones.on);
        let values = values.iter().enumerate().map(|(at, value)| {
            let (name, pick) = (value.clone(), value.clone());
            dress
                .row(div().rounded(px(p.sizes.corner(5.))))
                .id(("value", at))
                .debug_selector(move || format!("value-{name}"))
                .h(px(dress.height(28.)))
                .px(px(9.))
                .flex()
                .items_center()
                .cursor_pointer()
                .when(at == menu.at, |d| dress.lit(d, on))
                .hover(|d| dress.lit(d, on))
                .child(value.clone())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.pick(what, &pick, window, cx);
                }))
        });
        let list = v_flex()
            .w(px(FIELD_W))
            .p(px(4.))
            .rounded(px(p.sizes.corner(8.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.page))
            .shadow_md()
            .occlude()
            .map(|d| dress.frame(tones.list(d, p, cx)))
            .children(values);
        let list = deferred(anchored().snap_to_window_with_margin(px(8.)).child(list));
        let top = tones.field_height(30.) + 2.;
        let at = div().absolute().top(px(top)).left(px(-1.));
        Some(at.child(list.with_priority(1)).into_any_element())
    }

    fn press(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Item::Row(row)) = self.items.get(i) else {
            return;
        };
        let act = match &row.control {
            Control::Switch { act, .. }
            | Control::Button(_, act)
            | Control::Link(_, act)
            | Control::State(_, _, act) => act.clone(),
            Control::Choice { value, values, .. } => {
                let at = values.iter().position(|v| v == value).unwrap_or(0);
                self.menu = Some(super::Menu { item: i, at });
                return cx.notify();
            }
            Control::Password | Control::Field(_) | Control::Text(_) | Control::None => return,
        };
        self.act(&act, window, cx);
    }

    fn item(
        &self,
        i: usize,
        p: Skin,
        tones: &Cards,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = |id: &'static str| {
            h_flex()
                .debug_selector(move || id.into())
                .flex_none()
                .w_full()
                .max_w(px(COLUMN_W))
                .mb(px(20.))
                .px(px(14.))
                .py(px(10.))
                .gap(px(20.))
                .rounded(px(p.sizes.corner(9.)))
                .bg(fill(p.popup))
                .text_size(px(p.sizes.ui(12.)))
                .line_height(px(p.sizes.ui(18.)))
        };
        match &self.items[i] {
            Item::Row(row) => self.row(i, row, p, tones, window, cx).into_any_element(),
            Item::KeyTools(count) => {
                let tools = self.key_tools(*count, p, tones, cx).flex_none().w_full();
                tools.max_w(px(COLUMN_W)).into_any_element()
            }
            Item::Key(row) => {
                let row = self.key_row(i, row, p, tones, cx);
                row.max_w(px(COLUMN_W)).into_any_element()
            }
            Item::Title(title) if tones.has_title_in() => {
                let words = h_flex().child(tones.title_words(title, p));
                tones.title_in(words, p).into_any_element()
            }
            Item::Title(title) => div()
                .flex_none()
                .w_full()
                .max_w(px(COLUMN_W))
                .when(
                    i > 0 && matches!(self.items[i - 1], Item::Row(_) | Item::Key(_)),
                    |d| d.mt(px(28.)),
                )
                .mb(px(8.))
                .text_size(px(p.sizes.ui(15.)))
                .line_height(px(p.sizes.ui(22.)))
                .font_weight(FontWeight::SEMIBOLD)
                .map(|d| tones.title.plain(d, p.text))
                .child(title.clone())
                .into_any_element(),
            Item::Waits => {
                let review = div()
                    .id("review")
                    .debug_selector(|| "review".into())
                    .tab_stop(true)
                    .focusable()
                    .flex_none();
                let review = press(review, cx, |this, window, cx| {
                    this.act(&Act::Review, window, cx);
                });
                note("settings-waits")
                    .child(div().flex_1().min_w_0().child(
                        "The scripts of this vault wait for you. rnote does not use what they set.",
                    ))
                    .child(boxed(review, &"Review...".into(), p))
                    .into_any_element()
            }
            Item::Problem(why) => note("settings-problem")
                .text_color(fill(p.error))
                .child(div().flex_1().min_w_0().child(why.clone()))
                .into_any_element(),
            Item::Nothing(text) => div()
                .debug_selector(|| "settings-nothing".into())
                .flex_none()
                .w_full()
                .py(px(60.))
                .text_center()
                .text_color(fill(p.muted))
                .child(text.clone())
                .into_any_element(),
            _ => {
                let item = self.theme_item(i, p, tones, window, cx);
                let item = item.flex_none().w_full().max_w(px(self.width()));
                // The row number keeps the ids of two rows apart.
                item.id(("theme", i)).into_any_element()
            }
        }
    }

    /// `item` as its slice of the box around its group. Each item stays a child of the page,
    /// which finds a row by its place.
    fn in_group(&self, i: usize, item: AnyElement, cards: &Cards) -> AnyElement {
        let is_title = |i: usize| matches!(self.items[i], Item::Title(_) | Item::Head(..));
        let is_member = |i: usize| {
            let row = &self.items[i];
            is_title(i)
                || matches!(
                    row,
                    Item::Row(_)
                        | Item::Key(_)
                        | Item::Skins
                        | Item::SkinOption(_)
                        | Item::Themes(_)
                        | Item::Part(_)
                        | Item::More
                        | Item::Share
                )
        };
        if !cards.has_group() || !is_member(i) {
            return item;
        }
        let slot = div().flex_none().w_full().max_w(px(self.width()));
        if is_title(i) {
            let slot = slot.when(cards.has_title_in() && i > 0, |d| d.mt(px(18.)));
            return slot.child(item).into_any_element();
        }
        let is_joined = i > 0 && is_member(i - 1);
        let first = !is_joined || is_title(i - 1) && !cards.has_title_in();
        let next = i + 1;
        let last = next == self.items.len() || !is_member(next) || is_title(next);
        let slot = slot
            .px(px(14.))
            .when(first, |d| d.pt(px(6.)))
            .when(last, |d| d.pb(px(10.)));
        cards
            .group
            .slice(slot, first, last)
            .child(item)
            .into_any_element()
    }

    fn has_list(&self) -> bool {
        self.menu.is_some() || self.look.has_popup()
    }

    fn close_lists(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.close_popup(window, cx);
        cx.notify();
    }

    /// The left edge of the rows, from the left edge of the page.
    fn column_x(&self, narrow: bool) -> f32 {
        let nav = if narrow { NAV_ICONS_W } else { NAV_W };
        let page = self.area.size.width.as_f32() - nav;
        ((page - self.width()) / 2.).max(20.)
    }

    fn width(&self) -> f32 {
        match self.page == Page::Appearance && self.query.is_empty() {
            true => PAGE_W,
            false => COLUMN_W,
        }
    }
}

fn nav_box(name: &'static str, on: bool, narrow: bool, p: Skin, tones: Tones) -> Stateful<Div> {
    h_flex()
        .id(name)
        .debug_selector(move || format!("nav-{name}"))
        .tab_stop(true)
        .focusable()
        .flex_none()
        .w_full()
        .h(px(30.))
        .px(px(9.))
        .gap(px(9.))
        .rounded(px(p.sizes.corner(6.)))
        .border_1()
        .border_color(tint(p.line, 0.))
        .when(narrow, |d| {
            d.justify_center()
                .px_0()
                .tooltip(move |window, cx| crate::dress::hint(name, window, cx))
        })
        .when(on, |d| d.bg(fill(tones.on)).font_weight(MEDIUM))
        .hover(|d| d.bg(fill(tones.on)))
        .focus_visible(|d| d.border_color(fill(p.text)))
}

fn nav_item(
    name: &'static str,
    icon: &'static str,
    on: bool,
    narrow: bool,
    p: Skin,
    tones: Tones,
) -> Stateful<Div> {
    nav_box(name, on, narrow, p, tones)
        .child(Icon::default().data(icon.as_bytes()).size(px(15.)))
        .when(!narrow, |d| d.child(name))
}

/// The dot that says that a newer rnote is ready.
pub(crate) fn news(p: Skin) -> Div {
    div()
        .absolute()
        .debug_selector(|| "news".into())
        .size(px(6.))
        .rounded_full()
        .bg(fill(p.accent))
}

/// The box around buttons of which one is on.
pub(crate) fn segments(p: Skin, tones: Tones) -> Div {
    h_flex()
        .flex_none()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(p.sizes.corner(7.)))
        .map(|d| tones.field(d, p))
}

pub(crate) fn segment(
    name: impl Into<SharedString>,
    id: impl FnOnce() -> String + 'static,
    on: bool,
    p: Skin,
) -> Stateful<Div> {
    let name = name.into();
    div()
        .id(name.clone())
        .debug_selector(id)
        .tab_stop(true)
        .focusable()
        .h(px(24.))
        .px(px(11.))
        .flex()
        .items_center()
        .rounded(px(p.sizes.corner(5.)))
        .text_size(px(p.sizes.ui(12.)))
        .border_1()
        .border_color(tint(p.line, 0.))
        .text_color(fill(if on { p.text } else { p.muted }))
        .when(on, |d| d.bg(fill(p.page)).border_color(fill(p.line)))
        .hover(|d| d.text_color(fill(p.text)))
        .focus_visible(|d| d.border_color(fill(p.text)))
        .child(name)
}

/// A button with a line around it, which no skin changes.
pub(crate) fn boxed(button: Stateful<Div>, text: &SharedString, p: Skin) -> Stateful<Div> {
    button_box(button, text, p).hover(|d| d.border_color(fill(p.muted)))
}

fn button_box(button: Stateful<Div>, text: &SharedString, p: Skin) -> Stateful<Div> {
    button
        .h(px(30.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(p.sizes.corner(7.)))
        .border_1()
        .border_color(fill(p.line))
        .bg(fill(p.page))
        .text_size(px(p.sizes.ui(13.)))
        .focus_visible(|d| d.border_color(fill(p.text)))
        .child(text.clone())
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let look = cx.global::<Look>();
        let (p, is_dark) = (look.skin(), look.is_dark());
        let tones = Tones::new(p, is_dark);
        let fills = fills(window);
        let draws = |this: &Self, cx: &App| {
            let drawn = this.drawn(cx).filter(|_| !this.is_asking());
            drawn.is_some_and(|drawn| drawn.read(cx).draws(Part::Settings, cx))
        };
        self.area = area(window, draws(self, cx));
        let width = self.area.size.width.as_f32();
        let narrow = width < NARROW;
        let tree = self.tree(width, fills, cx);
        // `before` is the settings of rnote, with their own ground.
        let has_all = tree.as_ref().is_some_and(|tree| tree.has_piece("before"));
        let is_drawn = tree.is_some() && !has_all;
        let is_asking = self.is_asking();
        self.look.is_plain.set(is_asking);
        let dress = |part| match is_asking {
            true => Dress::none(part, cx),
            false => Dress::new(part, cx),
        };
        let cards = Cards {
            tones,
            dress: dress(SkinPart::Setting),
            title: dress(SkinPart::SettingTitle),
            group: dress(SkinPart::SettingGroup),
            button: dress(SkinPart::ControlButton),
            field: dress(SkinPart::ControlField),
            switch: dress(SkinPart::ControlSwitch),
            keyboard: window.focused(cx),
            is_drawn,
        };
        let offer = self.offer_card(p, cx);
        let sample = self.sample(self.width(), is_drawn);
        let top = if sample.is_some() { 16. } else { 24. };
        let mut items = Vec::with_capacity(self.items.len());
        for i in 0..self.items.len() {
            let item = self.item(i, p, &cards, window, cx);
            items.push(self.in_group(i, item, &cards));
        }
        let has_paper = self.toast.is_some() && !is_asking;
        let paper = has_paper.then(|| self.drawn(cx)).flatten();
        let paper = paper.and_then(|drawn| Paper::new("message", &drawn, cx));
        let toast = self.toast.as_ref().map(|toast| {
            let (ground, text) = match toast.refused {
                true => (p.popup, p.error),
                false if paper.is_some() => (p.popup, p.text),
                false => (p.text, p.page),
            };
            let undo = toast.undo.then(|| {
                let undo = div()
                    .id("undo")
                    .debug_selector(|| "undo".into())
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Undo");
                press(undo, cx, |this, window, cx| this.undo(window, cx))
            });
            let own = h_flex()
                .gap(px(12.))
                .px(px(12.))
                .py(px(7.))
                .child(div().min_w_0().child(toast.text.clone()))
                .children(undo);
            div()
                .occlude()
                .debug_selector(|| "settings-toast".into())
                .absolute()
                .right(px(18.))
                .bottom(px(16.))
                .max_w(px(460.))
                .when(paper.is_none(), |d| {
                    d.rounded(px(p.sizes.corner(7.)))
                        .when(toast.refused, |d| d.border_1().border_color(fill(p.line)))
                        .bg(fill(ground))
                })
                .text_color(fill(text))
                .text_size(px(p.sizes.ui(12.)))
                .line_height(px(p.sizes.ui(17.)))
                .child(match &paper {
                    Some(paper) => {
                        let me = cx.weak_entity();
                        let close = move |_: &mut Window, cx: &mut App| {
                            let close = |this: &mut Self, cx: &mut Context<Self>| {
                                this.toast = None;
                                cx.notify();
                            };
                            me.update(cx, close).ok();
                        };
                        paper.around(own, p, shadow(), close, cx)
                    }
                    None => own,
                })
        });
        // Under the open list, so a click beside it only closes it.
        let cover = self.has_list().then(|| {
            let cover = div().absolute().inset_0().occlude().on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_lists(window, cx)),
            );
            deferred(cover)
        });
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(offer)
            .children(sample)
            .child(if self.shows_code() {
                self.code_page(items, p, &cards, cx).into_any_element()
            } else {
                v_flex()
                    .id(self.page.title())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(!is_drawn, |d| d.items_center().px(px(20.)))
                    .pt(px(if is_drawn { 0. } else { top }))
                    .pb(px(44.))
                    .children(items)
                    .into_any_element()
            });
        let page = match is_drawn {
            true => page,
            false => {
                let nav = self.nav(narrow, fills, p, &cards, window, cx);
                let bar = self.bar(narrow, fills, p, &cards, window, cx);
                let page = v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(has_all, |d| d.bg(fill(p.page)))
                    .child(bar)
                    .child(page.min_h_0());
                div().size_full().flex().child(nav).child(page)
            }
        };
        let is_skinned = tree.is_some();
        // A skin that says nothing about its corners has square ones, as in the window.
        let corners = tree.as_ref().map_or([PANEL_CORNER; 4], |tree| {
            tree.style.look.round.unwrap_or_default()
        });
        let drawn = match tree {
            Some(tree) => self.skinned(&tree, page.into_any_element(), p, &cards, cx),
            None => Some(page),
        };
        let strip = (is_skinned && fills).then(|| {
            let strip = div().absolute().top_0().left_0().w_full().h(px(BAR_H));
            frame::drag_row(strip, window)
        });
        let rooms = div().size_full().relative().children(strip).children(drawn);
        let panel = div()
            .key_context("Settings")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                // The find panel of the text is open there.
                if !this.code_has_focus(window, cx) {
                    this.focus_search(window, cx);
                }
            }))
            .when(self.takes_undo(window, cx) && self.can_undo(), |d| {
                d.on_action(cx.listener(|this, _: &Undo, window, cx| this.undo(window, cx)))
            })
            .debug_selector(|| "settings".into())
            .relative()
            .flex()
            .map(|d| match fills {
                true => frame::round_page(d.size_full().bg(fill(p.page)), cx),
                false => {
                    let [top_left, top_right, bottom_right, bottom_left] = corners.map(px);
                    d.w(self.area.size.width)
                        .h(self.area.size.height)
                        .occlude()
                        .rounded_tl(top_left)
                        .rounded_tr(top_right)
                        .rounded_br(bottom_right)
                        .rounded_bl(bottom_left)
                        .shadow_2xl()
                        .bg(fill(p.page))
                        .when(!is_skinned, |d| d.border_1().border_color(fill(p.line)))
                }
            })
            .text_color(fill(p.text))
            .child(rooms)
            .children(toast)
            .children(cover);
        if fills {
            return panel.into_any_element();
        }
        // The colors of the note behind have to look right while someone changes them.
        let shade = match self.page == Page::Appearance && self.query.is_empty() {
            true => 0.,
            false if is_dark => 0.5,
            false => 0.28,
        };
        let leave = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if this.has_list() {
                return this.close_lists(window, cx);
            }
            cx.emit(SettingsEvent::Close);
        };
        // A drag of it moves the window, so it waits for the end of the click.
        let strip = div().absolute().top_0().left_0().w_full().h(px(HEADER_H));
        let strip = strip.id("settings-top").occlude();
        let strip = strip.on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
            if click.click_count() == 1 && !frame::has_moved(cx) {
                leave(this, window, cx);
            }
        }));
        div()
            .id("settings-behind")
            .debug_selector(|| "settings-behind".into())
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(tint(Color(0), shade))
            .map(|d| frame::round(d, frame::ALL, window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, press: &MouseDownEvent, window, cx| {
                    // The second press of a double click must not hide why a text was refused.
                    if press.click_count == 1 {
                        leave(this, window, cx);
                    }
                }),
            )
            .child(frame::drag_row(strip, window))
            .child(panel)
            .into_any_element()
    }
}
