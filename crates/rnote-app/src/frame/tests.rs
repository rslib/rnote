use gpui_kit::{
    AnyWindowHandle, Context, Modifiers, MouseUpEvent, Render, TestAppContext, Tiling,
    VisualTestContext, WeakEntity, WindowHandle,
};

use super::*;
use rnote_client::script::theme::{NodeStyle, SkinNode, SkinNodeKind};

use crate::drawn::{Drawn, Painter};
use crate::shell::Shell;
use crate::workspace::windows::draw;
use crate::workspace::wiring_tests::dir_vault;

/// What the header rows asked of the desktop.
#[derive(Default)]
pub struct Asked(pub Vec<Ask>);

impl Global for Asked {}

/// A part of a skin 300 px wide with 100 px of its own room at the left, over a header row.
struct Part {
    tree: SkinNode,
    drawn: WeakEntity<Drawn>,
}

impl Render for Part {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut piece = |_: &str, _: &NodeStyle, _, _: &mut App| {
            let tab = takes_press(div().w(px(50.)).h(px(HEADER_H)));
            Some(tab.into_any_element())
        };
        let mut painter = Painter::new(Skin::default(), self.drawn.clone(), &[], &mut piece);
        let part = painter.paint(&self.tree, cx);
        let strip = div().absolute().top_0().left_0().w_full().h(px(HEADER_H));
        div()
            .size_full()
            .child(drag_row(strip, window))
            .child(part)
            .child(follow())
    }
}

const W: f32 = 1300.;
const H: f32 = 820.;

fn decorate(tiling: Tiling, w: WindowHandle<Shell>, cx: &mut TestAppContext) {
    cx.simulate_window_decorations_change(w.into(), Decorations::Client { tiling });
    draw(w, cx);
}

/// A window with a frame of rnote, which shows `A.md`.
fn framed(cx: &mut TestAppContext) -> WindowHandle<Shell> {
    let vault = dir_vault(&[("A.md", "# A\n"), ("B.md", "# B\n")], cx);
    let w = vault.w;
    cx.simulate_window_resize(w.into(), size(px(W), px(H)));
    vault.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    decorate(Tiling::default(), w, cx);
    w
}

