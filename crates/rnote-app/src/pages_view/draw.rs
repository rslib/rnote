use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, CursorStyle, Div, MouseButton, MouseDownEvent, ObjectFit, Pixels, Render,
    ScrollEvent, SharedString, Stateful, Window, canvas, deferred, div, img, px, white,
};
use rnote_pages::{Citations, Look as PageLook, Paper, Setup};

use super::{DESK_PAD, Doc, Export, PAGE_GAP, PagesEvent, PagesView};
use crate::dress::Dress;
use crate::settings_view::{Tones, boxed, segment, segments};
use crate::theme::{Look, Skin, fill, window_font};
use rnote_client::script::theme::SkinPart;
use rnote_core::is_style_path;

const BAR_H: f32 = 44.0;
const FOOT_H: f32 = 32.0;
const PAD: f32 = 14.0;
/// The bar beside the line of the caret, in pt.
const MARK_W: f32 = 2.0;
const MARK_H: f32 = 12.0;
/// From the text to that bar, in pt.
const MARK_GAP: f32 = 10.0;

const PAPERS: [(Paper, &str); 4] = [
    (Paper::A4, "A4"),
    (Paper::Letter, "Letter"),
    (Paper::Legal, "Legal"),
    (Paper::A5, "A5"),
];
/// Each style with a sample of it.
const STYLES: [(Citations, &str, &str); 5] = [
    (Citations::Ieee, "IEEE", "[2], in order of use"),
    (Citations::Acm, "ACM", "[1], by author"),
    (Citations::Apa, "APA", "(Daly, 2006)"),
    (Citations::Chicago, "Chicago", "(Daly 2006)"),
    (Citations::Nature, "Nature", "word\u{b2}"),
];
const STYLE_FILES: usize = 100;

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn style_name(style: &Citations) -> SharedString {
    if let Citations::File(path) = style {
        return file_name(path).to_string().into();
    }
    let known = STYLES.iter().find(|(known, ..)| known == style);
    known.map_or("", |(_, name, _)| name).into()
}

