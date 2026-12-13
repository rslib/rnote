//! The panes: nested splits, a tab row on each and a note in each.

pub mod layout;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, MouseButton, Subscription, Window, WindowControlArea, div, px,
};

use crate::note_view;
use crate::sidebar::{TOP, WIDTH};
use crate::smoke;
use crate::theme::{Look, Palette, fill};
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

    fn pane(
        &self,
        v: &PaneView,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = v.id;
        let tabs = v.tabs.iter().enumerate().map(|(i, path)| {
            let name = path.rsplit('/').next().unwrap_or(path);
            let name = name.strip_suffix(".md").unwrap_or(name).to_string();
            let active = i == v.active;
            div()
                .id(("tab", id as usize * 1000 + i))
                .h(px(TOP))
                .flex()
                .items_center()
                .text_size(px(13.0))
                .text_color(if active { fill(p.ink) } else { fill(p.muted) })
                .when(active, |d| d.border_b(px(1.5)).border_color(fill(p.ink)))
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.vault.update(cx, |v, cx| v.focus_tab(id, i, cx));
                }))
        });
        let strip = h_flex()
            .h(px(TOP))
            .w_full()
            .flex_none()
            .px(px(18.0))
            .gap(px(18.0))
            .items_center()
            .border_b_1()
            .border_color(fill(p.hairline))
            .window_control_area(WindowControlArea::Drag)
            .children(tabs.collect::<Vec<_>>())
            .child(div().flex_1())
            .when(v.focused, |d| {
                d.child(div().size(px(6.0)).rounded_full().bg(fill(p.rule)))
            });
        let body = match (&v.body, v.tabs.get(v.active)) {
            (Some(b), Some(path)) => {
                if v.focused && matches!(b, NoteBody::Text(_)) {
                    window.on_next_frame(|_, cx| smoke::mark(cx, "note"));
                }
                note_view::render(id as usize, path, b, p, v.width, v.focused)
            }
            _ => note_view::empty(p),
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
            .child(strip)
            .child(div().flex_1().min_h_0().child(body))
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
                Some(v) => self.pane(v, p, window, cx),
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
        let avail = (window.viewport_size().width.as_f32() - WIDTH).max(0.0);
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
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(fill(p.paper))
            .child(self.node(&root, &panes, p, window, cx))
    }
}
