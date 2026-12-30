use std::rc::Rc;

use gpui_kit::component::input::{Escape, Search};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Context, CursorStyle, Div, Entity, FontWeight, Hitbox,
    HitboxBehavior, HoverListenerMode, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PinchEvent, Pixels, Point, ScrollEvent, Stateful, Window, anchored, canvas,
    deferred, div, point, px,
};
use rnote_core::plot::flame::{
    Change, FLAME_HEAD, FlameScene, FlameSpot, FlameView, amount, percent,
};

use super::compare::{CHANGE_W, change_el, head_el};
use super::{CLICK_SLOP, Drag, Drawn, FlamePlot, Hover, STEP, Seen, Under, WHOLE};
use rnote_client::script::theme::SkinPart;

use crate::dress::{Dress, hint};
use crate::editor::canvas::{CanvasAsk, outline, paint_scene};
use crate::editor::custom_blocks::{BlockStyle, EditSource, Press};
use crate::style::{SCROLL_LINE, SEARCH_FILL};
use crate::theme::{Skin, fill, tint};
use crate::workspace::bare;

const FIND: &str = r#"<svg viewBox="0 0 13 13" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="5.5" cy="5.5" r="4"/><path d="M8.6 8.6L12 12"/></svg>"#;
const LESS: &str = r#"<svg viewBox="0 0 13 13" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M2 6.5H11"/></svg>"#;
const MORE: &str = r#"<svg viewBox="0 0 13 13" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M2 6.5H11M6.5 2V11"/></svg>"#;
const ALL: &str = r#"<svg viewBox="0 0 13 13" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M2.2 4.4A5 5 0 1 1 1.6 7.4M2 1.2V4.6H5.4"/></svg>"#;
const FULL: &str = r#"<svg viewBox="0 0 13 13" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M8 1.5H11.5V5M5 11.5H1.5V8M11.5 1.5L7.6 5.4M1.5 11.5L5.4 7.6"/></svg>"#;
pub(super) const CLOSE: &str = r#"<svg viewBox="0 0 13 13" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M2.5 2.5L10.5 10.5M10.5 2.5L2.5 10.5"/></svg>"#;

const TIP_W: f32 = 300.0;
const FIND_W: f32 = 110.0;
/// How far the buttons are over the top of the plot, so they hide less of it.
const TOOLS_UP: f32 = 14.0;
/// About the px of the buttons, with the search shut and open, and of the switch of two runs.
const TOOLS_W: f32 = 160.0;
const TOOLS_FIND_W: f32 = 330.0;
const HEAD_W: f32 = 190.0;

/// Where a plot shows.
#[derive(Clone)]
pub(super) enum Place {
    /// A press on no box edits the source.
    Note(EditSource),
    /// A press and a drag are for the board, which has its own zoom.
    Board(EditSource),
    Full,
}

/// What shows beside the pointer.
pub(super) struct Tip {
    pub name: String,
    pub change: Option<Change>,
    /// What the values of `change` count.
    pub unit: String,
    pub facts: Vec<(String, String)>,
}

impl FlamePlot {
    pub(in crate::editor) fn forget_hover(&mut self, cx: &mut Context<Self>) {
        if self.hover.take().is_some() {
            cx.notify();
        }
    }

    /// What the plot shows in `width` and `height` px.
    fn scene(&mut self, width: f32, height: f32, p: Skin) -> FlameScene {
        if self.size != [width, height] {
            self.size = [width, height];
            self.set_top(self.top);
        }
        let colors = self.colors(p);
        let view = FlameView {
            width,
            height,
            range: self.range,
            top: self.top,
            found: self.found(),
            picked: self.picked,
            foot: true,
        };
        match colors {
            Some(colors) => self.tree.scene(&view, &colors),
            None => FlameScene::default(),
        }
    }

    /// The last frame shows the boxes of now.
    fn is_now(&self, seen: &Seen) -> bool {
        let seen = seen.borrow();
        seen.tree
            .as_ref()
            .is_some_and(|t| Rc::ptr_eq(t, &self.tree))
    }

    /// What is at a point of the last frame.
    fn hit(&self, seen: &Seen, at: Point<Pixels>, zoom: f32) -> Option<Under> {
        if !self.is_now(seen) {
            return None;
        }
        let seen = seen.borrow();
        let p = at - seen.bounds.origin;
        let spot = seen.scene.hit(p.x.as_f32() / zoom, p.y.as_f32() / zoom);
        match spot? {
            FlameSpot::Box(i) => Some(Under::Box(i)),
            FlameSpot::Joined(i) => seen
                .scene
                .joined
                .get(i as usize)
                .copied()
                .map(Under::Joined),
        }
    }