impl PagesView {
    fn button(
        &self,
        id: &'static str,
        text: &'static str,
        p: Skin,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let button = div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_none()
            .tab_stop(true)
            .focusable()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| run(this, cx)));
        boxed(button, &SharedString::new_static(text), p).h(px(28.))
    }

    /// Words that act on a click.
    fn link(
        &self,
        id: &'static str,
        text: impl Into<SharedString>,
        p: Skin,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_none()
            .tab_stop(true)
            .focusable()
            .cursor_pointer()
            .text_color(fill(p.text))
            .hover(|d| d.underline())
            .focus_visible(|d| d.underline())
            .on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
            .child(text.into())
    }

    fn bar(&self, p: Skin, tones: Tones, cx: &mut Context<Self>) -> Div {
        let setup = self.live.as_ref().map(|l| l.setup.clone());
        let setup = setup.unwrap_or_default();
        let choice = |name: &'static str, is_on, change: fn(&mut Setup), cx: &mut Context<Self>| {
            segment(name, move || format!("pages-{name}"), is_on, p)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.change_setup(change, cx)))
        };
        let (all, look) = (!setup.board_groups, setup.look);
        let choices = match &self.laid {
            _ if !self.is_board() => vec![
                choice(
                    "Book",
                    look == PageLook::Book,
                    |s| s.look = PageLook::Book,
                    cx,
                ),
                choice(
                    "Clean",
                    look == PageLook::Clean,
                    |s| s.look = PageLook::Clean,
                    cx,
                ),
                choice(
                    "Two columns",
                    look == PageLook::Columns,
                    |s| s.look = PageLook::Columns,
                    cx,
                ),
            ],
            Some(laid) if laid.has_groups => vec![
                choice("One page", all, |s| s.board_groups = false, cx),
                choice("Groups", !all, |s| s.board_groups = true, cx),
            ],
            _ => Vec::new(),
        };
        let has_choices = !choices.is_empty();
        let export = self.button("pages-export", "Export", p, cx, |this, cx| {
            this.export(false, cx)
        });
        h_flex()
            .relative()
            .flex_none()
            .w_full()
            .min_h(px(BAR_H))
            .flex_wrap()
            .py(px(7.))
            .px(px(PAD))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(fill(p.line))
            .children(has_choices.then(|| segments(p, tones).children(choices)))
            .child(div().flex_1())
            .child(
                self.button("pages-setup", "Page setup", p, cx, |this, cx| {
                    this.setup_open = !this.setup_open;
                    this.styles_open = false;
                    cx.notify();
                })
                .when(self.setup_open, |d| d.border_color(fill(p.muted))),
            )
            .child(export.bg(fill(p.text)).text_color(fill(p.page)))
            .children(self.setup_open.then(|| self.setup_card(p, tones, cx)))
    }

    fn setup_card(&self, p: Skin, tones: Tones, cx: &mut Context<Self>) -> AnyElement {
        let setup = self.live.as_ref().map(|l| l.setup.clone());
        let setup = setup.unwrap_or_default();
        let papers = PAPERS.map(|(paper, name)| {
            segment(
                name,
                move || format!("pages-{name}"),
                setup.paper == paper,
                p,
            )
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change_setup(|s| s.paper = paper, cx);
            }))
        });
        let numbers = [(true, "Show"), (false, "Hide")].map(|(on, name)| {
            let is_on = setup.page_numbers == on;
            segment(name, move || format!("pages-numbers-{name}"), is_on, p)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_setup(|s| s.page_numbers = on, cx);
                }))
        });
        let row = |name: &'static str, control: Div| {
            h_flex()
                .gap(px(18.))
                .items_center()
                .justify_between()
                .child(div().text_color(fill(p.muted)).child(name))
                .child(control)
        };
        let card = v_flex()
            .id("pages-setup-card")
            .debug_selector(|| "pages-setup-card".into())
            .absolute()
            .top(px(BAR_H - 2.))
            .right(px(PAD))
            .p(px(PAD))
            .gap(px(10.))
            .rounded(px(p.sizes.corner(9.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.popup))
            .shadow_md()
            .occlude()
            .text_size(px(p.sizes.ui(13.)))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.setup_open = false;
                cx.notify();
                // The press can be on the button, which must not open it again.
                cx.stop_propagation();
            }))
            .child(row("Paper", segments(p, tones).children(papers)))
            .child(row("Page numbers", segments(p, tones).children(numbers)))
            .child(row(
                "Citations",
                div().child(self.style_button(&setup.citations, p, cx)),
            ))
            .children(
                self.styles_open
                    .then(|| self.style_list(&setup.citations, p, tones, cx)),
            );
        deferred(card).into_any_element()
    }

    fn style_button(&self, now: &Citations, p: Skin, cx: &mut Context<Self>) -> Stateful<Div> {
        h_flex()
            .id("pages-citations")
            .debug_selector(|| "pages-citations".into())
            .w(px(200.))
            .h(px(28.))
            .px(px(10.))
            .gap(px(8.))
            .items_center()
            .justify_between()
            .rounded(px(p.sizes.corner(7.)))
            .border_1()
            .border_color(fill(if self.styles_open { p.muted } else { p.line }))
            .tab_stop(true)
            .focusable()
            .focus_visible(|d| d.border_color(fill(p.text)))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.styles_open = !this.styles_open;
                cx.notify();
            }))
            .child(div().min_w_0().truncate().child(style_name(now)))
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(12.))
                    .text_color(fill(p.muted)),
            )
    }

    fn style_list(
        &self,
        now: &Citations,
        p: Skin,
        tones: Tones,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let dress = Dress::new(SkinPart::Menu, cx);
        let on = fill(tones.on);
        let height = if dress.is_none() {
            28.
        } else {
            dress.height(28.)
        };
        let files = self.live.iter().flat_map(|l| l.files.iter());
        let files = files.filter(|path| is_style_path(path)).take(STYLE_FILES);
        let files: Vec<&str> = files.collect();
        let files = files.iter().map(|path| {
            let same = files.iter().filter(|p| file_name(p) == file_name(path));
            let name = if same.count() > 1 {
                path
            } else {
                file_name(path)
            };
            let style = Citations::File(path.to_string());
            (style, name, "a style file in your vault")
        });
        let rows = STYLES.into_iter().chain(files).enumerate();
        let rows = rows.map(|(i, (style, name, sample))| {
            let name = SharedString::from(name.to_string());
            let p = dress.inside(style == *now);
            let id = format!("pages-style-{name}");
            h_flex()
                .id(("pages-style", i))
                .debug_selector(move || id)
                .flex_none()
                .h(px(height))
                .px(px(8.))
                .gap(px(18.))
                .items_center()
                .justify_between()
                .map(|d| dress.row(d.rounded(px(p.sizes.corner(5.)))))
                .tab_stop(true)
                .focusable()
                .cursor_pointer()
                .when(style == *now, |d| dress.lit(d, on))
                .hover(|d| dress.lit(d, on))
                .focus_visible(|d| dress.lit(d, on))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.styles_open = false;
                    this.change_setup(|s| s.citations = style.clone(), cx);
                }))
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_none().text_color(fill(p.muted)).child(sample))
        });
        v_flex()
            .id("pages-styles")
            .debug_selector(|| "pages-styles".into())
            .max_h(px(260.))
            .overflow_y_scroll()
            .p(px(4.))
            .rounded(px(p.sizes.corner(7.)))
            .border_1()
            .border_color(fill(p.line))
            .map(|d| dress.frame(d))
            .children(rows)
    }

    /// A line under the bar that waits for an answer.
    fn question(&self, p: Skin, cx: &mut Context<Self>) -> Option<Div> {
        (self.export == Export::Asks).then(|| {
            h_flex()
                .flex_none()
                .flex_wrap()
                .px(px(PAD))
                .py(px(7.))
                .gap(px(10.))
                .items_center()
                .bg(fill(p.popup))
                .border_b_1()
                .border_color(fill(p.line))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.))
                        .child("This note is secret. The PDF is not encrypted."),
                )
                .child(self.button("pages-cancel", "Cancel", p, cx, |this, cx| {
                    this.export = Export::None;
                    cx.notify();
                }))
                .child(
                    self.button("pages-export-anyway", "Export anyway", p, cx, |this, cx| {
                        this.export(true, cx);
                    }),
                )
        })
    }

    fn page(&self, i: usize, p: Skin, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let laid = self.laid.as_ref()?;
        let size = laid.pages.get(i)?;
        let zoom = self.zoom(size);
        let mark = self.caret.and_then(|line| self.mark_of(line));
        let mark = mark.filter(|m| m.page == i).map(|m| {
            div()
                .debug_selector(|| "pages-mark".into())
                .absolute()
                .left(px((self.left_of(m) - MARK_GAP) * zoom))
                .top(px((m.y - MARK_W) * zoom))
                .w(px(MARK_W * zoom))
                .h(px(MARK_H * zoom))
                .rounded_full()
                .bg(fill(p.accent))
        });
        let bounds = self.bounds.clone();
        let measure = canvas(
            move |b, _, _| {
                bounds.borrow_mut().insert(i, b);
            },
            |_, _, _, _| {},
        );
        let image = self.images.get(&i).map(|(_, image)| {
            let image = img(image.clone()).size_full();
            image.object_fit(ObjectFit::Fill)
        });
        Some(
            div()
                .id(("pages-page", i))
                .debug_selector(move || format!("pages-page-{}", i + 1))
                .relative()
                .flex_none()
                .w(px(size.width * zoom))
                .h(px(size.height * zoom))
                .bg(white())
                .shadow_sm()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        let origin = this.bounds.borrow().get(&i).map(|b| b.origin);
                        let Some(at) = origin.map(|o| e.position - o) else {
                            return;
                        };
                        let pt = |v: Pixels| v.as_f32() / zoom;
                        if let Some(line) = this.line_at(i, [pt(at.x), pt(at.y)]) {
                            cx.emit(PagesEvent::GoTo(line));
                        }
                        cx.stop_propagation();
                    }),
                )
                .children(image)
                .children(mark)
                .child(measure.absolute().top_0().left_0().size_full()),
        )
    }

    fn desk(&self, tops: &[f32], p: Skin, tones: Tones, cx: &mut Context<Self>) -> AnyElement {
        let heights = self.laid.iter().flat_map(|l| &l.pages);
        let heights = heights.map(|page| page.height * self.zoom(page));
        let heights: Vec<f32> = heights.collect();
        let (top, height) = (self.view_top(), self.view_height());
        let is_near =
            |&i: &usize| tops[i] + heights[i] > top - height && tops[i] < top + 2.0 * height;
        let near: Vec<usize> = (0..tops.len()).filter(is_near).collect();
        let first = near.first().map_or(0.0, |&i| tops[i]);
        let end = tops.last().zip(heights.last());
        let end = end.map_or(0.0, |(top, height)| top + height + DESK_PAD);
        let pages = near.iter().filter_map(|&i| self.page(i, p, cx));
        let pages: Vec<_> = pages.collect();
        div()
            .id("pages-desk")
            .debug_selector(|| "pages-desk".into())
            .flex_1()
            .min_h_0()
            .bg(fill(tones.on))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
            .child(
                v_flex()
                    .w_full()
                    .h(px(end))
                    .pt(px(first))
                    .gap(px(PAGE_GAP))
                    .items_center()
                    .children(pages),
            )
            .into_any_element()
    }

    fn foot(&self, tops: &[f32], p: Skin, cx: &mut Context<Self>) -> Div {
        let count = tops.len();
        let at = match count {
            0 => String::new(),
            _ => format!("Page {} of {count}", self.page_in_view(tops) + 1),
        };
        let failed = self.laid.as_ref().map_or(0, |l| l.failed.len());
        let failed = (failed > 0).then(|| {
            let text = match failed {
                1 => "1 part is not drawn".to_string(),
                n => format!("{n} parts are not drawn"),
            };
            self.link("pages-failed", text, p, cx, |this, cx| {
                this.go_to_failed(cx)
            })
        });
        let unknown = self.laid.as_ref().map_or(0, |l| l.unknown.len());
        let unknown = (unknown > 0).then(|| {
            let text = match unknown {
                1 => "1 paper is not in a .bib file".to_string(),
                n => format!("{n} papers are not in a .bib file"),
            };
            self.link("pages-unknown", text, p, cx, |this, cx| {
                this.go_to_unknown(cx)
            })
        });
        let say = |text: SharedString| {
            div()
                .min_w_0()
                .truncate()
                .debug_selector(|| "pages-say".into())
                .child(text)
        };
        let export = match &self.export {
            Export::None | Export::Asks => None,
            Export::Saves => Some(say("Saving...".into())),
            Export::Failed(e) => Some(say(e.clone()).text_color(fill(p.error))),
            Export::Saved(file) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                let shown = file.clone();
                let link = self.link(
                    "pages-reveal",
                    crate::commands::SHOW_IN_FILES,
                    p,
                    cx,
                    move |_, cx| {
                        cx.reveal_path(&shown);
                    },
                );
                let saved = h_flex().gap(px(8.)).min_w_0();
                Some(saved.child(say(format!("Saved {name}").into())).child(link))
            }
        };
        let style = self.laid.as_ref().and_then(|l| l.bad_style.as_ref());
        let style = style.map(|path| {
            let text = format!("rnote cannot use {}", file_name(path));
            say(text.into()).debug_selector(|| "pages-bad-style".into())
        });
        let error = self.error.clone().filter(|_| count > 0);
        let error = error.map(|e| say(e).text_color(fill(p.error)));
        let is_beside = self.live.as_ref().is_some_and(|l| l.is_beside);
        // The pages of a secret note go away with its tab.
        let note = (!is_beside || !self.is_secret).then(|| {
            let text = match (is_beside, self.is_board()) {
                (true, false) => "Hide note",
                (false, false) => "Show note",
                (true, true) => "Hide board",
                (false, true) => "Show board",
            };
            self.link("pages-note", text, p, cx, move |_, cx| {
                cx.emit(PagesEvent::ShowNote(!is_beside));
            })
        });
        h_flex()
            .flex_none()
            .w_full()
            .h(px(FOOT_H))
            .px(px(PAD))
            .gap(px(PAD))
            .items_center()
            .border_t_1()
            .border_color(fill(p.line))
            .text_size(px(p.sizes.ui(12.)))
            .text_color(fill(p.muted))
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "pages-count".into())
                    .child(at),
            )
            .children(failed)
            .children(unknown)
            .children(style)
            .children(error)
            .children(export)
            .child(div().flex_1())
            .children(note)
    }

    fn message(&self, text: SharedString, p: Skin) -> Div {
        v_flex()
            .debug_selector(|| "pages-message".into())
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .p(px(DESK_PAD))
            .text_color(fill(p.muted))
            .child(text)
    }
}

