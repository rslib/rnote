//! The menu of a right click.

use std::rc::Rc;

use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectUp};
use gpui_kit::base::{A11yDisabledExt as _, POPUP_PRIORITY, TextSelection};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ThemeStyled as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, App, Bounds, Context, DismissEvent, EventEmitter, FocusHandle, FontWeight,
    LongPressEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point, Role,
    SharedString, TouchPhase, WeakEntity, Window, anchored, canvas, deferred, div, px, rems,
};
use rnote_client::script::theme::SkinPart;

use crate::dress::Dress;
use crate::theme::{fill, tint, window_font};
use crate::workspace::Workspace;

/// The context of the keys that gpui-component gives its own menus.
const KEYS: &str = "PopupMenu";
const EDGE: f32 = 8.;
const ROUND: f32 = 8.;
const ROW: f32 = 1.625;
/// How strong the mark of a row is.
const MARK: f32 = 0.07;

/// Makes a long press of a finger the right click of a mouse. A field that took the press for
/// itself keeps it, so this comes before all that can.
pub fn touch() -> impl IntoElement {
    let paint = |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        window.on_mouse_event(|event: &LongPressEvent, phase, window, cx| {
            let (position, button) = (event.start_position, MouseButton::Right);
            let is_new = phase.bubble() && event.phase == TouchPhase::Started;
            if !is_new
                || window.default_prevented()
                || TextSelection::is_selectable_at(position, window, cx)
            {
                return;
            }
            window.prevent_default();
            window.defer(cx, move |window, cx| {
                let down = MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    ..MouseDownEvent::default()
                };
                let up = MouseUpEvent {
                    position,
                    button,
                    click_count: 1,
                    ..MouseUpEvent::default()
                };
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            });
        });
    };
    canvas(|_, _, _| {}, paint).absolute().size_0()
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

enum Does {
    Run(Run),
    Act(Box<dyn Action>),
}

struct Item {
    name: SharedString,
    does: Does,
    is_off: bool,
}

/// What a menu offers, from the top. `None` is a line between two groups.
#[derive(Default)]
pub struct Items(Vec<Option<Item>>);

impl Items {
    fn add(mut self, name: &'static str, does: Does, is_off: bool) -> Self {
        let name = name.into();
        self.0.push(Some(Item { name, does, is_off }));
        self
    }

    pub fn item(self, name: &'static str, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.item_if(true, name, run)
    }

    /// An item that is quiet and takes no click when `is_on` is false.
    pub fn item_if(
        self,
        is_on: bool,
        name: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.add(name, Does::Run(Rc::new(run)), !is_on)
    }

    /// An item that does an action where the keyboard was, with the key of the action.
    pub fn action(self, name: &'static str, action: impl Action) -> Self {
        self.add(name, Does::Act(Box::new(action)), false)
    }

    pub fn line(mut self) -> Self {
        self.0.push(None);
        self
    }
}

/// Opens a menu at `at` in the window of `host`, over a menu that is open.
pub fn open_menu(
    host: &WeakEntity<Workspace>,
    items: Items,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let before = window.focused(cx);
    let host = host.clone();
    // Whatever the press gives the keyboard to comes first.
    window.defer(cx, move |window, cx| {
        let menu = cx.new(|cx| ContextMenu::new(items, at, before, window, cx));
        host.update(cx, |w, cx| w.show_menu(menu, cx)).ok();
    });
}

pub struct ContextMenu {
    items: Vec<Option<Item>>,
    marked: Option<usize>,
    at: Point<Pixels>,
    focus: FocusHandle,
    before: Option<FocusHandle>,
}

impl EventEmitter<DismissEvent> for ContextMenu {}

impl ContextMenu {
    /// A menu at `at` in the window. It takes the keyboard and gives it back to `before`.
    pub fn new(
        items: Items,
        at: Point<Pixels>,
        before: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        ContextMenu {
            items: items.0,
            marked: None,
            at,
            focus,
            before,
        }
    }

    /// True when the menu gives the keyboard back to `to`.
    pub fn is_from(&self, to: &FocusHandle) -> bool {
        self.before.as_ref() == Some(to)
    }

    fn is_on(&self, i: usize) -> bool {
        matches!(self.items.get(i), Some(Some(item)) if !item.is_off)
    }