    fn on_down(
        &mut self,
        e: &MouseDownEvent,
        seen: &Seen,
        place: &Place,
        zoom: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(EditSource, Press)> {
        if !self.is_now(seen) {
            return None;
        }
        let hit = self.hit(seen, e.position, zoom);
        let edit = match place {
            Place::Note(edit) if hit.is_none() => return Some((edit.clone(), Press::Source)),
            Place::Board(edit) => {
                let on = hit.map_or(Press::Source, |_| Press::Part);
                Some((edit.clone(), on))
            }
            _ => {
                window.focus(&self.focus, cx);
                None
            }
        };
        self.drag = Some(Drag {
            from: e.position,
            range: self.range,
            top: self.top,
            hit,
            moved: false,
        });
        edit
    }

    fn on_move(&mut self, e: &MouseMoveEvent, seen: &Seen, place: &Place, zoom: f32) {
        self.over[0] = true;
        if e.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
        }
        let Some(drag) = &mut self.drag else {
            let at = e.position;
            self.hover = self.hit(seen, at, zoom).map(|on| Hover { at, on });
            return;
        };
        let by = e.position - drag.from;
        drag.moved |= by.x.as_f32().abs() + by.y.as_f32().abs() > CLICK_SLOP;
        if drag.moved && !matches!(place, Place::Board(_)) {
            let ([from, to], top) = (drag.range, drag.top);
            let width = f64::from(seen.borrow().bounds.size.width.as_f32().max(1.0));
            let part = to - from;
            self.set_range(from - f64::from(by.x.as_f32()) / width * part, part);
            self.set_top(top - by.y.as_f32() / zoom);
        }
    }

    fn on_up(&mut self) {
        let drag = self.drag.take().filter(|d| !d.moved);
        if let Some(on) = drag.and_then(|d| d.hit) {
            self.click(on);
        }
    }

    /// False when the scroll is for what is around the plot.
    fn on_scroll(&mut self, e: &ScrollEvent, seen: &Seen, place: &Place, cx: &App) -> bool {
        let d = e.delta.pixel_delta(px(SCROLL_LINE));
        let (dx, dy) = (d.x.as_f32(), d.y.as_f32());
        let bounds = seen.borrow().bounds;
        let width = bounds.size.width.as_f32().max(1.0);
        let pan = |this: &mut Self| {
            let part = this.range[1] - this.range[0];
            this.set_range(this.range[0] - f64::from(dx / width) * part, part);
        };
        match place {
            Place::Board(_) => false,
            _ if e.modifiers.secondary(cx) => {
                let at = (e.position.x - bounds.left()).as_f32() / width;
                self.zoom_at(at.into(), f64::from(dy / 200.0).exp());
                true
            }
            Place::Note(_) => {
                let is_side = dx.abs() > dy.abs() && self.range != WHOLE;
                if is_side {
                    pan(self);
                }
                is_side
            }
            Place::Full => {
                pan(self);
                self.set_top(self.top - dy);
                true
            }
        }
    }

    fn on_pinch(&mut self, e: &PinchEvent, seen: &Seen) {
        let bounds = seen.borrow().bounds;
        let at = (e.position.x - bounds.left()).as_f32() / bounds.size.width.as_f32().max(1.0);
        self.zoom_at(at.into(), 1.0 / f64::from(1.0 + e.delta).max(0.1));
    }

