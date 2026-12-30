//! The list of what can come next in the text.

use std::rc::Rc;

use gpui_kit::component::{VirtualListScrollHandle, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::*;
use gpui_kit::{
    AvailableSpace, Context, Div, MouseButton, ScrollStrategy, Window, canvas, deferred, div, font,
    point, px, size,
};
use rnote_client::script::complete::{Found, Item, complete, take};
use rnote_client::script::theme::SkinPart;

use super::super::SettingsView;
use super::super::draw::Tones;
use crate::dress::Dress;
use crate::style::MEDIUM;
use crate::theme::{Look, Skin, fill};

const WIDTH: f32 = 330.0;
const HEIGHT: f32 = 264.0;
/// The space between the list and the line, and the edge of the window.
const GAP: f32 = 4.0;
const EDGE: f32 = 8.0;
/// The space around the rows with the border, and the one over and under the text of a row.
const PAD: f32 = 5.0;
const ROW_PAD: f32 = 4.0;
/// A longer type goes on a line of its own.
const SHORT_TYPE: usize = 12;

pub(super) struct List {
    /// The caret that the list is for.
    pub caret: usize,
    /// How many letters are between the start of the word and the caret.
    typed: usize,
    found: Found,
    marked: usize,
    scroll: VirtualListScrollHandle,
}

#[cfg(test)]
impl List {
    pub fn labels(&self) -> Vec<String> {
        let items = self.found.items.iter();
        items.map(|item| item.label.clone()).collect()
    }
}

impl SettingsView {
    /// Opens the list at the caret, or closes it when nothing fits. Without `asked` it needs a
    /// letter, a quote or a space after some text, so Return on an empty line stays Return.
    pub(in super::super) fn open_list(&mut self, asked: bool, cx: &mut Context<Self>) {
        self.code.list = None;
        let Some(buffer) = self.code.buffer(self.scope).filter(|_| self.shows_code()) else {
            return;
        };
        let editor = buffer.editor.read(cx);
        let caret = editor.cursor();
        if editor.is_composing() || !editor.selected_range().is_empty() {
            return;
        }
        let mut lexed = buffer.lexed.borrow_mut();
        lexed.read(editor.text());
        let before = &lexed.text[..caret];
        let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
        let invites = match line.chars().next_back() {
            Some(' ') => !line.trim().is_empty(),
            Some(c) => c.is_alphanumeric() || matches!(c, '"' | '\'' | '_' | '$' | '#'),
            None => false,
        };
        if !asked && !invites {
            return;
        }
        let names = self.look.fonts.as_ref().map_or(&[][..], |names| &names.all);
        let found = complete(&lexed.text, &lexed.tokens, caret, names);
        let list = found.map(|found| List {
            caret,
            typed: before[found.range.start..].chars().count(),
            found,
            marked: 0,
            scroll: VirtualListScrollHandle::new(),
        });
        drop(lexed);
        self.code.list = list;
        cx.notify();
    }

    pub(in super::super) fn close_list(&mut self, cx: &mut Context<Self>) {
        if self.code.list.take().is_some() {
            cx.notify();
        }
    }

    /// Marks the item above or below, around the ends.
    pub(super) fn step_list(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(list) = &mut self.code.list else {
            return;
        };
        let count = list.found.items.len();
        list.marked = (list.marked + if down { 1 } else { count - 1 }) % count;
        // Only a row outside of the list moves it.
        list.scroll
            .scroll_to_item(list.marked, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Puts the item `i` in the text, or the marked one.
    pub(super) fn take_item(
        &mut self,
        i: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.scope;
        let Some((list, buffer)) = self.code.list.take().zip(self.code.slot(scope).as_mut()) else {
            return;
        };
        let item = &list.found.items[i.unwrap_or(list.marked)];
        let edit = take(&buffer.text(cx), &list.found.range, item);
        buffer.took = true;
        buffer.replace(edit.range, edit.text, edit.caret..edit.caret, window, cx);
        cx.notify();
    }

    /// The open list under the word at the caret, or over it where there is no room.
    pub(super) fn code_list(
        &self,
        p: Skin,
        tones: Tones,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let list = self.code.list.as_ref()?;
        let editor = self.code.buffer(self.scope)?.editor.clone();
        let items = list.found.items.iter();
        let line = line_height(&Dress::new(SkinPart::Menu, cx));
        let heights = items.map(|item| 2. * ROW_PAD + line * lines(item) as f32);
        let sizes: Vec<_> = heights.map(|h| size(px(0.), px(h))).collect();
        let height = sizes.iter().map(|s| s.height).sum::<gpui_kit::Pixels>();
        let height = (height + px(2. * PAD)).min(px(HEIGHT));
        let rows = move |this: &mut Self,
                         range: std::ops::Range<usize>,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(list) = &this.code.list else {
                return Vec::new();
            };
            let shown = range.filter_map(|i| Some((i, list.found.items.get(i)?)));
            let rows = shown.map(|(i, item)| {
                row(item, i == list.marked, tones, cx)
                    .id(("item", i))
                    .debug_selector(move || format!("item-{i}"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            // The keyboard stays in the text.
                            window.prevent_default();
                            cx.stop_propagation();
                            this.take_item(Some(i), window, cx);
                        }),
                    )
            });
            rows.collect()
        };
        let rows = v_virtual_list(cx.entity(), "code-rows", Rc::new(sizes), rows);
        let dress = Dress::new(SkinPart::Menu, cx);
        let list_el = v_flex()
            .id("code-list")
            .debug_selector(|| "code-list".into())
            .w(px(WIDTH))
            .h(height)
            .p(px(PAD - 1.))
            .rounded(px(p.sizes.corner(8.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(tones.card))
            .text_color(fill(p.text))
            .text_size(px(p.sizes.ui(12.5)))
            .shadow_lg()
            .occlude()
            .map(|d| dress.frame(d))
            .child(rows.track_scroll(&list.scroll).size_full());
        let typed = list.typed as f32;
        let code_font = font(cx.global::<Look>().fonts.code.clone());
        let place = canvas(
            move |_, window, cx| {
                let caret = editor.read(cx).prepaint_caret_geometry()?;
                let (cursor, pane) = (caret.cursor_bounds(), caret.input_bounds());
                let fonts = window.text_system();
                let id = fonts.resolve_font(&code_font);
                let letter = fonts.layout_width(id, px(super::draw::TEXT), 'm');
                let mut list = list_el.into_any_element();
                let size = list.layout_as_root(AvailableSpace::min_size(), window, cx);
                let left = pane.left() + px(EDGE);
                let right = pane.right() - size.width - px(EDGE);
                let x = (cursor.left() - letter * typed).min(right).max(left);
                let under = cursor.bottom() + px(GAP);
                let has_room =
                    under + size.height + px(EDGE) <= crate::frame::inside(window).bottom();
                let y = match has_room {
                    true => under,
                    false => cursor.top() - size.height - px(GAP),
                };
                list.prepaint_at(point(x, y), window, cx);
                Some(list)
            },
            |_, list, window, cx| {
                if let Some(mut list) = list {
                    list.paint(window, cx);
                }
            },
        );
        Some(deferred(place.absolute().size_0()).with_priority(1))
    }
}

fn lines(item: &Item) -> usize {
    1 + usize::from(item.kind.len() > SHORT_TYPE)
}

/// The same for each row, as a skin can give the marked one bigger words.
fn line_height(dress: &Dress) -> f32 {
    let of = |is_marked| dress.inside(is_marked).sizes.ui(17.);
    of(false).max(of(true))
}

fn row(item: &Item, marked: bool, tones: Tones, cx: &mut Context<SettingsView>) -> Div {
    let code = cx.global::<Look>().fonts.code.clone();
    let dress = Dress::new(SkinPart::Menu, cx);
    let (p, on) = (dress.inside(marked), fill(tones.on));
    let kind = || {
        div()
            .font_family(code.clone())
            .text_size(px(p.sizes.ui(11.)))
            .text_color(fill(p.muted))
            .truncate()
            .child(item.kind.clone())
    };
    let is_short = lines(item) == 1;
    let first = h_flex()
        .w_full()
        .gap(px(10.))
        .children(item.color.map(|color| {
            div()
                .debug_selector(|| "swatch".into())
                .flex_none()
                .size(px(12.))
                .rounded(px(3.))
                .border_1()
                .border_color(fill(p.line))
                .bg(fill(color))
        }))
        .child(
            div()
                .flex_none()
                .font_family(code.clone())
                .font_weight(MEDIUM)
                .text_size(px(p.sizes.ui(12.)))
                .child(item.label.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(fill(p.muted))
                .child(item.help.clone()),
        )
        .when(is_short, |d| d.child(kind().flex_none()));
    v_flex()
        .flex_none()
        .w_full()
        .px(px(8.))
        .py(px(ROW_PAD))
        .line_height(px(line_height(&dress)))
        .map(|d| dress.row(d.rounded(px(p.sizes.corner(5.)))))
        .cursor_pointer()
        .when(marked, |d| dress.lit(d, on))
        .hover(|d| dress.lit(d, on))
        .child(first)
        .when(!is_short, |d| d.child(kind()))
}
