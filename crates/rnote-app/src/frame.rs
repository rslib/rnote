//! The frame that rnote gives its window on a desktop that draws none, such as GNOME with
//! Wayland: the window buttons, and the rows that move the window. The component library draws
//! the shadow and the edges.

use gpui_kit::component::{
    ActiveTheme, Icon, IconName, h_flex, window_corner_radii, window_paddings,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Bounds, Decorations, DispatchPhase, Div, Global, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Stateful, StatefulInteractiveElement, Styled, Window, WindowButton, WindowControlArea,
    canvas, div, point, px, size,
};

use crate::actions::CloseWindow;
use crate::style::{HEADER_H, TOGGLE_HIT};
use crate::theme::{Skin, fill, tint};

/// The line around the window, which the component library draws inside the shadow on Linux.
const LINE: f32 = if cfg!(target_os = "linux") { 1.0 } else { 0.0 };
/// From the edge of the window to the first button.
const EDGE: f32 = 8.0;
const GAP: f32 = 2.0;
const ICON: f32 = 14.0;
/// How far the pointer goes before a press in a header row moves the window, in px.
const MOVE_FROM: f32 = 4.0;
/// The corners of a window with no skin.
pub const CORNER: f32 = 12.0;

fn is_own(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

/// The part of the window that rnote draws in, without the shadow.
pub fn inside(window: &Window) -> Bounds<Pixels> {
    let mut around = window_paddings(window);
    if let Decorations::Client { tiling } = window.window_decorations() {
        let line = |is_tiled: bool| px(if is_tiled { 0. } else { LINE });
        around.top += line(tiling.top);
        around.right += line(tiling.right);
        around.bottom += line(tiling.bottom);
        around.left += line(tiling.left);
    }
    let all = window.viewport_size();
    Bounds::new(
        point(around.left, around.top),
        size(
            all.width - around.left - around.right,
            all.height - around.top - around.bottom,
        ),
    )
}

/// The corners of an element that are corners of the window too: top left, top right, bottom
/// right and bottom left.
pub type At = [bool; 4];
pub const ALL: At = [true; 4];
pub const LEFT: At = [true, false, false, true];
pub const RIGHT: At = [false, true, true, false];
pub const BOTTOM: At = [false, false, true, true];

/// Rounds `el` as the window is. GPUI clips to a box, so each ground in a corner needs it.
pub fn round<E: Styled>(el: E, at: At, window: &Window, cx: &App) -> E {
    let radii = window_corner_radii(window, cx);
    // The line around the window has the outer corner.
    let of = |is_at: bool, radius: Pixels| match is_at {
        true => (radius - px(LINE)).max(px(0.)),
        false => px(0.),
    };
    el.rounded_tl(of(at[0], radii.top_left))
        .rounded_tr(of(at[1], radii.top_right))
        .rounded_br(of(at[2], radii.bottom_right))
        .rounded_bl(of(at[3], radii.bottom_left))
}

/// Rounds a ground that lies on one of the same color, so only a corner of the window shows it.
pub fn round_page<E: Styled>(el: E, cx: &App) -> E {
    el.rounded((cx.theme().window_radius - px(LINE)).max(px(0.)))
}

/// The window buttons of this desktop, left and right.
fn buttons(window: &Window, cx: &App) -> [Vec<WindowButton>; 2] {
    if !is_own(window) || window.is_fullscreen() {
        return Default::default();
    }
    let can = window.window_controls();
    let can_do = |button: &WindowButton| match button {
        WindowButton::Minimize => can.minimize,
        WindowButton::Maximize => can.maximize,
        WindowButton::Close => true,
    };
    let all = [
        WindowButton::Minimize,
        WindowButton::Maximize,
        WindowButton::Close,
    ];
    let (left, right) = cx.button_layout().map_or_else(
        || (Vec::new(), all.to_vec()),
        |layout| {
            let side = |side: [Option<WindowButton>; 3]| side.into_iter().flatten().collect();
            (side(layout.left), side(layout.right))
        },
    );
    [left, right].map(|side: Vec<_>| side.into_iter().filter(can_do).collect())
}

/// The room for the window buttons at each end of a header row, 0 where there are none.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Room {
    pub left: f32,
    pub right: f32,
}

pub fn room(window: &Window, cx: &App) -> Room {
    let width = |n: usize| match n {
        0 => 0.,
        n => EDGE + n as f32 * (TOGGLE_HIT + GAP) - GAP,
    };
    let [left, right] = buttons(window, cx);
    let right = width(right.len());
    Room {
        left: width(left.len()),
        right: if right > 0. { right + EDGE } else { 0. },
    }
}

/// The window buttons, over the ends of the header row.
pub fn controls(p: Skin, window: &Window, cx: &App) -> Vec<AnyElement> {
    let [left, right] = buttons(window, cx);
    let is_max = window.is_maximized();
    let is_front = window.is_window_active();
    let group = |side: Vec<WindowButton>| {
        h_flex()
            .absolute()
            .top_0()
            .h(px(HEADER_H))
            .gap(px(GAP))
            .when(!is_front, |d| d.opacity(0.5))
            .children(side.into_iter().map(move |b| control(b, is_max, p)))
    };
    let mut all = Vec::new();
    if !left.is_empty() {
        all.push(group(left).left(px(EDGE)).into_any_element());
    }
    if !right.is_empty() {
        all.push(group(right).right(px(EDGE)).into_any_element());
    }
    all
}