    /// False for a key that means nothing here.
    pub(super) fn on_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &e.keystroke.modifiers;
        // The key of `Search` is bound only in a note.
        if e.keystroke.key == "f" && m.secondary(cx) && !m.shift && !m.alt {
            self.open_find(window, cx);
            return true;
        }
        if m.platform || m.control || m.alt {
            return false;
        }
        match e.keystroke.key_char.as_deref() {
            Some("+" | "=") => self.zoom_at(0.5, STEP),
            Some("-") => self.zoom_at(0.5, 1.0 / STEP),
            Some("0") => self.show_all(),
            Some("f") => self.toggle_full(cx),
            Some("b") if self.tree.compares() => self.flip_run(),
            _ => return false,
        }
        true
    }

    fn tip(&self, hover: &Hover) -> Tip {
        let unit = self.tree.flame().unit.clone();
        match hover.on {
            Under::Box(i) => Tip {
                name: self.tree.name(i).into(),
                change: self.tree.change(i),
                unit,
                facts: self.tree.facts(i),
            },
            Under::Joined(joined) => {
                let boxes = if joined.count == 1 { "box" } else { "boxes" };
                let share = percent(joined.value / self.tree.whole());
                let text = format!("{} \u{b7} {share}", amount(joined.value));
                let change = self.tree.change_of(joined.both);
                let fact = change.is_none().then(|| (unit.clone(), text));
                let click = ("Click to zoom in".into(), String::new());
                Tip {
                    name: format!("{} small {boxes}", joined.count),
                    change,
                    unit,
                    facts: fact.into_iter().chain([click]).collect(),
                }
            }
        }
    }

    pub(super) fn tool(
        &self,
        name: &'static str,
        icon: &'static str,
        tip: &'static str,
        p: Skin,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(name)
            .debug_selector(move || name.into())
            .flex_none()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(p.sizes.corner(5.)))
            .cursor_pointer()
            .text_color(fill(p.muted))
            .hover(move |d| d.text_color(fill(p.text)).bg(tint(p.text, SEARCH_FILL)))
            .child(Icon::default().data(icon.as_bytes()).size(px(13.)))
            .tooltip(move |window, cx| hint(tip, window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                run(this, window, cx);
                window.refresh();
            }))
    }

    /// The field of the search with what it found.
    pub(super) fn find_el(&self, width: f32, p: Skin) -> Option<Div> {
        let find = self.find.as_ref()?;
        let count = self.find_count();
        Some(
            h_flex()
                .flex_none()
                .gap(px(6.))
                .child(
                    div()
                        .debug_selector(|| "flame-field".into())
                        .w(px(width))
                        .child(bare(&find.field, p.sizes.ui(12.)).text_color(fill(p.text))),
                )
                .when(!count.is_empty(), |d| {
                    d.child(div().flex_none().text_color(fill(p.muted)).child(count))
                }),
        )
    }

    /// The buttons of the graph: the search, the zoom and the way in or out of the full window.
    pub(super) fn tools(&self, p: Skin, cx: &mut Context<Self>) -> Div {
        let line = || div().w(px(1.)).h(px(15.)).mx(px(3.)).bg(fill(p.line));
        let is_full = self.full.is_some();
        let find = match self.find_el(FIND_W, p) {
            Some(field) => h_flex().pl(px(6.)).child(field).child(self.tool(
                "flame-find-close",
                CLOSE,
                "Close find",
                p,
                cx,
                |this, w, cx| {
                    this.close_find(w, cx);
                },
            )),
            None => h_flex().child(self.tool("flame-find", FIND, "Find", p, cx, |this, w, cx| {
                this.open_find(w, cx);
            })),
        };
        h_flex()
            .gap(px(1.))
            .text_size(px(p.sizes.ui(12.)))
            .child(find)
            .child(line())
            .child(
                self.tool("flame-less", LESS, "Zoom out", p, cx, |this, _, _| {
                    this.zoom_at(0.5, 1.0 / STEP);
                }),
            )
            .child(
                self.tool("flame-more", MORE, "Zoom in", p, cx, |this, _, _| {
                    this.zoom_at(0.5, STEP);
                }),
            )
            .child(
                self.tool("flame-all", ALL, "Show all of it", p, cx, |this, _, _| {
                    this.show_all();
                }),
            )
            .when(!is_full, |d| {
                d.child(line()).child(self.tool(
                    "flame-full",
                    FULL,
                    "Full window",
                    p,
                    cx,
                    |this, _, cx| this.toggle_full(cx),
                ))
            })
    }

    pub(super) fn toggle_full(&mut self, cx: &mut Context<Self>) {
        match self.full {
            Some(_) => cx.emit(super::FlameEvent::Close),
            None => {
                self.hover = None;
                // The other end goes away only with the window.
                let _ = self.send.send(CanvasAsk::Full(cx.weak_entity()));
            }
        }
    }
}

