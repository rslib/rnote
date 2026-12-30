use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{Escape, Search};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Div, Entity, FocusHandle,
    FontWeight, KeyDownEvent, MouseButton, MouseMoveEvent, Pixels, Point, ScrollStrategy, Stateful,
    Subscription, UniformListScrollHandle, Window, canvas, div, px, size, uniform_list,
};
use rnote_core::plot::PlotLook;
use rnote_core::plot::flame::{
    Around, AroundCell, Change, FLAME_FOOT, FLAME_ROW, FlameTree, Function, amount, percent,
};

use super::compare::{change_el, change_ink, head_el, tag_el};
use super::draw::{CLOSE, Place, Tip, boxes, fact_el, tip_el};
use super::{FlameEvent, FlamePlot};
use crate::editor::canvas::{flame_look, outline, paint_scene};
use crate::frame;
use crate::settings_view::{Tones, segment, segments};
use crate::style::{HEADER_H, LIGHTS_END, MEDIUM};
use crate::theme::{Color, Look, Skin, fill, tint, window_font};

const SIDE_W: f32 = 250.0;
/// A window narrower than this has no room for the side.
const SIDE_MIN: f32 = 760.0;
const LIST_ROW: f32 = 27.0;
const FIND_W: f32 = 170.0;
/// The most rows of "Most inside".
const INSIDE: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Graph,
    Functions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Column {
    Name,
    Own,
    Total,
    Before,
    After,
    Change,
}

/// What only the full window has.
pub(super) struct Full {
    tab: Tab,
    /// The boxes with no recursion joined.
    plain: Rc<FlameTree>,
    /// A function that calls itself is one box.
    joins: bool,
    /// The functions in the order of the list, without those that the search leaves out.
    pub functions: Vec<Function>,
    /// The most own and the most total value of one function.
    most: [f64; 2],
    /// The list of two runs has the total values and not the own ones.
    pub of_total: bool,
    sort: (Column, bool),
    /// The place of the chosen function in the names.
    pub chosen: Option<u32>,
    list: UniformListScrollHandle,
    around: Option<((u32, f32, PlotLook), Rc<Around>)>,
    /// The function under the pointer at the right, and its value there.
    hover: Option<(Point<Pixels>, AroundCell)>,
    before: Option<FocusHandle>,
    _source: [Subscription; 2],
}

impl Full {
    /// Takes new boxes and gives the ones to show.
    pub fn set_tree(&mut self, tree: Rc<FlameTree>) -> Rc<FlameTree> {
        self.plain = tree.clone();
        if self.joins {
            Rc::new(tree.joined())
        } else {
            tree
        }
    }

    /// Takes the same boxes seen in another way.
    pub fn see_as(&mut self, tree: &Rc<FlameTree>) {
        self.plain = match self.joins {
            true => Rc::new(self.plain.seen_as(tree.versus())),
            false => tree.clone(),
        };
    }

    /// The change that the list shows for a function.
    fn change(&self, f: &Function) -> Option<Change> {
        f.change.map(|c| c[usize::from(self.of_total)])
    }
}

impl FlamePlot {
    /// The plot of `source` for the whole window, with the same zoom and search.
    pub(crate) fn full(source: &Entity<Self>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let before = window.focused(cx);
        let view = cx.new(|cx| {
            let new_data = cx.observe(source, |this: &mut Self, source, cx| {
                let plot = source.read(cx).plot.clone();
                if !std::sync::Arc::ptr_eq(&plot, &this.plot) && this.take(plot, cx).is_err() {
                    cx.emit(FlameEvent::Close);
                }
            });
            let gone = cx.observe_release(source, |_, _, cx| cx.emit(FlameEvent::Close));
            let from = source.read(cx);
            Self {
                focus: cx.focus_handle(),
                send: from.send.clone(),
                plot: from.plot.clone(),
                tree: from.tree.clone(),
                colors: from.colors.clone(),
                range: from.range,
                top: 0.0,
                size: [0.0; 2],
                picked: from.picked,
                hover: None,
                drag: None,
                over: [false; 3],
                find: None,
                full: Some(Full {
                    tab: Tab::Graph,
                    plain: from.tree.clone(),
                    joins: false,
                    functions: Vec::new(),
                    most: [0.0; 2],
                    of_total: false,
                    sort: (Column::Own, true),
                    chosen: None,
                    list: UniformListScrollHandle::new(),
                    around: None,
                    hover: None,
                    before,
                    _source: [new_data, gone],
                }),
            }
        });
        let find = source.read(cx).find.as_ref();
        let find = find.map(|f| (f.text.clone(), f.exact));
        view.update(cx, |v, cx| {
            if let Some((text, exact)) = find {
                v.find_text(&text, exact, window, cx);
            }
            window.focus(&v.focus, cx);
        });
        view
    }

