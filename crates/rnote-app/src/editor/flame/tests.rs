mod compare;
#[cfg(target_os = "macos")]
mod pictures;

use std::sync::Arc;

use gpui_kit::{
    Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, px,
};
use rnote_core::plot::Column;
use rnote_core::plot::flame::{Flame, FlameRows, Function};

use super::*;
use crate::workspace::windows::{draw, editor_text};
use crate::workspace::wiring_tests::{Dir, dir_vault, wait};

const SMALL: &str = r#"const rows = [
  { path: "main;read;copy", n: 30, kind: "I/O" },
  { path: "main;read;parse", n: 10, kind: "CPU" },
  { path: "main;solve;solve;dot", n: 60, kind: "CPU" },
];
canvas.plot(flamegraph(rows, { path: "path", value: "n", fill: "kind" }));"#;

struct Small {
    d: Dir,
    note: String,
}

impl Small {
    /// The plot in a note, drawn by its script.
    fn new(cx: &mut TestAppContext) -> Self {
        Self::open("A.md", format!("x\n```canvas\n{SMALL}\n```\ny"), cx)
    }

    /// The plot on a card of a board.
    fn on_board(cx: &mut TestAppContext) -> Self {
        let board = serde_json::json!({ "version": 1, "nodes": [{
            "id": "b1", "x": 40, "y": 80, "w": 400, "h": 200,
            "type": "block", "lang": "canvas", "source": SMALL,
        }] });
        Self::open("A.rboard", board.to_string(), cx)
    }

    fn open(path: &str, note: String, cx: &mut TestAppContext) -> Self {
        let d = dir_vault(&[(path, &note), ("B.md", "b")], cx);
        cx.update(crate::actions::bind_keys);
        d.ws.update(cx, |w, cx| w.open_note(path, cx));
        wait(&d, cx, "the flamegraph", |cx| {
            d.ws.read_with(cx, |w, _| w.canvases().unwrap().faces() == ["drawn"])
        });
        draw(d.w, cx);
        Self { d, note }
    }

    fn flame(&self, cx: &TestAppContext) -> Entity<FlamePlot> {
        self.d
            .ws
            .read_with(cx, |w, _| w.canvases().unwrap().flames().pop().unwrap())
    }

    fn full(&self, cx: &mut TestAppContext) -> Option<Entity<FlamePlot>> {
        cx.run_until_parked();
        self.d
            .w
            .read_with(cx, |shell, _| shell.flame().cloned())
            .unwrap()
    }

    fn vcx(&self, cx: &TestAppContext) -> VisualTestContext {
        draw(self.d.w, &mut cx.clone());
        VisualTestContext::from_window(self.d.w.into(), cx)
    }

    /// A point of the plot: `x` from 0 to 1 of its width, and a row.
    fn at(&self, what: &'static str, x: f32, row: usize, cx: &TestAppContext) -> Point<Pixels> {
        let b = self.vcx(cx).debug_bounds(what).unwrap();
        let y = (row as f32 + 0.6) * FLAME_ROW;
        gpui_kit::point(b.left() + b.size.width * x, b.top() + px(y))
    }

    fn click(&self, what: &'static str, x: f32, row: usize, cx: &TestAppContext) {
        let at = self.at(what, x, row, cx);
        let mut vcx = self.vcx(cx);
        vcx.simulate_mouse_move(at, None, Modifiers::default());
        vcx.simulate_click(at, Modifiers::default());
    }

    fn press(&self, what: &'static str, cx: &TestAppContext) {
        let mut vcx = self.vcx(cx);
        let at = vcx.debug_bounds(what).expect(what).center();
        vcx.simulate_mouse_move(at, None, Modifiers::default());
        vcx.simulate_click(at, Modifiers::default());
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.d.w.into(), keys);
        draw(self.d.w, cx);
    }

    fn scroll(&self, at: Point<Pixels>, by: (f32, f32), modifiers: Modifiers, cx: &TestAppContext) {
        let mut vcx = self.vcx(cx);
        vcx.simulate_mouse_move(at, None, modifiers);
        vcx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(gpui_kit::point(px(by.0), px(by.1))),
            modifiers,
            ..Default::default()
        });
    }
}