fn at(name: &'static str, w: WindowHandle<Shell>, cx: &mut TestAppContext) -> Bounds<Pixels> {
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.debug_bounds(name)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn has(name: &'static str, w: WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.debug_bounds(name).is_some()
}

fn right_edge(w: WindowHandle<Shell>, cx: &mut TestAppContext) -> f32 {
    at("window-close", w, cx).right().as_f32()
}

#[gpui_kit::test]
fn the_buttons_are_in_the_corner_and_the_rows_leave_room(cx: &mut TestAppContext) {
    let w = framed(cx);
    // The shadow and the line come from the root of a real window, and this one has none.
    assert_eq!(right_edge(w, cx), W - EDGE);
    let first = at("window-minimize", w, cx);
    assert_eq!(first.top(), px((HEADER_H - TOGGLE_HIT) / 2.));

    let strip = at("strip-tabs-0", w, cx);
    assert!(strip.right() <= first.left(), "{strip:?} {first:?}");

    cx.dispatch_action(w.into(), crate::actions::ToggleRightPanel);
    cx.run_until_parked();
    draw(w, cx);
    let panel = at("right-panel", w, cx);
    let gap = panel.left() - at("strip-tabs-0", w, cx).right();
    assert!(gap < px(TOGGLE_HIT), "the tabs get the room back");
    assert!(panel.contains(&first.center()));
    let tabs = at("right-panel-tabs", w, cx);
    assert!(!tabs.intersects(&first), "{tabs:?} {first:?}");
}

#[gpui_kit::test]
fn a_desktop_that_draws_the_frame_gets_no_buttons(cx: &mut TestAppContext) {
    let w = framed(cx);
    assert!(has("window-close", w, cx));
    cx.simulate_window_decorations_change(w.into(), Decorations::Server);
    draw(w, cx);
    assert!(!has("window-close", w, cx));
    let space = w.update(cx, |_, window, cx| (inside(window), room(window, cx)));
    let all = Bounds::new(point(px(0.), px(0.)), size(px(W), px(H)));
    assert_eq!(space.unwrap(), (all, Room::default()));
}

#[gpui_kit::test]
fn a_tiled_side_has_no_line_and_no_shadow(cx: &mut TestAppContext) {
    let w = framed(cx);
    let shadow = if cfg!(target_os = "linux") { 20. } else { 0. };
    let space = w.update(cx, |_, window, _| inside(window)).unwrap();
    assert_eq!(space.left(), px(shadow + LINE));
    assert_eq!(space.size.width, px(W - 2. * (shadow + LINE)));
    decorate(Tiling::tiled(), w, cx);
    let space = w.update(cx, |_, window, _| inside(window)).unwrap();
    assert_eq!(
        space,
        Bounds::new(point(px(0.), px(0.)), size(px(W), px(H)))
    );
    assert_eq!(right_edge(w, cx), W - EDGE);
}

/// Presses the left button at `from` and moves it by `by`.
fn drag(
    from: Point<Pixels>,
    by: (f32, f32),
    w: impl Into<AnyWindowHandle>,
    cx: &mut TestAppContext,
) {
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let to = from + point(px(by.0), px(by.1));
    vcx.simulate_event(MouseMoveEvent {
        position: to,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
}

fn press(
    button: MouseButton,
    count: usize,
    to: Point<Pixels>,
    w: impl Into<AnyWindowHandle>,
    cx: &mut TestAppContext,
) {
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    for click_count in 1..=count {
        vcx.simulate_event(MouseDownEvent {
            button,
            position: to,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        vcx.simulate_event(MouseUpEvent {
            button,
            position: to,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
}

fn asked(cx: &mut TestAppContext) -> Vec<Ask> {
    cx.update(|cx| std::mem::take(&mut cx.default_global::<Asked>().0))
}

#[gpui_kit::test]
fn the_empty_part_of_a_header_row_moves_the_window(cx: &mut TestAppContext) {
    let w = framed(cx);
    let row = at("window-minimize", w, cx);
    let empty = point(row.left() - px(60.), row.center().y);
    drag(empty, (MOVE_FROM - 1., 0.), w, cx);
    assert_eq!(asked(cx), [], "a click that shakes");
    drag(empty, (MOVE_FROM + 1., 0.), w, cx);
    assert_eq!(asked(cx), [Ask::Move]);
    drag(empty, (0., HEADER_H * 3.), w, cx);
    assert_eq!(asked(cx), [Ask::Move], "a step out of the row");
    cx.dispatch_action(w.into(), crate::actions::ToggleVaultRail);
    cx.run_until_parked();
    draw(w, cx);
    let rail = at("vault-rail", w, cx);
    drag(rail.origin + point(px(9.), px(9.)), (0., 9.), w, cx);
    assert_eq!(asked(cx), [Ask::Move], "over the vaults");
    press(MouseButton::Left, 2, empty, w, cx);
    assert_eq!(asked(cx), [Ask::Zoom]);
    press(MouseButton::Right, 1, empty, w, cx);
    assert_eq!(asked(cx), [Ask::Menu(empty)]);

    let tab = at("tab-0-A.md", w, cx).center();
    drag(tab, (30., 0.), w, cx);
    press(MouseButton::Left, 2, tab, w, cx);
    press(MouseButton::Right, 1, tab, w, cx);
    assert_eq!(asked(cx), [], "a tab keeps its presses");
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn a_header_row_moves_a_window_with_the_buttons_of_the_mac(cx: &mut TestAppContext) {
    let w = framed(cx);
    cx.simulate_window_decorations_change(w.into(), Decorations::Server);
    draw(w, cx);
    let row = at("strip-tabs-0", w, cx);
    let empty = point(row.right() - px(20.), row.center().y);
    drag(empty, (MOVE_FROM + 1., 0.), w, cx);
    press(MouseButton::Left, 2, empty, w, cx);
    press(MouseButton::Right, 1, empty, w, cx);
    assert_eq!(asked(cx), [Ask::Move, Ask::Zoom]);
    drag(at("tab-0-A.md", w, cx).center(), (30., 0.), w, cx);
    assert_eq!(asked(cx), [], "a tab keeps its presses");
}

#[gpui_kit::test]
fn a_press_ends_with_the_button(cx: &mut TestAppContext) {
    let w = framed(cx);
    let row = at("window-minimize", w, cx);
    let empty = point(row.left() - px(60.), row.center().y);
    press(MouseButton::Left, 1, empty, w, cx);
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.simulate_event(MouseMoveEvent {
        position: empty + point(px(0.), px(200.)),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    assert_eq!(asked(cx), [], "that button went down over the page");
}

#[gpui_kit::test]
fn the_close_button_closes_the_window(cx: &mut TestAppContext) {
    let w = framed(cx);
    let close = at("window-close", w, cx).center();
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.simulate_click(close, Modifiers::none());
    vcx.run_until_parked();
    assert!(w.update(cx, |_, _, _| ()).is_err());
}

#[gpui_kit::test]
fn the_settings_leave_room_for_the_buttons(cx: &mut TestAppContext) {
    let w = framed(cx);
    cx.dispatch_action(w.into(), crate::actions::ToggleSettings);
    cx.run_until_parked();
    draw(w, cx);
    let first = at("window-minimize", w, cx);
    let scope = at("settings-All vaults", w, cx);
    assert!(scope.right() <= first.left(), "{scope:?} {first:?}");
}

#[gpui_kit::test]
fn the_room_beside_the_tabs_of_a_skin_moves_the_window(cx: &mut TestAppContext) {
    let vault = dir_vault(&[], cx);
    let drawn = vault.ws.read_with(cx, |w, _| w.drawn.downgrade());
    for (name, moves) in [("tabs", vec![Ask::Move]), ("search", vec![])] {
        let style = NodeStyle {
            width: Some(300.),
            pad: [0., 0., 0., 100.],
            ..NodeStyle::default()
        };
        let tree = SkinNode {
            kind: SkinNodeKind::Piece(name.into()),
            style: Box::new(style),
            children: Vec::new(),
        };
        let drawn = drawn.clone();
        let w = cx.add_window(|_, _| Part { tree, drawn });
        let tiling = Tiling::default();
        cx.simulate_window_decorations_change(w.into(), Decorations::Client { tiling });
        w.update(cx, |_, _, cx| cx.notify()).unwrap();
        draw(w, cx);
        drag(point(px(20.), px(20.)), (MOVE_FROM, 0.), w, cx);
        assert_eq!(asked(cx), moves, "the room of {name}");
        drag(point(px(120.), px(20.)), (MOVE_FROM, 0.), w, cx);
        assert_eq!(asked(cx), [], "the tab in {name}");
    }
}