    /// Where the keyboard was before the full window.
    pub(crate) fn before(&self) -> Option<FocusHandle> {
        self.full.as_ref()?.before.clone()
    }

    /// Puts the functions that the search finds in order.
    pub(super) fn refresh_functions(&mut self) {
        let found = self
            .find
            .as_ref()
            .filter(|f| !f.exact && !f.text.is_empty());
        let names = found.map(|f| f.found.as_ref().map_or(&[][..], |f| &f.names));
        let Some(full) = self.full.as_mut().filter(|f| f.tab == Tab::Functions) else {
            return;
        };
        let mut all = self.tree.functions();
        let compares = self.tree.compares();
        if compares != matches!(full.sort.0, Column::Before | Column::After | Column::Change) {
            full.sort = match full.sort.0 {
                Column::Name => full.sort,
                _ if compares => (Column::Change, true),
                _ => (Column::Own, true),
            };
        }
        let change = |f: &Function| full.change(f).map_or(0.0, |c| c.delta().abs());
        let most = |of: &dyn Fn(&Function) -> f64| all.iter().map(of).fold(0.0, f64::max);
        full.most = match compares {
            true => [most(&change); 2],
            false => [most(&|f| f.own), most(&|f| f.total)],
        };
        if let Some(names) = names {
            all.retain(|f| names.get(f.name as usize) == Some(&true));
        }
        let text = |f: &Function| &self.tree.flame().names()[f.name as usize];
        let (column, down) = full.sort;
        let key = |f: &Function| {
            let change = full.change(f);
            let of = |v: fn(&Change) -> f64| change.as_ref().map_or(0.0, v);
            match column {
                Column::Name => 0.0,
                Column::Own => f.own,
                Column::Total => f.total,
                Column::Before => of(|c| c.before),
                Column::After => of(|c| c.after),
                Column::Change => of(|c| c.delta().abs()),
            }
        };
        all.sort_by(|a, b| {
            let by = match column {
                Column::Name => text(a).cmp(text(b)),
                _ => key(a).total_cmp(&key(b)),
            };
            let by = if down { by.reverse() } else { by };
            by.then_with(|| text(a).cmp(text(b)))
        });
        full.functions = all;
        full.around = None;
        full.hover = None;
        let is_there = |name| full.functions.iter().any(|f| f.name == name);
        if !full.chosen.is_some_and(is_there) {
            full.chosen = full.functions.first().map(|f| f.name);
        }
    }