type View = ([f64; 2], f32, Option<String>);

fn view(flame: &Entity<FlamePlot>, cx: &TestAppContext) -> View {
    flame.read_with(cx, |v, _| v.view())
}

fn on(range: [f64; 2], name: &str) -> View {
    (range, 0.0, Some(name.into()))
}

fn tools(command: bool) -> Modifiers {
    match command {
        true => crate::main_modifiers(),
        false => Modifiers::default(),
    }
}

#[test]
fn a_search_is_a_part_of_a_name_or_a_pattern() {
    let is = |text, exact, name| matcher(text, exact).map(|m| m(name));
    assert_eq!(is("READ", false, "pread64"), Some(true));
    assert_eq!(is("/^read/", false, "pread64"), Some(false));
    assert_eq!(is("/read\\d+$/", false, "pread64"), Some(true));
    assert_eq!(is("/", false, "a/b"), Some(true));
    assert_eq!(is("/(/", false, "a"), None);
    assert_eq!(is("/(/", true, "/(/"), Some(true));
    assert_eq!(is("read", true, "pread64"), Some(false));
}

#[gpui_kit::test]
fn a_click_zooms_and_a_plain_scroll_is_for_the_note(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    let flame = s.flame(cx);
    let plot = "canvas-flame";
    let at = s.at(plot, 0.8, 2, cx);
    let vcx = &mut s.vcx(cx);
    assert!(vcx.debug_bounds("flame-tools").is_none());
    vcx.simulate_mouse_move(at, None, Modifiers::default());
    let vcx = &mut s.vcx(cx);
    assert!(vcx.debug_bounds("flame-tip").is_some());
    assert!(vcx.debug_bounds("flame-tools").is_some());

    s.click(plot, 0.8, 2, cx);
    assert_eq!(view(&flame, cx), on([0.6, 1.0], "read"));

    // The box over it leads back.
    s.click(plot, 0.5, 1, cx);
    assert_eq!(view(&flame, cx), on(WHOLE, "main"));

    let at = s.at(plot, 0.25, 3, cx);
    s.scroll(at, (0.0, -80.0), tools(false), cx);
    s.scroll(at, (-80.0, 0.0), tools(false), cx);
    assert_eq!(view(&flame, cx).0, WHOLE);
    let at = s.at(plot, 0.25, 3, cx);
    s.scroll(at, (0.0, -80.0), tools(true), cx);
    let [from, to] = view(&flame, cx).0;
    assert!(from > 0.0 && to < 1.0 && to - from < 0.8, "{from} {to}");
    let held = from + (to - from) * 0.25;
    assert!((held - 0.25).abs() < 1e-3, "{held}");
    s.scroll(at, (-30.0, 0.0), tools(false), cx);
    assert!(view(&flame, cx).0[0] > from);

    let vcx = &mut s.vcx(cx);
    let before = view(&flame, cx).0[0];
    vcx.simulate_mouse_down(at, MouseButton::Left, tools(false));
    let to = at + gpui_kit::point(px(40.), px(0.));
    vcx.simulate_mouse_move(to, MouseButton::Left, tools(false));
    vcx.simulate_mouse_up(to, MouseButton::Left, tools(false));
    let after = view(&flame, cx);
    assert!(after.0[0] < before, "{after:?}");
    assert_eq!(after.2.as_deref(), Some("main"), "a drag is no click");

    s.keys("0", cx);
    assert_eq!(view(&flame, cx).0, WHOLE);
    s.keys("+", cx);
    assert!((view(&flame, cx).0[0] - 0.2).abs() < 1e-9);
    s.press("flame-all", cx);
    assert_eq!(view(&flame, cx).0, WHOLE);
    assert_eq!(s.note, s.text(cx), "the keys are not text of the note");

    // Right of the box "copy" and under "parse" there is nothing.
    s.click(plot, 0.8, 4, cx);
    s.keys("z", cx);
    assert_ne!(s.note, s.text(cx), "a click on no box edits the source");
}