/// The boxes, with all that the pointer does on them.
pub(super) fn boxes(
    frame: Stateful<Div>,
    this: &Entity<FlamePlot>,
    place: Place,
    zoom: f32,
    p: Skin,
    (window, cx): (&Window, &App),
) -> Stateful<Div> {
    let seen = Seen::default();
    let v = this.read(cx);
    let hover = v.hover.filter(|_| v.drag.is_none() && !v.over[1]);
    let tip = hover.map(|h| tip_el(h.at, v.tip(&h), window, cx));
    let is_full = matches!(place, Place::Full);
    let paint = {
        let (view, painted) = (this.clone(), this.clone());
        let (seen, drawn) = (seen.clone(), seen.clone());
        canvas(
            move |bounds: Bounds<_>, window, cx| {
                let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                *seen.borrow_mut() = view.update(cx, |v, _| Drawn {
                    bounds,
                    scene: v.scene(w / zoom, h / zoom, p),
                    tree: Some(v.tree.clone()),
                });
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox: Hitbox, window, cx| {
                let drawn = drawn.borrow();
                paint_scene(&drawn.scene.scene, bounds.origin, zoom, window, cx);
                let v = painted.read(cx);
                let is_moved = v.drag.is_some_and(|d| d.moved);
                let cursor = match v.hover {
                    _ if is_moved => CursorStyle::ClosedHand,
                    Some(_) => CursorStyle::PointingHand,
                    None => CursorStyle::Arrow,
                };
                window.set_cursor_style(cursor, &hitbox);
                if let Some(hover) = v.hover.filter(|h| bounds.contains(&h.at)) {
                    let at = hover.at - bounds.origin;
                    let form = drawn
                        .scene
                        .scene
                        .form_at(at.x.as_f32() / zoom, at.y.as_f32() / zoom);
                    if let Some(form) = form {
                        window.paint_layer(bounds, |window| {
                            outline(form, bounds.origin, zoom, tint(p.text, 0.6), window);
                        });
                    }
                }
                if is_full {
                    v.paint_thumb(bounds, p, window);
                }
            },
        )
    };
    let (downs, moves, ups, outs) = (this.clone(), this.clone(), this.clone(), this.clone());
    let (scrolls, pinches, leaves) = (this.clone(), this.clone(), this.clone());
    let (seen_down, seen_move) = (seen.clone(), seen.clone());
    let (seen_scroll, seen_pinch) = (seen.clone(), seen);
    let (place_down, place_move, place_scroll) = (place.clone(), place.clone(), place.clone());
    let is_board = matches!(place, Place::Board(_));
    frame
        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
            let edit = downs.update(cx, |v, cx| {
                v.on_down(e, &seen_down, &place_down, zoom, window, cx)
            });
            if let Some((edit, on)) = edit {
                edit(on, window, cx);
            }
            cx.stop_propagation();
            window.refresh();
        })
        .on_mouse_move(move |e, window, cx| {
            moves.update(cx, |v, _| v.on_move(e, &seen_move, &place_move, zoom));
            window.refresh();
        })
        .on_mouse_up(MouseButton::Left, move |_: &MouseUpEvent, window, cx| {
            ups.update(cx, |v, _| v.on_up());
            window.refresh();
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            outs.update(cx, |v, _| v.drag = None);
        })
        .on_scroll(move |e, window, cx| {
            if scrolls.update(cx, |v, cx| v.on_scroll(e, &seen_scroll, &place_scroll, cx)) {
                cx.stop_propagation();
                window.refresh();
            }
        })
        .when(!is_board, |d| {
            d.on_pinch(move |e, window, cx| {
                pinches.update(cx, |v, _| v.on_pinch(e, &seen_pinch));
                cx.stop_propagation();
                window.refresh();
            })
        })
        // The buttons stay after a key, such as the one that zooms.
        .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
        .on_hover(move |over, window, cx| {
            leaves.update(cx, |v, _| {
                v.over[0] = *over;
                if !over {
                    v.hover = None;
                }
            });
            window.refresh();
        })
        .child(paint.absolute().top_0().left_0().size_full())
        .children(tip)
}

