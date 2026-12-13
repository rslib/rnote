//! The panes: nested splits, a tab row on each and a note in each.
//! A lone pane puts its tabs in the title bar instead.

pub mod layout;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, MouseButton, Subscription, Window, WindowControlArea, div, px,
};

use crate::note_view;
use crate::smoke;
use crate::style::{
    FOCUS_DOT, HEADER_H, HEADER_TAB_GAP, HEADER_TAB_PAD, KEY_HINT_PX, MEDIUM, PANE_STRIP_H,
    PANE_TAB_GAP, PANE_TAB_H, PANE_TAB_PAD, SIDEBAR_W, TAB_LINE_UNFOCUSED, UNDERLINE,
};
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::{NoteBody, Vault};
use layout::{Axis, Node, PaneId, Rect};

/// What one pane needs to draw, copied out of the vault.
struct PaneView {
    id: PaneId,
    tabs: Vec<String>,
    active: usize,
    body: Option<NoteBody>,
    focused: bool,
    width: f32,
}

pub struct Workspace {
    vault: Entity<Vault>,
    _sub: Subscription,
}

impl Workspace {
    pub fn new(vault: Entity<Vault>, cx: &mut Context<Self>) -> Workspace {
        let sub = cx.observe(&vault, |_, _, cx| cx.notify());
        Workspace { vault, _sub: sub }
    }

    /// The tabs of pane `v`, as plain text; the open one has the underline.
    fn tabs(
        &self,
        v: &PaneView,
        p: Palette,
        in_header: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = v.id;
        v.tabs
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let name = path.rsplit('/').next().unwrap_or(path);
                let name = name.strip_suffix(".md").unwrap_or(name).to_string();
                let active = i == v.active;
                let line = if v.focused || in_header {
                    fill(p.ink)
                } else {
                    tint(p.ink, TAB_LINE_UNFOCUSED)
                };
                div()
                    .id(("tab", id as usize * 1000 + i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .when(in_header, |d| d.h_full())
                    .when(!in_header, |d| d.h(px(PANE_TAB_H)))
                    .text_color(if active { fill(p.ink) } else { fill(p.muted) })
                    .when(active, |d| {
                        d.font_weight(MEDIUM)
                            .border_b(px(UNDERLINE))
                            .border_color(line)
                    })
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.vault.update(cx, |v, cx| v.focus_tab(id, i, cx));
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn pane(
        &self,
        v: &PaneView,
        p: Palette,
        strip: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = v.id;
        let body = match (&v.body, v.tabs.get(v.active)) {
            (Some(b), Some(path)) => {
                if v.focused && matches!(b, NoteBody::Text(_)) {
                    window.on_next_frame(|_, cx| smoke::mark(cx, "note"));
                }
                note_view::render(id as usize, path, b, p, v.width)
            }
            _ => note_view::empty(p),
        };
        let tabs = if strip {
            self.tabs(v, p, false, cx)
        } else {
            Vec::new()
        };
        v_flex()
            .size_full()
            .overflow_hidden()
            .bg(fill(p.paper))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.vault.update(cx, |v, cx| v.focus_pane(id, cx));
                }),
            )
            .when(strip, |d| {
                d.child(
                    h_flex()
                        .h(px(PANE_STRIP_H + 1.0))
                        .w_full()
                        .flex_none()
                        .px(px(PANE_TAB_PAD))
                        .gap(px(PANE_TAB_GAP))
                        .items_center()
                        .border_b_1()
                        .border_color(fill(p.hair_side))
                        .children(tabs)
                        .child(div().flex_1())
                        .when(v.focused, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .size(px(FOCUS_DOT))
                                    .rounded_full()
                                    .bg(fill(p.rule)),
                            )
                        }),
                )
            })
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// The title bar right of the sidebar: the tabs of a lone pane, then Search.
    fn header(&self, lone: Option<&PaneView>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let tabs = match lone {
            Some(v) => self.tabs(v, p, true, cx),
            None => Vec::new(),
        };
        h_flex()
            .h(px(HEADER_H + 1.0))
            .w_full()
            .flex_none()
            .items_stretch()
            .px(px(HEADER_TAB_PAD))
            .gap(px(HEADER_TAB_GAP))
            .border_b_1()
            .border_color(fill(p.hairline))
            .window_control_area(WindowControlArea::Drag)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_stretch()
                    .gap(px(HEADER_TAB_GAP))
                    .children(tabs),
            )
            .child(
                h_flex()
                    .id("search")
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(fill(p.muted))
                    .child("Search")
                    .child(div().text_size(px(KEY_HINT_PX)).child("\u{2318}K")),
            )
            .into_any_element()
    }

    fn node(
        &self,
        n: &Node,
        panes: &[PaneView],
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match n {
            Node::Pane(id) => match panes.iter().find(|v| v.id == *id) {
                Some(v) => self.pane(v, p, true, window, cx),
                None => div().into_any_element(),
            },
            Node::Split {
                axis,
                first,
                second,
            } => {
                let a = self.node(first, panes, p, window, cx);
                let b = self.node(second, panes, p, window, cx);
                let side = |e: AnyElement| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(e)
                };
                let rule = match axis {
                    Axis::Row => div().w(px(1.0)).h_full().flex_none(),
                    Axis::Column => div().h(px(1.0)).w_full().flex_none(),
                }
                .bg(fill(p.hairline));
                match axis {
                    Axis::Row => div().flex().flex_row(),
                    Axis::Column => div().flex().flex_col(),
                }
                .size_full()
                .child(side(a))
                .child(rule)
                .child(side(b))
                .into_any_element()
            }
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().palette;
        let avail = (window.viewport_size().width.as_f32() - SIDEBAR_W).max(0.0);
        let (root, panes) = {
            let v = self.vault.read(cx);
            let l = &v.state.layout;
            let rects: Vec<(PaneId, Rect)> = l.rects();
            let panes: Vec<PaneView> = l
                .panes
                .iter()
                .map(|pane| {
                    let w = rects
                        .iter()
                        .find(|(id, _)| *id == pane.id)
                        .map_or(1.0, |(_, r)| r.w);
                    PaneView {
                        id: pane.id,
                        tabs: pane.tabs.clone(),
                        active: pane.active,
                        body: pane
                            .tabs
                            .get(pane.active)
                            .map(|t| v.notes.get(t).cloned().unwrap_or(NoteBody::Loading)),
                        focused: pane.id == l.focused,
                        width: avail * w,
                    }
                })
                .collect();
            (l.root.clone(), panes)
        };
        let lone = match &root {
            Node::Pane(id) => panes.iter().find(|v| v.id == *id),
            Node::Split { .. } => None,
        };
        let header = self.header(lone, p, cx);
        let body = match lone {
            Some(v) => self.pane(v, p, false, window, cx),
            None => self.node(&root, &panes, p, window, cx),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(fill(p.paper))
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}