impl Small {
    fn text(&self, cx: &TestAppContext) -> String {
        let key = (
            self.d.ws.read_with(cx, |w, _| w.focused_pane()),
            "A.md".to_string(),
        );
        cx.read(|cx| editor_text(&self.d.ws, &key, cx).unwrap())
    }
}

#[gpui_kit::test]
fn a_search_counts_its_boxes_and_goes_through_them(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    let flame = s.flame(cx);
    s.click("canvas-flame", 0.3, 0, cx);
    s.keys("secondary-f", cx);
    s.keys("s o l v e", cx);
    let count = |cx: &TestAppContext| flame.read_with(cx, |v, _| v.find_count());
    assert_eq!(count(cx), "2 \u{b7} 60.0%");
    assert_eq!(s.note, s.text(cx));
    s.keys("enter enter", cx);
    assert_eq!(count(cx), "2 / 2 \u{b7} 60.0%");
    assert_eq!(view(&flame, cx).2.as_deref(), Some("solve"));
    s.keys("enter", cx);
    assert_eq!(count(cx), "1 / 2 \u{b7} 60.0%");
    s.keys("shift-enter", cx);
    assert_eq!(count(cx), "2 / 2 \u{b7} 60.0%");
    s.keys(
        "backspace backspace backspace backspace backspace / ( /",
        cx,
    );
    assert_eq!(count(cx), "Not a pattern");
    s.keys("escape", cx);
    assert!(flame.read_with(cx, |v, _| v.find.is_none()));
    s.keys("+", cx);
    assert_ne!(view(&flame, cx).0, WHOLE, "the plot has the keys again");
}

#[gpui_kit::test]
fn the_full_window_lists_the_functions_and_goes_back(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    s.click("canvas-flame", 0.8, 2, cx);
    s.keys("f", cx);
    let full = s.full(cx).unwrap();
    assert_eq!(view(&full, cx), on([0.6, 1.0], "read"));
    s.press("flame-inside-5", cx);
    assert_eq!(view(&full, cx).2.as_deref(), Some("copy"));
    s.press("flame-copy", cx);
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("main;read;copy"));

    s.press("flame-tab-Functions", cx);
    let names = |cx: &TestAppContext| {
        full.read_with(cx, |v, _| {
            let full = v.full.as_ref().unwrap();
            let name = |f: &Function| v.tree.flame().names()[f.name as usize].clone();
            let list = full.functions.iter().map(name).collect::<Vec<_>>();
            (list, v.chosen().map(name).unwrap())
        })
    };
    let list = |cx: &TestAppContext| names(cx).0.join(" ");
    let chosen = |cx: &TestAppContext| names(cx).1;
    assert_eq!(
        (list(cx).as_str(), chosen(cx).as_str()),
        ("dot copy parse main read solve", "copy")
    );
    s.press("flame-by-Total", cx);
    assert_eq!(list(cx), "main dot solve read copy parse");
    s.press("flame-fn-solve", cx);
    // The first of the boxes under the middle one.
    let row = rnote_core::plot::flame::CALLERS + 2;
    s.click("flame-around", 0.5, row, cx);
    assert_eq!(chosen(cx), "solve", "recursion shows as its own box");
    s.press("flame-join", cx);
    s.click("flame-around", 0.5, row, cx);
    assert_eq!(chosen(cx), "dot");
    s.keys("down down", cx);
    assert_eq!(chosen(cx), "read");
    s.keys("secondary-f", cx);
    s.keys("p a r", cx);
    assert_eq!((list(cx).as_str(), chosen(cx).as_str()), ("parse", "parse"));
    s.keys("enter", cx);
    assert_eq!(view(&full, cx).2.as_deref(), Some("parse"));
    assert_eq!(full.read_with(cx, |v, _| v.find_count()), "1 \u{b7} 10.0%");
    s.keys("escape", cx);
    assert!(full.read_with(cx, |v, _| v.find.is_none()));
    s.keys("escape", cx);
    assert!(s.full(cx).is_none());
    s.keys("0", cx);
    assert_eq!(
        view(&s.flame(cx), cx).0,
        WHOLE,
        "the plot in the note has the keys"
    );
}