fn control(button: WindowButton, is_max: bool, p: Skin) -> Stateful<Div> {
    let icon = match button {
        WindowButton::Minimize => IconName::WindowMinimize,
        WindowButton::Maximize if is_max => IconName::WindowRestore,
        WindowButton::Maximize => IconName::WindowMaximize,
        WindowButton::Close => IconName::WindowClose,
    };
    div()
        .id(button.id())
        .debug_selector(move || format!("window-{}", button.id()))
        .occlude()
        .size(px(TOGGLE_HIT))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(p.sizes.radius))
        .text_color(fill(p.muted))
        .hover(|d| d.text_color(fill(p.text)).bg(tint(p.text, 0.07)))
        .active(|d| d.bg(tint(p.text, 0.12)))
        .child(Icon::new(icon).size(px(ICON)))
        .on_click(move |_, window, cx| match button {
            WindowButton::Minimize => window.minimize_window(),
            WindowButton::Maximize => window.zoom_window(),
            WindowButton::Close => window.dispatch_action(Box::new(CloseWindow), cx),
        })
}

/// A press that can move the window.
#[derive(Default)]
struct Press {
    from: Option<Point<Pixels>>,
    /// A button in the row took it.
    is_taken: bool,
    has_moved: bool,
}

impl Global for Press {}

/// What a header row asks of the desktop.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    Move,
    Zoom,
    Menu(Point<Pixels>),
}

#[cfg(not(test))]
fn ask(ask: Ask, window: &mut Window, _: &mut App) {
    if cfg!(target_os = "macos") && window.is_fullscreen() {
        return;
    }
    match ask {
        Ask::Move => window.start_window_move(),
        // What a double click does is a setting of macOS.
        Ask::Zoom if cfg!(target_os = "macos") => window.titlebar_double_click(),
        Ask::Zoom => window.zoom_window(),
        Ask::Menu(at) => window.show_window_menu(at),
    }
}

/// The window of a test has no desktop to ask.
#[cfg(test)]
fn ask(ask: Ask, _: &mut Window, cx: &mut App) {
    cx.default_global::<tests::Asked>().0.push(ask);
}

/// A drag of `el` moves the window, and a double click makes it big. The move waits for the
/// pointer, because a desktop takes the mouse away when it starts.
pub fn moves<E: InteractiveElement>(el: E) -> E {
    el.capture_any_mouse_down(|_, _, cx| cx.set_global(Press::default()))
        .on_mouse_down(MouseButton::Left, |event, window, cx| {
            let press = cx.default_global::<Press>();
            if press.is_taken || window.default_prevented() {
                return;
            }
            // Another row can be under this one.
            press.is_taken = true;
            match event.click_count {
                2 => ask(Ask::Zoom, window, cx),
                _ => press.from = Some(event.position),
            }
        })
}

/// True when the last press moved the window, so its end is no click.
pub fn has_moved(cx: &App) -> bool {
    cx.try_global::<Press>()
        .is_some_and(|press| press.has_moved)
}

/// Follows a press on what `moves` the window. Once in a window, because the first step of the
/// pointer can already leave the row.
pub fn follow() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, (), window, _| {
            window.on_mouse_event(|_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && cx.has_global::<Press>() {
                    let has_moved = has_moved(cx);
                    cx.set_global(Press {
                        has_moved,
                        ..Default::default()
                    });
                }
            });
            window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let Some(from) = cx.try_global::<Press>().and_then(|press| press.from) else {
                    return;
                };
                let is_held =
                    event.pressed_button == Some(MouseButton::Left) && !cx.has_active_drag();
                let is_far = (event.position - from).magnitude() >= f64::from(MOVE_FROM);
                if is_far || !is_held {
                    cx.set_global(Press::default());
                }
                if is_far && is_held {
                    cx.global_mut::<Press>().has_moved = true;
                    ask(Ask::Move, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Makes `row` a header row, which moves the window.
pub fn drag_row<E: InteractiveElement>(row: E, window: &Window) -> E {
    let row = row.window_control_area(WindowControlArea::Drag);
    if !is_own(window) {
        // Another desktop that draws the frame has its own title bar over this row.
        return match cfg!(target_os = "macos") {
            true => moves(row),
            false => row,
        };
    }
    moves(row).on_mouse_down(MouseButton::Right, |event, window, cx| {
        let press = cx.default_global::<Press>();
        if !std::mem::replace(&mut press.is_taken, true) && window.window_controls().window_menu {
            ask(Ask::Menu(event.position), window, cx);
        }
    })
}

/// Keeps a press on `el` from the header row under it.
pub fn takes_press<E: InteractiveElement>(el: E) -> E {
    let take = |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
        cx.default_global::<Press>().is_taken = true;
    };
    el.on_mouse_down(MouseButton::Left, take)
        .on_mouse_down(MouseButton::Right, take)
}

#[cfg(test)]
mod tests;
