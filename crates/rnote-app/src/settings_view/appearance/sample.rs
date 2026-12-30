//! A small rnote that shows the theme while someone changes it.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, EventEmitter, FontWeight, SharedString, Stateful, Window, div, px};
use rnote_client::script::theme::ColorName;

use crate::theme::{Color, Look, fill, tint};

pub const SAMPLE_H: f32 = 232.0;
const SIDE_W: f32 = 108.0;
/// The sidebar goes away in a window narrower than this.
const NO_SIDE: f32 = 620.0;
/// The parts are this much smaller than in a note.
const TEXT: f32 = 0.82;
const TITLE: f32 = 0.68;
const COLUMN: f32 = 0.62;
const CODE: f32 = 11.5;

pub struct Sample {
    look: Look,
    #[cfg(test)]
    pub draws: usize,
}

/// A click on the part with this color.
impl EventEmitter<ColorName> for Sample {}

impl Sample {
    pub fn new(look: Look) -> Self {
        Self {
            look,
            #[cfg(test)]
            draws: 0,
        }
    }

    pub fn show(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.look != look {
            self.look = look;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn look(&self) -> &Look {
        &self.look
    }

    /// `el` with a line around it under the pointer. A click goes to the row of `name`.
    fn part(
        &self,
        el: Div,
        name: ColorName,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let group = SharedString::new_static(id);
        let out = matches!(name, ColorName::Page | ColorName::Sidebar);
        let line = div()
            .absolute()
            .inset(px(if out { 0. } else { -2. }))
            .rounded(px(3.))
            .border_1()
            .border_color(tint(self.look.palette.accent, 0.))
            .group_hover(group.clone(), |d| {
                d.border_color(fill(self.look.palette.accent))
            });
        el.id(id)
            .debug_selector(move || format!("sample-{id}"))
            .group(group)
            .relative()
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(name);
            }))
            .child(line)
    }

    fn side(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (p, sizes) = (self.look.palette, self.look.sizes);
        let row = |name: &'static str| {
            div()
                .flex()
                .items_center()
                .h(px(sizes.row_height))
                .px(px(7.))
                .rounded(px(sizes.radius))
                .child(name)
        };
        let side = v_flex()
            .flex_none()
            .w(px(SIDE_W))
            .h_full()
            .px(px(7.))
            .py(px(12.))
            .bg(fill(p.sidebar))
            .border_r_1()
            .border_color(fill(p.line))
            .font_family(self.look.fonts.window.clone())
            .text_size(px(sizes.ui_size))
            .child(row("Morning").bg(fill(p.text.over(p.sidebar, 6))))
            .child(row("").text_color(fill(p.muted)).child(self.part(
                div().child("Reading"),
                ColorName::Muted,
                "muted",
                cx,
            )))
            .child(row("Garden"))
            .child(row("Recipes"));
        self.part(side, ColorName::Sidebar, "sidebar", cx)
    }

    fn page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (p, sizes, fonts) = (self.look.palette, self.look.sizes, &self.look.fonts);
        let size = sizes.text_size * TEXT;
        let line = (size * sizes.line_height).round();
        let word = |text: &'static str| div().whitespace_nowrap().child(text);
        let title = div()
            .font_family(fonts.heading.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(sizes.title_size * TITLE))
            .line_height(px((sizes.title_size * TITLE * 1.2).round()))
            .child("A quiet morning");
        let caret = div()
            .flex_none()
            .w(px(1.5))
            .h(px(size * 1.1))
            .bg(fill(p.accent));
        let text = h_flex()
            .flex_wrap()
            .items_center()
            .child(self.part(word("Coffee, then the "), ColorName::Text, "text", cx))
            .child(self.part(
                word("reading list").border_b_1().border_color(fill(p.link)),
                ColorName::Link,
                "link",
                cx,
            ))
            .child(word(". "))
            .child(self.part(
                word("Found text").bg(fill(p.highlight)),
                ColorName::Highlight,
                "highlight",
                cx,
            ))
            .child(word(" and "))
            .child(self.part(
                word("picked text").bg(fill(p.selection)),
                ColorName::Selection,
                "selection",
                cx,
            ))
            .child(self.part(caret, ColorName::Accent, "accent", cx));
        let code_word = |text: &'static str, color: Color| word(text).text_color(fill(color));
        let code = v_flex()
            .px(px(10.))
            .py(px(7.))
            .rounded(px(sizes.radius))
            .bg(fill(p.popup))
            .font_family(fonts.code.clone())
            .text_size(px(CODE))
            .line_height(px((CODE * 1.55).round()))
            .child(h_flex().child(self.part(
                code_word("// Water the garden", p.comment),
                ColorName::Comment,
                "comment",
                cx,
            )))
            .child(
                h_flex()
                    .child(self.part(
                        code_word("const", p.keyword),
                        ColorName::Keyword,
                        "keyword",
                        cx,
                    ))
                    .child(word(" days: "))
                    .child(self.part(code_word("Day", p.r#type), ColorName::Type, "type", cx))
                    .child(word(" = plan("))
                    .child(self.part(
                        code_word("\"tomatoes\"", p.string),
                        ColorName::String,
                        "string",
                        cx,
                    ))
                    .child(word(", "))
                    .child(self.part(code_word("3", p.number), ColorName::Number, "number", cx))
                    .child(word(");")),
            );
        let callout = h_flex()
            .pl(px(9.))
            .border_l_2()
            .border_color(fill(p.note))
            .child(
                word("Note ")
                    .font_weight(FontWeight::BOLD)
                    .text_color(fill(p.note)),
            )
            .child(word("Sow after the last frost."));
        let column = v_flex()
            .w_full()
            .max_w(px(sizes.column() * COLUMN))
            .gap(px(6.))
            .child(h_flex().child(self.part(title, ColorName::Text, "title", cx)))
            .child(text)
            .child(self.part(code, ColorName::Popup, "popup", cx).mb(px(1.)))
            .child(h_flex().child(self.part(callout, ColorName::Note, "note", cx)));
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .overflow_hidden()
            .px(px(18.))
            .py(px(14.))
            .font_family(fonts.text.clone())
            .text_size(px(size))
            .line_height(px(line))
            .child(column);
        self.part(page, ColorName::Page, "page", cx)
    }
}

impl Render for Sample {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let p = self.look.palette;
        let has_side = crate::frame::inside(window).size.width.as_f32() >= NO_SIDE;
        // The line around it is of the window, so the sample has its edge in any theme.
        let q = cx.global::<Look>().skin();
        h_flex()
            .debug_selector(|| "sample".into())
            .flex_none()
            .w_full()
            .h(px(SAMPLE_H))
            .rounded(px(q.sizes.corner(9.)))
            .border_1()
            .border_color(fill(q.line))
            .overflow_hidden()
            .bg(fill(p.page))
            .text_color(fill(p.text))
            .when(has_side, |d| d.child(self.side(cx)))
            .child(self.page(cx))
    }
}