#[gpui_kit::test]
fn the_full_window_closes_with_its_note(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    for leave in 0..4 {
        s.click("canvas-flame", 0.8, 2, cx);
        s.press("flame-full", cx);
        assert!(s.full(cx).is_some());
        draw(s.d.w, cx);
        match leave {
            0 => s.d.ws.update(cx, |w, cx| w.open_note("B.md", cx)),
            1 => s.d.ws.update(cx, |w, cx| w.lock_window(cx)),
            2 => s.keys("secondary-w", cx),
            _ => assert!(s.d.ws.update(cx, |w, cx| w.revoke_vault_code(cx))),
        }
        // The last frame holds the plot until the next one is there.
        (0..3).for_each(|_| draw(s.d.w, cx));
        assert!(s.full(cx).is_none(), "{leave}");
        if leave < 3 {
            s.d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
            draw(s.d.w, cx);
        }
    }
}

fn stacks(rows: &[(&str, f64)]) -> FlameRows {
    FlameRows {
        paths: Column::Text {
            names: rows.iter().map(|r| r.0.into()).collect(),
            index: (0..rows.len() as u32).collect(),
        },
        values: Column::Num {
            values: rows.iter().map(|r| r.1).collect(),
            time: false,
        },
        kinds: None,
        tips: Vec::new(),
        unit: "n".into(),
    }
}

fn data(rows: &[(&str, f64)]) -> Arc<Plot> {
    let flame = Flame::new(&stacks(rows), None);
    Arc::new(Plot {
        flame: Some(Arc::new(flame.unwrap())),
        ..Plot::default()
    })
}

#[gpui_kit::test]
fn new_data_keeps_the_zoom_on_its_box(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    s.click("canvas-flame", 0.8, 2, cx);
    s.keys("f", cx);
    let (flame, full) = (s.flame(cx), s.full(cx).unwrap());
    let more = data(&[("main;read", 75.0), ("main;solve", 25.0)]);
    flame.update(cx, |v, cx| v.take(more, cx)).unwrap();
    cx.run_until_parked();
    for v in [&flame, &full] {
        assert_eq!(view(v, cx), on([0.0, 0.75], "read"));
    }
    let none = data(&[("main;solve", 25.0)]);
    flame.update(cx, |v, cx| v.take(none, cx)).unwrap();
    cx.run_until_parked();
    for v in [&flame, &full] {
        assert_eq!(view(v, cx), (WHOLE, 0.0, None));
    }
}

#[gpui_kit::test]
fn on_a_board_a_click_zooms_and_a_drag_moves_the_card(cx: &mut TestAppContext) {
    let s = Small::on_board(cx);
    let flame = s.flame(cx);
    let plot = "canvas-flame";
    s.click(plot, 0.8, 2, cx);
    assert_eq!(view(&flame, cx), on([0.6, 1.0], "read"));

    let before = s.vcx(cx).debug_bounds(plot).unwrap();
    let from = s.at(plot, 0.8, 2, cx);
    let vcx = &mut s.vcx(cx);
    vcx.simulate_mouse_down(from, MouseButton::Left, tools(false));
    for step in [20., 60., 90.] {
        let to = from + gpui_kit::point(px(step), px(0.));
        vcx.simulate_mouse_move(to, MouseButton::Left, tools(false));
    }
    let to = from + gpui_kit::point(px(90.), px(0.));
    vcx.simulate_mouse_up(to, MouseButton::Left, tools(false));
    let after = s.vcx(cx).debug_bounds(plot).unwrap();
    assert!(
        after.left() > before.left() + px(50.),
        "{before:?} {after:?}"
    );
    assert_eq!(view(&flame, cx), on([0.6, 1.0], "read"));

    s.press("flame-full", cx);
    assert!(s.full(cx).is_some());
    s.keys("escape", cx);
    assert!(s.full(cx).is_none());
}