    pub(super) fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let exact = self.find.as_ref().is_some_and(|f| f.exact);
        let picked = self.picked.map(|i| self.tree.name_at(i));
        let Some(full) = self.full.as_mut().filter(|f| f.tab != tab) else {
            return;
        };
        full.tab = tab;
        match tab {
            Tab::Functions => {
                if picked.is_some() {
                    full.chosen = picked;
                }
                if exact {
                    self.find = None;
                }
                self.make_find(window, cx);
                self.refresh_functions();
                self.show_chosen();
            }
            // An empty field has no use over the graph.
            Tab::Graph if self.find.as_ref().is_some_and(|f| f.text.is_empty()) => self.find = None,
            Tab::Graph => {}
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The list of functions shows.
    pub(super) fn lists(&self) -> bool {
        self.full.as_ref().is_some_and(|f| f.tab == Tab::Functions)
    }

    pub(super) fn sort_by(&mut self, column: Column) {
        if let Some(full) = &mut self.full {
            full.sort = match full.sort {
                (now, down) if now == column => (column, !down),
                _ => (column, column != Column::Name),
            };
        }
        self.refresh_functions();
        self.show_chosen();
    }

    pub(super) fn chosen(&self) -> Option<&Function> {
        let full = self.full.as_ref()?;
        let name = full.chosen?;
        full.functions.iter().find(|f| f.name == name)
    }

    pub(super) fn show_chosen(&self) {
        let Some(full) = &self.full else {
            return;
        };
        let at = full
            .functions
            .iter()
            .position(|f| Some(f.name) == full.chosen);
        if let Some(at) = at {
            full.list.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    fn choose(&mut self, name: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(full) = &mut self.full else {
            return;
        };
        full.hover = None;
        full.chosen = Some(name);
        // A box at the right can be a function that the search left out of the list.
        if !full.functions.iter().any(|f| f.name == name) {
            self.find_text("", false, window, cx);
        }
        self.show_chosen();
        cx.notify();
    }

    pub(super) fn move_chosen(&mut self, by: isize) {
        let Some(full) = &mut self.full else {
            return;
        };
        let at = full
            .functions
            .iter()
            .position(|f| Some(f.name) == full.chosen);
        let last = full.functions.len().saturating_sub(1);
        let at = at.unwrap_or(0).saturating_add_signed(by).min(last);
        full.chosen = full.functions.get(at).map(|f| f.name);
        full.hover = None;
        self.show_chosen();
    }

    pub(super) fn show_in_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Function { name, widest, .. }) = self.chosen().cloned() else {
            return;
        };
        let text = self.tree.flame().names()[name as usize].clone();
        self.set_tab(Tab::Graph, window, cx);
        self.find_text(&text, true, window, cx);
        self.show_run_of(widest);
        self.show_all();
        self.go_to(widest);
    }

    fn copy_stack(&self, cx: &mut App) {
        let is_list = self.lists();
        let at = match is_list {
            true => self.chosen().map(|f| f.widest),
            false => self.picked,
        };
        if let Some(at) = at {
            cx.write_to_clipboard(ClipboardItem::new_string(self.tree.stack_text(at)));
        }
    }

    pub(super) fn join_recursion(&mut self) {
        let Some(full) = &mut self.full else {
            return;
        };
        full.joins = !full.joins;
        let tree = full.plain.clone();
        let tree = full.set_tree(tree);
        self.show_tree(tree);
        self.show_chosen();
    }

    pub(super) fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_list = self.lists();
        let has_text = self.find.as_ref().is_some_and(|f| !f.text.is_empty());
        match self.find.is_some() && (has_text || !is_list) {
            true if is_list => {
                self.find_text("", false, window, cx);
                self.show_chosen();
                window.focus(&self.focus, cx);
            }
            true => self.close_find(window, cx),
            false => cx.emit(FlameEvent::Close),
        }
        cx.notify();
    }