    /// Marks the item above or below, around the ends.
    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let count = self.items.len();
        let from = self.marked.unwrap_or(if is_down { count - 1 } else { 0 });
        let near = (1..=count).map(|by| (from + if is_down { by } else { count - by }) % count);
        self.marked = near.into_iter().find(|i| self.is_on(*i));
        cx.notify();
    }

    fn take(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Some(item)) = self.items.get(i).filter(|_| self.is_on(i)) else {
            return;
        };
        match &item.does {
            Does::Run(run) => run.clone()(window, cx),
            Does::Act(action) => {
                let action = action.boxed_clone();
                if let Some(before) = &self.before {
                    before.focus(window, cx);
                }
                window.dispatch_action(action, cx);
            }
        }
        self.close(window, cx);
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
        // What the item opened keeps the keyboard.
        if let Some(before) = self
            .before
            .as_ref()
            .filter(|_| self.focus.is_focused(window))
        {
            before.focus(window, cx);
        }
    }

    fn row(
        &self,
        i: usize,
        item: &Item,
        dress: &Dress,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let marked = self.marked == Some(i) && !item.is_off;
        let p = dress.inside(marked);
        let key = match &item.does {
            Does::Act(action) => {
                let before = self.before.as_ref();
                before.and_then(|at| Kbd::binding_for_action_in(action.as_ref(), at, window))
            }
            Does::Run(_) => None,
        };
        let key = key.map(|key| {
            let words = div().flex_none().text_xs().text_color(fill(p.muted));
            words.child(key.appearance(false))
        });
        let name = item.name.clone();
        let row = dress
            .row(h_flex().rounded(px(p.sizes.radius.min(ROUND))))
            .id(i)
            .debug_selector(move || format!("menu-{name}"))
            .role(Role::MenuItem)
            .aria_label(item.name.clone())
            .aria_selected(marked)
            .h(px(dress.height(ROW * window.rem_size().as_f32())))
            .px(rems(0.5))
            .gap_3()
            .justify_between()
            .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
            .children(key);
        if item.is_off {
            let row = row.text_color(fill(p.muted));
            return row.a11y_disabled(true).into_any_element();
        }
        row.when(marked, |row| dress.lit(row, tint(p.text, MARK)))
            .on_hover(cx.listener(move |this, is_over, window, cx| {
                // A key ends the hover of a still mouse, and the mark stays where the key put it.
                let is_gone = this.marked == Some(i) && !window.last_input_was_keyboard();
                match (*is_over, is_gone) {
                    (true, _) => this.marked = Some(i),
                    (false, true) => this.marked = None,
                    (false, false) => return,
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.take(i, window, cx);
            }))
            .into_any_element()
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dress = Dress::new(SkinPart::Menu, cx);
        let p = dress.inside(false);
        let rows = (0..self.items.len()).map(|i| match &self.items[i] {
            Some(item) => self.row(i, item, &dress, window, cx),
            None => {
                let line = div().my_0p5().mx_neg_1().h(px(2.)).border_b_1();
                line.border_color(fill(p.line)).into_any_element()
            }
        });
        let rows: Vec<_> = rows.collect();
        let list = v_flex()
            .id("context-menu")
            .debug_selector(|| "context-menu".into())
            .role(Role::Menu)
            .key_context(KEYS)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close(window, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                if let Some(i) = this.marked {
                    this.take(i, window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .occlude()
            .popover_style(cx)
            .when(dress.has_border(), |d| d.shadow_md())
            .font_family(window_font(cx))
            .font_weight(FontWeight::NORMAL)
            .text_sm()
            .p_1()
            .gap_y_0p5()
            .min_w(rems(8.))
            .max_w(rems(31.25));
        let list = anchored()
            .position(self.at)
            .snap_to_window_with_margin(px(EDGE))
            .child(dress.frame(list).children(rows));
        // What is behind the menu does not scroll.
        let view = window.viewport_size();
        let cover = div().w(view.width).h(view.height);
        let cover = anchored().child(cover.on_scroll(|_, _, cx| cx.stop_propagation()));
        div()
            .absolute()
            .child(deferred(cover).with_priority(POPUP_PRIORITY))
            .child(deferred(list).with_priority(POPUP_PRIORITY).beyond_window())
    }
}