#[gpui_kit::test]
fn on_a_board_two_quick_presses_edit_the_source_only_beside_the_boxes(cx: &mut TestAppContext) {
    let s = Small::on_board(cx);
    let flame = s.flame(cx);
    let plot = "canvas-flame";
    s.click(plot, 0.8, 2, cx);
    s.click(plot, 0.8, 2, cx);
    assert_eq!(view(&flame, cx), on([0.6, 1.0], "read"));
    assert!(s.vcx(cx).debug_bounds(plot).is_some());
    s.press("flame-all", cx);
    s.click(plot, 0.8, 4, cx);
    s.click(plot, 0.8, 4, cx);
    assert!(s.vcx(cx).debug_bounds(plot).is_none(), "the source shows");
}

#[gpui_kit::test]
fn data_that_gets_less_is_safe_in_the_note_and_over_the_window(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    let flame = s.flame(cx);
    let plot = "canvas-flame";
    let last = s.at(plot, 0.3, 4, cx);
    let vcx = &mut s.vcx(cx);
    // No notice, so the last frame still has the boxes that are gone.
    let less = tree_of(&data(&[("x", 1.0)])).unwrap();
    flame.update(vcx, |v, _| v.set_tree(less));
    vcx.simulate_mouse_down(last, MouseButton::Left, Modifiers::default());
    flame.read_with(vcx, |v, _| {
        assert!(v.drag.is_none() && v.hover.is_none());
    });
    let less = tree_of(&data(&[])).unwrap();
    flame.update(vcx, |v, _| v.set_tree(less));
    vcx.simulate_mouse_move(last, None, Modifiers::default());
    flame
        .update(vcx, |v, cx| v.take(data(&[("x", 1.0)]), cx))
        .unwrap();
    assert!(s.vcx(cx).debug_bounds(plot).is_some(), "the source is shut");
    s.click(plot, 0.3, 0, cx);
    s.keys("f", cx);
    let full = s.full(cx).unwrap();
    flame.update(cx, |v, cx| v.take(data(&[]), cx)).unwrap();
    draw(s.d.w, cx);
    draw(s.d.w, cx);
    assert!(s.vcx(cx).debug_bounds("flame-side").is_none());
    s.press("flame-tab-Functions", cx);
    s.keys("down enter", cx);
    assert!(full.read_with(cx, |v, _| v.tree.is_empty()));
}

#[gpui_kit::test]
fn new_data_keeps_the_function(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    s.click("canvas-flame", 0.8, 2, cx);
    s.keys("f", cx);
    let full = s.full(cx).unwrap();
    s.press("flame-tab-Functions", cx);
    let name = |cx: &TestAppContext| {
        full.read_with(cx, |v, _| {
            let name = v.chosen().unwrap().name;
            v.tree.flame().names()[name as usize].clone()
        })
    };
    assert_eq!(name(cx), "read");
    let new = data(&[("x;y;z", 5.0), ("main;read", 1.0)]);
    s.flame(cx).update(cx, |v, cx| v.take(new, cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(name(cx), "read");
}

#[gpui_kit::test]
fn an_error_of_the_script_closes_the_full_window(cx: &mut TestAppContext) {
    let s = Small::new(cx);
    s.click("canvas-flame", 0.8, 2, cx);
    s.keys("f", cx);
    assert!(s.full(cx).is_some());
    let all = s.d.ws.read_with(cx, |w, _| w.canvases().unwrap().clone());
    all.fail(all.ids()[0], "no".into());
    s.d.ws.update(cx, |_, cx| cx.notify());
    (0..3).for_each(|_| draw(s.d.w, cx));
    assert!(s.full(cx).is_none());
}

#[gpui_kit::test]
fn on_a_board_the_search_has_the_keys(cx: &mut TestAppContext) {
    let s = Small::on_board(cx);
    let flame = s.flame(cx);
    s.click("canvas-flame", 0.3, 2, cx);
    let before = s.vcx(cx).debug_bounds("canvas-flame").unwrap();
    s.press("flame-find", cx);
    s.keys("/ [ a - z ] 0 + = /", cx);
    let text = flame.read_with(cx, |v, _| v.find.as_ref().unwrap().text.clone());
    assert_eq!(text, "/[a-z]0+=/");
    assert_eq!(s.vcx(cx).debug_bounds("canvas-flame"), Some(before));
}