/// A plot in a note or on a board.
pub(in crate::editor) fn element(
    this: &Entity<FlamePlot>,
    frame: Stateful<Div>,
    height: f32,
    st: &BlockStyle,
    edit: EditSource,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let p = st.p;
    let is_board = st.height.is_some();
    let press = edit.clone();
    let place = match is_board {
        true => Place::Board(edit),
        false => Place::Note(edit),
    };
    let (over_tools, keys, finds, escapes) =
        (this.clone(), this.clone(), this.clone(), this.clone());
    let v = this.read(cx);
    let focus = v.focus.clone();
    let width = (!is_board).then(|| px(v.plot.width(st.width.as_f32())));
    let has_head = v.tree.has_head(height / st.zoom);
    let is_over = v.over[0] || v.over[1] || v.over[2] && has_head;
    let shows = is_over || v.find.is_some();
    // The buttons go under a head that has no room for them beside its own.
    let tools_w = if v.find.is_some() {
        TOOLS_FIND_W
    } else {
        TOOLS_W
    };
    let is_narrow = v.size[0] * st.zoom < HEAD_W * st.zoom + tools_w;
    let tools_top = match has_head {
        true if is_narrow => FLAME_HEAD * st.zoom + 4.,
        true => 4.,
        false if is_board => 4.,
        false => -TOOLS_UP,
    };
    let shows = shows && v.drag.is_none_or(|d| !d.moved);
    let tools = shows.then(|| this.update(cx, |v, cx| v.tools(p, cx)));
    let tools = tools.map(|tools| {
        tools
            .id("flame-tools")
            .debug_selector(|| "flame-tools".into())
            .absolute()
            .right(px(8.))
            .top(px(tools_top))
            .p(px(2.))
            .rounded(px(p.sizes.corner(7.)))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.popup))
            .shadow_md()
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |over, window, cx| {
                over_tools.update(cx, |v, _| v.over[1] = *over);
                window.refresh();
            })
    });
    let frame = frame
        .debug_selector(|| "canvas-flame".into())
        .relative()
        .h(px(height))
        .when_some(width, |d, width| d.w(width))
        .font_family(st.ui.clone())
        .track_focus(&focus)
        .on_key_down(move |e, window, cx| {
            let is_used = keys.update(cx, |v, cx| !v.types(window, cx) && v.on_key(e, window, cx));
            if is_used {
                window.refresh();
                cx.stop_propagation();
            }
        })
        .on_action(move |_: &Search, window, cx| {
            finds.update(cx, |v, cx| v.open_find(window, cx));
        })
        .on_action(move |_: &Escape, window, cx| {
            escapes.update(cx, |v, cx| v.close_find(window, cx));
        });
    let dark = cx.global::<crate::theme::Look>().is_dark();
    let head = has_head.then(|| head_el(this, Some((press, is_board)), st.zoom, p, dark, cx));
    let Some(head) = head.flatten() else {
        let frame = boxes(frame, this, place, st.zoom, p, (window, cx));
        return frame.children(tools).into_any_element();
    };
    let room = div()
        .id("flame-boxes")
        .debug_selector(|| "flame-boxes".into());
    let room = room.relative().flex_1().min_h_0().w_full();
    frame
        .flex()
        .flex_col()
        .child(head)
        .child(boxes(room, this, place, st.zoom, p, (window, cx)))
        .children(tools)
        .into_any_element()
}

/// The name of a box and its facts, beside the pointer.
pub(super) fn tip_el(at: Point<Pixels>, tip: Tip, window: &Window, cx: &App) -> AnyElement {
    let dress = Dress::new(SkinPart::Tip, cx);
    let p = dress.inside(false);
    let inside = crate::frame::inside(window);
    let is_low = at.y > inside.top() + inside.size.height * 0.6;
    let (anchor, by) = match is_low {
        true => (Anchor::BottomLeft, point(px(14.), px(-10.))),
        false => (Anchor::TopLeft, point(px(14.), px(16.))),
    };
    let card = v_flex()
        .debug_selector(|| "flame-tip".into())
        .max_w(px(TIP_W))
        .px(px(10.))
        .py(px(7.))
        .gap(px(2.))
        .rounded(px(p.sizes.corner(7.)))
        .border_1()
        .border_color(fill(p.line))
        .bg(fill(p.popup))
        .shadow_md()
        .text_size(px(p.sizes.ui(12.)))
        .text_color(fill(p.text));
    let card = dress
        .frame(card)
        .when(tip.change.is_some(), |d| d.w(px(CHANGE_W)))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(tip.name))
        .children(tip.change.map(|c| change_el(&c, &tip.unit, p)))
        .children(tip.facts.into_iter().map(|f| fact_el(f, p)));
    let card = anchored().anchor(anchor).position(at + by).child(card);
    deferred(card.snap_to_window_with_margin(px(8.))).into_any_element()
}

/// A name at the left and its text at the right.
pub(super) fn fact_el((name, text): (String, String), p: Skin) -> Div {
    h_flex()
        .items_start()
        .justify_between()
        .gap(px(14.))
        .child(div().flex_none().text_color(fill(p.muted)).child(name))
        .child(div().min_w_0().text_right().child(text))
}