impl Render for PagesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = cx.global::<Look>();
        let (p, tones) = (look.skin(), Tones::new(look.skin(), look.is_dark()));
        self.dpr = window.scale_factor();
        let root = v_flex()
            .id("rnote-pages")
            .size_full()
            .overflow_hidden()
            .bg(fill(p.page))
            .map(|d| crate::frame::round_page(d, cx))
            .track_focus(&self.focus)
            .key_context("Pages")
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui(13.)))
            .text_color(fill(p.text));
        match self.live.as_ref().map(|l| &l.doc) {
            Some(Doc::Locked) => {
                let open = self.button("pages-unlock", "Open the note", p, cx, |_, cx| {
                    cx.emit(PagesEvent::ShowNote(true));
                });
                let text = "The pages show when the note is unlocked.";
                return root.child(self.message(text.into(), p).child(open));
            }
            Some(Doc::None(why)) => {
                let why = why.clone();
                return root.child(self.message(why, p));
            }
            _ => {}
        }
        let tops = self.tops();
        self.follow_caret(&tops);
        self.draw_pages(&tops, cx);
        let body = match &self.error {
            _ if self.laid.is_some() => self.desk(&tops, p, tones, cx),
            Some(e) => self.message(e.clone(), p).into_any_element(),
            None => self
                .message("Making the pages...".into(), p)
                .into_any_element(),
        };
        root.child(self.bar(p, tones, cx))
            .children(self.question(p, cx))
            .child(body)
            .child(self.foot(&tops, p, cx))
    }
}