    /// The keys of the list work in the field of the search too.
    fn on_full_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        let is_list = self.lists();
        let types = self.types(window, cx);
        match key {
            "f" if m.secondary(cx) => {
                if !self.on_key(e, window, cx) {
                    return;
                }
            }
            _ if m.platform || m.control || m.alt => return,
            "escape" => self.leave(window, cx),
            "up" if is_list => self.move_chosen(-1),
            "down" if is_list => self.move_chosen(1),
            "enter" if is_list && !types => self.show_in_graph(window, cx),
            "f" if is_list && !types => cx.emit(FlameEvent::Close),
            _ if is_list || types || !self.on_key(e, window, cx) => return,
            _ => {}
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// How far down the rows the view is.
    pub(super) fn paint_thumb(&self, bounds: Bounds<Pixels>, p: Skin, window: &mut Window) {
        let room = self.size[1] - FLAME_FOOT;
        let rows = self.tree.rows() as f32 * FLAME_ROW;
        if rows <= room {
            return;
        }
        let part = room / rows;
        let thumb = Bounds::new(
            bounds.origin + gpui_kit::point(bounds.size.width - px(5.), px(self.top * part)),
            size(px(3.), px((room * part).max(16.))),
        );
        window.paint_quad(gpui_kit::fill(thumb, tint(p.text, 0.25)).corner_radii(px(1.5)));
    }

    fn bar(&self, tab: Tab, p: Skin, tones: Tones, window: &Window, cx: &mut Context<Self>) -> Div {
        let compares = self.tree.compares();
        let tabs = [("Graph", Tab::Graph), ("Functions", Tab::Functions)];
        let tabs = tabs.map(|(name, to)| {
            segment(name, move || format!("flame-tab-{name}"), tab == to, p)
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(to, window, cx)))
        });
        let right = match tab {
            Tab::Graph => self.tools(p, cx).into_any_element(),
            Tab::Functions => {
                let find = h_flex()
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(p.sizes.corner(7.)))
                    .bg(fill(tones.on))
                    .text_size(px(p.sizes.ui(12.)))
                    .children(self.find_el(FIND_W, p));
                let totals = compares.then(|| self.totals_el(p, tones, cx));
                let both = h_flex().gap(px(8.)).children(totals).child(find);
                both.into_any_element()
            }
        };
        let units = compares.then(|| self.units_el(p, tones, cx));
        let room = frame::room(window, cx);
        h_flex()
            .flex_none()
            .h(px(HEADER_H))
            .w_full()
            .pl(px(LIGHTS_END.max(room.left) + 16.))
            .pr(px(room.right.max(10.)))
            .gap(px(8.))
            .border_b_1()
            .border_color(fill(p.line))
            .map(|d| frame::drag_row(d, window))
            .child(segments(p, tones).occlude().children(tabs))
            .children(units)
            .child(div().flex_1())
            .child(div().occlude().child(right))
            .child(div().occlude().child(self.tool(
                "flame-close",
                CLOSE,
                "Go back",
                p,
                cx,
                |_, _, cx| {
                    cx.emit(FlameEvent::Close);
                },
            )))
    }

    fn action(
        &self,
        name: &'static str,
        text: &'static str,
        p: Skin,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(name)
            .debug_selector(move || name.into())
            .flex_none()
            .h(px(25.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(p.sizes.corner(6.)))
            .cursor_pointer()
            .text_color(fill(p.text))
            .hover(move |d| d.bg(tint(p.text, 0.07)))
            .child(text)
            .on_click(cx.listener(move |this, _, window, cx| {
                run(this, window, cx);
                cx.notify();
            }))
    }

    fn join_el(&self, p: Skin, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_on = self.full.as_ref().is_some_and(|f| f.joins);
        let mark = div()
            .size(px(13.))
            .flex_none()
            .rounded(px(p.sizes.corner(3.)))
            .border_1()
            .border_color(fill(if is_on { p.accent } else { p.muted }))
            .when(is_on, |d| {
                let dot = div().size_full().rounded(px(p.sizes.corner(2.)));
                d.p(px(2.)).child(dot.bg(fill(p.accent)))
            });
        self.action("flame-join", "Join recursion", p, cx, |this, _, _| {
            this.join_recursion();
        })
        .flex_row_reverse()
        .justify_end()
        .gap(px(7.))
        .child(mark)
    }

    /// What the chosen box is, and the most of what is in it.
    fn side(&self, p: Skin, cx: &mut Context<Self>) -> Stateful<Div> {
        let i = self.picked.unwrap_or(0);
        let stack = self.tree.stack(i);
        let callers: Vec<&str> = match stack.split_last() {
            Some((_, up)) => up.iter().map(|b| self.tree.name(*b)).collect(),
            None => Vec::new(),
        };
        let title = |text: &'static str| {
            let title = div().mt(px(14.)).mb(px(4.)).text_color(fill(p.muted));
            title.font_weight(MEDIUM).child(text)
        };
        let mut kids: Vec<u32> = self.tree.kids(i).collect();
        let change = self.tree.change(i);
        if change.is_some() {
            let size = |k: &u32| self.tree.change(*k).map_or(0.0, |c| c.delta().abs());
            kids.sort_by(|a, b| size(b).total_cmp(&size(a)));
        }
        let inside = kids.into_iter().take(INSIDE).map(|k| {
            let (share, color) = match self.tree.change(k) {
                Some(c) if c.is_same() => ("same".into(), p.muted),
                Some(c) => (c.delta_text(), change_ink(&c, p)),
                None => (percent(self.tree.value(k) / self.tree.whole()), p.muted),
            };
            let tree = self.tree.clone();
            h_flex()
                .id(("flame-inside", k as usize))
                .debug_selector(move || format!("flame-inside-{k}"))
                .justify_between()
                .gap(px(14.))
                .cursor_pointer()
                .hover(move |d| d.bg(tint(p.text, 0.06)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(self.tree.name(k).to_string()),
                )
                .child(div().flex_none().text_color(fill(color)).child(share))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if Rc::ptr_eq(&tree, &this.tree) {
                        this.show_run_of(k);
                        this.click(super::Under::Box(k));
                    }
                    cx.notify();
                }))
        });
        let inside: Vec<_> = inside.collect();
        let has_box = i != 0;
        v_flex()
            .id("flame-side")
            .debug_selector(|| "flame-side".into())
            .flex_none()
            .w(px(SIDE_W))
            .h_full()
            .px(px(16.))
            .py(px(14.))
            .border_l_1()
            .border_color(fill(p.line))
            .overflow_y_scroll()
            .gap(px(2.))
            .text_size(px(p.sizes.ui(12.5)))
            .child(
                div()
                    .mb(px(4.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.tree.name(i).to_string()),
            )
            .children(change.map(|c| change_el(&c, &self.tree.flame().unit, p)))
            .children(self.tree.facts(i).into_iter().map(|f| fact_el(f, p)))
            .when(!callers.is_empty(), |d| {
                d.child(title("Called from"))
                    .child(div().child(callers.join(" \u{203a} ")))
            })
            .when(!inside.is_empty(), |d| {
                let name = match change {
                    Some(_) => "Most changed inside",
                    None => "Most inside",
                };
                d.child(title(name)).children(inside)
            })
            .child(
                v_flex()
                    .mt(px(14.))
                    .mx(px(-8.))
                    .items_start()
                    .when(has_box, |d| {
                        d.child(
                            self.action("flame-copy", "Copy stack", p, cx, |this, _, cx| {
                                this.copy_stack(cx);
                            }),
                        )
                    })
                    .child(self.join_el(p, cx)),
            )
    }

    fn head(&self, p: Skin, cx: &mut Context<Self>) -> Div {
        let sort = self.full.as_ref().map(|f| f.sort);
        let cell = |name: &'static str, column: Column| {
            let on = sort.filter(|s| s.0 == column);
            let mark = on.map(|(_, down)| if down { "\u{2193}" } else { "\u{2191}" });
            h_flex()
                .id(name)
                .debug_selector(move || format!("flame-by-{name}"))
                .h_full()
                .gap(px(4.))
                .cursor_pointer()
                .text_color(fill(if on.is_some() { p.text } else { p.muted }))
                .hover(move |d| d.text_color(fill(p.text)))
                .child(name)
                .children(mark)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sort_by(column);
                    cx.notify();
                }))
        };
        h_flex()
            .flex_none()
            .h(px(30.))
            .px(px(16.))
            .border_b_1()
            .border_color(fill(p.line))
            .font_weight(MEDIUM)
            .child(cell("Function", Column::Name).flex_1())
            .children(
                self.columns()
                    .iter()
                    .map(|(name, column, w)| cell(name, *column).w(px(*w)).justify_end()),
            )
    }

    fn rows(&mut self, range: Range<usize>, p: Skin, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = self.colors(p);
        let Some((full, colors)) = self.full.as_ref().zip(colors) else {
            return Vec::new();
        };
        let whole = self.tree.whole();
        let shown = full.functions.get(range).unwrap_or_default();
        let row = |f: &Function| {
            let (name, tree) = (f.name, self.tree.clone());
            let is_on = full.chosen == Some(name);
            let color = Color(colors.of(f.kind));
            let change = full.change(f);
            let number = |column: Column, w: f32| {
                let cell = h_flex()
                    .relative()
                    .flex_none()
                    .w(px(w))
                    .h_full()
                    .justify_end();
                let bar = |part: f64, room: f32, color: Color| {
                    let bar = div().absolute().bottom(px(2.)).h(px(2.)).rounded(px(1.));
                    let part = part.clamp(0.0, 1.0) as f32;
                    bar.w(px(part * room)).bg(tint(color, 0.75))
                };
                let part = |v: f64, most: f64| if most > 0.0 { v / most } else { 0.0 };
                let run = |v: f64, c: &Change| match v > 0.0 {
                    true => c.text(v),
                    false => "\u{2013}".into(),
                };
                match (column, change) {
                    (Column::Before, Some(c)) => {
                        cell.text_color(fill(p.muted)).child(run(c.before, &c))
                    }
                    (Column::After, Some(c)) => cell.child(run(c.after, &c)),
                    (_, Some(c)) if c.is_same() => cell.text_color(fill(p.muted)).child("same"),
                    // Less goes to the left of the middle and more to the right.
                    (_, Some(c)) => {
                        let (ink, half) = (change_ink(&c, p), (w - 18.) / 2.);
                        let bar = bar(part(c.delta().abs(), full.most[0]), half, ink);
                        let bar = match c.delta() < 0.0 {
                            true => bar.right(px(half)),
                            false => bar.left(px(w - half)),
                        };
                        cell.text_color(fill(ink)).child(c.delta_text()).child(bar)
                    }
                    (column, None) => {
                        let (v, most) = match column {
                            Column::Own => (f.own, full.most[0]),
                            _ => (f.total, full.most[1]),
                        };
                        let bar = bar(part(v, most), w - 18., color).right_0();
                        cell.child(percent(v / whole)).child(bar)
                    }
                }
            };
            h_flex()
                .id(("flame-function", name as usize))
                .debug_selector({
                    let text = self.tree.flame().names()[name as usize].clone();
                    move || format!("flame-fn-{text}")
                })
                .h(px(LIST_ROW))
                .w_full()
                .px(px(16.))
                .cursor_pointer()
                .when(is_on, |d| d.bg(tint(p.text, 0.10)))
                .when(!is_on, |d| d.hover(move |d| d.bg(tint(p.text, 0.05))))
                .when(change.is_none(), |d| {
                    let dot = div().flex_none().size(px(8.)).mr(px(8.));
                    d.child(dot.rounded(px(2.)).bg(fill(color)))
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(self.tree.flame().names()[name as usize].clone()),
                        )
                        .children(f.change.and_then(|[_, total]| tag_el(&total, p))),
                )
                .children(
                    self.columns()
                        .iter()
                        .map(|(_, column, w)| number(*column, *w)),
                )
                .on_click(
                    cx.listener(move |this, e: &gpui_kit::ClickEvent, window, cx| {
                        if !Rc::ptr_eq(&tree, &this.tree) {
                            return;
                        }
                        this.choose(name, window, cx);
                        window.focus(&this.focus, cx);
                        if e.click_count() == 2 {
                            this.show_in_graph(window, cx);
                        }
                    }),
                )
                .into_any_element()
        };
        shown.iter().map(row).collect()
    }

    fn list(&self, p: Skin, cx: &mut Context<Self>) -> Div {
        let count = self.full.as_ref().map_or(0, |f| f.functions.len());
        let handle = self.full.as_ref().map(|f| f.list.clone());
        let this = cx.entity();
        let rows = uniform_list("flame-functions", count, move |range, _, cx| {
            this.update(cx, |this, cx| this.rows(range, p, cx))
        });
        let empty = div()
            .p(px(16.))
            .text_color(fill(p.muted))
            .child("No function has this name");
        v_flex()
            .w(gpui_kit::relative(if self.tree.compares() {
                0.54
            } else {
                0.46
            }))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(fill(p.line))
            .child(self.head(p, cx))
            .child(match (count, handle) {
                (0, _) | (_, None) => empty.into_any_element(),
                (_, Some(handle)) => rows
                    .track_scroll(&handle)
                    .flex_1()
                    .min_h_0()
                    .into_any_element(),
            })
    }

    /// The callers and the callees of the chosen function, `width` px wide.
    fn around(&mut self, width: f32, p: Skin) -> Option<Rc<Around>> {
        let colors = self.colors(p)?;
        let full = self.full.as_mut()?;
        let key = (full.chosen?, width, flame_look(p));
        if let Some((old, around)) = &full.around
            && *old == key
        {
            return Some(around.clone());
        }
        let around = Rc::new(self.tree.around(key.0, width, &colors));
        full.around = Some((key, around.clone()));
        Some(around)
    }

    fn at_right(&self, p: Skin, window: &Window, cx: &mut Context<Self>) -> Div {
        let pane = v_flex().flex_1().min_w_0().h_full();
        let Some(f) = self.chosen() else {
            return pane;
        };
        let whole = self.tree.whole();
        let name = self.tree.flame().names()[f.name as usize].clone();
        let of = |v: f64| format!("{} \u{b7} {}", amount(v), percent(v / whole));
        let change = self.full.as_ref().and_then(|full| full.change(f));
        let numbers = match change {
            Some(_) => String::new(),
            None => format!("own {}   total {}", of(f.own), of(f.total)),
        };
        let tag = f.change.and_then(|[_, total]| tag_el(&total, p));
        let unit = self.tree.flame().unit.clone();
        let bars = change.map(|c| {
            let bars = div().flex_none().px(px(14.)).pb(px(6.));
            bars.child(change_el(&c, &unit, p))
        });
        let hover = self.full.as_ref().and_then(|f| f.hover);
        let tip = hover.map(|(at, cell)| {
            let fact = (unit.clone(), of(cell.value));
            let tip = Tip {
                name: self.tree.flame().names()[cell.name as usize].clone(),
                change: cell.change,
                unit: unit.clone(),
                facts: cell.change.is_none().then_some(fact).into_iter().collect(),
            };
            tip_el(at, tip, window, cx)
        });
        let label = |text: &'static str| {
            let label = div().px(px(14.)).py(px(3.)).text_color(fill(p.muted));
            label.flex_none().child(text)
        };
        pane.child(
            h_flex()
                .flex_none()
                .px(px(14.))
                .pt(px(10.))
                .pb(px(6.))
                .gap(px(10.))
                .child(
                    div()
                        .debug_selector(|| "flame-chosen".into())
                        .min_w_0()
                        .truncate()
                        .text_size(px(p.sizes.ui(14.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .children(tag)
                .child(div().flex_1())
                .child(div().flex_none().text_color(fill(p.muted)).child(numbers)),
        )
        .children(bars)
        .child(label("Called by"))
        .child(self.around_el(p, cx).children(tip))
        .child(label("Calls"))
        .child(div().flex_1())
        .child(
            h_flex()
                .flex_none()
                .px(px(8.))
                .py(px(6.))
                .gap(px(4.))
                .border_t_1()
                .border_color(fill(p.line))
                .child(
                    self.action("flame-show", "Show in graph", p, cx, |this, window, cx| {
                        this.show_in_graph(window, cx);
                    }),
                )
                .child(
                    self.action("flame-copy", "Copy stack", p, cx, |this, _, cx| {
                        this.copy_stack(cx);
                    }),
                )
                .child(div().flex_1())
                .child(self.join_el(p, cx)),
        )
    }

    fn around_el(&self, p: Skin, cx: &mut Context<Self>) -> Stateful<Div> {
        type SeenAround = Rc<std::cell::RefCell<Option<(Bounds<Pixels>, Rc<Around>)>>>;
        let seen = SeenAround::default();
        let hit = |seen: &SeenAround, at: Point<Pixels>, now: Option<&Rc<Around>>| {
            let seen = seen.borrow();
            let (bounds, around) = seen.as_ref()?;
            // New data can come before the next frame does.
            now.filter(|now| Rc::ptr_eq(now, around))?;
            let p = at - bounds.origin;
            let (_, row) = around.scene.hit(p.x.as_f32(), p.y.as_f32())?;
            around.cells.get(row).copied()
        };
        let height = rnote_core::plot::flame::AROUND_H;
        let this = cx.entity();
        let (seen_move, seen_down) = (seen.clone(), seen.clone());
        let drawn = seen.clone();
        let paint = canvas(
            move |bounds, _, cx| {
                let around = this.update(cx, |v, _| v.around(bounds.size.width.as_f32(), p));
                *seen.borrow_mut() = around.map(|a| (bounds, a));
                this.read(cx)
                    .full
                    .as_ref()
                    .and_then(|f| f.hover)
                    .map(|h| h.0)
            },
            move |bounds, hover, window, cx| {
                let drawn = drawn.borrow();
                let Some((_, around)) = &*drawn else {
                    return;
                };
                paint_scene(&around.scene, bounds.origin, 1.0, window, cx);
                let at = hover.map(|at| at - bounds.origin);
                let form = at.and_then(|at| around.scene.form_at(at.x.as_f32(), at.y.as_f32()));
                if let Some(form) = form {
                    window.paint_layer(bounds, |window| {
                        outline(form, bounds.origin, 1.0, tint(p.text, 0.6), window);
                    });
                }
            },
        );
        let is_hit = self.full.as_ref().is_some_and(|f| f.hover.is_some());
        div()
            .id("flame-around")
            .debug_selector(|| "flame-around".into())
            .flex_none()
            .relative()
            .mx(px(14.))
            .h(px(height))
            .when(is_hit, |d| d.cursor(CursorStyle::PointingHand))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if let Some(full) = &mut this.full {
                    let now = full.around.as_ref().map(|(_, around)| around);
                    let on = hit(&seen_move, e.position, now);
                    full.hover = on.map(|cell| (e.position, cell));
                }
                cx.notify();
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if let Some(full) = this.full.as_mut().filter(|_| !over) {
                    full.hover = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &gpui_kit::MouseDownEvent, window, cx| {
                    let around = this.full.as_ref().and_then(|f| f.around.as_ref());
                    let on = hit(&seen_down, e.position, around.map(|(_, a)| a));
                    if let Some(cell) = on {
                        this.choose(cell.name, window, cx);
                    }
                }),
            )
            .child(paint.size_full())
    }
}

/// The keys that work now.
fn keys(tab: Tab, compares: bool, p: Skin, cx: &App) -> Div {
    let find = crate::commands::spell("secondary-f", cx);
    let find = find.as_str();
    let enter = crate::commands::spell("enter", cx);
    let enter = enter.as_str();
    let zoom = crate::commands::spell("secondary-scroll", cx);
    let zoom = format!("Pinch or {}", zoom.replace("Scroll", "scroll"));
    let zoom = zoom.as_str();
    let keys: &[(&str, &str)] = match tab {
        Tab::Graph => &[
            ("Scroll", "up and down"),
            (zoom, "zoom"),
            ("Drag", "move"),
            (find, "find"),
            ("0", "show all of it"),
            ("Esc", "go back"),
        ],
        Tab::Functions => &[
            ("Up Down", "next function"),
            (enter, "show in graph"),
            (find, "find, /x/ for a pattern"),
            ("Esc", "go back"),
        ],
    };
    let run: &[(&str, &str)] = match tab {
        Tab::Graph if compares => &[("B", "before or after")],
        _ => &[],
    };
    h_flex()
        .flex_none()
        .w_full()
        .overflow_hidden()
        .h(px(30.))
        .px(px(16.))
        .gap(px(16.))
        .border_t_1()
        .border_color(fill(p.line))
        .text_size(px(p.sizes.ui(12.)))
        .text_color(fill(p.muted))
        .children(run.iter().chain(keys).map(|(key, does)| {
            let key = div()
                .font_weight(MEDIUM)
                .text_color(fill(p.text))
                .child(key.to_string());
            h_flex().flex_none().gap(px(5.)).child(key).child(*does)
        }))
}

impl Render for FlamePlot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = cx.global::<Look>();
        let (p, tones) = (look.skin(), Tones::new(look.skin(), look.is_dark()));
        let tab = self.full.as_ref().map_or(Tab::Graph, |f| f.tab);
        let root = v_flex()
            .id("flame-window")
            .debug_selector(|| "flame-window".into())
            .size_full()
            .bg(fill(p.page))
            .map(|d| frame::round_page(d, cx))
            .text_color(fill(p.text))
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui(12.5)))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::on_full_key))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                this.open_find(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.leave(window, cx)))
            .child(self.bar(tab, p, tones, window, cx));
        let body = h_flex().flex_1().min_h_0().w_full().items_start();
        let body = match tab {
            Tab::Graph => {
                let is_wide = frame::inside(window).size.width.as_f32() >= SIDE_MIN;
                let has_side = is_wide && !self.tree.is_empty();
                let side = has_side.then(|| self.side(p, cx));
                body.child(FullBoxes(cx.entity(), p)).children(side)
            }
            Tab::Functions => {
                let list = self.list(p, cx);
                body.child(list).child(self.at_right(p, window, cx))
            }
        };
        root.child(body)
            .child(keys(tab, self.tree.compares(), p, cx))
    }
}

/// The boxes of the full window, made after the view gave its state back.
#[derive(IntoElement)]
struct FullBoxes(Entity<FlamePlot>, Skin);

impl RenderOnce for FullBoxes {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let frame = div()
            .id("flame-boxes")
            .debug_selector(|| "flame-boxes".into());
        let frame = frame.relative().w_full().flex_1().min_h_0();
        let dark = cx.global::<Look>().is_dark();
        let head = head_el(&self.0, None, 1.0, self.1, dark, cx);
        let boxes = boxes(frame, &self.0, Place::Full, 1.0, self.1, (window, cx));
        let room = v_flex().flex_1().min_w_0().h_full();
        let top = if head.is_some() { 4. } else { 10. };
        room.pt(px(top)).px(px(12.)).children(head).child(boxes)
    }
}
