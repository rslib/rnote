//! The open list of fonts with its search.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollStrategy,
    SharedString, Subscription, UniformListScrollHandle, Window, div, px, uniform_list,
};
use rnote_client::script::theme::{FontName, SAME, SkinPart};

use super::drag::Pick;
use crate::dress::Dress;
use crate::fonts::{self, FontNames};
use crate::theme::{Look, fill, line_of};
use crate::workspace::bare;

pub const LIST_W: f32 = 260.0;
const ROW_H: f32 = 28.0;
const ROWS: usize = 9;
/// The size of the names.
const NAME: f32 = 14.0;
const SEARCH_H: f32 = 30.0;
/// These have no letters, so their own name in them says nothing.
const SYMBOLS: [&str; 7] = [
    "Bodoni Ornaments",
    "Symbol",
    "Webdings",
    "Wingdings",
    "Wingdings 2",
    "Wingdings 3",
    "Zapf Dingbats",
];

pub struct FontList {
    names: Arc<FontNames>,
    /// The names in the order of the list: the ones of rnote, then those of the device.
    all: Vec<SharedString>,
    /// Places in `all`.
    found: Vec<usize>,
    /// The marked row, a place in `found`.
    at: usize,
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    _events: Subscription,
}

impl EventEmitter<Pick<SharedString>> for FontList {}

impl Focusable for FontList {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl FontList {
    pub fn new(
        font: FontName,
        now: &str,
        names: Arc<FontNames>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut all = vec![SharedString::new_static(font.default_name())];
        if font == FontName::Heading {
            all.push(SharedString::new_static(fonts::SYSTEM));
        }
        let own = all.len();
        let first: &[SharedString] = match font {
            FontName::Code => &names.one_width,
            _ => &[],
        };
        let rest = names.all.iter().filter(|name| !first.contains(name));
        let device = first.iter().chain(rest).cloned();
        let device: Vec<SharedString> = device.filter(|name| !all[..own].contains(name)).collect();
        all.extend(device);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search fonts"));
        let events = cx.subscribe_in(&search, window, |this, input, ev, _, cx| {
            if let InputEvent::Change = ev {
                let query = input.read(cx).value().trim().to_lowercase();
                this.find(&query, cx);
            }
        });
        let at = all.iter().position(|name| name == now).unwrap_or(0);
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(at, ScrollStrategy::Center);
        Self {
            names,
            found: (0..all.len()).collect(),
            all,
            at,
            search,
            scroll,
            _events: events,
        }
    }

    fn find(&mut self, query: &str, cx: &mut Context<Self>) {
        let found = |i: &usize| self.all[*i].to_lowercase().contains(query);
        self.found = (0..self.all.len()).filter(found).collect();
        self.at = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.emit(match self.marked() {
            Some(name) if !query.is_empty() => Pick::Try(name),
            _ => Pick::Leave,
        });
        cx.notify();
    }

    pub fn marked(&self) -> Option<SharedString> {
        self.found.get(self.at).map(|&i| self.all[i].clone())
    }

    #[cfg(test)]
    pub fn names_in_order(&self) -> Vec<SharedString> {
        self.found.iter().map(|&i| self.all[i].clone()).collect()
    }

    fn mark(&mut self, at: usize, cx: &mut Context<Self>) {
        if at != self.at && at < self.found.len() {
            self.at = at;
            cx.emit(Pick::Try(self.all[self.found[at]].clone()));
            cx.notify();
        }
    }

    pub fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let to = match down {
            true => self.at + 1,
            false => self.at.saturating_sub(1),
        };
        self.mark(to, cx);
        self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
    }

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let look = cx.global::<Look>();
        let on = fill(look.skin().text.over(look.skin().page, 9));
        let window_font = look.fonts.window.clone();
        let dress = Dress::new(SkinPart::Menu, cx);
        range
            .map(|at| {
                let p = dress.inside(at == self.at);
                let name = self.all[self.found[at]].clone();
                let is_plain = name == SAME
                    || name == fonts::SYSTEM
                    || SYMBOLS.contains(&name.as_ref())
                    || !self.names.has(&name);
                let family = match is_plain {
                    true => window_font.clone(),
                    false => name.clone(),
                };
                let id = name.clone();
                div()
                    .id(("font", at))
                    .debug_selector(move || format!("font-{id}"))
                    .w_full()
                    .h(px(height_of(&dress, ROW_H)))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .map(|d| dress.row(d.rounded(px(p.sizes.corner(5.)))))
                    .cursor_pointer()
                    .when(at == self.at, |d| dress.lit(d, on))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(family)
                            .text_size(px(p.sizes.ui(NAME)))
                            .child(name),
                    )
                    // A list that scrolls under a still pointer marks nothing.
                    .on_mouse_move(cx.listener(move |this, _, _, cx| this.mark(at, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.at = at;
                        if let Some(name) = this.marked() {
                            cx.emit(Pick::Take(name));
                        }
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// The most that the list takes, with its edges.
pub fn height(cx: &App) -> f32 {
    let dress = Dress::new(SkinPart::Menu, cx);
    height_of(&dress, SEARCH_H) + height_of(&dress, ROW_H) * ROWS as f32 + 14.
}

/// `own`, or more when the words of a skin need it.
fn height_of(dress: &Dress, own: f32) -> f32 {
    match dress.is_none() {
        true => own,
        false => {
            let words = |is_marked| line_of(dress.inside(is_marked).sizes.ui(NAME));
            dress.height(own).max(words(false)).max(words(true))
        }
    }
}

impl Render for FontList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dress = Dress::new(SkinPart::Menu, cx);
        let p = dress.inside(false);
        let this = cx.entity();
        let count = self.found.len();
        let height = px(height_of(&dress, ROW_H) * count.clamp(1, ROWS) as f32);
        let list = match count {
            0 => div()
                .h(height)
                .px(px(9.))
                .flex()
                .items_center()
                .text_color(fill(p.muted))
                .child("No font found")
                .into_any_element(),
            _ => uniform_list("fonts", count, move |range, _, cx| {
                this.update(cx, |this, cx| this.rows(range, cx))
            })
            .track_scroll(&self.scroll)
            .h(height)
            .into_any_element(),
        };
        v_flex()
            .debug_selector(|| "font-list".into())
            .w(px(LIST_W))
            .p(px(4.))
            .rounded(px(p.sizes.corner(8.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.page))
            .shadow_md()
            .occlude()
            .map(|d| dress.frame(d))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(height_of(&dress, SEARCH_H)))
                    .px(px(9.))
                    .mb(px(4.))
                    .border_b_1()
                    .border_color(fill(p.line))
                    .child(bare(&self.search, p.sizes.ui(13.)).text_color(fill(p.text))),
            )
            .child(list)
    }
}
