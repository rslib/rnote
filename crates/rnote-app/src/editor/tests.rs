use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
    Entity, EntityInputHandler, Modifiers, MouseButton, MouseDownEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, TestAppContext, TestDispatcher, VisualTestContext, point, px,
};
use rnote_client::script::theme::{HighlightCall, WordRules};
use rnote_editor::Pick;

use super::bench::bench_key;
use super::custom_blocks::{RenderedBlock, Scripts};
use super::layout::LaidLine;
use super::parts::{Parts, moved_parts, read_parts};
use super::*;

mod commands;
mod grid;
mod lists;

const WIDTH: f32 = 640.0;

fn open<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<EditorView>, &'a mut VisualTestContext) {
    let text = text.to_string();
    let (view, cx) = cx.add_window_view(|window, cx| {
        crate::actions::bind_keys(cx);
        EditorView::new(
            &text,
            "h0".into(),
            EditorStyle::sample(),
            px(WIDTH),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        let f = view.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    draw(cx);
    (view, cx)
}

/// The keys of this system that do what `keys` do on macOS.
fn here(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        return keys.into();
    }
    let key = |key: &str| match key {
        "secondary-up" => "ctrl-home".into(),
        "secondary-down" => "ctrl-end".into(),
        "secondary-left" => "home".into(),
        "secondary-right" => "end".into(),
        "secondary-shift-right" => "shift-end".into(),
        "secondary-backspace" => "shift-home backspace".into(),
        "alt-left" | "alt-right" | "alt-backspace" | "alt-delete" => key.replace("alt", "ctrl"),
        _ => key.into(),
    };
    keys.split(' ').map(key).collect::<Vec<String>>().join(" ")
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// A context with the real text system and the system font on macOS, so wrap and hit tests
/// measure real glyphs. Elsewhere the test text system gives fixed advances.
fn text_cx() -> TestAppContext {
    #[cfg(target_os = "macos")]
    {
        let ts = std::sync::Arc::new(gpui_apple::AppleTextSystem::new());
        let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, ts);
        cx.update(crate::fonts::register);
        cx
    }
    #[cfg(not(target_os = "macos"))]
    {
        TestAppContext::build(TestDispatcher::new(0), None)
    }
}

fn events(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<EditorEvent>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    cx.update(|_, cx| {
        cx.subscribe(view, move |_, e: &EditorEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
    });
    log
}

fn saves(log: &Rc<RefCell<Vec<EditorEvent>>>) -> Vec<(String, String)> {
    log.borrow()
        .iter()
        .filter_map(|e| match e {
            EditorEvent::SaveRequested { text, base } => Some((text.clone(), base.clone())),
            _ => None,
        })
        .collect()
}

fn text(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| view.read(cx).text())
}

fn head(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| view.read(cx).head())
}

/// The middle of the caret slot before `byte`, in window coordinates.
fn spot(view: &Entity<EditorView>, byte: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
    let b = cx
        .update(|_, cx| view.read(cx).caret_bounds(byte))
        .expect("byte in view");
    point(b.origin.x + px(1.0), b.origin.y + b.size.height / 2.0)
}

fn press(cx: &mut VisualTestContext, at: Point<Pixels>, mods: Modifiers, clicks: usize) {
    cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: mods,
        button: MouseButton::Left,
        click_count: clicks,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, mods);
}

/// Rows that a greedy word wrap gives, from the glyph positions of the unwrapped line.
/// As gpui's wrapper does, a word fits only with the space after it.
fn greedy_rows(laid: &LaidLine, text: &str, width: Pixels) -> usize {
    let ul = &laid.wrapped.unwrapped_layout;
    let mut words = Vec::new();
    let mut at = 0;
    for w in text.split_inclusive(' ') {
        let end = at + w.len();
        words.push((ul.x_for_index(at), ul.x_for_index(end)));
        at += w.len();
    }
    let mut rows = 1;
    let mut row_x = words[0].0;
    for &(start, end) in &words {
        if end - row_x > width && start > row_x {
            rows += 1;
            row_x = start;
        }
    }
    rows
}

#[test]
fn a_long_line_wraps_to_the_width() {
    let mut cx = text_cx();
    let line =
        "Large training jobs stall while every rank writes its shard to the parallel store. "
            .repeat(4);
    let line = line.trim_end().to_string();
    let (view, cx) = open(&mut cx, &line);
    let rows = cx.update(|_, cx| view.read(cx).rows_in_view());
    let wide = cx.update(|window, cx| {
        let style = view.read(cx).style.clone();
        LaidLine::shape(
            &line,
            false,
            None,
            &layout::Show::Marks,
            layout::Place::default(),
            px(100_000.0),
            &style,
            window,
        )
    });
    let want = greedy_rows(&wide, &line, px(WIDTH));
    assert!(want > 1, "the test line must wrap");
    assert_eq!(rows, vec![(0, want)]);
    let laid = cx.update(|_, cx| view.read(cx).frame.lines[0].laid.clone());
    for r in 0..laid.rows() {
        let end = laid.starts.get(r + 1).copied().unwrap_or(laid.len());
        let trimmed = line[..end].trim_end().len();
        assert!(
            laid.position(trimmed).x <= px(WIDTH) + px(0.5),
            "row {r} is too wide"
        );
    }
}

#[test]
fn a_box_behind_words_has_one_part_for_each_row() {
    let mut cx = text_cx();
    let words = "one two three four five six seven eight nine ten";
    let line = format!("Before {words} after");
    let (_, cx) = open(&mut cx, &line);
    let mut shape = |words: &str| {
        let call = HighlightCall {
            text: Some(words.into()),
            look: serde_json::json!({ "fill": "#ff0000" }),
            ..HighlightCall::default()
        };
        cx.update(|window, _| {
            let look = crate::theme::Look::default();
            let rules = Arc::new(WordRules::read(&[call]).0);
            let style = EditorStyle::new(&look).with_words(&rules, look.skin());
            LaidLine::shape(
                &line,
                false,
                None,
                &layout::Show::Preview,
                layout::Place::default(),
                px(150.),
                &style,
                window,
            )
        })
    };
    let laid = shape(words);
    let boxes = laid.word_boxes();
    assert!(laid.rows() > 2 && boxes.len() == laid.rows(), "{boxes:?}");
    for (row, at) in boxes.iter().enumerate() {
        let start = laid.starts[row].max(7);
        let end = laid.starts.get(row + 1).copied().unwrap_or(line.len());
        let end = line[..end.min(7 + words.len())].trim_end().len();
        let edge = |x: Pixels, i: usize| (x - laid.x_in_row(i, row)).abs();
        assert_eq!(edge(at.left(), start), px(2.0), "{row}");
        assert_eq!(edge(at.right(), end), px(2.0), "{row}");
    }
    let next = laid.starts[1];
    let boxes = shape(&line[7..next]).word_boxes();
    let end = laid.x_in_row(line[..next].trim_end().len(), 0);
    assert_eq!(boxes.len(), 1, "{boxes:?}");
    assert_eq!((boxes[0].right() - end).abs(), px(2.0));
}

#[test]
fn hit_testing_round_trips_every_char_of_a_wrapped_line() {
    let mut cx = text_cx();
    let line = "Caf\u{e9} na\u{ef}ve \u{1F600} r\u{e9}sum\u{e9} and plain ASCII words, then more. "
        .repeat(5);
    let (view, cx) = open(&mut cx, &line);
    let rows = cx.update(|_, cx| view.read(cx).rows_in_view());
    assert!(rows[0].1 > 1, "the test line must wrap");
    for (i, _) in line.char_indices().chain([(line.len(), ' ')]) {
        let p = spot(&view, i, cx);
        let back = cx.update(|_, cx| view.read(cx).hit(point(p.x - px(1.0), p.y), false));
        assert_eq!(back, i, "byte {i} of {:?}", &line[..i]);
    }
}

#[test]
fn headings_use_the_heading_size() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "# Title\nBody text\n## Two\n### Three\n#### Four");
    let size = |ix, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).font_size_of_line(ix))
            .expect("line in view")
    };
    let s = EditorStyle::sample();
    assert_eq!(size(0, cx), s.heading_sizes[0]);
    assert_eq!(size(1, cx), s.body_size);
    assert_eq!(size(2, cx), s.heading_sizes[1]);
    assert_eq!(size(3, cx), s.heading_sizes[2]);
    assert_eq!(size(4, cx), s.body_size, "H4 and below use the body size");
    assert!(s.heading_sizes[0] > s.heading_sizes[1] && s.heading_sizes[2] > s.body_size);
}

#[test]
fn only_lines_near_the_view_are_shaped() {
    let mut cx = text_cx();
    let note: String = (0..10_000)
        .map(|i| format!("Line {i} holds a few words to shape.\n"))
        .collect();
    let (view, cx) = open(&mut cx, &note);
    let first = cx.update(|_, cx| view.read(cx).shaped_lines());
    cx.update(|_, cx| view.update(cx, |v, cx| v.scroll_to_line(5_000, cx)));
    draw(cx);
    let (misses, rows) = cx.update(|_, cx| {
        let v = view.read(cx);
        (v.shaped_lines() - first, v.rows_in_view())
    });
    assert_eq!(rows[0].0, 5_000);
    assert!(
        misses <= rows.len() + 2,
        "{misses} lines shaped for {} in view",
        rows.len()
    );
    assert!(first <= rows.len() + 2, "{first} shaped at open");
}

#[gpui_kit::test]
fn typing_backspace_undo_and_redo(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("caf\u{e9}");
    assert_eq!(text(&view, cx), "caf\u{e9}");
    assert_eq!(head(&view, cx), 5);
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&view, cx), "caf");
    assert_eq!(head(&view, cx), 3);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "caf\u{e9}");
    assert_eq!(head(&view, cx), 5);
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(text(&view, cx), "caf");
    assert_eq!(head(&view, cx), 3);
    cx.simulate_keystrokes("enter tab");
    assert_eq!(text(&view, cx), "caf\n    ");
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&view, cx), "caf\n   ");
}

#[gpui_kit::test]
fn motions_select_and_clipboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one two\nthree");
    cx.simulate_keystrokes(&here("secondary-down"));
    assert_eq!(head(&view, cx), 13);
    cx.simulate_keystrokes(&here("alt-left"));
    assert_eq!(head(&view, cx), 8);
    cx.simulate_keystrokes(&here("secondary-shift-right"));
    let sel = cx.update(|_, cx| view.read(cx).selections().as_slice()[0].range());
    assert_eq!(sel, 8..13);
    cx.simulate_keystrokes("secondary-x");
    assert_eq!(text(&view, cx), "one two\n");
    cx.simulate_keystrokes(&here("secondary-up secondary-v"));
    assert_eq!(text(&view, cx), "threeone two\n");
    cx.simulate_keystrokes("secondary-a delete");
    assert_eq!(text(&view, cx), "");
}

#[gpui_kit::test]
fn ime_marked_text_is_replaced_on_commit(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a");
    cx.simulate_keystrokes(&here("secondary-right"));
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_and_mark_text_in_range(None, "n", None, window, cx);
            v.replace_and_mark_text_in_range(None, "\u{f1}", Some(1..1), window, cx);
        })
    });
    let marked = cx.update(|window, cx| view.update(cx, |v, cx| v.marked_text_range(window, cx)));
    assert_eq!(marked, Some(1..2));
    assert_eq!(text(&view, cx), "a\u{f1}");
    draw(cx);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_text_in_range(None, "\u{f1}o", window, cx)
        })
    });
    assert_eq!(text(&view, cx), "a\u{f1}o");
    assert_eq!(head(&view, cx), 4);
    let marked = cx.update(|window, cx| view.update(cx, |v, cx| v.marked_text_range(window, cx)));
    assert_eq!(marked, None);
}

#[gpui_kit::test]
fn cmd_click_on_a_wiki_link_opens_it(cx: &mut TestAppContext) {
    let note = "See [[Target note|alias]] now";
    let (view, cx) = open(cx, note);
    let log = events(&view, cx);
    let in_link = spot(&view, 9, cx);
    press(cx, in_link, crate::main_modifiers(), 1);
    let split = Modifiers {
        alt: true,
        ..crate::main_modifiers()
    };
    press(cx, in_link, split, 1);
    press(cx, in_link, Modifiers::default(), 1);
    assert_eq!(
        *log.borrow(),
        vec![
            EditorEvent::OpenLink {
                target: "Target note".into(),
                split: false
            },
            EditorEvent::OpenLink {
                target: "Target note".into(),
                split: true
            },
        ]
    );
    assert_eq!(head(&view, cx), 9);
    let outside = spot(&view, 1, cx);
    press(cx, outside, crate::main_modifiers(), 1);
    assert_eq!(log.borrow().len(), 2);
}

#[gpui_kit::test]
fn cmd_over_a_wiki_link_names_it_until_the_pointer_or_cmd_leaves(cx: &mut TestAppContext) {
    let note = "See [[Target note|alias]] now";
    let (view, cx) = open(cx, note);
    let log = events(&view, cx);
    let hover = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).hover_link());
    let (in_link, outside) = (spot(&view, 9, cx), spot(&view, 1, cx));
    cx.simulate_mouse_move(in_link, None, Modifiers::default());
    assert_eq!(hover(cx), None, "no Cmd, no card");
    cx.simulate_mouse_move(in_link, None, crate::main_modifiers());
    assert_eq!(hover(cx).map(|h| h.0).as_deref(), Some("Target note"));
    let also_in = spot(&view, 10, cx);
    cx.simulate_mouse_move(also_in, None, crate::main_modifiers());
    assert_eq!(log.borrow().len(), 1, "the same link says nothing new");
    cx.simulate_mouse_move(outside, None, crate::main_modifiers());
    assert_eq!(hover(cx), None);
    cx.simulate_mouse_move(in_link, None, crate::main_modifiers());
    cx.simulate_modifiers_change(Modifiers::default());
    assert_eq!(hover(cx), None, "letting go of Cmd ends it");
    assert_eq!(*log.borrow(), vec![EditorEvent::HoverLink; 4]);
    // Below the last line a hit clamps to it, but no link is drawn there.
    let below = point(in_link.x, in_link.y + px(200.0));
    cx.simulate_mouse_move(below, None, crate::main_modifiers());
    assert_eq!(hover(cx), None);
}

#[gpui_kit::test]
fn a_scroll_forgets_the_link_and_a_forgotten_link_names_itself_again(cx: &mut TestAppContext) {
    let note: String = std::iter::once("[[Target]]\n".to_string())
        .chain((0..200).map(|i| format!("line {i}\n")))
        .collect();
    let (view, cx) = open(cx, &note);
    let log = events(&view, cx);
    let hover = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).hover_link());
    let in_link = spot(&view, 3, cx);
    cx.simulate_mouse_move(in_link, None, crate::main_modifiers());
    assert!(hover(cx).is_some());
    cx.simulate_event(ScrollEvent {
        position: in_link,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-300.0))),
        ..Default::default()
    });
    assert_eq!(
        hover(cx),
        None,
        "a scroll moves the text from under the pointer"
    );
    draw(cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.scroll_to_line(0, cx)));
    draw(cx);
    cx.simulate_mouse_move(in_link, None, crate::main_modifiers());
    assert!(hover(cx).is_some());
    let before = log.borrow().len();
    cx.update(|_, cx| view.update(cx, |v, _| v.forget_hover()));
    cx.simulate_mouse_move(in_link, None, crate::main_modifiers());
    assert_eq!(log.borrow().len(), before + 1, "the same link speaks again");
}

#[gpui_kit::test]
fn cmd_past_the_end_of_a_wrapped_row_names_nothing(cx: &mut TestAppContext) {
    let note = "[[Target]]".repeat(80);
    let (view, cx) = open(cx, &note);
    let first = spot(&view, 0, cx);
    let wrap = (1..note.len())
        .find(|&b| spot(&view, b, cx).y > first.y)
        .expect("the line wraps");
    // The last glyph of the first row is in a link, and right of it is margin.
    let last = spot(&view, wrap - 1, cx);
    let margin = point(last.x + px(400.0), last.y);
    cx.update(|_, cx| view.update(cx, |v, cx| v.hover_at(Some(margin), true, cx)));
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_link()), None);
    let log = events(&view, cx);
    let opened = |log: &Rc<RefCell<Vec<EditorEvent>>>| {
        log.borrow()
            .iter()
            .any(|e| matches!(e, EditorEvent::OpenLink { .. }))
    };
    press(cx, margin, crate::main_modifiers(), 1);
    assert!(!opened(&log), "a click in the margin opens nothing");
    cx.update(|_, cx| view.update(cx, |v, cx| v.hover_at(Some(last), true, cx)));
    assert!(cx.update(|_, cx| view.read(cx).hover_link()).is_some());
    press(cx, last, crate::main_modifiers(), 1);
    assert!(opened(&log));
}

#[gpui_kit::test]
fn cmd_over_a_row_cut_by_the_top_edge_names_nothing_past_the_edge(cx: &mut TestAppContext) {
    let note: String = std::iter::once("[[Target]]\n".to_string())
        .chain((0..200).map(|i| format!("line {i}\n")))
        .collect();
    let (view, cx) = open(cx, &note);
    let row = cx
        .update(|_, cx| view.read(cx).caret_bounds(3))
        .expect("in view");
    // Scroll the first row half out above the top edge.
    let top = cx.update(|_, cx| view.read(cx).frame.bounds.origin.y);
    let cut = row.origin.y - top + row.size.height / 2.0;
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.autoscroll = false;
            v.offset += cut;
            cx.notify();
        })
    });
    draw(cx);
    let row = cx
        .update(|_, cx| view.read(cx).caret_bounds(3))
        .expect("in view");
    assert!(row.origin.y < top, "the row reaches past the edge");
    let x = row.origin.x + px(1.0);
    let above = point(x, top - px(2.0));
    cx.update(|_, cx| view.update(cx, |v, cx| v.hover_at(Some(above), true, cx)));
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_link()), None);
    let below = point(x, top + px(2.0));
    cx.update(|_, cx| view.update(cx, |v, cx| v.hover_at(Some(below), true, cx)));
    assert!(cx.update(|_, cx| view.read(cx).hover_link()).is_some());
}

#[gpui_kit::test]
fn cmd_after_a_key_names_the_link_under_a_resting_pointer(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "[[Target]] first");
    let in_link = spot(&view, 3, cx);
    cx.simulate_mouse_move(in_link, None, Modifiers::none());
    cx.simulate_keystrokes("right");
    draw(cx);
    cx.simulate_modifiers_change(crate::main_modifiers());
    let name = cx.update(|_, cx| view.read(cx).hover_link()).map(|h| h.0);
    assert_eq!(name.as_deref(), Some("Target"));
}

#[gpui_kit::test]
fn a_key_lets_go_of_the_named_link(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "[[Target]] first");
    let in_link = spot(&view, 3, cx);
    cx.simulate_mouse_move(in_link, None, crate::main_modifiers());
    assert!(cx.update(|_, cx| view.read(cx).hover_link()).is_some());
    cx.simulate_keystrokes(&here("secondary-right"));
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_link()), None);
}

#[gpui_kit::test]
fn cmd_after_the_window_went_inactive_names_no_link_until_the_pointer_moves(
    cx: &mut TestAppContext,
) {
    let (view, cx) = open(cx, "[[Target]] first");
    let in_link = spot(&view, 3, cx);
    let hover = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).hover_link());
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.simulate_mouse_move(in_link, None, Modifiers::none());
    cx.simulate_modifiers_change(crate::main_modifiers());
    assert!(hover(cx).is_some());
    cx.simulate_modifiers_change(Modifiers::none());
    cx.deactivate_window();
    // The test window puts the pointer at 0,0 here, so check the flag itself.
    assert!(
        !cx.update(|_, cx| view.read(cx).pointer_in),
        "the pointer may be in another app"
    );
    cx.simulate_modifiers_change(crate::main_modifiers());
    assert_eq!(hover(cx), None);
    cx.simulate_modifiers_change(Modifiers::none());
    cx.simulate_mouse_move(in_link, None, Modifiers::none());
    cx.simulate_modifiers_change(crate::main_modifiers());
    assert!(hover(cx).is_some(), "a move over the text says it is back");
}

#[gpui_kit::test]
fn cmd_after_the_pointer_leaves_the_window_names_no_link(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "[[Target]] first");
    let in_link = spot(&view, 3, cx);
    cx.simulate_mouse_move(in_link, None, Modifiers::none());
    cx.simulate_event(gpui_kit::MouseExitEvent {
        position: in_link,
        pressed_button: None,
        modifiers: Modifiers::none(),
    });
    cx.simulate_modifiers_change(crate::main_modifiers());
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_link()), None);
}

#[gpui_kit::test]
fn cmd_left_of_a_line_that_starts_with_a_link_names_nothing(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "[[Target]] first");
    let start = spot(&view, 0, cx);
    // A Cmd press reaches the editor with the pointer where it is, also left of the text.
    let left = point(start.x - px(20.0), start.y);
    cx.update(|_, cx| view.update(cx, |v, cx| v.hover_at(Some(left), true, cx)));
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_link()), None);
    let in_link = spot(&view, 3, cx);
    cx.simulate_mouse_move(in_link, None, crate::main_modifiers());
    let name = cx.update(|_, cx| view.read(cx).hover_link()).map(|h| h.0);
    assert_eq!(name.as_deref(), Some("Target"));
}

#[gpui_kit::test]
fn mouse_selects_words_lines_and_drags(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "alpha beta gamma\nnext");
    let sel = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).selections().as_slice()[0].range())
    };
    let p = spot(&view, 8, cx);
    press(cx, p, Modifiers::default(), 2);
    assert_eq!(sel(cx), 6..10);
    press(cx, p, Modifiers::default(), 3);
    assert_eq!(sel(cx), 0..17);
    let (a, b) = (spot(&view, 2, cx), spot(&view, 12, cx));
    press(cx, a, Modifiers::default(), 1);
    press(cx, b, Modifiers::shift(), 1);
    assert_eq!(sel(cx), 2..12);
    let (a, b) = (spot(&view, 1, cx), spot(&view, 18, cx));
    cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(b, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::default());
    assert_eq!(sel(cx), 1..18);
}

#[gpui_kit::test]
fn wheel_scrolls_and_keys_keep_the_caret_in_view(cx: &mut TestAppContext) {
    let note: String = (0..500).map(|i| format!("line {i}\n")).collect();
    let (view, cx) = open(cx, &note);
    let at = spot(&view, 0, cx);
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-300.0))),
        ..Default::default()
    });
    draw(cx);
    let top = cx.update(|_, cx| view.read(cx).top_line());
    assert!(top >= 9, "top line {top}");
    cx.simulate_keystrokes(&here("secondary-down"));
    draw(cx);
    let end = note.len();
    assert!(cx.update(|_, cx| view.read(cx).caret_bounds(end)).is_some());
    cx.simulate_keystrokes(&here("secondary-up"));
    draw(cx);
    assert_eq!(cx.update(|_, cx| view.read(cx).top_line()), 0);
}

#[gpui_kit::test]
fn caret_blinks_with_focus_and_rests_after_five_seconds(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("x");
    let on = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).caret_visible());
    assert!(on(cx));
    cx.executor().advance_clock(BLINK);
    cx.run_until_parked();
    assert!(!on(cx));
    cx.executor().advance_clock(BLINK);
    cx.run_until_parked();
    assert!(on(cx));
    for _ in 0..10 {
        cx.executor().advance_clock(BLINK);
        cx.run_until_parked();
    }
    assert!(on(cx));
    assert!(!cx.update(|_, cx| view.read(cx).is_blinking()));
}

#[gpui_kit::test]
fn autosave_waits_for_a_pause(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    cx.simulate_input("ab");
    cx.executor().advance_clock(Duration::from_millis(900));
    cx.run_until_parked();
    assert!(saves(&log).is_empty());
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(saves(&log), vec![("ab".into(), "h0".into())]);
    let late = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).is_save_late(cx));
    assert!(!late(cx));
    cx.executor().advance_clock(Duration::from_millis(2_100));
    assert!(late(cx));
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    assert!(!late(cx));
    assert!(!cx.update(|_, cx| view.read(cx).is_dirty()));
}

#[gpui_kit::test]
fn a_clean_conflict_merges_and_saves_again(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-down"));
    cx.simulate_input("three");
    cx.executor().advance_clock(SAVE_PAUSE);
    cx.run_until_parked();
    assert_eq!(saves(&log), vec![("one\n\ntwo\nthree".into(), "h0".into())]);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("ONE\n\ntwo\n".into(), "h9".into(), cx)
        })
    });
    let merged = "ONE\n\ntwo\nthree";
    assert_eq!(text(&view, cx), merged);
    assert_eq!(head(&view, cx), merged.len());
    assert_eq!(saves(&log)[1], (merged.into(), "h9".into()));
    assert!(!log.borrow().contains(&EditorEvent::ConflictShown));
}

#[gpui_kit::test]
fn a_conflicting_merge_shows_the_conflict_and_stops_autosave(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-up secondary-right"));
    cx.simulate_input(" mine");
    cx.executor().advance_clock(SAVE_PAUSE);
    cx.run_until_parked();
    assert_eq!(saves(&log).len(), 1);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("one theirs\n\ntwo\n".into(), "h9".into(), cx)
        })
    });
    assert!(log.borrow().contains(&EditorEvent::ConflictShown));
    assert_eq!(text(&view, cx), "one mine\n\ntwo\n");
    assert_eq!(cx.update(|_, cx| view.read(cx).conflicts().len()), 1);
    assert!(cx.update(|_, cx| view.read(cx).is_save_late(cx)));
    cx.simulate_input("!");
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(saves(&log).len(), 1, "autosave must wait");
    cx.update(|_, cx| view.update(cx, |v, cx| v.conflicts_resolved(cx)));
    assert_eq!(saves(&log).len(), 2);
    assert_eq!(saves(&log)[1].1, "h9");
}

#[gpui_kit::test]
fn a_second_conflict_in_a_row_stops_autosave(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-down"));
    cx.simulate_input("three");
    cx.executor().advance_clock(SAVE_PAUSE);
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("ONE\n\ntwo\n".into(), "h8".into(), cx)
        })
    });
    assert_eq!(saves(&log).len(), 2);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("ONE\n\nTWO\n".into(), "h9".into(), cx)
        })
    });
    assert!(log.borrow().contains(&EditorEvent::ConflictShown));
    assert!(cx.update(|_, cx| view.read(cx).needs_attention()));
}

fn p95(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[(v.len() * 95).div_ceil(100) - 1]
}

#[test]
fn key_timing_smoke() {
    let mut cx = text_cx();
    let note: String = (0..10_000)
        .map(|i| format!("Line {i} of a long note, with **marks** and a [[Link {i}]].\n"))
        .collect();
    let (view, cx) = open(&mut cx, &note);
    cx.update(|_, cx| view.update(cx, |v, cx| v.scroll_to_line(5_000, cx)));
    draw(cx);
    let start = cx.update(|_, cx| view.read(cx).editor.buffer().line_to_byte(5_010));
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::cursor(start)]), cx)
        })
    });
    draw(cx);
    let keys = ["a", "b", "c", "space", "backspace", "left", "right", "x"];
    let mut times = Vec::new();
    for i in 0..220 {
        let key = keys[i % keys.len()];
        let t = Instant::now();
        cx.update(|window, cx| bench_key(&view, key, window, cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        if i >= 20 {
            times.push(t.elapsed());
        }
    }
    assert_eq!(times.len(), 200);
    assert!(text(&view, cx).len() > note.len(), "the keys typed text");
    println!(
        "key to drawn frame over 10,000 lines: p95 {:?}, median {:?}",
        p95(times.clone()),
        {
            let mut t = times;
            t.sort();
            t[t.len() / 2]
        }
    );
}

/// Each byte's color, underline color and font of `text` as styled.
fn styled(
    text: &str,
    marked: Option<std::ops::Range<usize>>,
) -> Vec<(gpui_kit::Hsla, Option<gpui_kit::Hsla>, gpui_kit::Font)> {
    styled_as(text, marked, layout::Show::Marks)
}

/// As `styled`, for a line drawn as `show` gives; with `Show::Preview`, of the text shown.
fn styled_as(
    text: &str,
    marked: Option<std::ops::Range<usize>>,
    show: layout::Show,
) -> Vec<(gpui_kit::Hsla, Option<gpui_kit::Hsla>, gpui_kit::Font)> {
    let style = EditorStyle::sample();
    let m = super::layout::line_marks(text, &show);
    let runs = super::layout::runs(text, false, &m, marked, &show, Default::default(), &style).runs;
    runs.iter()
        .flat_map(|r| {
            std::iter::repeat_n(
                (r.color, r.underline.and_then(|u| u.color), r.font.clone()),
                r.len,
            )
        })
        .collect()
}

#[test]
fn marks_are_muted_and_wiki_links_underlined() {
    let s = EditorStyle::sample();
    let text = "## A **bold** and *em* `code` [[Target|alias]]";
    let b = styled(text, None);
    assert_eq!(b.len(), text.len());
    let at = |needle: &str| text.find(needle).expect("needle in text");
    let color = |i: usize| b[i].0;
    for i in 0..3 {
        assert_eq!(color(i), s.muted, "heading mark {i}");
    }
    assert_eq!(color(at("A")), s.text);
    let bold = at("**bold");
    assert_eq!(color(bold), s.muted);
    assert_eq!(color(bold + 2), s.text);
    assert_eq!(b[bold + 2].2.weight, s.strong_weight);
    let em = at("*em");
    assert_eq!(color(em), s.muted);
    assert_eq!(b[em + 1].2.style, gpui_kit::FontStyle::Italic);
    let code = at("`code");
    assert_eq!(color(code), s.muted);
    assert_eq!(color(code + 1), s.text);
    let link = at("[[");
    assert_eq!((color(link), b[link].1), (s.muted, None));
    assert_eq!((color(link + 2), b[link + 2].1), (s.text, Some(s.link)));
    let bar = at("|");
    assert_eq!((color(bar), b[bar].1), (s.muted, None));
    assert_eq!(b[bar + 1].1, Some(s.link));
    assert_eq!(color(text.len() - 1), s.muted);

    let marked = styled("abc", Some(1..2));
    assert_eq!(marked[1].1, Some(s.text));
    assert_eq!(marked[0].1, None);
}

#[test]
fn a_selection_over_a_wrapped_line_covers_each_row() {
    let mut cx = text_cx();
    let line = "Two levels of aggregation cut opens by a lot in the second figure. ".repeat(4);
    let note = format!("{line}\nnext");
    let (view, cx) = open(&mut cx, &note);
    cx.simulate_keystrokes("secondary-a");
    draw(cx);
    let (rects, rows) = cx.update(|_, cx| {
        let v = view.read(cx);
        (v.selection_rects(), v.rows_in_view())
    });
    let total: usize = rows.iter().map(|r| r.1).sum();
    assert!(rows[0].1 > 1, "the test line must wrap");
    assert_eq!(rects.len(), total);
    for r in &rects {
        assert!(r.size.width > px(10.0), "{r:?}");
    }
}

fn notifies(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Rc<RefCell<usize>> {
    let n = Rc::new(RefCell::new(0));
    let sink = n.clone();
    cx.update(|_, cx| {
        cx.observe(view, move |_, _| *sink.borrow_mut() += 1)
            .detach();
    });
    n
}

fn tick(cx: &mut VisualTestContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_failed_save_retries_the_queued_edit_with_backoff(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    cx.simulate_input("A");
    tick(cx, 1_000);
    assert_eq!(saves(&log), vec![("A".into(), "h0".into())]);
    cx.simulate_input("B");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1, "a save is on the way");
    cx.update(|_, cx| view.update(cx, |v, cx| v.save_failed(cx)));
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 2, "the retry comes after 1 s");
    assert_eq!(saves(&log)[1].0, "AB");
    cx.update(|_, cx| view.update(cx, |v, cx| v.save_failed(cx)));
    tick(cx, 1_500);
    assert_eq!(saves(&log).len(), 2, "the second retry waits 2 s");
    tick(cx, 600);
    assert_eq!(saves(&log).len(), 3);
    for _ in 0..4 {
        cx.update(|_, cx| view.update(cx, |v, cx| v.save_failed(cx)));
        tick(cx, 8_000);
    }
    assert_eq!(saves(&log).len(), 7, "the backoff stops at 8 s");
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    assert!(!cx.update(|_, cx| view.read(cx).is_dirty()));
    assert!(!cx.update(|_, cx| view.read(cx).is_save_late(cx)));
    tick(cx, 20_000);
    assert_eq!(saves(&log).len(), 7, "no retry after a save lands");
}

#[gpui_kit::test]
fn conflict_ranges_follow_edits(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-up secondary-right"));
    cx.simulate_input(" mine");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("one theirs\n\ntwo\n".into(), "h9".into(), cx)
        })
    });
    let range = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .conflicts()
                .iter()
                .map(|c| c.range_in_merged.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(range(cx), vec![0..10]);
    cx.simulate_keystrokes(&here("secondary-down"));
    cx.simulate_input("zz");
    assert_eq!(range(cx), vec![0..10], "an edit after the conflict");
    cx.simulate_keystrokes(&here("secondary-up"));
    cx.simulate_input("X:");
    assert_eq!(range(cx), vec![2..12], "an edit before the conflict");
    assert_eq!(&text(&view, cx)[2..12], "one mine\n\n");
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_text("X:one mine\n\ntwo\n", cx)));
    assert_eq!(range(cx), vec![2..12], "set_text of an unrelated part");
    cx.simulate_keystrokes("right right right right");
    cx.simulate_input("q");
    assert_eq!(
        range(cx),
        Vec::<std::ops::Range<usize>>::new(),
        "an edit inside drops it"
    );
}

#[gpui_kit::test]
fn autosave_never_writes_marked_text(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_and_mark_text_in_range(None, "n", None, window, cx)
        })
    });
    tick(cx, 3_000);
    assert!(saves(&log).is_empty(), "{:?}", saves(&log));
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_text_in_range(None, "\u{f1}", window, cx)
        })
    });
    tick(cx, 1_000);
    assert_eq!(saves(&log), vec![("\u{f1}".into(), "h0".into())]);
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));

    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_and_mark_text_in_range(None, "x", None, window, cx)
        })
    });
    tick(cx, 1_500);
    assert_eq!(saves(&log).len(), 1);
    cx.update(|window, cx| view.update(cx, |v, cx| v.unmark_text(window, cx)));
    assert_eq!(saves(&log).len(), 2, "unmark saves the held edit");
    assert_eq!(saves(&log)[1].0, "\u{f1}x");
}

#[gpui_kit::test]
fn a_conflict_during_composition_waits_for_the_commit(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-down"));
    cx.simulate_input("x");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_and_mark_text_in_range(None, "n", None, window, cx)
        })
    });
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("ONE\n\ntwo\n".into(), "h9".into(), cx)
        })
    });
    assert_eq!(text(&view, cx), "one\n\ntwo\nxn", "the merge waits");
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_text_in_range(None, "\u{f1}", window, cx)
        })
    });
    assert_eq!(text(&view, cx), "ONE\n\ntwo\nx\u{f1}");
    tick(cx, 1_000);
    let s = saves(&log);
    assert_eq!(s.last(), Some(&("ONE\n\ntwo\nx\u{f1}".into(), "h9".into())));
}

#[gpui_kit::test]
fn a_hit_from_an_old_frame_never_splits_a_char(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "ab");
    let p = spot(&view, 1, cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_text("\u{e9}", cx)));
    let at = cx.update(|_, cx| view.read(cx).hit(p, false));
    assert!("\u{e9}".is_char_boundary(at), "hit {at}");
    let word = cx.update(|_, cx| view.read(cx).word_at(1));
    assert_eq!(word, 0..2);
    let word = cx.update(|_, cx| view.read(cx).word_at(99));
    assert_eq!(word, 0..2, "a byte past the end snaps to it");
    let link = cx.update(|_, cx| view.read(cx).link_at(1));
    assert_eq!(link, None);
    press(cx, p, Modifiers::default(), 2);
    press(cx, p, Modifiers::default(), 3);
}

#[gpui_kit::test]
fn a_stalled_save_turns_late_while_typing_and_notifies(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    cx.simulate_input("a");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1);
    let late = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).is_save_late(cx));
    for _ in 0..5 {
        cx.simulate_input("b");
        tick(cx, 500);
    }
    assert!(late(cx), "the save in flight is 2.5 s old");
}

#[gpui_kit::test]
fn a_save_that_turns_late_notifies(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    cx.simulate_input("a");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1);
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            v.blink_task = None;
            v.blink_epoch += 1;
        })
    });
    let n = notifies(&view, cx);
    tick(cx, 1_900);
    assert_eq!(*n.borrow(), 0);
    tick(cx, 200);
    assert!(cx.update(|_, cx| view.read(cx).is_save_late(cx)));
    assert!(*n.borrow() > 0, "turning late redraws the tab");
}

#[test]
fn a_click_past_a_wrapped_row_puts_the_caret_at_its_end() {
    let mut cx = text_cx();
    let line =
        "Large training jobs stall while every rank writes its shard to the parallel store. "
            .repeat(4);
    let (view, cx) = open(&mut cx, line.trim_end());
    let (laid, o) = cx.update(|_, cx| {
        let v = view.read(cx);
        (v.frame.lines[0].laid.clone(), v.frame.bounds.origin)
    });
    assert!(laid.rows() > 1, "the test line must wrap");
    let end = laid.starts[1];
    let x = o.x + laid.x_in_row(end, 0) + px(4.0);
    let y = o.y + laid.row_h / 2.0;
    press(cx, point(x, y), Modifiers::default(), 1);
    assert_eq!(head(&view, cx), end);
    let b = cx
        .update(|_, cx| view.read(cx).head_bounds())
        .expect("caret in view");
    let pad = (laid.row_h - laid.caret_h) / 2.0;
    assert_eq!(b.origin.y, o.y + pad, "the caret stays on the first row");
    assert!(b.origin.x > o.x + px(100.0), "the caret is at the row end");
    cx.simulate_keystrokes("left right");
    let b = cx
        .update(|_, cx| view.read(cx).head_bounds())
        .expect("caret");
    assert_eq!(
        b.origin.y,
        o.y + laid.row_h + pad,
        "a key move goes to the next row"
    );
}

#[test]
fn typing_on_a_blank_line_keeps_the_caret_and_row_size() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "One\n\nTwo");
    let blank = cx.update(|_, cx| view.read(cx).caret_bounds(4).expect("caret"));
    let row = cx.update(|_, cx| view.read(cx).frame.lines[1].laid.row_h);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::cursor(4)]), cx)
        })
    });
    cx.simulate_input("x");
    let typed = cx.update(|_, cx| view.read(cx).caret_bounds(5).expect("caret"));
    let row2 = cx.update(|_, cx| view.read(cx).frame.lines[1].laid.row_h);
    assert_eq!(
        blank.size.height, typed.size.height,
        "the caret keeps its size"
    );
    assert_eq!(blank.origin.y, typed.origin.y, "the caret stays on its row");
    assert_eq!(row, row2, "the line below does not move");
}

fn mark(view: &Entity<EditorView>, s: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_and_mark_text_in_range(None, s, None, window, cx)
        })
    });
}

fn marked_range(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Option<Range<usize>> {
    cx.update(|window, cx| view.update(cx, |v, cx| v.marked_text_range(window, cx)))
}

#[gpui_kit::test]
fn a_move_during_composition_keeps_the_mark_and_the_held_save(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "ab");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-right"));
    mark(&view, "n", cx);
    tick(cx, 1_500);
    assert!(saves(&log).is_empty());
    cx.simulate_keystrokes("left");
    let p = spot(&view, 0, cx);
    press(cx, p, Modifiers::default(), 1);
    tick(cx, 3_000);
    assert!(saves(&log).is_empty(), "{:?}", saves(&log));
    assert_eq!(marked_range(&view, cx), Some(2..3));
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_text_in_range(None, "\u{f1}", window, cx)
        })
    });
    assert_eq!(text(&view, cx), "ab\u{f1}");
    assert_eq!(marked_range(&view, cx), None);
    tick(cx, 1_000);
    assert_eq!(saves(&log), vec![("ab\u{f1}".into(), "h0".into())]);
}

#[gpui_kit::test]
fn a_move_during_composition_keeps_the_held_merge(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-down"));
    cx.simulate_input("x");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1);
    mark(&view, "n", cx);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("ONE\n\ntwo\n".into(), "h9".into(), cx)
        })
    });
    cx.simulate_keystrokes(&here("secondary-up"));
    tick(cx, 1_000);
    assert_eq!(text(&view, cx), "one\n\ntwo\nxn", "the merge still waits");
    assert_eq!(saves(&log).len(), 1);
    cx.update(|window, cx| view.update(cx, |v, cx| v.unmark_text(window, cx)));
    assert_eq!(text(&view, cx), "ONE\n\ntwo\nxn");
    assert_eq!(
        saves(&log).last(),
        Some(&("ONE\n\ntwo\nxn".into(), "h9".into()))
    );
}

#[gpui_kit::test]
fn a_key_edit_away_from_the_mark_keeps_the_composition(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "ab");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-right"));
    mark(&view, "n", cx);
    cx.simulate_keystrokes(&here("secondary-left enter"));
    assert_eq!(text(&view, cx), "\nabn");
    assert_eq!(
        marked_range(&view, cx),
        Some(3..4),
        "the mark moves with the edit"
    );
    tick(cx, 3_000);
    assert!(saves(&log).is_empty(), "{:?}", saves(&log));
}

/// A conflict over `one mine\n\n` at 0..10 of `one mine\n\ntwo\n`.
fn conflicted(cx: &mut TestAppContext) -> (Entity<EditorView>, &mut VisualTestContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-up secondary-right"));
    cx.simulate_input(" mine");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("one theirs\n\ntwo\n".into(), "h9".into(), cx)
        })
    });
    (view, cx)
}

fn ranges(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<Range<usize>> {
    cx.update(|_, cx| {
        view.read(cx)
            .conflicts()
            .iter()
            .map(|c| c.range_in_merged.clone())
            .collect()
    })
}

#[gpui_kit::test]
fn a_repeated_char_typed_before_a_conflict_shifts_it(cx: &mut TestAppContext) {
    let (view, cx) = conflicted(cx);
    assert_eq!(ranges(&view, cx), vec![0..10]);
    cx.simulate_keystrokes(&here("secondary-up"));
    cx.simulate_input("o");
    assert_eq!(ranges(&view, cx), vec![1..11]);
    assert_eq!(&text(&view, cx)[1..11], "one mine\n\n");
    cx.simulate_keystrokes(&here("secondary-down"));
    cx.simulate_input("\n");
    cx.simulate_keystrokes("left backspace");
    assert_eq!(ranges(&view, cx), vec![1..11], "a delete after it");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(ranges(&view, cx), vec![1..11], "undo maps by its edits");
}

#[gpui_kit::test]
fn undo_of_a_repeated_char_before_a_conflict_keeps_it(cx: &mut TestAppContext) {
    let (view, cx) = conflicted(cx);
    cx.simulate_keystrokes(&here("secondary-up"));
    cx.simulate_input("o");
    assert_eq!(ranges(&view, cx), vec![1..11]);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        ranges(&view, cx),
        vec![0..10],
        "a text diff puts the undo inside it"
    );
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(ranges(&view, cx), vec![1..11], "redo moves it back");
}

#[gpui_kit::test]
fn flush_saves_now_and_waits_where_it_must(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    let flush =
        |cx: &mut VisualTestContext| cx.update(|_, cx| view.update(cx, |v, cx| v.flush(cx)));
    flush(cx);
    assert!(saves(&log).is_empty(), "nothing to save");
    cx.simulate_input("a");
    flush(cx);
    assert_eq!(saves(&log), vec![("a".into(), "h0".into())], "no pause");
    cx.simulate_input("b");
    flush(cx);
    assert_eq!(saves(&log).len(), 1, "a save is on the way");
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    assert_eq!(
        saves(&log)[1],
        ("ab".into(), "h1".into()),
        "right after saved"
    );
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h2".into(), cx)));

    mark(&view, "n", cx);
    flush(cx);
    assert_eq!(saves(&log).len(), 2, "held by the composition");
    cx.update(|window, cx| view.update(cx, |v, cx| v.unmark_text(window, cx)));
    assert_eq!(saves(&log)[2], ("abn".into(), "h2".into()));
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h3".into(), cx)));
    assert!(!cx.update(|_, cx| view.read(cx).needs_attention()));
}

#[gpui_kit::test]
fn flush_does_nothing_while_a_conflict_pauses_autosave(cx: &mut TestAppContext) {
    let (view, cx) = conflicted(cx);
    let log = events(&view, cx);
    assert!(cx.update(|_, cx| view.read(cx).needs_attention()));
    cx.simulate_input("!");
    cx.update(|_, cx| view.update(cx, |v, cx| v.flush(cx)));
    tick(cx, 3_000);
    assert!(saves(&log).is_empty());
    cx.update(|_, cx| view.update(cx, |v, cx| v.conflicts_resolved(cx)));
    assert!(!cx.update(|_, cx| view.read(cx).needs_attention()));
    assert_eq!(saves(&log).len(), 1);
}

fn disk(view: &Entity<EditorView>, text: &str, hash: &str, cx: &mut VisualTestContext) {
    let (text, hash) = (text.to_string(), hash.to_string());
    cx.update(|_, cx| view.update(cx, |v, cx| v.disk_changed(text, hash, cx)));
}

#[gpui_kit::test]
fn a_disk_change_with_the_base_hash_is_skipped(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    disk(&view, "other\n", "h0", cx);
    tick(cx, 3_000);
    assert_eq!(text(&view, cx), "one\n\ntwo\n");
    assert!(log.borrow().is_empty());
}

#[gpui_kit::test]
fn a_clean_editor_takes_the_disk_text_without_a_save(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    disk(&view, "xone\n\nTWO\n", "h2", cx);
    tick(cx, 3_000);
    assert_eq!(text(&view, cx), "xone\n\nTWO\n");
    assert_eq!(saves(&log).len(), 1, "a reload does not save");
    assert!(!cx.update(|_, cx| view.read(cx).is_dirty()));
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        text(&view, cx),
        "one\n\nTWO\n",
        "undo takes back the own edit and keeps the reload"
    );
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        text(&view, cx),
        "one\n\nTWO\n",
        "the reload is no undo step"
    );
    cx.simulate_keystrokes("secondary-shift-z");
    cx.simulate_input("y");
    tick(cx, 1_000);
    assert_eq!(
        saves(&log)[1].1,
        "h2",
        "the next save builds on the disk text"
    );
}

#[gpui_kit::test]
fn a_dirty_editor_merges_the_disk_text_and_saves_once(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-up secondary-right"));
    cx.simulate_input(" mine");
    disk(&view, "one\n\nTWO\n", "h5", cx);
    assert_eq!(text(&view, cx), "one mine\n\nTWO\n");
    tick(cx, 1_000);
    assert_eq!(saves(&log), vec![("one mine\n\nTWO\n".into(), "h5".into())]);
    disk(&view, "one theirs\n\nTWO\n", "h6", cx);
    assert_eq!(saves(&log).len(), 1, "a save on the way: the change waits");
    assert_eq!(text(&view, cx), "one mine\n\nTWO\n");
    cx.simulate_input("!");
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h7".into(), cx)));
    assert_eq!(text(&view, cx), "one mine!\n\nTWO\n");
    assert!(
        log.borrow().contains(&EditorEvent::RereadWanted),
        "the held read is read again after the save"
    );
    disk(&view, "one theirs\n\nTWO\n", "h6", cx);
    assert_eq!(text(&view, cx), "one mine!\n\nTWO\n");
    assert!(cx.update(|_, cx| view.read(cx).needs_attention()));
    assert_eq!(cx.update(|_, cx| view.read(cx).conflicts().len()), 1);
}

#[gpui_kit::test]
fn the_own_save_coming_back_is_skipped(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    disk(&view, "xone\n", "h1", cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    tick(cx, 3_000);
    assert_eq!(text(&view, cx), "xone\n");
    assert_eq!(saves(&log).len(), 1);
    assert!(!log.borrow().contains(&EditorEvent::ConflictShown));
}

#[gpui_kit::test]
fn a_disk_change_during_composition_waits_for_the_commit(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-down"));
    mark(&view, "n", cx);
    disk(&view, "ONE\n\ntwo\n", "h9", cx);
    assert_eq!(text(&view, cx), "one\n\ntwo\nn", "the merge waits");
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.replace_text_in_range(None, "\u{f1}", window, cx)
        })
    });
    assert_eq!(text(&view, cx), "ONE\n\ntwo\n\u{f1}");
    tick(cx, 1_000);
    let s = saves(&log);
    assert_eq!(s.last(), Some(&("ONE\n\ntwo\n\u{f1}".into(), "h9".into())));
}

#[gpui_kit::test]
fn settle_takes_one_conflict_at_a_time(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-up secondary-right"));
    cx.simulate_input(" mine");
    cx.simulate_keystrokes(&here("secondary-down"));
    cx.simulate_keystrokes("up");
    cx.simulate_keystrokes(&here("secondary-right"));
    cx.simulate_input(" mine");
    assert_eq!(text(&view, cx), "one mine\n\ntwo mine\n");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.conflict("one theirs\n\ntwo theirs\n".into(), "h9".into(), cx)
        })
    });
    assert_eq!(ranges(&view, cx).len(), 2);
    cx.update(|_, cx| view.update(cx, |v, cx| v.settle(0, Pick::Theirs, cx)));
    assert_eq!(text(&view, cx), "one theirs\n\ntwo mine\n");
    assert_eq!(ranges(&view, cx), vec![12..21]);
    assert!(cx.update(|_, cx| view.read(cx).needs_attention()));
    tick(cx, 3_000);
    assert!(saves(&log).is_empty(), "autosave waits for the last one");
    cx.update(|_, cx| view.update(cx, |v, cx| v.settle(0, Pick::Both, cx)));
    assert!(!cx.update(|_, cx| view.read(cx).needs_attention()));
    assert_eq!(
        saves(&log),
        vec![("one theirs\n\ntwo mine\n\ntwo theirs\n".into(), "h9".into())]
    );
}

#[gpui_kit::test]
fn a_finder_link_types_over_the_selection_as_one_undo_step(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "# A\n\nSee here.\n");
    view.update(cx, |e, cx| {
        e.go_to_line(2, cx);
        e.insert("[[B]] ", cx);
    });
    assert_eq!(text(&view, cx), "# A\n\n[[B]] See here.\n");
    assert_eq!(head(&view, cx), 11);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "# A\n\nSee here.\n");
}

#[gpui_kit::test]
fn going_to_a_line_past_the_end_puts_the_caret_at_the_end(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\ntwo");
    view.update(cx, |e, cx| e.go_to_line(1, cx));
    assert_eq!(head(&view, cx), 4);
    view.update(cx, |e, cx| e.go_to_line(9, cx));
    assert_eq!(head(&view, cx), 7);
}

#[gpui_kit::test]
fn undo_after_a_merge_keeps_the_outside_edit(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_keystrokes(&here("secondary-up secondary-right"));
    cx.simulate_input(" mine");
    disk(&view, "one\n\nTWO\n", "h5", cx);
    assert_eq!(text(&view, cx), "one mine\n\nTWO\n");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "one\n\nTWO\n", "only the own edit goes");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "one\n\nTWO\n", "the merge is no undo step");
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h6".into(), cx)));
    tick(cx, 1_000);
    assert_eq!(
        saves(&log).last(),
        Some(&("one\n\nTWO\n".into(), "h6".into())),
        "the save keeps the outside edit"
    );
}

#[gpui_kit::test]
fn a_save_on_the_way_keeps_only_the_latest_disk_read(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    assert_eq!(saves(&log), vec![("xa\n".into(), "h0".into())]);
    disk(&view, "b\n", "hb", cx);
    disk(&view, "a\n", "h0", cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.save_failed(cx)));
    assert_eq!(
        text(&view, cx),
        "xa\n",
        "the disk is back at the base: no merge"
    );
    assert!(!cx.update(|_, cx| view.read(cx).needs_attention()));
}

#[gpui_kit::test]
fn a_read_of_the_base_held_during_a_save_is_older_than_the_save(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    disk(&view, "b\n", "hb", cx);
    disk(&view, "a\n", "h0", cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    assert_eq!(
        text(&view, cx),
        "xa\n",
        "the save landed over the base it read"
    );
    assert!(!cx.update(|_, cx| view.read(cx).is_dirty()));
    // Another writer may have put `a` back after the save: only a fresh read can say.
    assert!(
        log.borrow()
            .iter()
            .any(|e| matches!(e, EditorEvent::RereadWanted)),
        "a read of the old base asks for a fresh read"
    );
}

#[gpui_kit::test]
fn a_save_on_the_way_replays_a_newer_read_after_the_reply(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    disk(&view, "xa\n", "h1", cx);
    disk(&view, "xa\nb\n", "h2", cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    assert!(log.borrow().contains(&EditorEvent::RereadWanted));
    disk(&view, "xa\nb\n", "h2", cx);
    assert_eq!(
        text(&view, cx),
        "xa\nb\n",
        "a read newer than the save lands"
    );
}

/// An editor whose find field can open: the input widget needs gpui-kit's setup.
fn open_findable<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<EditorView>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    open(cx, text)
}

fn sel(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Range<usize> {
    cx.update(|_, cx| view.read(cx).selection_range().unwrap_or(0..0))
}

fn find_label(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| view.read(cx).find_label())
}

fn editor_focused(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| view.read(cx).focus.is_focused(window))
}

#[gpui_kit::test]
fn cmd_over_the_find_bar_names_no_link_under_it(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, &"[[Target]] ".repeat(40));
    cx.simulate_resize(size(px(WIDTH), px(400.0)));
    draw(cx);
    let first = spot(&view, 0, cx);
    // A byte of the first row near its right end, where the bar will be.
    let under = cx
        .update(|_, cx| {
            let v = view.read(cx);
            (1..40 * 11)
                .filter_map(|b| v.caret_bounds(b))
                .map(|c| point(c.origin.x + px(1.0), c.origin.y + c.size.height / 2.0))
                .take_while(|p| p.y == first.y)
                .filter(|p| p.x > px(WIDTH - 150.0) && v.link_under(*p).is_some())
                .last()
        })
        .expect("the first row reaches under the bar");
    // Well inside the bar, not on its edge.
    let under = point(under.x, px(FIND_INSET + 8.0));
    cx.simulate_mouse_move(under, None, crate::main_modifiers());
    assert!(cx.update(|_, cx| view.read(cx).hover_link()).is_some());
    cx.update(|window, cx| view.update(cx, |v, cx| v.open_find(window, cx)));
    assert_eq!(
        cx.update(|_, cx| view.read(cx).hover_link()),
        None,
        "the bar opens over the link"
    );
    draw(cx);
    cx.simulate_mouse_move(under, None, Modifiers::none());
    cx.simulate_mouse_move(under, None, crate::main_modifiers());
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_link()), None);
    cx.simulate_modifiers_change(Modifiers::none());
    cx.simulate_modifiers_change(crate::main_modifiers());
    assert_eq!(
        cx.update(|_, cx| view.read(cx).hover_link()),
        None,
        "a Cmd press"
    );
}

#[gpui_kit::test]
fn a_link_named_after_a_key_is_let_go_on_the_find_bar(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, &"[[Target]] ".repeat(40));
    cx.simulate_resize(size(px(WIDTH), px(400.0)));
    draw(cx);
    let first = spot(&view, 0, cx);
    let under = cx
        .update(|_, cx| {
            let v = view.read(cx);
            (1..40 * 11)
                .filter_map(|b| v.caret_bounds(b))
                .map(|c| point(c.origin.x + px(1.0), c.origin.y + c.size.height / 2.0))
                .take_while(|p| p.y == first.y)
                .filter(|p| p.x > px(WIDTH - 150.0) && v.link_under(*p).is_some())
                .last()
        })
        .expect("the first row reaches under the bar");
    let under = point(under.x, px(FIND_INSET + 8.0));
    cx.update(|window, cx| view.update(cx, |v, cx| v.open_find(window, cx)));
    cx.update(|window, cx| {
        let f = view.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    draw(cx);
    let beside = spot(&view, 3, cx);
    cx.simulate_mouse_move(beside, None, Modifiers::none());
    cx.simulate_keystrokes("right");
    draw(cx);
    cx.simulate_modifiers_change(crate::main_modifiers());
    assert!(cx.update(|_, cx| view.read(cx).hover_link()).is_some());
    cx.simulate_mouse_move(under, None, crate::main_modifiers());
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_link()), None);
}

#[gpui_kit::test]
fn cmd_f_starts_with_the_selection_and_typing_selects_the_first_match(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "Alpha beta alpha\nALPHA gamma");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::new(6, 10)]), cx)
        })
    });
    assert_eq!(find_label(&view, cx), None);
    cx.simulate_keystrokes("secondary-f");
    draw(cx);
    assert_eq!(find_label(&view, cx).as_deref(), Some("1 of 1"));
    assert!(!editor_focused(&view, cx), "the field takes the keyboard");
    // The field starts with "beta" selected, so typing replaces it.
    cx.simulate_input("alpha");
    draw(cx);
    assert_eq!(
        text(&view, cx),
        "Alpha beta alpha\nALPHA gamma",
        "the note is untouched"
    );
    assert_eq!(find_label(&view, cx).as_deref(), Some("2 of 3"));
    assert_eq!(
        sel(&view, cx),
        11..16,
        "the first match from the caret; no capital, so ALPHA too"
    );
    cx.simulate_keystrokes("backspace backspace backspace backspace backspace");
    cx.simulate_input("ALPHA");
    draw(cx);
    assert_eq!(
        find_label(&view, cx).as_deref(),
        Some("1 of 1"),
        "a capital matches case"
    );
    assert_eq!(sel(&view, cx), 17..22);
    cx.simulate_input("zz");
    draw(cx);
    assert_eq!(find_label(&view, cx).as_deref(), Some("No matches"));
    assert_eq!(sel(&view, cx), 17..22, "no match keeps the selection");
}

#[gpui_kit::test]
fn a_block_wraps_its_text_at_the_width_of_a_thin_pane(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "text");
    cx.simulate_resize(size(px(320.0), px(400.0)));
    view.update(cx, |e, cx| e.set_wrap_width(px(660.0), cx));
    draw(cx);
    view.read_with(cx, |e, _| {
        assert!(e.laid_width <= px(320.0));
        let drawn = custom_blocks::line_cols(e.laid_width.into(), e.style.block_size.into());
        assert_eq!(e.block_cols(), drawn);
        assert!(drawn < 88);
    });
}

#[gpui_kit::test]
fn an_open_secret_part_follows_the_style_of_its_note(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "above");
    let style = EditorStyle {
        title: Some("Above".into()),
        body_size: px(21.0),
        ..EditorStyle::sample()
    };
    let part = cx.update(|window, cx| {
        let part = cx.new(|cx| {
            let sample = EditorStyle::sample();
            EditorView::new("in", String::new(), sample, px(400.0), window, cx)
        });
        view.update(cx, |e, cx| {
            e.live_part = Some(part.clone());
            e.set_style(style, cx);
        });
        part
    });
    part.read_with(cx, |e, _| {
        assert_eq!((e.style.body_size, &e.style.title), (px(21.0), &None));
    });
}

#[gpui_kit::test]
fn only_a_selected_match_paints_over_the_selection(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "alpha beta alpha gamma alpha");
    let rects = |cx: &mut VisualTestContext| {
        let (under, over) = cx.update(|_, cx| view.read(cx).match_rects(cx));
        (under.len(), over.len())
    };
    assert_eq!(rects(cx), (0, 0));
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("alpha");
    draw(cx);
    assert_eq!(rects(cx), (2, 1));
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::new(0, 28)]), cx)
        })
    });
    assert_eq!(rects(cx), (3, 0));
}

#[gpui_kit::test]
fn a_multi_line_selection_does_not_seed_the_field(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "one\ntwo one");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::new(0, 7)]), cx)
        })
    });
    cx.simulate_keystrokes("secondary-f");
    draw(cx);
    assert_eq!(find_label(&view, cx).as_deref(), Some(""));
    assert_eq!(sel(&view, cx), 0..7);
}

#[gpui_kit::test]
fn return_and_cmd_g_step_through_matches_and_wrap(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "ab x ab y ab");
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("ab");
    draw(cx);
    assert_eq!(sel(&view, cx), 0..2);
    cx.simulate_keystrokes("enter");
    assert_eq!(sel(&view, cx), 5..7);
    assert_eq!(find_label(&view, cx).as_deref(), Some("2 of 3"));
    cx.simulate_keystrokes("secondary-g");
    assert_eq!(sel(&view, cx), 10..12);
    cx.simulate_keystrokes("enter");
    assert_eq!(sel(&view, cx), 0..2, "next wraps to the first");
    cx.simulate_keystrokes("shift-enter");
    assert_eq!(sel(&view, cx), 10..12, "previous wraps to the last");
    cx.simulate_keystrokes("secondary-shift-g");
    assert_eq!(sel(&view, cx), 5..7);
    assert_eq!(text(&view, cx), "ab x ab y ab");
}

#[gpui_kit::test]
fn escape_gives_the_keyboard_back_and_cmd_g_still_finds(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "ab x ab y ab");
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("ab");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(sel(&view, cx), 5..7);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert_eq!(find_label(&view, cx), None, "the field is closed");
    assert!(editor_focused(&view, cx));
    assert_eq!(sel(&view, cx), 5..7, "the selection stays on the match");
    cx.simulate_keystrokes("secondary-g");
    assert_eq!(
        sel(&view, cx),
        10..12,
        "the last query, with the field closed"
    );
    cx.simulate_keystrokes("secondary-shift-g");
    assert_eq!(sel(&view, cx), 5..7);
    cx.simulate_input("Z");
    assert_eq!(
        text(&view, cx),
        "ab x Z y ab",
        "typing reaches the note again"
    );
    cx.simulate_keystrokes("secondary-f");
    draw(cx);
    assert_eq!(
        find_label(&view, cx).as_deref(),
        Some("2 of 2"),
        "the last query comes back, from the caret"
    );
}

#[gpui_kit::test]
fn the_matches_follow_local_outside_and_undo_edits(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "ab x ab");
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("ab");
    draw(cx);
    assert_eq!(find_label(&view, cx).as_deref(), Some("1 of 2"));
    let matches = |view: &Entity<EditorView>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).find.matches.clone())
    };
    disk(&view, "x ab x ab ab", "h1", cx);
    assert_eq!(matches(&view, cx), [2..4, 7..9, 10..12], "an outside edit");
    assert_eq!(find_label(&view, cx).as_deref(), Some("1 of 3"));
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::cursor(0)]), cx);
            v.insert("ab\u{e9} ", cx);
        })
    });
    assert_eq!(text(&view, cx), "ab\u{e9} x ab x ab ab");
    assert_eq!(
        matches(&view, cx),
        [0..2, 7..9, 12..14, 15..17],
        "a local edit"
    );
    // The field stays open while the note takes the keyboard back.
    cx.update(|window, cx| {
        let f = view.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "x ab x ab ab");
    assert_eq!(matches(&view, cx), [2..4, 7..9, 10..12], "after an undo");
    assert_eq!(find_label(&view, cx).as_deref(), Some("1 of 3"));
}

#[gpui_kit::test]
fn the_find_start_follows_an_outside_edit(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "ab x ab");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::cursor(5)]), cx);
        })
    });
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("ab");
    draw(cx);
    assert_eq!(find_label(&view, cx).as_deref(), Some("2 of 2"));
    disk(&view, "zzzzzzz ab x ab", "h1", cx);
    // A new query starts again from where the field opened, now 7 bytes on.
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("b");
    draw(cx);
    assert_eq!(sel(&view, cx), 13..15);
    assert_eq!(find_label(&view, cx).as_deref(), Some("2 of 2"));
}

#[gpui_kit::test]
fn a_read_held_during_a_save_is_read_again_after_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    disk(&view, "old\n", "hold", cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.saved("h1".into(), cx)));
    assert_eq!(
        text(&view, cx),
        "xa\n",
        "a held read may be older than the save: it does not land"
    );
    assert!(
        log.borrow()
            .iter()
            .any(|e| matches!(e, EditorEvent::RereadWanted))
    );
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "a\n", "undo still holds the own edit");
}

#[gpui_kit::test]
fn a_save_that_finds_no_note_waits_without_retries(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1);
    cx.update(|_, cx| view.update(cx, |v, cx| v.save_gone(cx)));
    assert!(
        cx.update(|_, cx| view.read(cx).is_dirty()),
        "the edit stays"
    );
    assert!(cx.update(|_, cx| view.read(cx).is_save_late(cx)));
    tick(cx, 20_000);
    assert_eq!(saves(&log).len(), 1, "no retry timer");
    cx.update(|_, cx| view.update(cx, |v, cx| v.resume(cx)));
    assert_eq!(
        saves(&log).len(),
        2,
        "nothing is on the way, so the next save goes"
    );
    cx.update(|_, cx| view.update(cx, |v, cx| v.save_gone(cx)));
    disk(&view, "one\n\nTWO\n", "h2", cx);
    assert_eq!(
        text(&view, cx),
        "xone\n\nTWO\n",
        "a disk change merges at once, not held for a save"
    );
}

#[gpui_kit::test]
fn a_held_save_goes_again_on_flush_and_is_not_a_failure(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    cx.update(|_, cx| view.update(cx, |v, cx| v.hold_save(cx)));
    assert!(cx.update(|_, cx| view.read(cx).is_dirty()));
    assert!(
        !cx.update(|_, cx| view.read(cx).is_save_late(cx)),
        "no failure dot"
    );
    assert!(
        !cx.update(|_, cx| view.read(cx).is_stopped()),
        "it still saves"
    );
    tick(cx, 20_000);
    assert_eq!(saves(&log).len(), 1, "no retry while held");
    cx.update(|_, cx| view.update(cx, |v, cx| v.flush(cx)));
    assert_eq!(saves(&log).len(), 2);
}

#[gpui_kit::test]
fn a_stopped_editor_waits_through_flush_and_edits(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    cx.update(|_, cx| view.update(cx, |v, cx| v.save_gone(cx)));
    assert!(cx.update(|_, cx| view.read(cx).is_stopped()));
    cx.update(|_, cx| view.update(cx, |v, cx| v.flush(cx)));
    cx.simulate_input("y");
    tick(cx, 1_000);
    assert_eq!(saves(&log).len(), 1, "quit and edits send nothing");
    assert!(cx.update(|_, cx| view.read(cx).is_stopped()));
    cx.update(|_, cx| view.update(cx, |v, cx| v.resume(cx)));
    assert!(!cx.update(|_, cx| view.read(cx).is_stopped()));
    assert_eq!(saves(&log).len(), 2, "a followed move sends it");
}

#[gpui_kit::test]
fn a_stopped_editor_starts_again_when_valid_text_comes(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n");
    let log = events(&view, cx);
    cx.simulate_input("x");
    tick(cx, 1_000);
    cx.update(|_, cx| view.update(cx, |v, cx| v.save_gone(cx)));
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.disk_changed("one\n\nTWO\n".into(), "h9".into(), cx)
        })
    });
    assert!(!cx.update(|_, cx| view.read(cx).is_stopped()));
    tick(cx, 2_000);
    assert_eq!(text(&view, cx), "xone\n\nTWO\n");
    assert_eq!(saves(&log).len(), 2, "the merge saves");
}

#[gpui_kit::test]
fn the_head_and_foot_scroll_with_the_text(cx: &mut TestAppContext) {
    let note: String = (0..500).map(|i| format!("line {i}\n")).collect();
    let (view, cx) = open(cx, &note);
    let block = |h: f32| -> Decor {
        Rc::new(move |_, _| gpui_kit::div().h(px(h)).w_full().into_any_element())
    };
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_decor(Some(block(100.0)), Some(block(60.0)));
            cx.notify();
        })
    });
    draw(cx);
    let frame = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let f = &view.read(cx).frame;
            (f.head_y, f.lines[0].y, f.foot_y)
        })
    };
    assert_eq!(
        frame(cx),
        (Some(px(0.0)), px(100.0), None),
        "a new view opens at its head"
    );
    let at = spot(&view, 0, cx);
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
        ..Default::default()
    });
    draw(cx);
    assert_eq!(
        frame(cx).0,
        Some(px(-40.0)),
        "the head scrolls with the text"
    );
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(900.0))),
        ..Default::default()
    });
    draw(cx);
    assert_eq!(
        frame(cx).0,
        Some(px(0.0)),
        "no scroll past the top of the head"
    );
    cx.simulate_keystrokes(&here("secondary-down"));
    draw(cx);
    assert_eq!(frame(cx).0, None);
    cx.simulate_keystrokes(&here("secondary-up"));
    draw(cx);
    assert_eq!(
        frame(cx).0,
        Some(px(0.0)),
        "the caret at the start shows the head"
    );
}

#[gpui_kit::test]
fn the_foot_follows_the_last_line(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a\nb");
    let block: Decor = Rc::new(|_, _| gpui_kit::div().h(px(60.0)).w_full().into_any_element());
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_decor(None, Some(block));
            cx.notify();
        })
    });
    draw(cx);
    let (foot, last) = cx.update(|_, cx| {
        let f = &view.read(cx).frame;
        let l = f.lines.last().unwrap();
        (f.foot_y, l.y + l.laid.height())
    });
    assert_eq!(foot, Some(last));
}

#[test]
fn a_heading_has_space_above_and_the_title_has_none() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "# Plan\n\n## Part\n\n# Other\n\n# Plan\n");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut style = EditorStyle::sample();
            style.heading_space = [px(16.0), px(12.0), px(8.0)];
            style.title = Some("Plan".into());
            style.title_size = px(32.0);
            v.set_style(style, cx);
        })
    });
    draw(cx);
    let pads = cx.update(|_, cx| {
        view.read(cx)
            .frame
            .lines
            .iter()
            .map(|l| (l.ix, l.laid.pad_top))
            .collect::<Vec<_>>()
    });
    assert_eq!(pads[0], (0, px(0.0)), "the title line");
    assert_eq!(pads[2], (2, px(12.0)));
    assert_eq!(pads[4], (4, px(16.0)), "an H1 that is not the title");
    assert_eq!(pads[6], (6, px(16.0)), "a later H1 with the title's text");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).font_size_of_line(0)),
        Some(px(32.0))
    );
    assert_ne!(
        cx.update(|_, cx| view.read(cx).font_size_of_line(6)),
        Some(px(32.0)),
        "only the first line takes the title size"
    );
}

fn laid_of(view: &Entity<EditorView>, ix: usize, cx: &mut VisualTestContext) -> Rc<LaidLine> {
    cx.update(|_, cx| {
        view.read(cx)
            .frame
            .lines
            .iter()
            .find(|l| l.ix == ix)
            .expect("line in view")
            .laid
            .clone()
    })
}

fn shown(view: &Entity<EditorView>, ix: usize, cx: &mut VisualTestContext) -> String {
    laid_of(view, ix, cx).wrapped.text.to_string()
}

#[test]
fn a_heading_off_the_caret_line_hides_its_marks() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n## Part two");
    assert_eq!(shown(&view, 1, cx), "Part two");
    let laid = laid_of(&view, 1, cx);
    let ul = &laid.wrapped.unwrapped_layout;
    assert_eq!(laid.len(), "## Part two".len());
    assert_eq!(laid.position(0).x, px(0.0));
    assert_eq!(laid.position(3).x, px(0.0));
    assert_eq!(laid.position(5).x, ul.x_for_index(2));
    assert_eq!(laid.position(11).x, ul.x_for_index(8));
}

#[test]
fn a_click_on_hidden_strong_marks_lands_after_them() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n**bold** rest");
    assert_eq!(shown(&view, 1, cx), "bold rest");
    let laid = laid_of(&view, 1, cx);
    let y = laid.pad_top + laid.row_h / 2.0;
    assert_eq!(laid.hit(point(px(0.5), y), false).0, 2);
    assert_eq!(laid.hit(point(px(0.5), y), true).0, 2);
    let after = laid.wrapped.unwrapped_layout.x_for_index(4);
    assert_eq!(laid.hit(point(after + px(0.5), y), false).0, 8);
}

#[test]
fn a_wiki_link_with_an_alias_shows_only_the_alias() {
    let mut cx = text_cx();
    let note = "x\nSee [[Target|Alias]] now\n![[Pic]] and `code` _em_ __strong__\nmy_var a_b_c";
    let (view, cx) = open(&mut cx, note);
    assert_eq!(shown(&view, 1, cx), "See Alias now");
    assert_eq!(shown(&view, 2, cx), "Pic and code em strong");
    assert_eq!(shown(&view, 3, cx), "my_var a_b_c");
}

#[test]
fn the_caret_line_keeps_all_marks() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "## Part **b** [[T|A]]\n## Next");
    assert_eq!(shown(&view, 0, cx), "## Part **b** [[T|A]]");
    assert_eq!(shown(&view, 1, cx), "Next");
}

#[test]
fn a_list_line_shows_a_bullet_and_a_click_after_it_lands_there() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- item\n  * deep\n- [ ] task\n- [x] done");
    assert_eq!(shown(&view, 1, cx), "\u{2022} item");
    assert_eq!(shown(&view, 2, cx), "\u{2022} deep");
    assert_eq!(
        shown(&view, 3, cx),
        "\u{2003}task",
        "a drawn box takes the mark"
    );
    assert_eq!(shown(&view, 4, cx), "\u{2003}done");
    let laid = laid_of(&view, 1, cx);
    let y = laid.pad_top + laid.row_h / 2.0;
    assert_eq!(laid.hit(point(px(1.0), y), false).0, 2);
    assert_eq!(laid.hit(point(px(1.0), y), true).0, 2);

    let line = cx.update(|_, cx| {
        let v = view.read(cx);
        let l = v.frame.lines.iter().find(|l| l.ix == 1).expect("line 1");
        point(
            v.frame.bounds.origin.x + l.laid.hang + px(1.0),
            v.frame.bounds.origin.y + l.y + l.laid.row_h / 2.0,
        )
    });
    press(cx, line, Modifiers::none(), 1);
    draw(cx);
    assert_eq!(head(&view, cx), 4);
    assert_eq!(shown(&view, 1, cx), "- item");
}

#[test]
fn a_quote_line_hides_its_mark_and_indents_the_text() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n> said");
    assert_eq!(shown(&view, 1, cx), "said");
    let laid = laid_of(&view, 1, cx);
    assert!(laid.quote);
    assert_eq!(laid.position(2).x, layout::QUOTE_INDENT);
    let y = laid.pad_top + laid.row_h / 2.0;
    assert_eq!(laid.hit(point(layout::QUOTE_INDENT, y), false).0, 2);
}

#[test]
fn moving_the_caret_reveals_its_line_and_hides_the_last_one() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "## A\n## B");
    assert_eq!(
        (shown(&view, 0, cx), shown(&view, 1, cx)),
        ("## A".into(), "B".into())
    );
    cx.simulate_keystrokes("down");
    draw(cx);
    assert_eq!(
        (shown(&view, 0, cx), shown(&view, 1, cx)),
        ("A".into(), "## B".into())
    );
    cx.simulate_keystrokes("right shift-up");
    draw(cx);
    assert_eq!(
        (shown(&view, 0, cx), shown(&view, 1, cx)),
        ("## A".into(), "## B".into())
    );
}

struct Two {
    a: Entity<EditorView>,
    b: Entity<EditorView>,
}

impl Render for Two {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().h(px(200.0)).child(self.a.clone()))
            .child(div().h(px(200.0)).child(self.b.clone()))
    }
}

#[test]
fn only_the_focused_editor_reveals_its_caret_line() {
    let mut cx = text_cx();
    let (two, cx) = cx.add_window_view(|window, cx| {
        let mut make = |cx: &mut Context<Two>| {
            cx.new(|cx| {
                EditorView::new(
                    "## A\n## B",
                    "h0".into(),
                    EditorStyle::sample(),
                    px(WIDTH),
                    window,
                    cx,
                )
            })
        };
        let a = make(cx);
        let b = make(cx);
        Two { a, b }
    });
    let (a, b) = cx.update(|_, cx| (two.read(cx).a.clone(), two.read(cx).b.clone()));
    let focus = |e: &Entity<EditorView>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let f = e.read(cx).focus.clone();
            window.focus(&f, cx);
        });
        draw(cx);
    };
    focus(&a, cx);
    assert_eq!(
        (shown(&a, 0, cx), shown(&b, 0, cx)),
        ("## A".into(), "A".into())
    );
    focus(&b, cx);
    assert_eq!(
        (shown(&a, 0, cx), shown(&b, 0, cx)),
        ("A".into(), "## A".into())
    );
}

#[gpui_kit::test]
fn the_caret_line_keeps_its_marks_while_the_find_field_has_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open_findable(cx, "## Alpha\n## Beta");
    cx.simulate_keystrokes("secondary-f");
    draw(cx);
    assert!(!editor_focused(&view, cx), "the field takes the keyboard");
    assert_eq!(shown(&view, 0, cx), "## Alpha");
    assert_eq!(shown(&view, 1, cx), "Beta");
}

#[test]
fn lines_in_a_code_fence_draw_as_typed() {
    let mut cx = text_cx();
    let note = "x\n```md\n**x**\n- item\n> q\n```\n**y** after\n~~~~\n# no\n~~~\n~~~~\n- z";
    let (view, cx) = open(&mut cx, note);
    for (ix, line) in note.lines().enumerate().skip(1).take(5) {
        assert_eq!(shown(&view, ix, cx), line, "line {ix}");
        assert!(!laid_of(&view, ix, cx).quote);
    }
    assert_eq!(
        shown(&view, 6, cx),
        "y after",
        "the line after a closed fence"
    );
    for ix in 7..11 {
        assert_eq!(
            shown(&view, ix, cx),
            note.lines().nth(ix).unwrap(),
            "line {ix}"
        );
    }
    assert_eq!(shown(&view, 11, cx), "\u{2022} z");
    let s = EditorStyle::sample();
    assert_eq!(
        cx.update(|_, cx| view.read(cx).font_size_of_line(8)),
        Some(s.body_size),
        "a # line in a fence is no heading"
    );
}

#[test]
fn a_front_matter_draws_as_typed() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "---\ntags:\n- tag\n---\n- item\n---");
    assert_eq!(shown(&view, 2, cx), "- tag");
    assert_eq!(shown(&view, 3, cx), "---");
    assert_eq!(shown(&view, 4, cx), "\u{2022} item");
}

#[test]
fn an_edit_that_closes_a_fence_updates_the_lines_after_it() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "```\ncode\n**b**");
    assert_eq!(
        shown(&view, 2, cx),
        "**b**",
        "an open fence runs to the end"
    );
    cx.simulate_keystrokes("down right right right right enter");
    cx.simulate_input("```");
    draw(cx);
    assert_eq!(text(&view, cx), "```\ncode\n```\n**b**");
    assert_eq!(shown(&view, 3, cx), "b");
}

#[test]
fn verbatim_lines_pair_fences_and_find_the_front_matter() {
    let v = |t: &str| super::layout::verbatim_lines(&rnote_editor::Buffer::new(t));
    assert_eq!(v("a\n```\nb\n```\nc"), vec![1..4]);
    assert_eq!(
        v("````\n```\n````"),
        vec![0..3],
        "a shorter fence does not close"
    );
    assert_eq!(
        v("```\n~~~\n```"),
        vec![0..3],
        "a fence closes with its own char"
    );
    assert_eq!(
        v("```\n``` x\n```"),
        vec![0..3],
        "a closer has no info string"
    );
    assert_eq!(
        v("    ```\nx"),
        Vec::<std::ops::Range<usize>>::new(),
        "4 spaces is no fence"
    );
    assert_eq!(
        v("x ```\n   ```\ny\n  ```"),
        vec![1..4],
        "up to 3 spaces lead a fence"
    );
    assert_eq!(v("```\nx"), vec![0..usize::MAX]);
    assert_eq!(v("---\na: 1\n---\n```\n```"), vec![0..3, 3..5]);
    assert_eq!(v("---\na: 1"), Vec::<std::ops::Range<usize>>::new());
    assert_eq!(v("x\n---\na\n---"), Vec::<std::ops::Range<usize>>::new());
    let deep = v("10. a\n    - b\n\n      ```\n      x\n      ```\n- c");
    assert_eq!(deep, vec![3..6; 1], "a fence under a list item");
    let mixed = v("- a\n\t- b\n\t\t```\n\t\tx\n        ```\n- c");
    assert_eq!(mixed, vec![2..5; 1], "tabs and spaces");
    let one = v(" ```\n code\n    ```\n more\n ```\nend");
    assert_eq!(one, vec![0..5; 1], "four spaces close nothing");
    assert_eq!(
        v("- a\n\n        ```\n- b"),
        Vec::<std::ops::Range<usize>>::new()
    );
}

#[test]
fn a_block_opens_on_the_line_of_an_item_and_ends_with_the_item() {
    let none: [std::ops::Range<usize>; 0] = [];
    let blocks = |t: &str| {
        let buf = rnote_editor::Buffer::new(t);
        let code = layout::verbatim_lines(&buf);
        let math = layout::math_lines(&buf, &code);
        (code, math)
    };
    for (note, code) in [
        ("- ```js\n  a\n  ```\n- b\n\n# H", vec![1..3; 1]),
        ("1. ~~~\n   a\n\n   ~~~\nb", vec![1..4; 1]),
        ("- a\n\t- ```\n\t  b\n\t  ```\n- c", vec![2..4; 1]),
        ("- ```\n  ```\n- b", vec![1..2; 1]),
        ("- ```\n  a\n\n- b\n```\nc\n```", vec![1..2, 4..7]),
        ("- ```\n  a", vec![1..usize::MAX; 1]),
        ("```\n- ```\n```\nb", vec![0..3; 1]),
        ("- `a`\n- ```a```\n- b", vec![]),
        ("- ```\nb", vec![]),
    ] {
        assert_eq!(blocks(note), (code, none.to_vec()), "{note:?}");
    }
    for (note, math) in [
        ("- $$\n  a\n  $$\n- b\n\n$$\ny\n$$", vec![1..3, 5..8]),
        ("- $$\n  $$\n$$\ny\n$$", vec![1..2, 2..5]),
        ("- $$\n  a\n$$\ny\n$$", vec![2..5; 1]),
        ("- $$\n  a", vec![]),
        ("$$\n- $$\n$$", vec![0..3; 1]),
    ] {
        assert_eq!(blocks(note), (none.to_vec(), math), "{note:?}");
    }
    let under = |note: &str| {
        let lines: Vec<&str> = note.split('\n').collect();
        layout::item_fence(1, |ix| lines[ix].to_string())
    };
    assert_eq!(under("- ```js\n  ~~~").as_deref(), Some("```js"));
    assert_eq!(under("- $$\n  a").as_deref(), Some("$$"));
    assert_eq!(under("- $$\n  ```js"), None, "the code has its own fence");
}

#[gpui_kit::test]
fn the_code_and_math_of_an_item_draw_under_its_mark(cx: &mut TestAppContext) {
    use layout::Show;
    let note = "x\n- ```js\n  let a;\n    b;\n  ```\n- $$\n  \\frac{a}{b}\n  $$\n- **c**";
    let (view, cx) = open(cx, note);
    let show = |v: &mut EditorView, ix: usize| {
        let (text, start) = (v.line_text(ix), v.editor.buffer().line_to_byte(ix));
        v.show_of(ix, &text, start..start + text.len())
    };
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            let js = Show::Code(Some("js".into()));
            assert_eq!(show(v, 1), Show::Opener { drawn: false });
            assert_eq!([show(v, 2), show(v, 4)], [js.clone(), js]);
            assert_eq!(show(v, 5), Show::Opener { drawn: true });
            assert_eq!(show(v, 6), Show::MathBlock(0));
            assert!(matches!(show(v, 7), Show::MathBlock(h) if h > 0));
            assert_eq!(show(v, 8), Show::Preview);
            v.copy_code(2, cx);
        })
    });
    assert_eq!(clipboard(cx).as_deref(), Some("let a;\n  b;"));
    let block = cx.debug_bounds("math-block").expect("an equation");
    press(cx, block.center(), Modifiers::default(), 1);
    draw(cx);
    assert_eq!(head(&view, cx), note.find("\\frac").unwrap());
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            assert_eq!(show(v, 5), Show::Opener { drawn: false })
        })
    });
    assert_eq!(
        shown(&view, 5, cx).trim_start_matches(['\u{2022}', ' ']),
        "$$"
    );
    go_to(&view, 5, cx);
    assert!(
        cx.debug_bounds("math-block").is_none(),
        "its `$$` is on the caret"
    );
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            let lines = std::mem::take(&mut v.frame.lines);
            let overlays = v.overlays_for(&lines);
            let code = overlays.iter().filter_map(|o| match o {
                Overlay::Code { fence, y, .. } => Some((*fence, *y)),
                _ => None,
            });
            let y = lines[1].y + lines[1].laid.pad_top;
            assert_eq!(
                code.collect::<Vec<_>>(),
                [(2, y)],
                "Copy is beside the fence"
            );
            v.frame.lines = lines;
        })
    });
    select(&view, 2, 2, cx);
    cx.update(|_, cx| view.update(cx, |v, _| v.block_edit("divider", Instant::now())));
    let new = text(&view, cx);
    assert!(
        new.contains("  ```\n\n---"),
        "a new block goes under the code: {new}"
    );
}

#[test]
fn the_verbatim_scan_of_10k_lines_is_cheap() {
    for (case, first, code) in [
        ("few backticks", "", ""),
        ("`code` on every line", "", " `code`"),
        ("`code` first in every item", "- `code` ", ""),
    ] {
        let note: String = (0..10_000)
            .map(|i| match i % 50 {
                0 | 10 => "```\n".to_string(),
                _ => format!(
                    "{first}Line {i} of a long note, with **marks**{code} and a [[Link {i}]].\n"
                ),
            })
            .collect();
        let buf = rnote_editor::Buffer::new(&note);
        let mut times = Vec::new();
        for _ in 0..50 {
            let t = Instant::now();
            let v = super::layout::verbatim_lines(&buf);
            times.push(t.elapsed());
            assert_eq!(v.len(), 200);
        }
        times.sort();
        let median = times[times.len() / 2];
        println!(
            "verbatim scan over 10,000 lines, {case}: median {median:?}, p95 {:?}",
            p95(times)
        );
    }
}

/// The verbatim lines by a plain walk over every line, to check the fast scan.
fn verbatim_by_lines(t: &str) -> Vec<std::ops::Range<usize>> {
    let lines: Vec<&str> = t.split('\n').collect();
    let fence = |l: &str| {
        let s = l.trim_start_matches([' ', '\t']);
        let c = s.chars().next().filter(|c| *c == '`' || *c == '~')?;
        let n = s.len() - s.trim_start_matches(c).len();
        let tick = c == '`' && s[n..].contains('`');
        (n >= 3 && !tick).then(|| (l.len() - s.len(), c, n, s[n..].trim().is_empty()))
    };
    // The only item in the notes of the test is `- a`, whose text starts at column 2.
    let column = |ix: usize| {
        let white = lines[ix].bytes().take_while(|b| matches!(b, b' ' | b'\t'));
        white.fold(0, |at, b| if b == b'\t' { at + 4 - at % 4 } else { at + 1 })
    };
    let is_in_item = |ix: usize| {
        let mut above = lines[..ix].iter().rev();
        column(ix) >= 2 && above.find(|l| !l.starts_with([' ', '\t'])) == Some(&"- a")
    };
    let mut out = Vec::new();
    let mut from = 0;
    let rule = |i: usize| lines[i].trim_end() == "---";
    if let Some(end) = (1..lines.len()).find(|&i| rule(0) && rule(i)) {
        out.push(0..end + 1);
        from = end + 1;
    }
    let mut open: Option<(usize, usize, char, usize)> = None;
    for (ix, l) in lines.iter().enumerate().skip(from) {
        let Some((lead, c, n, bare)) = fence(l) else {
            continue;
        };
        match open {
            None => {
                let far = if is_in_item(ix) { 5 } else { 3 };
                if lead <= 3 || column(ix) <= far {
                    open = Some((ix, far, c, n));
                }
            }
            Some((s, far, oc, on))
                if c == oc && n >= on && bare && (lead <= 3 || column(ix) <= far) =>
            {
                out.push(s..ix + 1);
                open = None;
            }
            _ => {}
        }
    }
    if let Some((s, ..)) = open {
        out.push(s..usize::MAX);
    }
    out
}

#[test]
fn the_verbatim_scan_matches_a_walk_over_every_line() {
    let parts = [
        "```",
        "  ```",
        "    ```",
        "~~~",
        "````",
        "``` x",
        "x ```",
        "---",
        "- a",
        "`c` d",
        "   ~~~",
        "\t```",
        " \t ~~~",
        "```a`b",
        "text that is a bit longer than the others, to move the chunk edges",
    ];
    let mut seed = 7u64;
    for round in 0..40 {
        let note: Vec<&str> = (0..2_000)
            .map(|_| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                parts[(seed >> 33) as usize % parts.len()]
            })
            .collect();
        let mut note = note.join("\n");
        if round % 2 == 0 {
            note.insert_str(0, "---\n");
        }
        let fast = super::layout::verbatim_lines(&rnote_editor::Buffer::new(&note));
        assert_eq!(fast, verbatim_by_lines(&note), "round {round}");
    }
}

#[test]
fn a_verbatim_line_draws_its_list_and_quote_marks_in_ink() {
    let s = EditorStyle::sample();
    for text in ["- item", "> q", "# h **b**"] {
        let b = styled_as(text, None, layout::Show::Verbatim);
        assert_eq!(b.len(), text.len(), "{text}");
        assert!(b.iter().all(|x| x.0 == s.text), "{text}");
    }
}

#[test]
fn emphasis_pairs_a_closer_with_the_nearest_opener_before_it() {
    let mut cx = text_cx();
    let lines = [
        ("_my_file.txt and _x_", "_my_file.txt and x"),
        ("_a _b_", "_a b"),
        ("3*x + *y*", "3*x + y"),
        ("café_juice _x_", "café_juice x"),
        ("é_a_", "é_a_"),
        ("a ** b", "a ** b"),
    ];
    let note = std::iter::once("x")
        .chain(lines.iter().map(|l| l.0))
        .collect::<Vec<_>>()
        .join("\n");
    let (view, cx) = open(&mut cx, &note);
    for (ix, (typed, want)) in lines.iter().enumerate() {
        assert_eq!(shown(&view, ix + 1, cx), *want, "{typed}");
    }
}

#[test]
fn a_one_line_code_span_of_three_backticks_is_no_fence() {
    let v = |t: &str| super::layout::verbatim_lines(&rnote_editor::Buffer::new(t));
    assert_eq!(v("```code```\n**b**"), Vec::<std::ops::Range<usize>>::new());
    assert_eq!(
        v("~~~ a`b\nx\n~~~"),
        vec![0..3],
        "a tilde fence may hold a backtick"
    );
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n```code```\n**b**");
    assert_eq!(shown(&view, 1, cx), "code");
    assert_eq!(shown(&view, 2, cx), "b");
}

#[test]
fn a_thematic_break_draws_as_typed_and_muted() {
    let s = EditorStyle::sample();
    let breaks = ["***", "___", "****", "* * *", "- - -", "  ---", "_ _ _"];
    for text in breaks {
        for show in [layout::Show::Preview, layout::Show::Marks] {
            let b = styled_as(text, None, show.clone());
            assert_eq!(b.len(), text.len(), "{text}");
            assert!(b.iter().all(|x| x.0 == s.muted), "{text} {show:?}");
        }
    }
    let mut cx = text_cx();
    let note = std::iter::once("x")
        .chain(breaks)
        .collect::<Vec<_>>()
        .join("\n");
    let (view, cx) = open(&mut cx, &note);
    for (ix, text) in breaks.iter().enumerate() {
        assert_eq!(shown(&view, ix + 1, cx), *text);
    }
}

#[test]
fn an_indented_heading_hides_its_indent_and_marks_and_can_be_the_title() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "  # Plan\n   ## Part\nx");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut style = EditorStyle::sample();
            style.title = Some("Plan".into());
            style.title_size = px(32.0);
            v.set_style(style, cx);
        })
    });
    draw(cx);
    assert_eq!(
        cx.update(|_, cx| view.read(cx).font_size_of_line(0)),
        Some(px(32.0))
    );
    assert_eq!(shown(&view, 1, cx), "Part");
    cx.simulate_keystrokes(&here("secondary-down"));
    draw(cx);
    assert_eq!(shown(&view, 0, cx), "Plan");
}

#[test]
fn a_quote_needs_no_space_and_a_tab_leads_a_fence() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n>said");
    assert_eq!(shown(&view, 1, cx), "said");
    assert!(laid_of(&view, 1, cx).quote);
    let v = |t: &str| super::layout::verbatim_lines(&rnote_editor::Buffer::new(t));
    assert_eq!(v("\t```\n**b**\n \t```"), vec![0..3]);
}

/// The middle of the task box of line `ix`, in window coordinates.
fn box_spot(view: &Entity<EditorView>, ix: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.update(|_, cx| {
        let v = view.read(cx);
        let l = v
            .frame
            .lines
            .iter()
            .find(|l| l.ix == ix)
            .expect("line in view");
        let b = l.laid.task.as_ref().expect("a task box").bounds;
        let o = v.frame.bounds.origin;
        point(o.x + b.center().x, o.y + l.y + b.center().y)
    })
}

fn checked(view: &Entity<EditorView>, ix: usize, cx: &mut VisualTestContext) -> Option<bool> {
    laid_of(view, ix, cx).task.as_ref().map(|t| t.checked)
}

#[test]
fn a_hidden_task_line_draws_a_box_for_its_mark() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ] buy\n+ [x] done\n  * [X] deep");
    assert_eq!(shown(&view, 1, cx), "\u{2003}buy");
    assert_eq!(shown(&view, 2, cx), "\u{2003}done");
    assert_eq!(shown(&view, 3, cx), "\u{2003}deep");
    assert_eq!(checked(&view, 1, cx), Some(false));
    assert_eq!(checked(&view, 2, cx), Some(true));
    assert_eq!(checked(&view, 3, cx), Some(true));
    let laid = laid_of(&view, 1, cx);
    let b = laid.task.as_ref().expect("a task box").bounds;
    assert_eq!(b.origin.x, px(0.0));
    // The hidden mark shows as an em space, as wide as the text size, so the box must be
    // narrower. The test text system draws it as narrow as a letter, so only real glyphs
    // can check the text itself.
    let em = EditorStyle::sample().body_size;
    assert!(b.size.width > px(8.0) && b.size.width < em, "{b:?}");
    #[cfg(target_os = "macos")]
    {
        let text_x = laid.position(6).x;
        assert!(b.origin.x + b.size.width < text_x, "{b:?} {text_x:?}");
    }
    let y = laid.pad_top + laid.row_h / 2.0;
    assert_eq!(laid.hit(point(b.center().x, y), false).0, 6);
    let s = EditorStyle::sample();
    let done = styled_as("- [x] done", None, layout::Show::Preview);
    assert!(done.iter().all(|x| x.0 == s.muted), "checked text is muted");
    let open_task = styled_as("- [ ] buy", None, layout::Show::Preview);
    assert_eq!(open_task.last().map(|x| x.0), Some(s.text));
}

#[cfg(target_os = "macos")]
#[test]
fn the_words_of_a_task_keep_their_room_with_a_thin_em_space() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ] buy");
    for room in [None, Some(px(38.0))] {
        let style = EditorStyle {
            text_family: "Avenir Next".into(),
            task_indent: room,
            ..EditorStyle::sample()
        };
        let want = room.unwrap_or(style.body_size);
        view.update(cx, |e, cx| e.set_style(style, cx));
        let laid = laid_of(&view, 1, cx);
        let x = laid.position(6).x;
        assert!((x - want).abs() < px(0.5), "{x:?} {want:?}");
    }
    let style = EditorStyle {
        text_family: crate::fonts::UI.into(),
        ..EditorStyle::sample()
    };
    view.update(cx, |e, cx| e.set_style(style, cx));
    assert_eq!(laid_of(&view, 1, cx).indent, px(0.0));
}

#[test]
fn a_click_on_a_task_box_toggles_it_without_moving_the_caret() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ] buy");
    let log = events(&view, cx);
    let at = box_spot(&view, 1, cx);
    press(cx, at, Modifiers::none(), 1);
    draw(cx);
    assert_eq!(text(&view, cx), "x\n- [x] buy");
    assert_eq!(head(&view, cx), 0);
    assert_eq!(sel(&view, cx), 0..0);
    assert_eq!(checked(&view, 1, cx), Some(true), "the line stays hidden");
    let at = box_spot(&view, 1, cx);
    press(cx, at, Modifiers::none(), 1);
    draw(cx);
    assert_eq!(text(&view, cx), "x\n- [ ] buy");
    cx.simulate_keystrokes("secondary-z");
    draw(cx);
    assert_eq!(text(&view, cx), "x\n- [x] buy");
    tick(cx, 1_000);
    assert_eq!(
        saves(&log).last().map(|s| s.0.as_str()),
        Some("x\n- [x] buy")
    );
}

#[test]
fn a_click_on_the_task_text_does_not_toggle() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ] buy milk");
    let at = spot(&view, 2 + "- [ ] buy".len(), cx);
    press(cx, at, Modifiers::none(), 1);
    draw(cx);
    assert_eq!(text(&view, cx), "x\n- [ ] buy milk");
    assert_eq!(head(&view, cx), 2 + "- [ ] buy".len());
    assert_eq!(shown(&view, 1, cx), "- [ ] buy milk");
}

#[test]
fn the_caret_line_shows_the_raw_task_marks_muted() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "- [ ] a\nx");
    assert_eq!(shown(&view, 0, cx), "- [ ] a");
    assert_eq!(checked(&view, 0, cx), None);
    let s = EditorStyle::sample();
    let b = styled_as("- [ ] a", None, layout::Show::Marks);
    assert!(b[..6].iter().all(|x| x.0 == s.muted));
    assert_eq!(b[6].0, s.text);
}

#[test]
fn a_task_line_in_a_fence_stays_as_typed() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n```\n- [ ] a\n```");
    assert_eq!(shown(&view, 2, cx), "- [ ] a");
    assert_eq!(checked(&view, 2, cx), None);
}

#[test]
fn a_click_on_a_task_box_in_an_unfocused_editor_toggles_it() {
    let mut cx = text_cx();
    let (two, cx) = cx.add_window_view(|window, cx| {
        let mut make = |cx: &mut Context<Two>| {
            cx.new(|cx| {
                EditorView::new(
                    "x\n- [ ] a",
                    "h0".into(),
                    EditorStyle::sample(),
                    px(WIDTH),
                    window,
                    cx,
                )
            })
        };
        let a = make(cx);
        let b = make(cx);
        Two { a, b }
    });
    let (a, b) = cx.update(|_, cx| (two.read(cx).a.clone(), two.read(cx).b.clone()));
    cx.update(|window, cx| {
        let f = a.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    draw(cx);
    let at = box_spot(&b, 1, cx);
    press(cx, at, Modifiers::none(), 1);
    draw(cx);
    assert_eq!(text(&b, cx), "x\n- [x] a");
    assert_eq!(text(&a, cx), "x\n- [ ] a");
    assert_eq!(head(&b, cx), 0);
}

fn down(at: Point<Pixels>, clicks: usize) -> MouseDownEvent {
    MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: clicks,
        first_mouse: false,
    }
}

/// A press and a release at `at` with no frame between them.
fn click_now(
    v: &mut EditorView,
    at: Point<Pixels>,
    clicks: usize,
    window: &mut Window,
    cx: &mut Context<EditorView>,
) {
    v.on_mouse_down(&down(at, clicks), window, cx);
    let up = gpui_kit::MouseUpEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: clicks,
    };
    v.on_mouse_up(&up, window, cx);
}

#[test]
fn a_double_click_on_a_task_box_toggles_once_and_selects_nothing() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ] buy");
    let at = box_spot(&view, 1, cx);
    let stale = cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            click_now(v, at, 1, window, cx);
            let stale = v.frame.stale;
            click_now(v, at, 2, window, cx);
            stale
        })
    });
    assert!(stale, "the second press comes before a frame");
    draw(cx);
    assert_eq!(text(&view, cx), "x\n- [x] buy");
    assert_eq!((head(&view, cx), sel(&view, cx)), (0, 0..0));
}

#[test]
fn a_press_on_a_task_box_right_after_an_outside_change_does_nothing() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ] buy");
    let at = box_spot(&view, 1, cx);
    let stale = cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.disk_changed("xyz\n- [ ] buy".into(), "h1".into(), cx);
            let stale = v.frame.stale;
            click_now(v, at, 1, window, cx);
            stale
        })
    });
    assert!(stale, "the press comes before a frame");
    draw(cx);
    assert_eq!(text(&view, cx), "xyz\n- [ ] buy");
    assert_eq!((head(&view, cx), sel(&view, cx)), (0, 0..0));
}

#[test]
fn a_press_on_a_stale_box_after_a_line_above_is_added_does_nothing_until_the_next_frame() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "a\n- [ ] one\n- [ ] two");
    let at = box_spot(&view, 2, cx);
    let caret = cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.disk_changed("new\na\n- [ ] one\n- [ ] two".into(), "h1".into(), cx);
            assert!(v.frame.stale, "the press comes before a frame");
            let caret = (v.head(), v.selection_range());
            click_now(v, at, 1, window, cx);
            assert_eq!((v.head(), v.selection_range()), caret);
            caret
        })
    });
    draw(cx);
    assert_eq!(text(&view, cx), "new\na\n- [ ] one\n- [ ] two");
    assert_eq!(box_spot(&view, 2, cx), at, "line 2 holds the box");
    press(cx, at, Modifiers::none(), 1);
    draw(cx);
    assert_eq!(text(&view, cx), "new\na\n- [x] one\n- [ ] two");
    assert_eq!(cx.update(|_, cx| view.read(cx).head()), caret.0);
}

#[test]
fn a_press_on_a_box_in_the_same_batch_as_enter_does_nothing() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "- [ ] a\n- [ ] b");
    let at = box_spot(&view, 1, cx);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.insert("\n", cx);
            assert!(v.frame.stale, "the press comes before a frame");
            v.on_mouse_down(&down(at, 1), window, cx);
        })
    });
    draw(cx);
    assert_eq!(text(&view, cx), "\n- [ ] a\n- [ ] b");
    assert_eq!((head(&view, cx), sel(&view, cx)), (1, 1..1));
}

#[test]
fn crlf_caret_stays_in_prose_when_typing_across_lines() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "a\r\nb\r\nc");
    cx.simulate_keystrokes("right right");
    assert_eq!(head(&view, cx), 3);
    cx.simulate_keystrokes("left");
    assert_eq!(head(&view, cx), 1);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::cursor(2)]), cx);
            assert!(v.caret_in_prose().is_some());
        })
    });
    cx.simulate_input("x");
    assert_eq!(text(&view, cx), "ax\r\nb\r\nc");
}

#[test]
fn crlf_clicks_snap_but_exact_replacements_can_change_line_endings() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "a\r\nb\r\nc");
    let end = spot(&view, 1, cx);
    press(cx, end, Modifiers::none(), 1);
    assert_eq!(head(&view, cx), 1);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_text("a\nb\r\nc", cx);
            assert_eq!(v.text(), "a\nb\r\nc");
            assert_eq!(v.snap(4), 3);
            v.set_selections(Selections::new(vec![Selection::cursor(3)]), cx);
            v.insert_at(4, "!", cx);
            assert_eq!(v.text(), "a\nb!\r\nc");
            assert_eq!(v.caret(), 4);
        });
    });
}

#[test]
fn undo_and_redo_of_a_toggle_keep_the_caret() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "xy\n- [X] buy");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::cursor(1)]), cx)
        })
    });
    draw(cx);
    let at = box_spot(&view, 1, cx);
    press(cx, at, Modifiers::none(), 1);
    draw(cx);
    assert_eq!(text(&view, cx), "xy\n- [ ] buy", "[X] toggles back");
    cx.simulate_keystrokes("secondary-z");
    draw(cx);
    assert_eq!(text(&view, cx), "xy\n- [X] buy");
    assert_eq!((head(&view, cx), sel(&view, cx)), (1, 1..1));
    cx.simulate_keystrokes("secondary-shift-z");
    draw(cx);
    assert_eq!(text(&view, cx), "xy\n- [ ] buy");
    assert_eq!((head(&view, cx), sel(&view, cx)), (1, 1..1));
}

#[test]
fn a_toggle_of_a_byte_that_is_no_task_changes_nothing() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ] a\nabcdef");
    for at in [0, 1, 4, 11] {
        cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_task(at, cx)));
    }
    assert_eq!(text(&view, cx), "x\n- [ ] a\nabcdef");
}

#[test]
fn a_toggle_of_brackets_in_prose_or_a_fence_changes_nothing() {
    let mut cx = text_cx();
    let note = "x\nab[ ]cd\n```\n- [ ] a\n```";
    let (view, cx) = open(&mut cx, note);
    for at in [2 + "ab[".len(), "x\nab[ ]cd\n```\n- [".len()] {
        cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_task(at, cx)));
    }
    assert_eq!(text(&view, cx), note);
}

#[test]
fn a_task_with_no_text_after_it_is_a_task() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "x\n- [ ]\n* [x]\n- []");
    assert_eq!(shown(&view, 1, cx), "\u{2003}");
    assert_eq!(checked(&view, 1, cx), Some(false));
    assert_eq!(checked(&view, 2, cx), Some(true));
    assert_eq!(shown(&view, 3, cx), "\u{2022} []");
}

#[test]
fn a_done_task_keeps_its_bold_and_italic() {
    let s = EditorStyle::sample();
    let text = "- [x] **b** *i*";
    let b = styled_as(text, None, layout::Show::Preview);
    let bold = b.len() - "b i".len();
    assert_eq!((b[bold].0, b[bold].2.weight), (s.muted, s.strong_weight));
    let it = b.len() - 1;
    assert_eq!(
        (b[it].0, b[it].2.style),
        (s.muted, gpui_kit::FontStyle::Italic)
    );
}

#[test]
fn a_box_on_a_wrapped_task_line_sits_on_the_first_row_and_toggles() {
    let mut cx = text_cx();
    let long = "a long task that runs on and on past the width of the page ".repeat(4);
    let note = format!("x\n- [ ] {}", long.trim_end());
    let (view, cx) = open(&mut cx, &note);
    let laid = laid_of(&view, 1, cx);
    assert!(laid.rows() > 1, "the task line must wrap");
    let b = laid.task.as_ref().expect("a task box").bounds;
    assert!(
        b.origin.y + b.size.height <= laid.pad_top + laid.row_h,
        "{b:?}"
    );
    assert_eq!(laid.hit(point(b.center().x, b.center().y), false).0, 6);
    let at = box_spot(&view, 1, cx);
    press(cx, at, Modifiers::none(), 1);
    draw(cx);
    assert!(text(&view, cx).starts_with("x\n- [x] a long"));
}

#[test]
fn a_tab_before_dashes_makes_no_thematic_break() {
    let s = EditorStyle::sample();
    let b = styled_as("\t---", None, layout::Show::Preview);
    assert!(b.iter().all(|x| x.0 == s.text));
}

#[gpui_kit::test]
fn hide_front_matter_first_visible_line_and_byte(cx: &mut TestAppContext) {
    let note = "---\ntitle: Test\ntags: [a, b]\n---\nBody line 1\nBody line 2";
    let expected_byte = "---\ntitle: Test\ntags: [a, b]\n---\n".len();
    let (view, cx) = open(cx, note);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(!v.is_hiding_front_matter());
        assert_eq!(v.first_visible_line(), 0);
        assert_eq!(v.first_visible_byte(), 0);
    });
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            cx.notify();
        });
    });
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(v.is_hiding_front_matter());
        assert_eq!(v.first_visible_line(), 4);
        assert_eq!(v.first_visible_byte(), expected_byte);
        assert_eq!(v.top_line(), 4);
        assert_eq!(v.head(), expected_byte);
        assert_eq!(v.rows_in_view().first().map(|r| r.0), Some(4));
    });
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_hide_front_matter(false);
            cx.notify();
        });
    });
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(!v.is_hiding_front_matter());
        assert_eq!(v.first_visible_line(), 0);
        assert_eq!(v.first_visible_byte(), 0);
        assert_eq!(v.top_line(), 0);
    });

    // A fenced code block at line 0 must NOT be hidden.
    let (fence_view, fence_cx) = open(cx, "```\n---\n```\nBody");
    fence_cx.update(|_, cx| {
        fence_view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            cx.notify();
        });
    });
    draw(fence_cx);
    fence_cx.update(|_, cx| {
        let v = fence_view.read(cx);
        assert_eq!(v.first_visible_line(), 0);
        assert_eq!(v.first_visible_byte(), 0);
        assert_eq!(v.rows_in_view().first().map(|r| r.0), Some(0));
    });

    // Unclosed front matter must NOT be hidden.
    let (unclosed_view, unclosed_cx) = open(cx, "---\ntitle: Test\nBody");
    unclosed_cx.update(|_, cx| {
        unclosed_view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            cx.notify();
        });
    });
    draw(unclosed_cx);
    unclosed_cx.update(|_, cx| {
        assert_eq!(unclosed_view.read(cx).first_visible_line(), 0);
    });

    // Front matter with no body line after closing `---` stays safe.
    let (only_fm_view, only_fm_cx) = open(cx, "---\ntitle: Test\n---");
    only_fm_cx.update(|_, cx| {
        only_fm_view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            cx.notify();
        });
    });
    draw(only_fm_cx);
    only_fm_cx.update(|_, cx| {
        let v = only_fm_view.read(cx);
        assert_eq!(v.first_visible_line(), 0);
        assert!(!v.rows_in_view().is_empty());
    });
}

#[gpui_kit::test]
fn hide_front_matter_backspace_and_select_all(cx: &mut TestAppContext) {
    let prefix = "---\na: 1\n---\n";
    let note = "---\na: 1\n---\nBody\nMore";
    let min_byte = prefix.len();
    let (view, cx) = open(cx, note);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            cx.notify();
        });
    });
    draw(cx);
    assert_eq!(head(&view, cx), min_byte);

    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&view, cx), note);
    assert_eq!(head(&view, cx), min_byte);

    cx.simulate_keystrokes(&here("secondary-backspace"));
    assert_eq!(text(&view, cx), note);
    assert_eq!(head(&view, cx), min_byte);

    cx.simulate_keystrokes(&here("alt-backspace"));
    assert_eq!(text(&view, cx), note);
    assert_eq!(head(&view, cx), min_byte);

    // Alt+backspace after leading spaces on the first body line must stop at min_byte.
    cx.simulate_input("  ");
    assert_eq!(text(&view, cx), "---\na: 1\n---\n  Body\nMore");
    cx.simulate_keystrokes(&here("alt-backspace"));
    assert_eq!(text(&view, cx), note);
    assert_eq!(head(&view, cx), min_byte);

    // A selection entirely inside hidden YAML clamps to min_byte and backspace does nothing.
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::new(2, 6)]), cx);
        });
    });
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&view, cx), note);
    assert_eq!(head(&view, cx), min_byte);

    // A selection spanning from YAML into the body clamps to min_byte..end before backspace.
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::new(2, min_byte + 2)]), cx);
        });
    });
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&view, cx), "---\na: 1\n---\ndy\nMore");
    assert_eq!(head(&view, cx), min_byte);

    // Cmd+A selects only the body (min_byte..len).
    cx.simulate_keystrokes("secondary-a");
    let full_len = text(&view, cx).len();
    assert_eq!(sel(&view, cx), min_byte..full_len);
}

#[gpui_kit::test]
fn hide_front_matter_navigation_scroll_head_and_remote_clamp(cx: &mut TestAppContext) {
    let prefix = "---\na: 1\n---\n";
    let body: String = (0..80).map(|i| format!("body line {i}\n")).collect();
    let note = format!("{prefix}{body}");
    let min_byte = prefix.len();
    let (view, cx) = open(cx, &note);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_decor(
                Some(Rc::new(|_, _| div().h(px(40.0)).into_any_element())),
                None,
            );
            cx.notify();
        });
    });
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.top_line(), 0);
        assert_eq!(v.frame.head_y, Some(px(0.0)));
    });

    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            cx.notify();
        });
    });
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.top_line(), 3);
        assert_eq!(v.frame.head_y, Some(px(0.0)));
        assert_eq!(v.head(), min_byte);
    });

    // Toggling back to false at the top reveals YAML right away.
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_hide_front_matter(false);
            cx.notify();
        });
    });
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.top_line(), 0);
        assert_eq!(v.frame.head_y, Some(px(0.0)));
    });

    // Hide again and test scroll + navigation bounds.
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            cx.notify();
        });
    });
    draw(cx);
    cx.simulate_keystrokes(&here("secondary-down"));
    draw(cx);
    assert!(cx.update(|_, cx| view.read(cx).top_line()) > 3);

    cx.simulate_keystrokes(&here("secondary-up"));
    draw(cx);
    assert_eq!(cx.update(|_, cx| view.read(cx).top_line()), 3);
    assert_eq!(head(&view, cx), min_byte);

    cx.simulate_keystrokes("right right");
    assert_eq!(head(&view, cx), min_byte + 2);
    cx.simulate_keystrokes("up");
    assert_eq!(head(&view, cx), min_byte);
    cx.simulate_keystrokes("left");
    assert_eq!(head(&view, cx), min_byte);
    cx.simulate_keystrokes("right right home");
    assert_eq!(head(&view, cx), min_byte);

    cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_line(0, cx)));
    assert_eq!(head(&view, cx), min_byte);

    cx.update(|_, cx| view.update(cx, |v, cx| v.scroll_to_line(0, cx)));
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.top_line(), 3);
        assert_eq!(v.frame.head_y, Some(px(0.0)));
    });

    // Wheel scroll up at top stops at min_line and keeps head visible.
    let p = spot(&view, min_byte, cx);
    cx.simulate_event(ScrollEvent {
        position: p,
        delta: ScrollDelta::Pixels(point(px(0.0), px(200.0))),
        ..Default::default()
    });
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.top_line(), 3);
        assert_eq!(v.frame.head_y, Some(px(0.0)));
    });

    // Clicking above the first visible line lands at >= min_byte.
    let above = point(p.x, p.y - px(20.0));
    press(cx, above, Modifiers::none(), 1);
    assert!(head(&view, cx) >= min_byte);

    // Remote disk_changed adding a YAML line clamps the caret to the new min_byte.
    let new_prefix = "---\na: 1\nb: 2\n---\n";
    let new_note = format!("{new_prefix}{body}");
    disk(&view, &new_note, "h1", cx);
    draw(cx);
    assert_eq!(head(&view, cx), new_prefix.len());
}

#[gpui_kit::test]
fn hide_front_matter_multi_caret_backspace_find_and_bom(cx: &mut TestAppContext) {
    // 1. Multi-caret backspace: one caret at min_byte, one in body must not touch YAML.
    let prefix = "---\nstatus: todo\n---\n";
    let note = format!("{prefix}hello world\n");
    let min_byte = prefix.len();
    let (view, cx) = open(cx, &note);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_hide_front_matter(true);
            v.editor.set_selections(Selections::new(vec![
                Selection::new(min_byte, min_byte),
                Selection::new(min_byte + 5, min_byte + 5),
            ]));
            cx.notify();
        });
    });
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&view, cx), format!("{prefix}hell world\n"));

    // 2. Find ignores hidden YAML and typing after Escape cannot overwrite it.
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.find_typed("status", cx);
        });
    });
    assert!(cx.update(|_, cx| view.read(cx).find.matches.is_empty()));
    cx.update(|_, cx| {
        view.update(cx, |v, cx| v.insert("X", cx));
    });
    assert!(text(&view, cx).starts_with(prefix));

    // 3. BOM-prefixed front matter is hidden cleanly.
    let bom_note = "\u{feff}---\nstatus: todo\n---\nBody\n";
    let (bom_view, cx) = open(cx, bom_note);
    cx.update(|_, cx| {
        bom_view.update(cx, |v, _| {
            assert!(v.can_hide_front_matter());
            v.set_hide_front_matter(true);
            assert_eq!(v.first_visible_line(), 3);
        });
    });
}

fn select(view: &Entity<EditorView>, a: usize, b: usize, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::new(a, b)]), cx)
        })
    });
}

fn at_end(view: &Entity<EditorView>, cx: &mut VisualTestContext) {
    let n = text(view, cx).len();
    select(view, n, n, cx);
}

#[gpui_kit::test]
fn enter_continues_lists_and_leaves_an_empty_one(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- one");
    at_end(&view, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "- one\n- ");
    cx.simulate_input("two");
    cx.simulate_keystrokes("enter enter");
    assert_eq!(text(&view, cx), "- one\n- two\n");
    assert_eq!(head(&view, cx), 12);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "- one\n- two\n- ", "one undo step");

    let (view, cx) = open(cx, "1. a");
    at_end(&view, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "1. a\n2. ");

    let (view, cx) = open(cx, "- [x] done");
    at_end(&view, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "- [x] done\n- [ ] ");

    let (view, cx) = open(cx, "```\n- code");
    at_end(&view, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(
        text(&view, cx),
        "```\n- code\n",
        "a code fence keeps a plain Enter"
    );
}

#[gpui_kit::test]
fn tab_and_shift_tab_move_list_lines(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- a\n- b");
    at_end(&view, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&view, cx), "- a\n  - b");
    assert_eq!(head(&view, cx), 9);
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(text(&view, cx), "- a\n- b");
    assert_eq!(head(&view, cx), 7);
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(text(&view, cx), "- a\n- b", "nothing to remove");

    select(&view, 0, 7, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&view, cx), "- a\n- b", "nothing is over the first one");

    let (view, cx) = open(cx, "- z\n- a\n- b");
    select(&view, 4, 11, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&view, cx), "- z\n  - a\n  - b");
    assert_eq!(sel(&view, cx), 6..15);
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(text(&view, cx), "- z\n- a\n- b");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        text(&view, cx),
        "- z\n  - a\n  - b",
        "one undo step for both lines"
    );

    let (view, cx) = open(cx, "plain");
    at_end(&view, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&view, cx), "plain    ");
}

#[gpui_kit::test]
fn cmd_shortcuts_wrap_and_unwrap(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "hello world");
    select(&view, 6, 11, cx);
    cx.simulate_keystrokes("secondary-b");
    assert_eq!(text(&view, cx), "hello **world**");
    assert_eq!(sel(&view, cx), 8..13);
    cx.simulate_keystrokes("secondary-b");
    assert_eq!(text(&view, cx), "hello world");
    assert_eq!(sel(&view, cx), 6..11);
    cx.simulate_keystrokes("secondary-i");
    assert_eq!(text(&view, cx), "hello *world*");
    cx.simulate_keystrokes("secondary-i secondary-e");
    assert_eq!(text(&view, cx), "hello `world`");
    cx.simulate_keystrokes("secondary-e secondary-shift-x");
    assert_eq!(text(&view, cx), "hello ~~world~~");
    cx.simulate_keystrokes("secondary-shift-x secondary-shift-h");
    assert_eq!(text(&view, cx), "hello ==world==");

    let (view, cx) = open(cx, "see text");
    select(&view, 4, 8, cx);
    cx.simulate_keystrokes("secondary-shift-k");
    assert_eq!(text(&view, cx), "see [text](url)");
    assert_eq!(sel(&view, cx), 11..14);

    let (view, cx) = open(cx, "- item");
    at_end(&view, cx);
    cx.simulate_keystrokes("secondary-enter");
    assert_eq!(text(&view, cx), "- [ ] item");
    assert_eq!(head(&view, cx), 10);
    cx.simulate_keystrokes("secondary-enter");
    assert_eq!(text(&view, cx), "- [x] item");
}

#[gpui_kit::test]
fn typing_closes_pairs_and_steps_over_the_closer(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("(");
    assert_eq!(text(&view, cx), "()");
    assert_eq!(head(&view, cx), 1);
    cx.simulate_input("x)");
    assert_eq!(text(&view, cx), "(x)");
    assert_eq!(head(&view, cx), 3);

    let (view, cx) = open(cx, "");
    cx.simulate_input("[");
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&view, cx), "", "backspace in an empty pair takes both");

    let (view, cx) = open(cx, "");
    cx.simulate_input("```");
    assert_eq!(text(&view, cx), "```");
    let (view, cx) = open(cx, "");
    cx.simulate_input("say \"hi\" it's");
    assert_eq!(text(&view, cx), "say \"hi\" it's");

    let (view, cx) = open(cx, "");
    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("(".into())));
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(text(&view, cx), "(", "a paste adds no closer");

    let (view, cx) = open(cx, "```\n");
    at_end(&view, cx);
    cx.simulate_input("(");
    assert_eq!(text(&view, cx), "```\n(", "a code fence adds no closer");

    let (view, cx) = open(cx, "a");
    at_end(&view, cx);
    cx.simulate_input("(");
    assert_eq!(text(&view, cx), "a()");
    cx.simulate_keystrokes("left");
    cx.simulate_input("(");
    assert_eq!(text(&view, cx), "a(()", "no closer before an opener");
}

fn labels(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| {
        view.read(cx)
            .completion
            .as_ref()
            .map(|c| c.items.iter().map(|i| i.label.clone()).collect())
            .unwrap_or_default()
    })
}

fn offer(view: &Entity<EditorView>, cx: &mut VisualTestContext) {
    let notes =
        NoteChoice::list(["Alpha.md", "Beta.md", "notes/Gamma.md", "notes/Alpine.md"].into_iter());
    let tags: Rc<[String]> = ["rust", "python", "rustacean"].map(String::from).into();
    cx.update(|_, cx| view.update(cx, |v, _| v.set_completions(notes, tags)));
}

#[gpui_kit::test]
fn a_wiki_link_popup_filters_moves_and_inserts_once(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("[[");
    draw(cx);
    assert_eq!(text(&view, cx), "[[]]");
    assert_eq!(labels(&view, cx), ["Alpha", "Beta", "Gamma", "Alpine"]);
    cx.simulate_input("alp");
    assert_eq!(labels(&view, cx), ["Alpha", "Alpine"]);
    cx.simulate_keystrokes("down");
    assert_eq!(
        text(&view, cx),
        "[[alp]]",
        "an arrow key moves the pick, not the caret"
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "[[Alpine]]");
    assert_eq!(head(&view, cx), 10);
    assert!(labels(&view, cx).is_empty());

    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("[[amm");
    assert_eq!(labels(&view, cx), ["Gamma"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "[[Gamma]]");

    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("[[b");
    cx.simulate_keystrokes("escape");
    assert!(labels(&view, cx).is_empty());
    assert_eq!(text(&view, cx), "[[b]]");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        text(&view, cx),
        "[[b\n]]",
        "with no popup Enter breaks the line"
    );
}

fn selected(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| {
        view.read(cx)
            .completion
            .as_ref()
            .map_or(usize::MAX, |c| c.selected)
    })
}

#[gpui_kit::test]
fn tab_and_shift_tab_cycle_the_popup_and_enter_takes_the_pick(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("[[");
    assert_eq!(selected(&view, cx), 0);
    cx.simulate_keystrokes("tab");
    assert_eq!(selected(&view, cx), 1);
    assert_eq!(text(&view, cx), "[[]]", "tab types no spaces");
    cx.simulate_keystrokes("tab tab tab");
    assert_eq!(selected(&view, cx), 0, "tab wraps around");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(selected(&view, cx), 3, "shift-tab goes back and wraps");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(selected(&view, cx), 2);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "[[Gamma]]");
    assert!(labels(&view, cx).is_empty());

    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("[[");
    cx.simulate_keystrokes("tab escape");
    assert!(labels(&view, cx).is_empty());
    assert_eq!(text(&view, cx), "[[]]");
}

#[gpui_kit::test]
fn enter_with_the_function_flag_or_a_typed_newline_takes_the_pick(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("/divide");
    assert_eq!(labels(&view, cx), ["Divider"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "---");
    assert!(labels(&view, cx).is_empty());

    let (view, cx) = open(cx, "");
    cx.simulate_input("/divide");
    cx.simulate_keystrokes("fn-enter");
    assert_eq!(text(&view, cx), "---", "fn-enter is still Enter");

    let (view, cx) = open(cx, "");
    cx.simulate_input("/divide");
    cx.simulate_input("\n");
    assert_eq!(
        text(&view, cx),
        "---",
        "a newline from the IME takes the pick"
    );

    let (view, cx) = open(cx, "");
    cx.simulate_input("/divide");
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "---");
}

#[gpui_kit::test]
fn a_callout_popup_takes_the_auto_closed_bracket(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("> [");
    assert_eq!(text(&view, cx), "> []");
    cx.simulate_input("!");
    assert_eq!(
        labels(&view, cx),
        ["Note", "Tip", "Important", "Warning", "Caution"]
    );
    cx.simulate_input("ti");
    assert_eq!(labels(&view, cx), ["Tip", "Caution"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "> [!tip] ");
    assert_eq!(head(&view, cx), 9);
    assert!(labels(&view, cx).is_empty());

    let (view, cx) = open(cx, "");
    cx.simulate_input("> [!");
    cx.simulate_keystrokes("tab tab");
    assert_eq!(selected(&view, cx), 2);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "> [!important] ");

    let (view, cx) = open(cx, "");
    cx.simulate_input("> [!");
    cx.simulate_keystrokes("escape");
    assert!(labels(&view, cx).is_empty());
    assert_eq!(text(&view, cx), "> [!]");
}

#[gpui_kit::test]
fn a_note_embed_popup_gives_one_pair_of_brackets(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("![[");
    assert_eq!(text(&view, cx), "![[]]");
    cx.simulate_input("be");
    assert_eq!(labels(&view, cx), ["Beta"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "![[Beta]]");
    assert_eq!(head(&view, cx), 9);

    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("/embed");
    assert_eq!(labels(&view, cx), ["Note embed"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "![[]]");
    assert_eq!(head(&view, cx), 3);
    assert_eq!(labels(&view, cx).len(), 4, "the note list opens inside");
    cx.simulate_keystrokes("down enter");
    assert_eq!(text(&view, cx), "![[Beta]]");
}

#[gpui_kit::test]
fn a_tag_popup_offers_tags_and_adds_a_space(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.simulate_input("#ru");
    assert_eq!(labels(&view, cx), ["#rust", "#rustacean"]);
    cx.simulate_keystrokes("down enter");
    assert_eq!(text(&view, cx), "#rustacean ");
    assert!(labels(&view, cx).is_empty());
    cx.simulate_input("# ");
    assert!(labels(&view, cx).is_empty(), "a heading mark is no tag");
    cx.simulate_keystrokes("left left");
    assert!(labels(&view, cx).is_empty());
}

#[gpui_kit::test]
fn cmd_click_on_an_external_link_opens_the_url_and_names_no_note(cx: &mut TestAppContext) {
    let note = "See [site](https://example.com/a) and https://b.org/x now";
    let (view, cx) = open(cx, note);
    let log = events(&view, cx);
    let label = spot(&view, 6, cx);
    cx.simulate_mouse_move(label, None, crate::main_modifiers());
    assert!(log.borrow().is_empty(), "no note card for an outside link");
    press(cx, label, crate::main_modifiers(), 1);
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/a"));
    let bare = spot(&view, note.find("b.org").unwrap(), cx);
    press(cx, bare, crate::main_modifiers(), 1);
    assert_eq!(cx.opened_url().as_deref(), Some("https://b.org/x"));
    assert!(log.borrow().is_empty());
    assert!(cx.update(|_, cx| view.read(cx).hover_link()).is_none());
}

fn overlays(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<Overlay> {
    cx.update(|_, cx| view.read(cx).frame.overlays.clone())
}

fn lines_in_view(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<usize> {
    cx.update(|_, cx| view.read(cx).rows_in_view())
        .into_iter()
        .map(|(ix, _)| ix)
        .collect()
}

fn clipboard(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
}

#[test]
fn a_code_line_draws_mono_with_syntax_colors_and_a_fence_line_muted() {
    use layout::Show;
    let s = EditorStyle::sample();
    let line = "let n = 42; // hi";
    let b = styled_as(line, None, Show::Code(Some("rust".into())));
    assert_eq!(b.len(), line.len());
    assert!(b.iter().all(|x| x.2.family == s.mono_family));
    let at = |needle: &str| line.find(needle).expect("needle in line");
    assert_eq!(b[at("let")].0, s.code_keyword);
    assert_eq!(b[at("42")].0, s.code_number);
    assert_eq!(b[at("// hi")].0, s.code_comment);
    assert_eq!(b[at("n =")].0, s.text);

    let plain = styled_as(line, None, Show::Code(None));
    assert!(
        plain
            .iter()
            .all(|x| x.0 == s.text && x.2.family == s.mono_family)
    );
    let fence = styled_as("```rust", None, Show::Code(Some("rust".into())));
    assert!(
        fence
            .iter()
            .all(|x| x.0 == s.muted && x.2.family == s.mono_family)
    );
    let front = styled_as("title: x", None, Show::Verbatim);
    assert!(
        front
            .iter()
            .all(|x| x.0 == s.text && x.2.family != s.mono_family)
    );
}

#[gpui_kit::test]
fn changing_the_fence_language_shapes_its_lines_again(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n```rust\nlet a = 1;\n```");
    let before = cx.update(|_, cx| view.read(cx).shaped_lines());
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_text("x\n```py\nlet a = 1;\n```", cx)));
    draw(cx);
    let after = cx.update(|_, cx| view.read(cx).shaped_lines());
    assert!(
        after - before >= 2,
        "the fence and its code line shape again"
    );
    let lang = cx.update(|_, cx| view.update(cx, |v, _| v.show_of(2, "let a = 1;", 0..10)));
    assert_eq!(lang, layout::Show::Code(Some("py".into())));
}

#[gpui_kit::test]
fn the_front_matter_stays_plain_and_a_fence_is_code(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "---\na: 1\n---\n```\ncode\n```");
    let shows = cx.update(|_, cx| {
        view.update(cx, |v, _| {
            (v.show_of(1, "a: 1", 0..4), v.show_of(4, "code", 0..4))
        })
    });
    assert_eq!(shows.0, layout::Show::Verbatim);
    assert_eq!(shows.1, layout::Show::Code(None));
}

#[gpui_kit::test]
fn a_code_block_offers_its_language_and_copy_off_the_caret_line(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n```rust\nlet a = 1;\nlet b = 2;\n```\ny");
    let tags: Vec<_> = overlays(&view, cx)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Code { fence, lang, .. } => Some((fence, lang)),
            _ => None,
        })
        .collect();
    assert_eq!(tags, [(1, Some(SharedString::from("rust")))]);

    cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_line(1, cx)));
    draw(cx);
    assert!(
        !overlays(&view, cx)
            .iter()
            .any(|o| matches!(o, Overlay::Code { .. })),
        "the caret line shows its fence as typed"
    );
}

#[gpui_kit::test]
fn copy_puts_the_lines_inside_the_fence_on_the_clipboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n```rust\nlet a = 1;\nlet b = 2;\n```\ny");
    cx.update(|_, cx| view.update(cx, |v, cx| v.copy_code(1, cx)));
    assert_eq!(clipboard(cx).as_deref(), Some("let a = 1;\nlet b = 2;"));

    let (view, cx) = open(cx, "```\na\nb");
    cx.update(|_, cx| view.update(cx, |v, cx| v.copy_code(0, cx)));
    assert_eq!(
        clipboard(cx).as_deref(),
        Some("a\nb"),
        "an open fence runs to the end"
    );

    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("keep".into())));
    let (view, cx) = open(cx, "plain\n```\na\n```");
    cx.update(|_, cx| view.update(cx, |v, cx| v.copy_code(0, cx)));
    cx.update(|_, cx| view.update(cx, |v, cx| v.copy_code(2, cx)));
    assert_eq!(
        clipboard(cx).as_deref(),
        Some("keep"),
        "only a fence line copies"
    );
}

#[test]
fn a_table_row_draws_mono_with_muted_pipes_and_a_muted_separator() {
    use layout::Show;
    let s = EditorStyle::sample();
    let row = "| a | b |";
    for show in [Show::Preview, Show::Marks] {
        let b = styled_as(row, None, show);
        assert!(b.iter().all(|x| x.2.family == s.mono_family));
        for (i, c) in row.char_indices() {
            let want = if c == '|' { s.muted } else { s.text };
            assert_eq!(b[i].0, want, "byte {i}");
        }
    }
    let sep = styled_as("| --- | :-: |", None, Show::Preview);
    assert!(
        sep.iter()
            .all(|x| x.0 == s.muted && x.2.family == s.mono_family)
    );
    let prose = styled_as("a | b", None, Show::Preview);
    assert!(prose.iter().all(|x| x.2.family != s.mono_family));
}

#[gpui_kit::test]
fn tab_and_shift_tab_jump_between_table_cells(cx: &mut TestAppContext) {
    let note = "| a | b |\n| --- | --- |\n| 1 | 2 |";
    let (view, cx) = open(cx, note);
    select(&view, 3, 3, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(head(&view, cx), 7, "the end of the next cell");
    assert_eq!(text(&view, cx), note, "no spaces are typed");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(head(&view, cx), 3);

    let (view, cx) = open(cx, "| a | b |\n");
    select(&view, 0, 0, cx);
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(head(&view, cx), 0, "nothing before the first cell");
    assert_eq!(text(&view, cx), "| a | b |\n");

    let (view, cx) = open(cx, "plain");
    at_end(&view, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(
        text(&view, cx),
        "plain    ",
        "a line that is no table row takes the spaces"
    );
}

const FOLDING: &str = "# A\nbody1\nbody2\n## B\nb\n# C\nc";

#[gpui_kit::test]
fn cmd_alt_brackets_fold_and_unfold_the_heading_at_the_caret(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, FOLDING);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4, 5, 6]);
    select(&view, 6, 6, cx);
    cx.simulate_keystrokes("secondary-alt-[");
    draw(cx);
    assert_eq!(
        lines_in_view(&view, cx),
        [0, 5, 6],
        "A hides its lines and B"
    );
    assert_eq!(head(&view, cx), 3, "the caret leaves the folded lines");

    let fold = overlays(&view, cx).into_iter().find_map(|o| match o {
        Overlay::Fold {
            line: 0, folded, ..
        } => Some(folded),
        _ => None,
    });
    assert_eq!(fold, Some(true));

    cx.simulate_keystrokes("secondary-alt-]");
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(text(&view, cx), FOLDING, "folding edits nothing");
}

#[gpui_kit::test]
fn toggle_fold_hides_a_section_and_a_line_that_is_no_heading_does_nothing(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, FOLDING);
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(3, cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 5, 6]);
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(1, cx)));
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(6, cx)));
    draw(cx);
    assert_eq!(
        lines_in_view(&view, cx),
        [0, 1, 2, 3, 5, 6],
        "no heading, no fold"
    );
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(3, cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4, 5, 6]);

    let (view, cx) = open(cx, "# A\n```\n# not\n```\n# B");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 4], "a fence holds no heading");
}

#[gpui_kit::test]
fn go_to_line_unfolds_the_heading_over_a_folded_line(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, FOLDING);
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 5, 6]);
    cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_line(4, cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(head(&view, cx), 21);
}

#[gpui_kit::test]
fn a_fold_goes_with_its_heading_through_a_change_of_the_text(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, FOLDING);
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 5, 6]);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_text("new\n# A\nbody1\nbody2\n## B\nb\n# C\nc", cx)
        })
    });
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 6, 7]);
}

#[gpui_kit::test]
fn a_folded_heading_shows_its_dots_and_a_heading_without_lines_no_button(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n# A\n# B\nb");
    let folds: Vec<(usize, bool)> = overlays(&view, cx)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Fold { line, folded, .. } => Some((line, folded)),
            _ => None,
        })
        .collect();
    assert_eq!(folds, [(2, false)], "A has nothing under it");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(2, cx)));
    draw(cx);
    let folded = overlays(&view, cx).into_iter().any(|o| {
        matches!(
            o,
            Overlay::Fold {
                line: 2,
                folded: true,
                ..
            }
        )
    });
    assert!(folded);
}

#[gpui_kit::test]
fn typing_a_slash_offers_the_commands_and_filters_them(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("/");
    let all = labels(&view, cx);
    assert!(all.len() > 8 && all.contains(&"Code block".to_string()));
    cx.simulate_input("co");
    assert_eq!(labels(&view, cx), ["Code block"]);
    cx.simulate_keystrokes("backspace backspace backspace");
    assert!(labels(&view, cx).is_empty(), "no slash, no popup");

    let (view, cx) = open(cx, "word/co");
    at_end(&view, cx);
    cx.simulate_input("d");
    assert!(
        labels(&view, cx).is_empty(),
        "a slash inside a word is no command"
    );
}

#[gpui_kit::test]
fn accepting_a_slash_command_puts_the_caret_inside_the_block(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("/code");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "```\n\n```");
    assert_eq!(head(&view, cx), 4);
    assert!(labels(&view, cx).is_empty());

    let (view, cx) = open(cx, "");
    cx.simulate_input("/math");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "$$\n\n$$");
    assert_eq!(head(&view, cx), 3);

    let (view, cx) = open(cx, "a ");
    at_end(&view, cx);
    cx.simulate_input("/task");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "a - [ ] ");
    assert_eq!(head(&view, cx), 8);

    let (view, cx) = open(cx, "");
    cx.simulate_input("/date");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), crate::tasks_view::today_ymd());
}

#[gpui_kit::test]
fn an_extension_slash_command_is_offered_and_deletes_its_trigger(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a ");
    let slashes: Arc<[String]> = ["sig", "mycode"].map(String::from).into();
    cx.update(|_, cx| view.update(cx, |v, _| v.set_ext_slashes(slashes)));
    let log = events(&view, cx);
    at_end(&view, cx);
    cx.simulate_input("/");
    let all = labels(&view, cx);
    assert!(all.contains(&"sig".to_string()) && all.contains(&"mycode".to_string()));
    cx.simulate_input("co");
    assert_eq!(
        labels(&view, cx),
        ["Code block", "mycode"],
        "a prefix comes first"
    );
    cx.simulate_keystrokes("backspace backspace");
    cx.simulate_input("si");
    assert_eq!(labels(&view, cx), ["sig"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "a ");
    assert_eq!(head(&view, cx), 2);
    assert!(
        log.borrow()
            .contains(&EditorEvent::RunExtSlash("sig".into()))
    );
}

#[test]
fn inline_math_hides_its_dollars_and_sets_the_inside_in_italic_mono() {
    use layout::Show;
    let s = EditorStyle::sample();
    let b = styled_as("a $x_1$ b", None, Show::Preview);
    assert_eq!(b.len(), "a x_1 b".len(), "the dollars hide");
    for (i, x) in b.iter().enumerate().take(5).skip(2) {
        assert_eq!(x.2.family, s.mono_family, "byte {i}");
        assert_eq!(x.2.style, gpui_kit::FontStyle::Italic);
    }
    assert_ne!(b[0].2.family, s.mono_family);
    assert_eq!(b[5].2.style, gpui_kit::FontStyle::Normal);

    let on_caret = styled_as("a $x$ b", None, Show::Marks);
    assert_eq!(on_caret.len(), 7);
    assert_eq!(
        on_caret[2].0, s.muted,
        "a dollar shows muted on the caret line"
    );
    assert_eq!(on_caret[3].2.style, gpui_kit::FontStyle::Italic);

    let price = styled_as("it costs $5 or $ 6", None, Show::Preview);
    assert_eq!(
        price.len(),
        "it costs $5 or $ 6".len(),
        "a price is no math"
    );
}

#[gpui_kit::test]
fn display_math_hides_its_source_off_the_caret_and_raw_lines_set_mono(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n$$\\alpha + \\beta$$\n$$\ny = \\pi\n$$\nz");
    for ix in [1, 2, 3, 4] {
        assert_eq!(shown(&view, ix, cx), "", "line {ix} draws as an equation");
    }
    let s = EditorStyle::sample();
    let inside = styled_as("y = \\pi", None, layout::Show::Math { raw: false });
    assert!(inside.iter().all(|x| x.2.family == s.mono_family));
    assert!(
        inside
            .iter()
            .all(|x| x.2.style == gpui_kit::FontStyle::Italic)
    );
    let raw = styled_as("y = \\pi", None, layout::Show::Math { raw: true });
    assert!(raw.iter().all(|x| x.2.style == gpui_kit::FontStyle::Normal));
    let delim = styled_as("$$", None, layout::Show::Math { raw: false });
    assert!(delim.iter().all(|x| x.0 == s.muted));

    go_to(&view, 1, cx);
    assert_eq!(
        shown(&view, 1, cx),
        "$$\\alpha + \\beta$$",
        "the caret line shows the source"
    );
    assert_eq!(shown(&view, 3, cx), "", "the other block stays drawn");
}

fn go_to(view: &Entity<EditorView>, line: usize, cx: &mut VisualTestContext) {
    cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_line(line, cx)));
    draw(cx);
}

#[test]
fn a_callout_header_hides_its_tag_and_shows_the_label_in_bold() {
    use layout::Show;
    let s = EditorStyle::sample();
    let b = styled_as("> [!warning] Heads up", None, Show::Preview);
    assert_eq!(b.len(), "Heads up".len());
    assert!(
        b.iter()
            .all(|x| x.2.weight == s.strong_weight && x.0 == s.callout_warning)
    );

    let plain = styled_as("> [!note]", None, Show::Preview);
    assert_eq!(
        plain.len(),
        "Note".len(),
        "a header with no title shows its kind"
    );
    assert!(
        plain
            .iter()
            .all(|x| x.2.weight == s.strong_weight && x.0 == s.callout_note)
    );

    let on_caret = styled_as("> [!note] T", None, Show::Marks);
    assert_eq!(on_caret.len(), "> [!note] T".len());
    assert_eq!(
        on_caret[0].0, s.text,
        "the caret line shows a quote mark as typed"
    );

    let not_callout = styled_as("> [!other] T", None, Show::Preview);
    assert_eq!(not_callout.len(), "T".len() + "[!other] ".len());
}

#[gpui_kit::test]
fn a_callout_header_draws_a_bar_and_names_its_kind(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n> [!warning] Heads up\n> body\n> [!tip]");
    let head = laid_of(&view, 1, cx);
    assert_eq!(head.callout, Some(blocks::CalloutKind::Warning));
    assert!(head.quote);
    assert_eq!(shown(&view, 1, cx), "Heads up");
    assert_eq!(laid_of(&view, 2, cx).callout, None);
    assert_eq!(
        laid_of(&view, 3, cx).callout,
        Some(blocks::CalloutKind::Tip)
    );
    assert_eq!(shown(&view, 3, cx), "Tip");
}

#[test]
fn each_callout_kind_has_its_own_color_in_both_themes() {
    use blocks::CalloutKind::{Caution, Important, Note, Tip, Warning};
    use layout::Show;
    for s in [
        EditorStyle::sample(),
        EditorStyle::new(&Look::new(&Default::default(), true)),
    ] {
        let colors = [Note, Tip, Important, Warning, Caution].map(|k| s.callout_color(k));
        for (i, a) in colors.iter().enumerate() {
            assert_ne!(*a, gpui_kit::Hsla::default());
            assert_ne!(*a, s.text);
            assert_ne!(*a, s.muted);
            for b in &colors[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
    let s = EditorStyle::sample();
    for (tag, kind) in [
        ("note", Note),
        ("tip", Tip),
        ("important", Important),
        ("warning", Warning),
        ("caution", Caution),
    ] {
        let b = styled_as(&format!("> [!{tag}] T"), None, Show::Preview);
        assert!(b.iter().all(|x| x.0 == s.callout_color(kind)), "{tag}");
    }
}

#[gpui_kit::test]
fn the_box_of_a_quote_stays_off_a_callout(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "> plain\n> [!tip] T\n> body\n\nx");
    let spans = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = view.read(cx);
            let y = |ix: usize| view.frame.lines.iter().find(|l| l.ix == ix).unwrap().y;
            (view.quote_spans(), y(1), y(2))
        })
    };
    for caret in ["", "> plain\n> [!t"] {
        view.update(cx, |view, cx| view.go_to_byte(caret.len(), cx));
        let (spans, head, body) = spans(cx);
        assert_eq!(spans.len(), 1, "a callout has a bar and no box");
        assert!(spans[0].1 < head + (body - head) / 2.0);
    }
}

#[gpui_kit::test]
fn a_callout_body_bar_takes_the_color_of_its_header(cx: &mut TestAppContext) {
    let (view, cx) = open(
        cx,
        "x\n> [!tip] T\n> one\n> two\n\n> plain\n> [!caution]\n> body\n\n> [!bogus]\n> after",
    );
    let bar = |ix: usize, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .frame
                .lines
                .iter()
                .find(|l| l.ix == ix)
                .expect("line in view")
                .bar
        })
    };
    use blocks::CalloutKind::{Caution, Tip};
    assert_eq!(bar(0, cx), None);
    assert_eq!(bar(1, cx), Some(Tip));
    assert_eq!(bar(2, cx), Some(Tip));
    assert_eq!(bar(3, cx), Some(Tip));
    assert_eq!(
        bar(5, cx),
        None,
        "a plain quote after a gap keeps the muted bar"
    );
    assert_eq!(bar(6, cx), Some(Caution));
    assert_eq!(bar(7, cx), Some(Caution));
    assert_eq!(bar(9, cx), None, "an unknown kind is no callout");
    assert_eq!(bar(10, cx), None, "a blank line ended the run");
}

fn line_y(view: &Entity<EditorView>, ix: usize, cx: &mut VisualTestContext) -> Pixels {
    cx.update(|_, cx| {
        view.read(cx)
            .frame
            .lines
            .iter()
            .find(|l| l.ix == ix)
            .expect("line in view")
            .y
    })
}

#[gpui_kit::test]
fn an_image_embed_takes_room_under_its_line(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("pic.png"), b"png").unwrap();
    let (view, cx) = open(cx, "x\n![alt](pic.png)\n![gone](none.png)\nafter");
    let root = dir.path().to_path_buf();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_embed_context(Some(root), "n.md".into(), None);
            cx.notify();
        })
    });
    draw(cx);
    let embed = laid_of(&view, 1, cx);
    assert_eq!(embed.extra, px(EMBED_IMAGE_H + EMBED_GAP));
    assert_eq!(
        line_y(&view, 2, cx),
        line_y(&view, 1, cx) + embed.height(),
        "the next line starts under the image"
    );
    assert_eq!(
        laid_of(&view, 2, cx).extra,
        px(0.0),
        "a missing file draws no room"
    );
    for forgets in [false, true] {
        if forgets {
            view.update(cx, |v, cx| {
                v.forget_previews();
                cx.notify();
            });
            draw(cx);
        }
        let image = overlays(&view, cx).into_iter().find_map(|o| match o {
            Overlay::Embed {
                block: EmbedBlock::Image(p),
                ..
            } => Some(p),
            _ => None,
        });
        assert!(image.is_some_and(|p| p.ends_with("pic.png")));
    }

    go_to(&view, 1, cx);
    assert_eq!(
        laid_of(&view, 1, cx).extra,
        px(0.0),
        "the caret line shows its source only"
    );
}

#[gpui_kit::test]
fn a_note_embed_shows_its_first_lines_and_a_click_opens_the_note(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n![[Other]]\nafter");
    let log = events(&view, cx);
    let peek: PeekNote =
        Arc::new(|t| (t == "Other").then(|| "---\nk: 1\n---\n# Other\n\nl1\nl2".to_string()));
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_embed_context(None, "n.md".into(), Some(peek));
            cx.notify();
        })
    });
    draw(cx);
    let embed = laid_of(&view, 1, cx);
    assert_eq!(embed.extra, px(3.0 * EMBED_NOTE_ROW + EMBED_GAP));
    let (y, lines) = overlays(&view, cx)
        .into_iter()
        .find_map(|o| match o {
            Overlay::Embed {
                y,
                block: EmbedBlock::Note { lines, target },
            } => {
                assert_eq!(target, "Other");
                Some((y, lines))
            }
            _ => None,
        })
        .expect("a note overlay");
    assert_eq!(&lines[..], ["# Other", "l1", "l2"]);

    let o = cx.update(|_, cx| view.read(cx).frame.bounds.origin);
    press(
        cx,
        point(o.x + px(40.0), o.y + y + px(5.0)),
        Modifiers::default(),
        1,
    );
    assert!(log.borrow().contains(&EditorEvent::OpenLink {
        target: "Other".into(),
        split: false
    }));
}

#[gpui_kit::test]
fn a_board_embed_shows_a_miniature_and_a_click_opens_the_board(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n![[arch.rboard]]\n![[bad.rboard]]\nafter");
    let log = events(&view, cx);
    let json = r#"{"nodes":[{"id":"a","type":"text","text":"hi","x":0,"y":0,"w":100,"h":50}]}"#;
    let peek: PeekNote = std::sync::Arc::new(move |t| match t {
        "arch.rboard" => Some(json.to_string()),
        "bad.rboard" => Some("not json".to_string()),
        _ => None,
    });
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_embed_context(None, "n.md".into(), Some(peek));
            cx.notify();
        })
    });
    draw(cx);
    assert_eq!(
        laid_of(&view, 1, cx).extra,
        px(EMBED_BOARD_H + EMBED_GAP),
        "a board takes its miniature's room"
    );
    assert_eq!(
        laid_of(&view, 2, cx).extra,
        px(0.0),
        "a board that does not parse draws no room"
    );
    let (y, board) = overlays(&view, cx)
        .into_iter()
        .find_map(|o| match o {
            Overlay::Embed {
                y,
                block: EmbedBlock::Board { target, board },
            } => {
                assert_eq!(target, "arch.rboard");
                Some((y, board))
            }
            _ => None,
        })
        .expect("a board overlay");
    assert_eq!(board.nodes.len(), 1);

    let o = cx.update(|_, cx| view.read(cx).frame.bounds.origin);
    press(
        cx,
        point(o.x + px(40.0), o.y + y + px(5.0)),
        Modifiers::default(),
        1,
    );
    assert!(log.borrow().contains(&EditorEvent::OpenLink {
        target: "arch.rboard".into(),
        split: false
    }));
}

#[gpui_kit::test]
fn tab_cycles_completion_inside_gpui_kit_root(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::actions::bind_keys(cx);
    });
    let mut editor = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            EditorView::new(
                "",
                "h0".into(),
                EditorStyle::sample(),
                px(WIDTH),
                window,
                cx,
            )
        });
        editor = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let view = editor.expect("editor view");
    cx.update(|window, cx| {
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    draw(cx);
    cx.simulate_input("/");
    draw(cx);
    assert_eq!(
        cx.update(|_, cx| view.read(cx).completion.as_ref().map(|c| c.selected)),
        Some(0)
    );

    cx.simulate_keystrokes("tab");
    draw(cx);
    assert!(editor_focused(&view, cx), "Root::Tab must not steal focus");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).completion.as_ref().map(|c| c.selected)),
        Some(1)
    );

    cx.simulate_keystrokes("shift-tab");
    draw(cx);
    assert!(
        editor_focused(&view, cx),
        "Root::TabPrev must not steal focus"
    );
    assert_eq!(
        cx.update(|_, cx| view.read(cx).completion.as_ref().map(|c| c.selected)),
        Some(0)
    );

    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(text(&view, cx), "# ");
}

const SOURCE_NOTE: &str =
    "---\ntitle: T\n---\n# Head\n\ntext **b**\n\n$$\nx\n$$\n\n```rust\nlet a;\n```\n\n![[Other]]\n";

#[gpui_kit::test]
fn source_mode_shows_raw_marks_and_front_matter(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, SOURCE_NOTE);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            assert!(!v.source_mode());
            v.set_hide_front_matter(true);
            assert_eq!(v.first_visible_line(), 3);
            v.set_source_mode(true, cx);
            assert!(v.source_mode());
            assert_eq!(v.first_visible_line(), 0);
            assert_eq!(v.first_visible_byte(), 0);
            let show = |v: &mut EditorView, ix: usize| {
                let t = v.line_text(ix);
                let s = v.editor.buffer().line_to_byte(ix);
                v.show_of(ix, &t, s..s + t.len())
            };
            assert_eq!(show(v, 1), Show::Verbatim);
            assert_eq!(show(v, 3), Show::Marks);
            assert_eq!(show(v, 5), Show::Marks);
            assert_eq!(show(v, 8), Show::Math { raw: true });
            assert_eq!(show(v, 12), Show::Code(Some("rust".into())));
            assert_eq!(show(v, 15), Show::Marks);
            v.set_source_mode(false, cx);
            assert_eq!(v.first_visible_line(), 3);
            assert_eq!(show(v, 5), Show::Preview);
            assert_eq!(show(v, 8), Show::MathBlock(0));
            assert!(matches!(show(v, 9), Show::MathBlock(h) if h > 0));
        })
    });
}

fn image_clip(bytes: &[u8], format: gpui_kit::ImageFormat) -> ClipboardItem {
    ClipboardItem::new_image(&gpui_kit::Image::from_bytes(format, bytes.to_vec()))
}

#[gpui_kit::test]
fn pasting_an_image_emits_paste_image_and_text_still_pastes(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    cx.update(|_, cx| cx.write_to_clipboard(image_clip(&[1, 2, 3], gpui_kit::ImageFormat::Jpeg)));
    cx.simulate_keystrokes("secondary-v");
    cx.update(|_, cx| cx.write_to_clipboard(image_clip(&[9], gpui_kit::ImageFormat::Svg)));
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(
        *log.borrow(),
        vec![
            EditorEvent::PasteImage {
                bytes: vec![1, 2, 3],
                ext: "jpeg".into()
            },
            EditorEvent::PasteImage {
                bytes: vec![9],
                ext: "svg".into()
            },
        ]
    );
    assert_eq!(text(&view, cx), "");
    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("hi".into())));
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(text(&view, cx), "hi");
    assert_eq!(log.borrow().len(), 2);
}

#[gpui_kit::test]
fn pasting_copied_files_prefers_their_paths_over_the_file_name_text(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    let paths = gpui_kit::ExternalPaths([PathBuf::from("/tmp/a.png")].into_iter().collect());
    cx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![
                gpui_kit::ClipboardEntry::String(gpui_kit::ClipboardString::new("a.png".into())),
                gpui_kit::ClipboardEntry::ExternalPaths(paths.clone()),
            ],
        })
    });
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(
        *log.borrow(),
        vec![EditorEvent::DropFiles {
            paths: paths.paths().to_vec()
        }]
    );
    assert_eq!(text(&view, cx), "");
}

#[gpui_kit::test]
fn dropping_files_on_the_editor_emits_drop_files(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "body");
    let log = events(&view, cx);
    let at = spot(&view, 1, cx);
    let paths = gpui_kit::ExternalPaths(
        [PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b.pdf")]
            .into_iter()
            .collect(),
    );
    cx.simulate_event(gpui_kit::FileDropEvent::Entered {
        position: at,
        paths: paths.clone(),
    });
    cx.simulate_event(gpui_kit::FileDropEvent::Submit { position: at });
    assert_eq!(
        *log.borrow(),
        vec![EditorEvent::DropFiles {
            paths: paths.paths().to_vec()
        }]
    );
}

#[gpui_kit::test]
fn insert_puts_an_embed_at_the_caret_as_one_undo_step(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "ab");
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_selections(Selections::new(vec![Selection::new(1, 1)]), cx);
            v.insert("![[pic.png]]", cx);
        })
    });
    assert_eq!(text(&view, cx), "a![[pic.png]]b");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), "ab");
}

const SUBPATH_NOTE: &str = "intro\n\n# Top\n\nPara one ^blk-1\n\n## Sub Head\n\n- item ^it\n";

#[gpui_kit::test]
fn go_to_subpath_jumps_to_headings_and_blocks(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, SUBPATH_NOTE);
    let jump = |s: &str, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_subpath(s, cx)))
    };
    let line = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let v = view.read(cx);
            v.editor.buffer().byte_to_line(v.head())
        })
    };
    assert!(jump("#sub head", cx));
    assert_eq!(line(cx), 6);
    assert!(jump("Top", cx));
    assert_eq!(line(cx), 2);
    assert!(jump("#^blk-1", cx));
    assert_eq!(line(cx), 4);
    assert!(jump("^it", cx));
    assert_eq!(line(cx), 8);
    assert!(!jump("#Missing", cx));
    assert!(!jump("#^nope", cx));
    assert_eq!(line(cx), 8);
}

#[gpui_kit::test]
fn a_click_on_a_heading_or_block_link_keeps_the_subpath(cx: &mut TestAppContext) {
    let note = "[[Note#Heading|Alias]]\n[[Note#^id]]\n[[#Local]]\n[[^blk]]\n[[Note]]";
    let (view, cx) = open(cx, note);
    let log = events(&view, cx);
    for needle in ["Note#H", "Note#^", "#Local", "^blk", "Note]]"] {
        let at = note.find(needle).expect("needle") + 2;
        let p = spot(&view, at, cx);
        press(cx, p, crate::main_modifiers(), 1);
    }
    let targets: Vec<String> = log
        .borrow()
        .iter()
        .filter_map(|e| match e {
            EditorEvent::OpenLink { target, .. } => Some(target.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        targets,
        ["Note#Heading", "Note#^id", "#Local", "^blk", "Note"]
    );
}

fn peek_of(note: &'static str) -> PeekNote {
    Arc::new(move |t: &str| (t == "Other").then(|| note.to_string()))
}

#[gpui_kit::test]
fn wiki_completion_offers_headings_and_block_ids(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "# Alpha\n\n## Beta Two\n\npara ^p1\n\n");
    offer(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            let end = v.text().len();
            v.set_selections(Selections::new(vec![Selection::new(end, end)]), cx);
        })
    });
    cx.simulate_input("[[#");
    assert_eq!(labels(&view, cx), ["#Alpha", "#Beta Two"]);
    cx.simulate_input("be");
    assert_eq!(labels(&view, cx), ["#Beta Two"]);
    cx.simulate_keystrokes("enter");
    assert!(text(&view, cx).ends_with("[[#Beta Two]]"));

    cx.simulate_input("\n[[^");
    assert_eq!(labels(&view, cx), ["#^p1"]);
    cx.simulate_keystrokes("enter");
    assert!(text(&view, cx).ends_with("[[#^p1]]"));
    cx.simulate_input("\n[[#");
    assert_eq!(labels(&view, cx), ["#Alpha", "#Beta Two"]);
    cx.update(|_, cx| view.update(cx, |v, _| v.forget_previews()));
    assert!(labels(&view, cx).is_empty());
}

#[gpui_kit::test]
fn wiki_completion_reads_headings_of_another_note_through_peek(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    offer(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            v.set_embed_context(
                None,
                "x.md".into(),
                Some(peek_of("# One\n\n## Two\n\nline ^zz\n")),
            )
        })
    });
    cx.simulate_input("[[Other#");
    assert_eq!(labels(&view, cx), ["Other#One", "Other#Two"]);
    cx.simulate_input("tw");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "[[Other#Two]]");

    cx.simulate_input(" [[Other#^");
    assert_eq!(labels(&view, cx), ["Other#^zz"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "[[Other#Two]] [[Other#^zz]]");

    cx.simulate_input(" [[Nope#");
    assert!(labels(&view, cx).is_empty());
}

const MARGIN_TEXT: &str = "alpha\nbeta\ngamma\ndelta\nomega\n";

fn margin_mark(line: usize, end_line: usize, kind: MarginKind, id: Option<i64>) -> MarginMark {
    MarginMark {
        line,
        end_line,
        author: "agent:claude-code".into(),
        letters: "C".into(),
        kind,
        change_id: id,
    }
}

fn set_marks(view: &Entity<EditorView>, marks: Vec<MarginMark>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_margin_marks(marks, cx)));
    draw(cx);
}

fn marks_of(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<MarginMark> {
    cx.update(|_, cx| view.read(cx).margin_marks().to_vec())
}

#[gpui_kit::test]
fn set_margin_marks_stores_marks(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MARGIN_TEXT);
    assert!(marks_of(&view, cx).is_empty());
    let marks = vec![
        margin_mark(1, 1, MarginKind::Change, Some(7)),
        margin_mark(0, 0, MarginKind::Presence, None),
        margin_mark(2, 2, MarginKind::Held, None),
    ];
    set_marks(&view, marks.clone(), cx);
    assert_eq!(marks_of(&view, cx), marks);
    set_marks(&view, Vec::new(), cx);
    assert!(marks_of(&view, cx).is_empty());
}

#[gpui_kit::test]
fn editing_a_line_clears_only_the_change_marks_over_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MARGIN_TEXT);
    let other = margin_mark(3, 3, MarginKind::Change, Some(8));
    let ring = margin_mark(1, 1, MarginKind::Presence, None);
    let tick = margin_mark(1, 1, MarginKind::Held, None);
    set_marks(
        &view,
        vec![
            margin_mark(1, 1, MarginKind::Change, Some(7)),
            other.clone(),
            ring.clone(),
            tick.clone(),
        ],
        cx,
    );
    select(&view, 8, 8, cx);
    cx.simulate_input("x");
    assert_eq!(marks_of(&view, cx), [other, ring, tick]);
}

#[gpui_kit::test]
fn editing_the_last_line_of_a_multi_line_change_mark_clears_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MARGIN_TEXT);
    let keep = margin_mark(4, 4, MarginKind::Change, Some(2));
    set_marks(
        &view,
        vec![margin_mark(1, 2, MarginKind::Change, Some(1)), keep.clone()],
        cx,
    );
    // Line 2 starts at byte 11.
    select(&view, 13, 13, cx);
    cx.simulate_input("x");
    assert_eq!(marks_of(&view, cx), [keep]);
}

#[gpui_kit::test]
fn a_change_mark_survives_a_move_and_an_edit_elsewhere(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MARGIN_TEXT);
    let m = margin_mark(3, 3, MarginKind::Change, Some(5));
    set_marks(&view, vec![m.clone()], cx);
    select(&view, 2, 2, cx);
    cx.simulate_input("x");
    assert_eq!(marks_of(&view, cx), [m]);
}

#[test]
fn author_letters_maps_agents_to_one_capital() {
    assert_eq!(author_letters("agent:claude-code"), "C");
    assert_eq!(author_letters("agent:codex"), "X");
    assert_eq!(author_letters("agent:gemini"), "G");
    assert_eq!(author_letters("outside"), "O");
    assert_eq!(author_letters("Ray"), "R");
    assert_eq!(author_letters("agent:"), "A");
    assert_eq!(author_letters(""), "A");
    assert_eq!(author_letters("agent:9"), "A");
}

/// An editor with room at its left for the margin, and a panel over all of it.
struct Margined {
    editor: Entity<EditorView>,
    is_covered: bool,
}

impl Render for Margined {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let cover = self.is_covered.then(|| {
            let cover = div().absolute().inset_0();
            cover.occlude()
        });
        div()
            .relative()
            .size_full()
            .pl(px(40.0))
            .child(self.editor.clone())
            .children(cover)
    }
}

#[gpui_kit::test]
fn clicking_a_change_badge_emits_its_change_id(cx: &mut TestAppContext) {
    let (host, cx) = cx.add_window_view(|window, cx| {
        crate::actions::bind_keys(cx);
        let style = EditorStyle::sample();
        let editor =
            cx.new(|cx| EditorView::new(MARGIN_TEXT, "h0".into(), style, px(WIDTH), window, cx));
        Margined {
            editor,
            is_covered: false,
        }
    });
    let view = cx.update(|_, cx| host.read(cx).editor.clone());
    let log = events(&view, cx);
    set_marks(
        &view,
        vec![
            margin_mark(1, 2, MarginKind::Change, Some(7)),
            margin_mark(4, 4, MarginKind::Presence, None),
        ],
        cx,
    );
    let badges = cx.update(|_, cx| view.read(cx).margin_badges());
    assert_eq!(badges.len(), 1, "only a change mark has a badge");
    let (b, id) = badges[0];
    assert_eq!(id, 7);
    press(cx, b.center(), Modifiers::default(), 1);
    let clicked = [EditorEvent::ClickMarginMark { change_id: 7 }];
    assert_eq!(*log.borrow(), clicked);
    assert_eq!(head(&view, cx), 0, "the click did not move the caret");

    cx.update(|_, cx| {
        host.update(cx, |host, cx| {
            host.is_covered = true;
            cx.notify();
        })
    });
    draw(cx);
    press(cx, b.center(), Modifiers::default(), 1);
    assert_eq!(
        *log.borrow(),
        clicked,
        "a panel over the note takes the click"
    );
}

#[gpui_kit::test]
fn a_press_off_the_badge_emits_no_margin_event(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MARGIN_TEXT);
    let log = events(&view, cx);
    set_marks(
        &view,
        vec![margin_mark(1, 1, MarginKind::Change, Some(7))],
        cx,
    );
    let at = spot(&view, 12, cx);
    press(cx, at, Modifiers::default(), 1);
    assert!(
        !log.borrow()
            .iter()
            .any(|e| matches!(e, EditorEvent::ClickMarginMark { .. }))
    );
}

const MERMAID_NOTE: &str = "x\n```mermaid\nflowchart TD\n  A[Start] --> B[End]\n```\ny";

fn custom_blocks(
    view: &Entity<EditorView>,
    cx: &mut VisualTestContext,
) -> Vec<(Pixels, RenderedBlock, usize)> {
    overlays(view, cx)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::CustomBlock {
                y,
                block,
                fence_start,
            } => Some((y, block, fence_start)),
            _ => None,
        })
        .collect()
}

fn provide_notes(
    view: &Entity<EditorView>,
    notes: Vec<rnote_core::QueryNote>,
    rev: u64,
    cx: &mut VisualTestContext,
) {
    let notes: QueryNotes = Arc::new(notes.into_iter().map(Arc::new).collect());
    let provider: QueryProvider = Rc::new(move || QueryData {
        rev,
        notes: notes.clone(),
        reading: false,
    });
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_query_provider(Some(provider));
            cx.notify();
        })
    });
    draw(cx);
}

fn query_note(path: &str, status: &str) -> rnote_core::QueryNote {
    rnote_core::QueryNote {
        path: path.into(),
        title: path.trim_end_matches(".md").into(),
        props: vec![("status".into(), status.into())],
        tags: vec![],
        ..Default::default()
    }
}

#[gpui_kit::test]
fn a_mermaid_fence_off_the_caret_draws_its_diagram_under_the_closing_fence(
    cx: &mut TestAppContext,
) {
    let (view, cx) = open(cx, MERMAID_NOTE);
    let blocks = custom_blocks(&view, cx);
    assert_eq!(blocks.len(), 1);
    let (y, block, fence_start) = &blocks[0];
    let RenderedBlock::Mermaid(layout) = block else {
        panic!("a diagram, got {block:?}");
    };
    assert_eq!(layout.nodes.len(), 2);
    assert_eq!(*fence_start, 1);
    let close = laid_of(&view, 4, cx);
    let want = custom_blocks::rendered_height(block, 88) + EMBED_GAP;
    assert_eq!(close.extra, px(want));
    assert_eq!(
        laid_of(&view, 3, cx).extra,
        px(0.0),
        "only the closing fence"
    );
    let line_y = cx.update(|_, cx| {
        view.read(cx)
            .frame
            .lines
            .iter()
            .find(|l| l.ix == 4)
            .map(|l| l.y)
            .unwrap()
    });
    assert_eq!(*y, line_y + close.height() - close.extra);
}

#[gpui_kit::test]
fn the_caret_in_a_custom_fence_shows_its_source_with_no_room_reserved(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MERMAID_NOTE);
    let below = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.read(cx)
                .frame
                .lines
                .iter()
                .find(|l| l.ix == 5)
                .map(|l| l.y)
                .unwrap()
        })
    };
    let with_block = below(cx);
    let inside = MERMAID_NOTE.find("A[Start]").unwrap();
    select(&view, inside, inside, cx);
    draw(cx);
    assert!(custom_blocks(&view, cx).is_empty());
    assert_eq!(laid_of(&view, 4, cx).extra, px(0.0));
    assert!(below(cx) < with_block, "the text under the fence moves up");

    let end = MERMAID_NOTE.find("```\ny").unwrap() + 3;
    select(&view, end, end, cx);
    draw(cx);
    assert!(
        custom_blocks(&view, cx).is_empty(),
        "a caret at the fence end"
    );

    select(&view, 0, 0, cx);
    draw(cx);
    assert_eq!(custom_blocks(&view, cx).len(), 1);
    assert_eq!(below(cx), with_block, "no jump after the caret leaves");

    select(&view, 0, inside, cx);
    draw(cx);
    assert!(
        custom_blocks(&view, cx).is_empty(),
        "a selection into the fence"
    );
}

#[gpui_kit::test]
fn a_rendered_custom_block_hides_its_fence_until_the_caret_enters_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MERMAID_NOTE);
    let show = |ix: usize, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |v, _| {
                let t = v.line_text(ix);
                let s = v.editor.buffer().line_to_byte(ix);
                v.show_of(ix, &t, s..s + t.len())
            })
        })
    };
    let line_y = |ix: usize, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let lines = &view.read(cx).frame.lines;
            lines.iter().find(|l| l.ix == ix).map(|l| l.y).unwrap()
        })
    };
    for ix in 1..4 {
        assert_eq!(show(ix, cx), Show::CustomBlock(0), "line {ix}");
        assert_eq!(laid_of(&view, ix, cx).height(), px(0.0), "line {ix}");
    }
    assert!(matches!(show(4, cx), Show::CustomBlock(h) if h > 0));
    let (y, ..) = custom_blocks(&view, cx).remove(0);
    assert!(
        (y - line_y(1, cx)).abs() < px(0.01),
        "the block takes the place of the fence"
    );
    let tags = |cx: &mut VisualTestContext| {
        let all = overlays(&view, cx);
        all.iter()
            .filter(|o| matches!(o, Overlay::Code { .. }))
            .count()
    };
    assert_eq!(tags(cx), 0, "no code tag over the block");

    let inside = MERMAID_NOTE.find("A[Start]").unwrap();
    select(&view, inside, inside, cx);
    draw(cx);
    for ix in 1..5 {
        assert_eq!(
            show(ix, cx),
            Show::Code(Some("mermaid".into())),
            "line {ix}"
        );
        assert!(laid_of(&view, ix, cx).height() > px(0.0), "line {ix}");
    }
}

#[gpui_kit::test]
fn source_mode_draws_no_custom_block(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MERMAID_NOTE);
    assert_eq!(custom_blocks(&view, cx).len(), 1);
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_source_mode(true, cx)));
    draw(cx);
    assert!(custom_blocks(&view, cx).is_empty());
    assert_eq!(laid_of(&view, 4, cx).extra, px(0.0));
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_source_mode(false, cx)));
    draw(cx);
    assert_eq!(custom_blocks(&view, cx).len(), 1);
}

#[gpui_kit::test]
fn a_fence_of_another_language_or_with_no_close_draws_no_block(cx: &mut TestAppContext) {
    let (view, cx) = open(
        cx,
        "x\n```rust\nfn a() {}\n```\ny\n```mermaid\nflowchart TD\n  A --> B",
    );
    assert!(custom_blocks(&view, cx).is_empty());
}

#[gpui_kit::test]
fn a_bad_diagram_draws_an_error_line(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n```mermaid\nnot a diagram\n```\ny");
    let blocks = custom_blocks(&view, cx);
    assert!(matches!(blocks[0].1, RenderedBlock::Error(_)));
    assert_eq!(laid_of(&view, 3, cx).extra, px(36.0 + EMBED_GAP));
}

#[gpui_kit::test]
fn a_typst_fence_draws_a_clean_preview(cx: &mut TestAppContext) {
    let (view, cx) = open(
        cx,
        "x\n```typst\n#set page(width: 8cm)\n= Hi\nA $\\pi$ b\n```\ny",
    );
    let blocks = custom_blocks(&view, cx);
    let RenderedBlock::Typst {
        preview_lines,
        hint,
        ..
    } = &blocks[0].1
    else {
        panic!("a preview");
    };
    assert_eq!(preview_lines, &["Hi", "A \u{3c0} b"]);
    assert!(hint.is_some());
}

#[gpui_kit::test]
fn a_query_fence_lists_the_vault_notes_and_a_row_click_opens_the_note(cx: &mut TestAppContext) {
    let (view, cx) = open(
        cx,
        "x\n```query\nprop:status=open\ncolumns: title, status\n```\ny",
    );
    let log = events(&view, cx);
    let notes = vec![query_note("Work/A.md", "open"), query_note("B.md", "done")];
    provide_notes(&view, notes, 1, cx);
    let (y, block, _) = custom_blocks(&view, cx).remove(0);
    let RenderedBlock::Table { columns, rows, .. } = &block else {
        panic!("a table");
    };
    assert_eq!(columns, &["title", "status"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].cells, ["Work/A", "open"]);

    let o = cx.update(|_, cx| view.read(cx).frame.bounds.origin);
    let row = point(o.x + px(40.0), o.y + y + px(HEAD_ROW + 4.0));
    press(cx, row, Modifiers::default(), 1);
    assert!(log.borrow().contains(&EditorEvent::OpenLink {
        target: "Work/A.md".into(),
        split: false
    }));
    log.borrow_mut().clear();
    press(cx, row, crate::main_modifiers(), 1);
    assert!(log.borrow().contains(&EditorEvent::OpenLink {
        target: "Work/A.md".into(),
        split: true
    }));
}

const HEAD_ROW: f32 = 26.0;

#[gpui_kit::test]
fn a_query_fence_with_no_match_draws_an_empty_table_and_follows_the_vault_rev(
    cx: &mut TestAppContext,
) {
    let (view, cx) = open(cx, "x\n```base\nprop:status=open\n```\ny");
    let first = |cx: &mut VisualTestContext| match custom_blocks(&view, cx).remove(0).1 {
        RenderedBlock::Table { rows, .. } => rows.len(),
        other => panic!("a table, got {other:?}"),
    };
    assert_eq!(first(cx), 0, "no provider, no notes");
    provide_notes(&view, vec![query_note("A.md", "open")], 1, cx);
    assert_eq!(first(cx), 1);
    provide_notes(
        &view,
        vec![query_note("A.md", "open"), query_note("C.md", "open")],
        2,
        cx,
    );
    assert_eq!(first(cx), 2, "a new vault rev renders the block again");
}

#[gpui_kit::test]
fn a_click_on_a_diagram_puts_the_caret_in_its_source(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MERMAID_NOTE);
    let (y, ..) = custom_blocks(&view, cx).remove(0);
    let o = cx.update(|_, cx| view.read(cx).frame.bounds.origin);
    press(
        cx,
        point(o.x + px(40.0), o.y + y + px(20.0)),
        Modifiers::default(),
        1,
    );
    draw(cx);
    assert_eq!(line_of(&view, cx), 2, "the first source line");
    assert!(custom_blocks(&view, cx).is_empty());
}

#[gpui_kit::test]
fn a_click_on_a_rendered_block_in_an_unfocused_editor_focuses_it_and_reveals_the_fence(
    cx: &mut TestAppContext,
) {
    let notes = [
        ("a diagram", MERMAID_NOTE),
        ("a typst preview", "x\n```typst\n= Title\nbody\n```\ny"),
        ("an error", "x\n```mermaid\nnonsense\n```\ny"),
    ];
    for (what, note) in notes {
        let (view, cx) = open(cx, note);
        cx.update(|window, cx| window.blur(cx));
        draw(cx);
        assert!(!editor_focused(&view, cx), "{what}: starts unfocused");
        let (y, ..) = custom_blocks(&view, cx).remove(0);
        let o = cx.update(|_, cx| view.read(cx).frame.bounds.origin);
        press(
            cx,
            point(o.x + px(40.0), o.y + y + px(10.0)),
            Modifiers::default(),
            1,
        );
        draw(cx);
        assert!(editor_focused(&view, cx), "{what}: the click focuses");
        assert_eq!(line_of(&view, cx), 2, "{what}: the caret enters the fence");
        assert!(
            custom_blocks(&view, cx).is_empty(),
            "{what}: the fence shows"
        );
    }
}

fn line_of(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| {
        let v = view.read(cx);
        v.editor.buffer().byte_to_line(v.head())
    })
}

const MATH_NOTE: &str = "x\n$$\n\\frac{a}{b} + \\sqrt{x}\n$$\ny";

/// The room a rendered block of `latex` reserves in the default style.
fn math_room(latex: &str) -> Pixels {
    let size = EditorStyle::sample().body_size.as_f32();
    px(math_render::math_block_height(&rnote_core::parse_math(latex), size).ceil())
}

#[gpui_kit::test]
fn a_math_block_off_the_caret_draws_the_equation_in_place_of_its_source(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MATH_NOTE);
    let block = cx.debug_bounds("math-block").expect("a rendered equation");
    let want = math_room("\\frac{a}{b} + \\sqrt{x}");
    assert_eq!(block.size.height, want);
    for ix in [1, 2] {
        assert_eq!(laid_of(&view, ix, cx).height(), px(0.0), "line {ix} hides");
    }
    let last = laid_of(&view, 3, cx);
    assert_eq!((last.height(), shown(&view, 3, cx).as_str()), (want, ""));
}

#[gpui_kit::test]
fn the_caret_or_source_mode_shows_the_latex_of_a_math_block(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MATH_NOTE);
    let source = ["$$", "\\frac{a}{b} + \\sqrt{x}", "$$"];
    let shows_source = |cx: &mut VisualTestContext| {
        assert!(cx.debug_bounds("math-block").is_none());
        for ix in 1..4 {
            assert_eq!(shown(&view, ix, cx), source[ix - 1]);
            assert!(laid_of(&view, ix, cx).height() > px(0.0));
        }
    };
    for line in [1, 2, 3] {
        go_to(&view, line, cx);
        shows_source(cx);
    }
    go_to(&view, 0, cx);
    assert!(cx.debug_bounds("math-block").is_some());
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_source_mode(true, cx)));
    draw(cx);
    shows_source(cx);
}

#[gpui_kit::test]
fn arrow_keys_walk_into_a_math_block_and_out_of_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MATH_NOTE);
    for want in [1, 2, 3, 4] {
        cx.simulate_keystrokes("down");
        draw(cx);
        assert_eq!(line_of(&view, cx), want);
        assert_eq!(cx.debug_bounds("math-block").is_some(), want == 4);
    }
}

#[gpui_kit::test]
fn a_click_on_an_equation_puts_the_caret_in_its_latex(cx: &mut TestAppContext) {
    let notes = [
        ("a fenced block", MATH_NOTE, MATH_NOTE.find("\\frac")),
        ("a single line", "x\n  $$a+b$$\ny", Some("x\n  $$".len())),
    ];
    for (what, note, caret) in notes {
        let (view, cx) = open(cx, note);
        cx.update(|window, cx| window.blur(cx));
        draw(cx);
        let block = cx.debug_bounds("math-block").expect(what);
        press(cx, block.center(), Modifiers::default(), 1);
        draw(cx);
        assert!(editor_focused(&view, cx), "{what}: the click focuses");
        assert_eq!(Some(head(&view, cx)), caret, "{what}");
        assert!(cx.debug_bounds("math-block").is_none(), "{what}: source");
    }
}

#[gpui_kit::test]
fn a_math_block_with_nothing_to_draw_keeps_its_source(cx: &mut TestAppContext) {
    for note in ["x\n$$\n\n$$\ny", "x\n$$\n  \n$$\ny", "x\n$$\nz\ny"] {
        let (view, cx) = open(cx, note);
        assert!(cx.debug_bounds("math-block").is_none(), "{note:?}");
        assert_eq!(shown(&view, 1, cx), "$$", "{note:?}");
    }
}

#[gpui_kit::test]
fn every_equation_draws_at_its_estimated_height(cx: &mut TestAppContext) {
    let deep = "\\frac{1}{".repeat(20) + "x" + &"}".repeat(20);
    let sources = [
        "x",
        "-x_i^2 + \\mathbb{R} \\le \\mathbf{y} \\quad \\mathtt{z} \\! q'",
        "\\frac{\\frac{a}{b}}{\\sqrt[3]{x^{\\frac{1}{2}}}} + \\binom{n}{k}",
        "\\sum_{i=1}^{n} i^2 = \\int_0^\\infty e^{-x} \\, dx + \\lim_{x \\to 0} \\sin x",
        "\\left( \\begin{matrix} 1 & 0 \\\\ 0 & \\frac{1}{2} \\end{matrix} \\right)",
        "\\begin{bmatrix} a \\\\ b \\end{bmatrix} \\begin{Bmatrix} c \\end{Bmatrix} \
         \\begin{vmatrix} d \\\\ e \\end{vmatrix} \\begin{Vmatrix} f \\\\ g \\end{Vmatrix}",
        "f(x) = \\begin{cases} 1 & x > 0 \\\\ 0 & \\text{else} \\end{cases}",
        "\\begin{aligned} a &= b \\\\ c + d &= e \\end{aligned}",
        "\\hat{x} \\bar{y} \\vec{v} \\tilde{n} \\dot{a} \\ddot{a} \\overline{AB} \\underline{CD}",
        "\\left\\langle \\frac{a}{b} \\right\\rangle \\left\\lfloor \\frac{c}{d} \\right\\rceil",
        "\\left. \\frac{df}{dx} \\right|_{0} \\unknown { } \\frac{}{}",
        deep.as_str(),
    ];
    for source in sources {
        let (_, cx) = open(cx, &format!("x\n$$\n{source}\n$$\ny"));
        let room = math_room(source);
        let block = cx.debug_bounds("math-block").expect(source);
        assert_eq!(block.size.height, room, "{source}");
        let eq = cx.debug_bounds("math-equation").expect(source);
        let want = room - px(2.0 * math_render::MATH_PAD);
        assert_eq!(eq.size.height, want, "{source}: drawn and estimated");
    }
}

#[gpui_kit::test]
fn a_wide_equation_starts_at_the_left_so_it_can_scroll(cx: &mut TestAppContext) {
    let wide = "a + ".repeat(80);
    let (_, cx) = open(cx, &format!("x\n$$\n{wide}\n$$\ny"));
    let block = cx.debug_bounds("math-block").expect("a block");
    let eq = cx.debug_bounds("math-equation").expect("an equation");
    assert!(eq.size.width > block.size.width);
    assert_eq!(eq.origin.x, block.origin.x);

    let (_, cx) = open(cx, "x\n$$\na\n$$\ny");
    let block = cx.debug_bounds("math-block").expect("a block");
    let eq = cx.debug_bounds("math-equation").expect("an equation");
    assert!(
        (eq.center().x - block.center().x).abs() <= px(1.0),
        "centered"
    );
}

#[gpui_kit::test]
fn a_change_mark_on_a_hidden_math_line_spans_the_drawn_equation(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, MATH_NOTE);
    set_marks(
        &view,
        vec![margin_mark(2, 2, MarginKind::Change, Some(1))],
        cx,
    );
    let block = cx.debug_bounds("math-block").expect("a block");
    let bar = cx.update(|_, cx| view.read(cx).margin_shapes()[0].mark);
    assert_eq!(bar.size.height, block.size.height);
}

#[gpui_kit::test]
fn a_config_fence_draws_its_output_until_the_caret_enters_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "x\n```summary\nnotes\n```\ny");
    assert!(custom_blocks(&view, cx).is_empty(), "no config, plain code");
    let log = events(&view, cx);
    let (send, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let scripts = Scripts::new(send);
    let store = scripts.clone();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_block_config(BlockConfig {
                config_ts: Some(scripts),
                config_blocks: ["summary".to_string()].into(),
                config_rev: 1,
                canvases: None,
            });
            cx.notify();
        })
    });
    draw(cx);
    let (_, block, _) = custom_blocks(&view, cx).remove(0);
    assert!(matches!(block, RenderedBlock::Loading), "{block:?}");
    draw(cx);
    let request = requests.try_recv().expect("one request");
    assert_eq!(
        (request.lang.as_str(), request.source.as_str()),
        ("summary", "notes")
    );
    assert!(requests.try_recv().is_err(), "a redraw asks no more");
    store.finish(
        request.key,
        Ok(rnote_core::CustomBlockOutput::Table {
            columns: vec!["notes".into()],
            rows: vec![vec!["Work/A".into()]],
            links: vec![Some("Work/A.md".into())],
        }),
    );
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    draw(cx);
    let (y, block, _) = custom_blocks(&view, cx).remove(0);
    let RenderedBlock::Script(output) = &block else {
        panic!("a script block, got {block:?}");
    };
    assert_eq!(
        **output,
        rnote_core::CustomBlockOutput::Table {
            columns: vec!["notes".into()],
            rows: vec![vec!["Work/A".into()]],
            links: vec![Some("Work/A.md".into())],
        }
    );

    let o = cx.update(|_, cx| view.read(cx).frame.bounds.origin);
    let row = point(o.x + px(40.0), o.y + y + px(HEAD_ROW + 4.0));
    press(cx, row, Modifiers::default(), 1);
    assert!(log.borrow().contains(&EditorEvent::OpenLink {
        target: "Work/A.md".into(),
        split: false
    }));

    let head = point(o.x + px(40.0), o.y + y + px(HEAD_ROW / 2.0));
    press(cx, head, Modifiers::default(), 1);
    draw(cx);
    assert_eq!(line_of(&view, cx), 2, "a click off the rows edits");
    assert!(custom_blocks(&view, cx).is_empty(), "the source shows");
}

fn paper(key: &str, title: &str, authors: &[&str], year: &str) -> rnote_core::Paper {
    rnote_core::Paper {
        key: key.into(),
        title: title.into(),
        authors: authors.iter().map(|a| a.to_string()).collect(),
        year: year.into(),
        ..Default::default()
    }
}

fn with_papers(view: &Entity<EditorView>, cx: &mut VisualTestContext) {
    let papers = [
        paper("li2024", "Bursty writes", &["Bo Li", "Ada Smith"], "2024"),
        paper("smith2020", "Old caches", &["Smith, Ada"], "2020"),
        paper("zed", "", &[], ""),
        paper("a--b", "Dashes", &["Cy Poe"], "1999"),
    ];
    let items = papers::paper_items(papers.iter());
    cx.update(|_, cx| view.update(cx, |v, _| v.set_papers(items)));
}

fn popup(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<(String, String)> {
    cx.update(|_, cx| {
        view.read(cx).completion.as_ref().map_or(Vec::new(), |c| {
            c.items
                .iter()
                .map(|i| (i.label.clone(), i.detail.clone().unwrap_or_default()))
                .collect()
        })
    })
}

#[gpui_kit::test]
fn a_citation_popup_ranks_a_key_prefix_first(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    with_papers(&view, cx);
    cx.simulate_input("@smi");
    draw(cx);
    let row = |l: &str, d: &str| (l.to_string(), d.to_string());
    assert_eq!(
        popup(&view, cx),
        [
            row("Old caches", "Smith, 2020, smith2020"),
            row("Bursty writes", "Li et al., 2024, li2024"),
        ]
    );
    cx.simulate_keystrokes("backspace backspace backspace");
    cx.simulate_input("BURS");
    draw(cx);
    assert_eq!(popup(&view, cx).len(), 1, "a title word, without case");
    cx.simulate_keystrokes("backspace backspace backspace backspace");
    cx.simulate_input("ze");
    draw(cx);
    assert_eq!(popup(&view, cx), [row("zed", "zed")]);
}

#[gpui_kit::test]
fn with_no_papers_an_at_opens_no_popup(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    cx.simulate_input("@a");
    draw(cx);
    assert!(popup(&view, cx).is_empty());
}

#[gpui_kit::test]
fn a_taken_citation_gets_brackets_only_outside_a_group(cx: &mut TestAppContext) {
    for (start, typed, want, caret) in [
        ("", "@smi", "[@smith2020]", "[@smith2020".len()),
        (
            "",
            "see -@smi",
            "see [-@smith2020]",
            "see [-@smith2020".len(),
        ),
        ("", "[@smi", "[@smith2020]", "[@smith2020".len()),
        (
            "",
            "[see -@smi",
            "[see -@smith2020]",
            "[see -@smith2020".len(),
        ),
        ("", "@a--", "[@{a--b}]", "[@{a--b}".len()),
        (
            "[@zed; ",
            "@smi",
            "[@zed; @smith2020",
            "[@zed; @smith2020".len(),
        ),
        ("]", "@smi", "[@smith2020]", "[@smith2020".len()),
    ] {
        let (view, cx) = open(cx, start);
        with_papers(&view, cx);
        if start == "[@zed; " {
            cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_byte(start.len(), cx)));
        }
        cx.simulate_input(typed);
        draw(cx);
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert_eq!(text(&view, cx), want, "{start:?} then {typed:?}");
        assert_eq!(head(&view, cx), caret, "{start:?} then {typed:?}");
    }
}

#[gpui_kit::test]
fn a_cmd_click_on_a_citation_asks_to_open_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "\n[@smith2020]");
    let log = events(&view, cx);
    let at = cx.update(|_, cx| view.read(cx).caret_bounds("\nsmi".len()).unwrap());
    let mods = crate::main_modifiers();
    press(cx, point(at.origin.x + px(1.0), at.center().y), mods, 1);
    assert!(log.borrow().contains(&EditorEvent::OpenCitation {
        key: "smith2020".into(),
        split: false,
    }));
}

#[gpui_kit::test]
fn a_changed_pdf_crop_keeps_the_old_image_until_the_new_one_is_ready(cx: &mut TestAppContext) {
    use super::pdf_embed::{Figure, figure_of};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("doc.pdf");
    std::fs::write(&file, crate::pdf_view::testing::sample_pdf()).unwrap();
    let mut found = HighlightEmbed {
        pdf: "doc.pdf".into(),
        file,
        modified: None,
        highlight: crate::workspace::wiring_tests::highlight("hl-a", 1, "area"),
    };
    cx.executor().allow_parking();
    let (view, cx) = open(cx, "");
    view.update(cx, |e, _| {
        e.set_pdf_embeds(Some((PdfService::new(), Rc::new(|_| None))), (0, 0))
    });
    let figure = |found: &HighlightEmbed, cx: &mut VisualTestContext| {
        cx.update(|_, cx| figure_of(&view, found, cx)).unwrap()
    };
    assert!(matches!(figure(&found, cx), Figure::Loading));
    cx.run_until_parked();
    let Figure::Shown(first) = figure(&found, cx) else {
        panic!("first image")
    };
    found.highlight.page = 2;
    assert!(matches!(figure(&found, cx), Figure::Shown(pic) if Arc::ptr_eq(&pic, &first)));
    cx.run_until_parked();
    assert!(matches!(figure(&found, cx), Figure::Shown(pic) if !Arc::ptr_eq(&pic, &first)));
}

#[gpui_kit::test]
fn a_click_on_a_highlight_row_asks_to_open_the_pdf_there(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "\n```highlights\n```\n");
    let (send, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let handle = highlights::Highlights::new(send);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_highlights(handle.clone(), 0);
            cx.notify();
        })
    });
    draw(cx);
    let found = highlights::HighlightsData::Found {
        pdf: "papers/k.pdf".into(),
        list: rnote_pdf::parse_highlights(
            r#"{"version":1,"highlights":[{"id":"hl-1","page":3,"kind":"text","color":"red","rects":[[0.1,0.1,0.2,0.1]],"quote":"q"}]}"#,
        ),
    };
    assert!(handle.finish(&requests.try_recv().unwrap(), found));
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    draw(cx);
    let log = events(&view, cx);
    let row = cx.debug_bounds("highlight-row-0").expect("a row is drawn");
    press(cx, row.center(), Modifiers::default(), 1);
    assert!(log.borrow().contains(&EditorEvent::OpenLink {
        target: "papers/k.pdf#hl-1".into(),
        split: false,
    }));
}

/// An editor in the app's root with its keys bound, so a field takes Tab and Return.
fn open_in_root<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<EditorView>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::actions::bind_keys(cx);
    });
    let mut editor = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let style = EditorStyle::sample();
        let view = cx.new(|cx| EditorView::new(text, "h0".into(), style, px(WIDTH), window, cx));
        editor = Some(view.clone());
        // A window that is not active tells nothing of a lost focus.
        window.activate_window();
        gpui_kit::component::Root::new(view, window, cx)
    });
    draw(cx);
    (editor.expect("editor view"), cx)
}

fn click_on(selector: &'static str, mods: Modifiers, cx: &mut VisualTestContext) {
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no {selector}"));
    press(cx, at.center(), mods, 1);
    draw(cx);
}

fn set_cell(path: &str, column: &str, was: &str, typed: &str) -> EditorEvent {
    EditorEvent::SetCell {
        path: path.into(),
        column: column.into(),
        was: was.into(),
        typed: typed.into(),
    }
}

fn row_paths(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> Vec<String> {
    let rows = cx.update(|_, cx| view.read(cx).query_table_in_view());
    rows.unwrap_or_default().into_iter().map(|r| r.0).collect()
}

#[gpui_kit::test]
fn a_click_on_a_column_head_writes_the_sort_line_as_one_undo_step(cx: &mut TestAppContext) {
    let src = "x\n```query\ncolumns: title, status\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let notes = vec![query_note("A.md", "done"), query_note("B.md", "todo")];
    provide_notes(&view, notes, 1, cx);
    click_on("block-head-1", Modifiers::default(), cx);
    assert_eq!(
        text(&view, cx),
        "x\n```query\ncolumns: title, status\nsort: status\n```\ny"
    );
    assert_eq!(row_paths(&view, cx), ["B.md", "A.md"], "todo before done");
    click_on("block-head-1", Modifiers::default(), cx);
    assert!(text(&view, cx).contains("\nsort: status desc\n```"));
    assert_eq!(row_paths(&view, cx), ["A.md", "B.md"]);
    cx.update(|window, cx| {
        let f = view.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    cx.simulate_keystrokes("secondary-z");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&view, cx), src);
}

#[gpui_kit::test]
fn a_sort_works_on_an_empty_query_and_keeps_the_fence(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\n```\ny");
    provide_notes(&view, vec![query_note("A.md", "done")], 1, cx);
    click_on("block-head-0", Modifiers::default(), cx);
    assert_eq!(text(&view, cx), "x\n```query\nsort: title desc\n```\ny");
}

#[gpui_kit::test]
fn a_property_cell_edits_in_place_and_tab_goes_to_the_next_one(cx: &mut TestAppContext) {
    let src = "x\n```query\ncolumns: title, status, effort\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let log = events(&view, cx);
    let notes = vec![query_note("A.md", "todo"), query_note("B.md", "done")];
    provide_notes(&view, notes, 1, cx);
    let taken = || std::mem::take(&mut *log.borrow_mut());

    click_on("block-cell-0-1", Modifiers::default(), cx);
    assert_eq!(text(&view, cx), src, "the source stays hidden");
    cx.simulate_input("doing");
    cx.simulate_keystrokes("tab");
    draw(cx);
    assert_eq!(taken(), [set_cell("A.md", "status", "todo", "doing")]);
    cx.simulate_input("2h");
    cx.simulate_keystrokes("tab");
    draw(cx);
    assert_eq!(taken(), [set_cell("A.md", "effort", "", "2h")]);
    cx.simulate_keystrokes("shift-tab shift-tab tab tab");
    draw(cx);
    assert_eq!(taken(), [], "a cell with the same text writes nothing");
    cx.simulate_input("open");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(taken(), [set_cell("B.md", "status", "done", "open")]);
    assert!(editor_focused(&view, cx));

    click_on("block-cell-1-1", Modifiers::default(), cx);
    cx.simulate_input("lost");
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert_eq!(taken(), [], "Escape drops the text");
    click_on("block-cell-1-1", Modifiers::default(), cx);
    cx.simulate_input("kept");
    click_on("block-cell-0-1", Modifiers::default(), cx);
    assert_eq!(taken(), [set_cell("B.md", "status", "done", "kept")]);
    assert_eq!(text(&view, cx), src);
}

#[gpui_kit::test]
fn a_click_in_the_text_writes_the_open_cell(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\ncolumns: title, status\n```\ny");
    let log = events(&view, cx);
    provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx);
    click_on("block-cell-0-1", Modifiers::default(), cx);
    cx.simulate_input("done");
    let at = spot(&view, 0, cx);
    press(cx, at, Modifiers::default(), 1);
    draw(cx);
    assert_eq!(*log.borrow(), [set_cell("A.md", "status", "todo", "done")]);
}

#[gpui_kit::test]
fn a_true_or_false_cell_toggles_and_cmd_click_opens_the_note(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\ncolumns: title, status\n```\ny");
    let log = events(&view, cx);
    provide_notes(&view, vec![query_note("A.md", "true")], 1, cx);
    click_on("block-cell-0-1", Modifiers::default(), cx);
    click_on("block-cell-0-1", crate::main_modifiers(), cx);
    let open = |split| EditorEvent::OpenLink {
        target: "A.md".into(),
        split,
    };
    click_on("block-cell-0-0", Modifiers::default(), cx);
    assert_eq!(
        *log.borrow(),
        [
            set_cell("A.md", "status", "true", "false"),
            open(true),
            open(false)
        ]
    );
}

fn many_notes(n: usize) -> Vec<rnote_core::QueryNote> {
    let notes = (0..n).map(|i| query_note(&format!("N{i:03}.md"), "todo"));
    notes.collect()
}

/// Scrolls to the end of the first block.
fn show_end(view: &Entity<EditorView>, cx: &mut VisualTestContext) {
    let (y, block, _) = custom_blocks(view, cx).remove(0);
    let end = y + px(custom_blocks::rendered_height(&block, 88));
    view.update(cx, |v, cx| {
        v.offset += (end - v.frame.bounds.size.height).max(px(0.0));
        cx.notify();
    });
    draw(cx);
}

/// The first and last row of the page, and the text under the table.
fn page_of(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> (String, String, String) {
    let (_, block, _) = custom_blocks(view, cx).remove(0);
    let RenderedBlock::Table { page, rows, .. } = &block else {
        panic!("a table, got {block:?}");
    };
    let path = |row: Option<&rnote_core::QueryRow>| row.unwrap().path.clone();
    (path(rows.first()), path(rows.last()), page.count())
}

fn shows(first: &str, last: &str, count: &str) -> (String, String, String) {
    (first.into(), last.into(), count.into())
}

#[gpui_kit::test]
fn a_long_table_goes_from_its_first_rows_to_every_page(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\ncolumns: title, status\n```\ny");
    let log = events(&view, cx);
    provide_notes(&view, many_notes(130), 1, cx);
    let first = shows("N000.md", "N009.md", "10 of 130");
    let one = shows("N000.md", "N049.md", "1 to 50 of 130");
    let two = shows("N050.md", "N099.md", "51 to 100 of 130");
    let last = shows("N100.md", "N129.md", "101 to 130 of 130");
    let click = |to: &'static str, cx: &mut VisualTestContext| {
        show_end(&view, cx);
        click_on(to, Modifiers::default(), cx);
        page_of(&view, cx)
    };
    assert_eq!(page_of(&view, cx), first);
    assert!(cx.debug_bounds("block-next").is_none(), "only Show more");
    assert_eq!(click("block-more", cx), one);
    assert!(cx.debug_bounds("block-row-49").is_none(), "out of view");
    assert_eq!(click("block-previous", cx), one, "nothing before it");
    assert_eq!(click("block-next", cx), two);
    let head = cx
        .debug_bounds("block-head-0")
        .expect("the top of the page");
    let bounds = cx.update(|_, cx| view.read(cx).frame.bounds);
    assert!(head.top() >= bounds.top() && head.bottom() <= bounds.bottom());
    assert_eq!(click("block-next", cx), last);
    assert_eq!(click("block-next", cx), last, "nothing after it");
    assert_eq!(click("block-previous", cx), two);

    click_on("block-head-0", Modifiers::default(), cx);
    let turned = shows("N129.md", "N080.md", "1 to 50 of 130");
    assert_eq!(page_of(&view, cx), turned, "a sort goes to the first page");
    assert_eq!(click("block-less", cx).2, "10 of 130");
    assert_eq!(*log.borrow(), [], "no click showed the source or a note");
}

#[gpui_kit::test]
fn a_page_stays_and_ends_at_the_last_one_when_rows_go(cx: &mut TestAppContext) {
    for secret in [false, true] {
        let (view, cx) = open_in_root(cx, "x\n```query\nlimit: 5\n```\ny");
        let log = events(&view, cx);
        if secret {
            view.update(cx, |v, _| v.make_secret());
        }
        provide_notes(&view, many_notes(12), 1, cx);
        assert_eq!(
            page_of(&view, cx),
            shows("N000.md", "N004.md", "1 to 5 of 12")
        );
        assert!(cx.debug_bounds("block-more").is_none());
        assert!(cx.debug_bounds("block-less").is_none());
        click_on("block-next", Modifiers::default(), cx);
        click_on("block-next", Modifiers::default(), cx);
        assert_eq!(page_of(&view, cx).2, "11 to 12 of 12");
        provide_notes(&view, many_notes(7), 2, cx);
        assert_eq!(
            page_of(&view, cx),
            shows("N005.md", "N006.md", "6 to 7 of 7")
        );
        click_on("block-previous", Modifiers::default(), cx);
        assert_eq!(page_of(&view, cx).2, "1 to 5 of 7");
        provide_notes(&view, many_notes(4), 3, cx);
        assert!(cx.debug_bounds("block-next").is_none(), "one page");
        assert_eq!(*log.borrow(), [], "nothing goes outside the note");
    }
}

#[gpui_kit::test]
fn tab_goes_over_the_ends_of_the_pages(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\ncolumns: title, status\n```\ny");
    let log = events(&view, cx);
    provide_notes(&view, many_notes(60), 1, cx);
    let open = |cx: &mut VisualTestContext| {
        draw(cx);
        view.read_with(cx, |v, _| v.tables.open_cell(1).map(|c| c.0))
    };
    click_on("block-cell-9-1", Modifiers::default(), cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(open(cx).as_deref(), Some("N010.md"), "past the first rows");
    for _ in 0..40 {
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
    assert_eq!(open(cx).as_deref(), Some("N050.md"));
    assert_eq!(page_of(&view, cx).2, "51 to 60 of 60");
    let cell = cx.debug_bounds("block-cell-0-1").expect("in view");
    let bounds = cx.update(|_, cx| view.read(cx).frame.bounds);
    assert!(cell.top() >= bounds.top() && cell.bottom() <= bounds.bottom());
    cx.simulate_input("done");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(open(cx).as_deref(), Some("N049.md"));
    assert_eq!(
        *log.borrow(),
        [set_cell("N050.md", "status", "todo", "done")]
    );
    click_on("block-cell-49-1", Modifiers::default(), cx);
    for _ in 0..11 {
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
    assert_eq!(open(cx), None);
    assert!(editor_focused(&view, cx), "after the last cell");
}

#[gpui_kit::test]
fn tab_opens_a_true_cell_and_does_not_swap_it(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\ncolumns: title, effort, status\n```\ny");
    let log = events(&view, cx);
    provide_notes(&view, vec![query_note("A.md", "true")], 1, cx);
    click_on("block-cell-0-1", Modifiers::default(), cx);
    cx.simulate_keystrokes("tab enter");
    draw(cx);
    assert_eq!(*log.borrow(), []);
    assert!(editor_focused(&view, cx));
}

#[gpui_kit::test]
fn a_cell_that_scrolls_out_of_view_is_written_and_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let tail = "line\n".repeat(200);
    let src = format!("x\n```query\ncolumns: title, status\n```\n{tail}");
    let (view, cx) = open_in_root(cx, &src);
    let log = events(&view, cx);
    provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx);
    click_on("block-cell-0-1", Modifiers::default(), cx);
    cx.simulate_input("done");
    cx.update(|_, cx| view.update(cx, |v, cx| v.scroll_to_line(150, cx)));
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("block-cell-0-1").is_none());
    assert_eq!(*log.borrow(), [set_cell("A.md", "status", "todo", "done")]);
    assert!(editor_focused(&view, cx));
}

#[gpui_kit::test]
fn a_sort_keeps_the_blank_lines_and_the_text_around_the_fence(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\ntag:a\n\n\n```\ny");
    provide_notes(&view, vec![], 1, cx);
    click_on("block-head-1", Modifiers::default(), cx);
    assert_eq!(
        text(&view, cx),
        "x\n```query\ntag:a\nsort: status\n\n\n```\ny"
    );
}

#[gpui_kit::test]
fn a_sort_uses_the_line_breaks_of_the_note(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\r\n```query\r\ntag:a\r\n```\r\ny");
    provide_notes(&view, vec![], 1, cx);
    click_on("block-head-1", Modifiers::default(), cx);
    assert_eq!(
        text(&view, cx),
        "x\r\n```query\r\ntag:a\r\nsort: status\r\n```\r\ny"
    );
}

#[gpui_kit::test]
fn a_preview_column_draws_a_picture_in_a_high_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    image::RgbaImage::from_pixel(40, 20, image::Rgba([255, 0, 0, 255]))
        .save(dir.path().join("a.png"))
        .unwrap();
    let src = "x\n```query\ntype:any\ncolumns: preview, title, status\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let mut picture = query_note("a.png", "");
    picture.file = Some(rnote_core::QueryFile {
        kind: rnote_core::FileKind::Image,
        size: 1,
        modified: String::new(),
        modified_ns: 0,
    });
    view.update(cx, |v, _| v.embed.root = Some(dir.path().into()));
    provide_notes(&view, vec![picture, query_note("b.md", "todo")], 1, cx);
    draw(cx);
    cx.run_until_parked();
    draw(cx);
    let row = cx.debug_bounds("block-row-0").unwrap();
    let shown = cx.debug_bounds("block-preview-0").unwrap();
    assert_eq!(row.size.height, px(56.0));
    assert!(row.contains(&shown.center()));
    assert_eq!((shown.size.width, shown.size.height), (px(48.0), px(24.0)));
    assert!(
        cx.debug_bounds("block-preview-1").is_none(),
        "a note has none"
    );
    click_on("block-cell-1-2", Modifiers::default(), cx);
    cx.simulate_keystrokes("shift-tab");
    draw(cx);
    let open = view.read_with(cx, |v, _| v.tables.open_cell(1).map(|c| (c.0, c.1)));
    assert_eq!(
        open,
        Some(("a.png".into(), 2)),
        "Shift+Tab goes over the preview"
    );
}

fn new_row(folder: &str, text: &str, name: &str) -> EditorEvent {
    EditorEvent::NewRow {
        row: Rc::new(rnote_core::NewRow {
            folder: folder.into(),
            text: text.into(),
            keeps_out: vec![],
        }),
        name: name.into(),
    }
}

#[gpui_kit::test]
fn the_new_note_line_takes_a_name_and_asks_for_a_note_that_fits(cx: &mut TestAppContext) {
    let src = "x\n```query\npath:Work/ prop:status=todo\ncolumns: title, status\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let log = events(&view, cx);
    let taken = || std::mem::take(&mut *log.borrow_mut());
    let made = |name: &str| new_row("Work", "---\nstatus: todo\n---\n", name);
    provide_notes(&view, vec![query_note("Work/A.md", "todo")], 1, cx);

    click_on("block-new", Modifiers::default(), cx);
    cx.simulate_input("  First run ");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(taken(), [made("First run")]);
    assert!(editor_focused(&view, cx));
    assert_eq!(text(&view, cx), src, "the source stays hidden");

    click_on("block-new", Modifiers::default(), cx);
    cx.simulate_input("lost");
    cx.simulate_keystrokes("escape");
    draw(cx);
    click_on("block-new", Modifiers::default(), cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(taken(), [], "Escape and an empty name make nothing");

    click_on("block-new", Modifiers::default(), cx);
    cx.simulate_input("Second");
    click_on("block-cell-0-1", Modifiers::default(), cx);
    assert_eq!(taken(), [made("Second")]);
    cx.simulate_input("done");
    click_on("block-new", Modifiers::default(), cx);
    assert_eq!(taken(), [set_cell("Work/A.md", "status", "todo", "done")]);
    cx.simulate_input("Third");
    let at = spot(&view, 0, cx);
    press(cx, at, Modifiers::default(), 1);
    draw(cx);
    assert_eq!(taken(), [made("Third")]);
}

#[gpui_kit::test]
fn an_empty_table_has_the_new_note_line_and_one_of_files_has_none(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\npath:New/\n```\ny");
    provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx);
    let line = cx.debug_bounds("block-new").expect("the line");
    let (y, block, _) = custom_blocks(&view, cx).remove(0);
    let top = cx.update(|_, cx| view.read(cx).frame.bounds.origin.y) + y;
    let end = top + px(custom_blocks::rendered_height(&block, 88));
    let gap = f32::from(end - line.bottom());
    assert!((0.0..2.0).contains(&gap), "the last thing in the block");

    let (view, cx) = open_in_root(cx, "x\n```query\ntype:pdf\n```\ny");
    provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx);
    assert!(cx.debug_bounds("block-new").is_none());
}

#[gpui_kit::test]
fn an_edit_that_moves_rows_keeps_the_open_cell_and_skips_no_row(cx: &mut TestAppContext) {
    let src = "x\n```query\nprop:status=todo\ncolumns: title, status\nlimit: 3\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let log = events(&view, cx);
    let mut notes = many_notes(8);
    provide_notes(&view, notes.clone(), 1, cx);
    click_on("block-cell-0-1", Modifiers::default(), cx);
    for i in 0..8 {
        let open = view.read_with(cx, |v, _| v.tables.open_cell(1).map(|c| c.0));
        assert_eq!(open, Some(format!("N{i:03}.md")));
        cx.simulate_input("do");
        // The table reads the edit of the row before while this one is typed.
        if i > 0 {
            notes[i - 1].props[0].1 = "done".into();
            provide_notes(&view, notes.clone(), i as u64 + 1, cx);
        }
        cx.simulate_input("ne");
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
    let edits = (0..8).map(|i| set_cell(&format!("N{i:03}.md"), "status", "todo", "done"));
    assert_eq!(*log.borrow(), edits.collect::<Vec<_>>());
    assert!(editor_focused(&view, cx));
    assert_eq!(row_paths(&view, cx), ["N007.md"], "the closed cell lets go");
}

/// The rows that Tab goes to, from the first one. The table reads each of the `edits`, a
/// path and its new status, once Tab left that row.
fn tab_down(
    query: &str,
    mut notes: Vec<rnote_core::QueryNote>,
    edits: &[(&str, &str)],
    cx: &mut TestAppContext,
) -> Vec<String> {
    let (view, cx) = open_in_root(cx, &format!("x\n```query\n{query}\n```\ny"));
    provide_notes(&view, notes.clone(), 1, cx);
    click_on("block-cell-0-1", Modifiers::default(), cx);
    let mut seen = Vec::new();
    for rev in 2..30 {
        let open = view.read_with(cx, |v, _| v.tables.open_cell(1).map(|c| c.0));
        let Some(path) = open else {
            break;
        };
        if let Some((_, value)) = edits.iter().find(|(edit, _)| *edit == path) {
            let note = notes.iter_mut().find(|n| n.path == path).unwrap();
            note.props[0].1 = value.to_string();
        }
        seen.push(path);
        cx.simulate_keystrokes("tab");
        draw(cx);
        provide_notes(&view, notes.clone(), rev, cx);
    }
    seen
}

#[gpui_kit::test]
fn tab_goes_to_each_row_when_edits_move_rows_to_another_page(cx: &mut TestAppContext) {
    let names = [
        "A.md", "B.md", "C.md", "D.md", "E.md", "F.md", "G.md", "H.md",
    ];
    let note = |(i, name): (usize, &&str)| query_note(name, &format!("{}", i + 1));
    let notes = names.iter().enumerate().map(note).collect();
    let query = "columns: title, status\nsort: status\nlimit: 5";
    let seen = tab_down(query, notes, &[("A.md", "7"), ("B.md", "8")], cx);
    let moved = [
        "A.md", "B.md", "C.md", "D.md", "E.md", "F.md", "A.md", "G.md", "B.md", "H.md",
    ];
    assert_eq!(seen, moved, "none is skipped");

    let query = "prop:status=todo\ncolumns: title, status\nlimit: 3";
    let mut notes = many_notes(7);
    let (view, cx) = open_in_root(cx, &format!("x\n```query\n{query}\n```\ny"));
    provide_notes(&view, notes.clone(), 1, cx);
    click_on("block-next", Modifiers::default(), cx);
    click_on("block-cell-2-1", Modifiers::default(), cx);
    for note in &mut notes[..5] {
        note.props[0].1 = "done".into();
    }
    provide_notes(&view, notes, 2, cx);
    let open =
        |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.tables.open_cell(1).map(|c| c.0));
    assert_eq!(open(cx).as_deref(), Some("N005.md"));
    cx.simulate_keystrokes("tab");
    draw(cx);
    assert_eq!(open(cx).as_deref(), Some("N006.md"), "it came to page 1");
}

#[gpui_kit::test]
fn tab_goes_on_from_the_old_place_of_a_row_that_its_edit_moved(cx: &mut TestAppContext) {
    let src = "x\n```query\ncolumns: title, status, effort\nsort: status\nlimit: 5\n```\ny";
    for forward in [true, false] {
        let (view, cx) = open_in_root(cx, src);
        let mut notes = many_notes(15);
        provide_notes(&view, notes.clone(), 1, cx);
        let (cell, key, edited, moved, next) = if forward {
            ("block-cell-4-1", "tab", 4, "done", "N005.md")
        } else {
            click_on("block-next", Modifiers::default(), cx);
            ("block-cell-0-2", "shift-tab", 5, "done", "N004.md")
        };
        click_on(cell, Modifiers::default(), cx);
        let open = |cx: &mut VisualTestContext| {
            draw(cx);
            view.read_with(cx, |v, _| v.tables.open_cell(1).map(|c| c.0))
        };
        cx.simulate_keystrokes(key);
        notes[edited].props[0].1 = moved.into();
        provide_notes(&view, notes, 2, cx);
        assert_eq!(open(cx), Some(format!("N{edited:03}.md")), "the row stays");
        cx.simulate_keystrokes(key);
        assert_eq!(open(cx).as_deref(), Some(next));
    }
}

#[gpui_kit::test]
fn tab_leaves_a_page_whose_rows_all_moved(cx: &mut TestAppContext) {
    let src = "x\n```query\ncolumns: title, status, effort\nsort: status desc\nlimit: 5\n```\ny";
    for (key, cell, count, next) in [
        ("tab", "block-cell-4-2", 15, Some("N010.md")),
        ("tab", "block-cell-4-2", 10, None),
        ("shift-tab", "block-cell-0-1", 15, Some("N004.md")),
    ] {
        let (view, cx) = open_in_root(cx, src);
        let mut notes = many_notes(count);
        provide_notes(&view, notes.clone(), 1, cx);
        click_on("block-next", Modifiers::default(), cx);
        click_on(cell, Modifiers::default(), cx);
        for note in &mut notes[5..10] {
            note.props[0].1 = "done".into();
        }
        provide_notes(&view, notes, 2, cx);
        cx.simulate_keystrokes(key);
        draw(cx);
        let open = view.read_with(cx, |v, _| v.tables.open_cell(1).map(|c| c.0));
        assert_eq!(open.as_deref(), next);
    }
}

#[gpui_kit::test]
fn an_open_cell_stays_when_a_line_comes_in_above_its_table(cx: &mut TestAppContext) {
    let src = "x\n```query\ncolumns: title, status\n```\ny";
    for new in [false, true] {
        let (view, cx) = open_in_root(cx, src);
        let log = events(&view, cx);
        provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx);
        let on = if new { "block-new" } else { "block-cell-0-1" };
        click_on(on, Modifiers::default(), cx);
        cx.simulate_input("do");
        let added = format!("closed: today\n{src}");
        view.update(cx, |v, cx| v.set_text_in_place(&added, cx));
        draw(cx);
        cx.simulate_input("ne");
        cx.simulate_keystrokes("enter");
        draw(cx);
        let want = if new {
            new_row("", "", "done")
        } else {
            set_cell("A.md", "status", "todo", "done")
        };
        assert!(log.borrow().contains(&want), "{:?}", log.borrow());
        assert_eq!(text(&view, cx), added, "no key went to the note");
    }
}

#[gpui_kit::test]
fn the_second_click_of_a_double_click_on_next_changes_no_row(cx: &mut TestAppContext) {
    for (query, status) in [
        ("columns: title, status", "true"),
        ("board: status", "todo"),
    ] {
        let (view, cx) = open_in_root(cx, &format!("x\n```query\n{query}\n```\ny"));
        let log = events(&view, cx);
        provide_notes(&view, vec![query_note("A.md", status)], 1, cx);
        let on = if query.starts_with("board") {
            &["card-0-0"][..]
        } else {
            &["block-cell-0-0", "block-cell-0-1"]
        };
        for cell in on {
            let at = cx.debug_bounds(cell).unwrap().center();
            cx.simulate_event(MouseDownEvent {
                position: at,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 2,
                first_mouse: false,
            });
            cx.simulate_event(gpui_kit::MouseUpEvent {
                position: at,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 2,
            });
            draw(cx);
        }
        assert_eq!(*log.borrow(), [], "{query}");
    }
}

#[gpui_kit::test]
fn an_action_after_a_new_note_keeps_the_page(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\npath:Work/\nlimit: 5\n```\ny");
    let mut notes: Vec<_> = (0..8)
        .map(|i| query_note(&format!("Work/N{i}.md"), "todo"))
        .collect();
    provide_notes(&view, notes.clone(), 1, cx);
    click_on("block-new", Modifiers::default(), cx);
    cx.simulate_input("Z");
    click_on("block-cell-0-1", Modifiers::default(), cx);
    cx.simulate_keystrokes("escape");
    notes.push(query_note("Work/Z.md", "todo"));
    provide_notes(&view, notes, 2, cx);
    assert_eq!(page_of(&view, cx).2, "1 to 5 of 9");
}

#[gpui_kit::test]
fn a_new_card_shows_the_page_that_holds_it(cx: &mut TestAppContext) {
    let src = "x\n```query\npath:Work/\nboard: status\nlimit: 2\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let mut notes: Vec<_> = (0..4)
        .map(|i| query_note(&format!("Work/N{i}.md"), "todo"))
        .collect();
    provide_notes(&view, notes.clone(), 1, cx);
    click_on("lane-new-0", Modifiers::default(), cx);
    cx.simulate_input("Z");
    cx.simulate_keystrokes("enter");
    notes.push(query_note("Work/Z.md", "todo"));
    provide_notes(&view, notes, 2, cx);
    let z = "todo: Work/Z | in-progress:  | done: ";
    assert_eq!(lane_titles(&view, cx), z);
    click_on("block-previous", Modifiers::default(), cx);
    assert!(lane_titles(&view, cx).starts_with("todo: Work/N2 Work/N3 |"));
}

#[gpui_kit::test]
fn a_new_note_shows_the_page_that_holds_it(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\npath:Work/\nlimit: 20\n```\ny");
    let mut notes: Vec<_> = (0..45)
        .map(|i| query_note(&format!("Work/N{i:02}.md"), "todo"))
        .collect();
    provide_notes(&view, notes.clone(), 1, cx);
    click_on("block-new", Modifiers::default(), cx);
    cx.simulate_input("Z");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(page_of(&view, cx).2, "10 of 45", "until the note is there");
    notes.push(query_note("Work/Z.md", "todo"));
    provide_notes(&view, notes.clone(), 2, cx);
    let end = shows("Work/N40.md", "Work/Z.md", "41 to 46 of 46");
    assert_eq!(page_of(&view, cx), end);
    notes.retain(|note| note.path != "Work/Z.md");
    provide_notes(&view, notes, 3, cx);
    assert_eq!(page_of(&view, cx).2, "41 to 45 of 45", "the page stays");
}

/// Presses on `from`, moves to `to` and lets go there.
fn drag(from: &'static str, to: &'static str, cx: &mut VisualTestContext) {
    let at = |s: &'static str, cx: &mut VisualTestContext| {
        cx.debug_bounds(s).unwrap_or_else(|| panic!("no {s}"))
    };
    let (start, end) = (at(from, cx).center(), at(to, cx).center());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    let near = start + point(px(6.0), px(0.0));
    for spot in [near, end] {
        cx.simulate_mouse_move(spot, MouseButton::Left, Modifiers::default());
        draw(cx);
    }
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(cx);
}

fn lane_titles(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> String {
    let RenderedBlock::Lanes(board) = custom_blocks(view, cx).remove(0).1 else {
        panic!("a board");
    };
    let lanes = board.titles().into_iter();
    let lanes = lanes.map(|(value, cards)| format!("{value}: {}", cards.join(" ")));
    lanes.collect::<Vec<_>>().join(" | ")
}

#[gpui_kit::test]
fn a_card_dropped_on_a_lane_writes_its_property(cx: &mut TestAppContext) {
    let src = "x\n```query\nboard: status\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let log = events(&view, cx);
    let taken = || std::mem::take(&mut *log.borrow_mut());
    let notes = vec![query_note("A.md", "todo"), query_note("B.md", "doing")];
    provide_notes(&view, notes, 1, cx);
    assert_eq!(lane_titles(&view, cx), "todo: A | doing: B | done: ");

    drag("card-0-0", "lane-2", cx);
    assert_eq!(taken(), [set_cell("A.md", "status", "todo", "done")]);
    drag("card-0-0", "lane-1", cx);
    let own_word = set_cell("A.md", "status", "todo", "doing");
    assert_eq!(taken(), [own_word], "the lane keeps the word of the notes");
    drag("card-0-0", "lane-0", cx);
    assert_eq!(taken(), [], "its own lane changes nothing");
    assert_eq!(text(&view, cx), src, "the source stays hidden");

    let open = |split| EditorEvent::OpenLink {
        target: "B.md".into(),
        split,
    };
    click_on("card-1-0", Modifiers::default(), cx);
    click_on("card-1-0", crate::main_modifiers(), cx);
    assert_eq!(taken(), [open(false), open(true)]);
}

#[gpui_kit::test]
fn a_card_does_not_go_to_another_board(cx: &mut TestAppContext) {
    let src = "x\n```query\nboard: status\n```\n\n```query\nboard: stage = a, b, c, d\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let log = events(&view, cx);
    provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx);
    let RenderedBlock::Lanes(_) = custom_blocks(&view, cx).remove(1).1 else {
        panic!("a second board");
    };
    // The fourth lane is only in the second board.
    drag("card-0-0", "lane-3", cx);
    assert_eq!(*log.borrow(), []);
}

#[gpui_kit::test]
fn a_lane_makes_a_note_with_its_value(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\npath:Work/\nboard: status\n```\ny");
    let log = events(&view, cx);
    let taken = || std::mem::take(&mut *log.borrow_mut());
    provide_notes(&view, vec![query_note("Work/A.md", "todo")], 1, cx);
    for (lane, status) in [("lane-new-0", "todo"), ("lane-new-2", "done")] {
        click_on(lane, Modifiers::default(), cx);
        cx.simulate_input("New");
        cx.simulate_keystrokes("enter");
        draw(cx);
        let front = format!("---\nstatus: {status}\n---\n");
        assert_eq!(taken(), [new_row("Work", &front, "New")]);
        assert!(editor_focused(&view, cx));
    }
}

#[gpui_kit::test]
fn an_empty_board_and_a_lane_of_a_synonym_make_a_note(cx: &mut TestAppContext) {
    let made = |query: &str, lane: &'static str, cx: &mut TestAppContext| {
        let (view, cx) = open_in_root(cx, &format!("x\n```query\n{query}\n```\ny"));
        let log = events(&view, cx);
        provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx);
        click_on(lane, Modifiers::default(), cx);
        cx.simulate_input("New");
        cx.simulate_keystrokes("enter");
        draw(cx);
        log.take()
    };
    assert_eq!(
        made("path:Work/\nboard: stage", "lane-new-0", cx),
        [new_row("Work", "", "New")]
    );
    let (view, cx2) = open_in_root(cx, "x\n```query\nprop:stage=idea\nboard: stage\n```\ny");
    provide_notes(&view, vec![query_note("A.md", "todo")], 1, cx2);
    assert_eq!(lane_titles(&view, cx2), "idea: ");
    assert_eq!(
        made(
            "path:Work/ prop:status=doing\nboard: status = in-progress",
            "lane-new-0",
            cx
        ),
        [new_row("Work", "---\nstatus: doing\n---\n", "New")]
    );
}

#[gpui_kit::test]
fn the_lanes_of_a_board_turn_their_pages_together(cx: &mut TestAppContext) {
    let (view, cx) = open_in_root(cx, "x\n```query\nboard: status\nlimit: 20\n```\ny");
    let log = events(&view, cx);
    let mut notes = many_notes(50);
    for note in &mut notes[..12] {
        note.props[0].1 = "done".into();
    }
    provide_notes(&view, notes, 1, cx);
    let lanes = |cx: &mut VisualTestContext| {
        let titles = lane_titles(&view, cx);
        let ends = titles.split(" | ").map(|lane| {
            let mut cards = lane.split(' ').skip(1).filter(|c| !c.is_empty());
            let first = cards.next().unwrap_or("-");
            format!("{first} {}", cards.count())
        });
        ends.collect::<Vec<_>>().join(", ")
    };
    assert_eq!(lanes(cx), "N012 9, - 0, N000 9");
    click_on("block-more", Modifiers::default(), cx);
    assert_eq!(lanes(cx), "N012 19, - 0, N000 11");
    let next = |cx: &mut VisualTestContext| {
        show_end(&view, cx);
        click_on("block-next", Modifiers::default(), cx);
    };
    next(cx);
    assert_eq!(lanes(cx), "N032 17, - 0, - 0");
    next(cx);
    assert_eq!(lanes(cx), "N032 17, - 0, - 0", "38 cards are 2 pages");
    drag("card-0-0", "lane-2", cx);
    let moved = set_cell("N032.md", "status", "todo", "done");
    assert_eq!(*log.borrow(), [moved]);
}

#[gpui_kit::test]
fn a_board_of_no_property_or_of_too_many_values_says_so(cx: &mut TestAppContext) {
    let src = "x\n```query\nboard: tags\n```\n\n```query\nboard: status\n```\ny";
    let (view, cx) = open_in_root(cx, src);
    let notes = (0..30).map(|i| query_note(&format!("N{i}.md"), &format!("s{i}")));
    provide_notes(&view, notes.collect(), 1, cx);
    let said: Vec<String> = custom_blocks(&view, cx)
        .into_iter()
        .map(|(_, block, _)| match block {
            RenderedBlock::Error(why) => why,
            other => panic!("an error, got {other:?}"),
        })
        .collect();
    assert!(said[0].contains("\"tags\" is not a property"), "{said:?}");
    assert!(said[1].contains("has 33 values"), "{said:?}");
}

#[gpui_kit::test]
fn secret_blocks_draw_builtins_and_stop_executable_content(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    for (lang, source) in [
        ("query", "columns: title"),
        ("query", "board: status"),
        ("mermaid", "flowchart TD\n A --> B"),
        ("typst", "= Sample"),
        ("canvas", "draw()"),
        ("summary", "input"),
        ("query", "view: lib"),
        ("script", "run()"),
    ] {
        let block = cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.make_secret();
                v.set_block_config(BlockConfig {
                    config_blocks: vec!["summary".into()].into(),
                    ..Default::default()
                });
                v.set_text(&format!("x\n```{lang}\n{source}\n```\n"), cx);
                v.go_to_byte(0, cx);
                let lines = v.verbatim_range(1).unwrap();
                v.custom_block(&lines, Some(lang)).map(|(b, _)| b)
            })
        });
        match (lang, source) {
            ("query", "columns: title") => {
                assert!(matches!(block, Some(RenderedBlock::Table { .. })))
            }
            ("query", "board: status") => {
                assert!(matches!(block, Some(RenderedBlock::Lanes(_))))
            }
            ("mermaid", _) => assert!(matches!(block, Some(RenderedBlock::Mermaid(_)))),
            ("typst", _) => assert!(matches!(block, Some(RenderedBlock::Typst { .. }))),
            _ => assert!(matches!(
                block,
                Some(RenderedBlock::Quiet("Scripts do not run in a secret note."))
            )),
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn secret_copy_marks_the_pasteboard_as_concealed() {
    let board = objc2_app_kit::NSPasteboard::pasteboardWithUniqueName();
    concealed_copy(&board, "copy");
    let concealed = objc2_foundation::ns_string!("org.nspasteboard.ConcealedType");
    assert!(board.stringForType(concealed).is_some());
    let plain = unsafe { objc2_app_kit::NSPasteboardTypeString };
    assert!(
        board
            .stringForType(plain)
            .is_some_and(|s| s.to_string() == "copy")
    );
    board.clearContents();
}

#[gpui_kit::test]
fn secret_row_never_reveals_armor_at_the_caret(cx: &mut TestAppContext) {
    let src = format!(
        "```secret hint=\"home\"\n{}\n```",
        include_str!("../../../rnote-seal/tests/armor_scrypt.txt").trim_end()
    );
    let (view, cx) = open(cx, &src);
    for line in [0, 2, 5] {
        cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_line(line, cx)));
        draw(cx);
        assert!(matches!(
            overlays(&view, cx).as_slice(),
            [Overlay::Part { .. }]
        ));
    }
}

#[gpui_kit::test]
fn executable_fences_in_parts_stay_disabled_on_the_caret(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "```script\nrun()\n```");
    cx.update(|_, cx| {
        view.update(cx, |e, cx| {
            e.make_secret();
            e.inside_part = true;
            cx.notify();
        })
    });
    draw(cx);
    assert!(matches!(
        custom_blocks(&view, cx).as_slice(),
        [(
            _,
            RenderedBlock::Quiet("Scripts do not run in a secret note."),
            _
        )]
    ));
}

#[gpui_kit::test]
fn typing_on_hidden_armor_never_splits_the_fence(cx: &mut TestAppContext) {
    let src = format!(
        "above\n```secret\n{}```\nbelow",
        include_str!("../../../rnote-seal/tests/armor_scrypt.txt")
    );
    let (view, cx) = open(cx, &src);
    cx.update(|_, cx| view.update(cx, |e, cx| e.go_to_line(3, cx)));
    cx.simulate_input("x");
    cx.simulate_keystrokes("backspace delete");
    assert!(text(&view, cx) == src);
}

#[gpui_kit::test]
fn a_mib_with_twenty_parts_opens_without_unlocking(cx: &mut TestAppContext) {
    let armor = include_str!("../../../rnote-seal/tests/armor_scrypt.txt");
    let mut src = format!("```secret\n{armor}```\n\n").repeat(20);
    let left = (1 << 20) - src.len();
    src.push_str(&"a short line\n".repeat(left / 13));
    src.push_str(&"x".repeat((1 << 20) - src.len()));
    let start = Instant::now();
    let (view, cx) = open(cx, &src);
    assert_eq!(cx.update(|_, cx| view.read(cx).part_lines.len()), 20);
    assert!(cx.update(|_, cx| view.read(cx).live_part.is_none()));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[gpui_kit::test]
fn typing_beside_a_part_starts_a_line_of_its_own(cx: &mut TestAppContext) {
    let fence = format!(
        "```secret\n{}```",
        include_str!("../../../rnote-seal/tests/armor_scrypt.txt")
    );
    let caret = |view: &Entity<EditorView>, cx: &mut VisualTestContext, at: usize| {
        cx.update(|_, cx| {
            view.update(cx, |e, cx| {
                e.editor
                    .set_selections(Selections::new(vec![Selection::cursor(at)]));
                cx.notify();
            })
        });
        draw(cx);
    };
    for typed in ["ab", "(b", "\nb"] {
        for after in [true, false] {
            let (view, cx) = open(cx, &fence);
            caret(&view, cx, if after { fence.len() } else { 0 });
            for c in typed.chars() {
                if c == '\n' {
                    cx.simulate_keystrokes("enter");
                } else {
                    cx.simulate_input(&c.to_string());
                }
            }
            let now = text(&view, cx);
            let rest = now.replace(&fence, "");
            assert_eq!(rnote_core::secret_parts(&now).len(), 1, "{typed:?} {after}");
            assert_eq!(now.starts_with(&fence), after);
            assert_eq!(rest.trim(), typed.trim());
        }
    }
}

#[gpui_kit::test]
fn keys_step_over_a_closed_part_and_delete_the_lines_beside_it(cx: &mut TestAppContext) {
    let fence = format!(
        "```secret\n{}```",
        include_str!("../../../rnote-seal/tests/armor_scrypt.txt")
    );
    let src = format!("above\n{fence}\nbelow");
    let (start, end) = (6, 6 + fence.len());
    let (view, cx) = open(cx, &src);
    let head = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).head());
    cx.simulate_keystrokes("down down");
    assert_eq!(head(cx), end);
    cx.simulate_keystrokes("down");
    assert!(head(cx) > end);
    cx.simulate_keystrokes("up");
    assert_eq!(head(cx), end);
    cx.simulate_keystrokes("up");
    assert_eq!(head(cx), start);
    cx.simulate_keystrokes("up");
    assert!(head(cx) < start);
    cx.simulate_keystrokes("home shift-down backspace");
    assert!(text(&view, cx) == format!("{fence}\nbelow"));
    cx.simulate_keystrokes("secondary-z");
    cx.update(|_, cx| {
        view.update(cx, |e, cx| {
            e.dragging = true;
            for inside in [40, 80, 40, 90] {
                let drag = Selection::new(0, start + inside);
                e.editor.set_selections(Selections::new(vec![drag]));
                e.after_move(cx);
                assert_eq!(e.head(), end);
            }
            e.dragging = false;
        })
    });
    cx.simulate_keystrokes(&here("secondary-down shift-home backspace backspace"));
    assert!(text(&view, cx).starts_with(&format!("above\n{fence}")));
    assert!(!text(&view, cx).contains("below"));
}

#[test]
fn word_edits_move_the_parts_as_a_full_parse_does() {
    use rand::{Rng, SeedableRng, rngs::StdRng};
    let armor = include_str!("../../../rnote-seal/tests/armor_scrypt.txt");
    let fence = format!("```secret\n{armor}```\n");
    let lines = [
        "plain words here\n",
        "a %% b\n",
        "%% note\n",
        "end --> of it\n",
        "<!-- open\n",
        "<div>\n",
        "<script>\n",
        "let x </script> y\n",
        "- item\n",
        "- [ ] do it\n",
        "1. one two\n",
        "# Head here\n",
        "word\n",
        "    code of it\n",
        "<b>\n",
        "===\n",
        "[a b]: cd\n",
        "[a b]:\n",
        "[a]: b \"c\n",
        "d\" x\n",
        "end %% x\n",
        "end %% ```secre\n",
        "a b\r```secre\n",
        "a b\r\n",
        "  more of it\n",
        "> quote\n",
        "```\n",
        "~~~ js\n",
        "$$\n",
        "---\n",
        "title: x\n",
        "a | b\n",
        "a | \n",
        "-- | --\n",
        "[^1]: foot\n",
        "ab ```\n",
        "\n",
        "\n",
        "caf\u{e9} na\u{ef}ve\n",
        &fence,
        &fence,
    ];
    let typed = [
        "a", "t", " ", "\u{e9}", "-", "%", ">", "<", "`", "\n", "1", "$", "",
    ];
    let mut rng = StdRng::seed_from_u64(7);
    let (mut quick, mut kept) = (0, 0);
    for _ in 0..8000 {
        let n = rng.random_range(2..9);
        let mut text: String = (0..n)
            .map(|_| lines[rng.random_range(0..lines.len())])
            .chain(["\n", &fence, "last words\n"])
            .collect();
        let rope = |s: &str| rnote_editor::Buffer::new(s).snapshot();
        for _ in 0..4 {
            let last = Parts {
                edit_gen: 0,
                text: rope(&text),
                ranges: read_parts(&rope(&text)),
            };
            let line = rng.random_range(0..last.text.len_lines());
            let line = last.text.line_to_char(line) + rng.random_range(0..8);
            let from = last.text.char_to_byte(line.min(last.text.len_chars()));
            let cut = text[from..].chars().next().map_or(0, char::len_utf8);
            let to = from + if rng.random_bool(0.3) { cut } else { 0 };
            text.replace_range(from..to, typed[rng.random_range(0..typed.len())]);
            let new = rope(&text);
            if let Some(ranges) = moved_parts(&last, &new) {
                assert_eq!(
                    ranges,
                    read_parts(&new),
                    "{:?} -> {text:?}",
                    last.text.to_string()
                );
                quick += 1;
                kept += usize::from(!ranges.is_empty());
            }
        }
    }
    assert!(quick > 1000 && kept > 200, "{quick} {kept}");
}

#[gpui_kit::test]
fn one_fence_scan_per_edit_covers_completion_front_matter_and_layout(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "plain");
    for (s, fenced) in [("x", false), ("\n```\n", true), ("\n```\n", false)] {
        layout::FENCE_SCANS.set(0);
        cx.update(|_, cx| view.update(cx, |v, cx| v.insert(s, cx)));
        draw(cx);
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(!v.can_hide_front_matter());
            assert_eq!(v.caret_in_prose().is_none(), fenced);
        });
        assert_eq!(layout::FENCE_SCANS.get(), 1);
    }
}

#[gpui_kit::test]
fn subpath_completion_reads_once_per_target_and_drops_late_replies(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (view, cx) = open(cx, "");
    let reads = Arc::new(AtomicUsize::new(0));
    let calls = reads.clone();
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            v.set_embed_context(
                None,
                "x.md".into(),
                Some(Arc::new(move |target| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Some(format!("# Alpha {target}\n\nline ^id\n"))
                })),
            )
        })
    });
    cx.simulate_input("[[Other#alp");
    draw(cx);
    assert_eq!(labels(&view, cx), ["Other#Alpha Other"]);
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.clear_subpaths();
            v.set_embed_context(None, "x.md".into(), Some(peek_of("# Alphabet")));
            v.insert("h", cx);
        })
    });
    draw(cx);
    assert_eq!(labels(&view, cx), ["Other#Alphabet"]);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.set_embed_context(
                None,
                "x.md".into(),
                Some(Arc::new(|_| Some("line ^id".into()))),
            );
            v.insert("]] [[Next#", cx);
            assert!(v.completion.is_none());
            v.insert("]] [[Last#^", cx);
        })
    });
    draw(cx);
    assert_eq!(labels(&view, cx), ["Last#^id"]);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.insert("]] [[Pending#^", cx);
            v.reload_subpaths(Arc::new(|_| Some("line ^new".into())), cx);
        })
    });
    draw(cx);
    assert_eq!(labels(&view, cx), ["Pending#^new"]);
    cx.update(|_, cx| view.update(cx, |v, cx| v.insert("]] [[More#", cx)));
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(labels(&view, cx).is_empty());
}

#[gpui_kit::test]
fn a_wiki_pick_opens_the_chosen_row_without_rescanning_titles(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let mut paths = vec![
        "A/Plan.md".to_string(),
        "B/Plan.MD".to_string(),
        "C/Map.rboard".to_string(),
        "D/Plan.md.md".to_string(),
    ];
    paths.extend((0..4996).map(|n| format!("X/{n}.md")));
    let files = paths.iter().collect();
    let notes = NoteChoice::list(paths.iter().map(String::as_str));
    cx.update(|_, cx| view.update(cx, |v, _| v.set_completions(notes, Rc::default())));
    TITLES.set(0);
    cx.simulate_input("[[");
    let visits = TITLES.get();
    let inserts: Vec<_> = cx.update(|_, cx| {
        view.read(cx)
            .completion
            .as_ref()
            .unwrap()
            .items
            .iter()
            .map(|i| i.insert.clone())
            .collect()
    });
    assert_eq!(inserts.len(), COMPLETION_MAX);
    assert!(visits <= 2 * COMPLETION_MAX, "{visits} title lookups");
    for (insert, path) in inserts.iter().zip(paths) {
        let parsed = rnote_core::parse(insert);
        assert_eq!(
            crate::vault::resolve_in(&files, &parsed.links[0].target),
            Some(path),
            "{insert}"
        );
    }
    cx.simulate_keystrokes("down enter");
    assert_eq!(text(&view, cx), "[[B/Plan]]");
}

#[gpui_kit::test]
fn unrepresentable_wiki_paths_take_no_places_from_valid_choices(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let mut paths: Vec<_> = (0..COMPLETION_MAX).map(|i| format!("bad#{i}.md")).collect();
    paths.extend(["Folder/Good.MD".into(), "Folder/Good.md".into()]);
    let notes = NoteChoice::list(paths.iter().map(String::as_str));
    cx.update(|_, cx| view.update(cx, |v, _| v.set_completions(notes, Rc::default())));
    cx.simulate_input("[[");
    assert_eq!(labels(&view, cx), ["Good"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "[[Good]]");
}

#[gpui_kit::test]
fn sealing_forgets_loaded_and_pending_heading_suggestions(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    for wait in [true, false] {
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.set_embed_context(None, "x.md".into(), Some(peek_of("# Private")));
                v.insert("[[Other#", cx);
                assert!(v.subpaths.is_some());
                if !wait {
                    v.forget_previews();
                    assert!(v.subpaths.is_none());
                }
            })
        });
        draw(cx);
        if wait {
            assert_eq!(labels(&view, cx), ["Other#Private"]);
            cx.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.forget_previews();
                    assert!(v.subpaths.is_none());
                    assert!(v.completion.is_none());
                    v.insert("]] ", cx);
                })
            });
        }
        assert!(labels(&view, cx).is_empty());
    }
}

#[test]
fn the_scroll_bar_knows_the_part_in_view() {
    let mut cx = text_cx();
    let (view, cx) = open(&mut cx, "One line");
    let part = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).shown_part());
    assert_eq!(part(cx), (0.0, 1.0));

    let note = "A line of the note.\n".repeat(1_000);
    let (view, cx) = open(cx, &note);
    let part = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).shown_part());
    let (above, shown) = part(cx);
    assert!(above == 0.0 && shown > 0.0 && shown < 0.1, "{shown}");
    cx.update(|_, cx| view.update(cx, |v, cx| v.scroll_to_part(0.5, cx)));
    draw(cx);
    assert!((part(cx).0 - 0.5).abs() < 0.01, "{:?}", part(cx));
    cx.update(|_, cx| view.update(cx, |v, cx| v.scroll_to_part(2.0, cx)));
    draw(cx);
    assert!(part(cx).0 > 0.99, "{:?}", part(cx));
}

#[cfg(all(test, target_os = "macos"))]
#[gpui_kit::test]
fn a_note_reads_from_its_top_with_the_caret_at_its_end(cx: &mut TestAppContext) {
    let text = "a line\n".repeat(200);
    let (view, cx) = open(cx, &text);
    cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_byte(usize::MAX, cx)));
    draw(cx);
    assert!(cx.update(|_, cx| view.read(cx).top_line()) > 0);
    cx.update(|_, cx| view.update(cx, |v, cx| v.read_from_top(cx)));
    draw(cx);
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!((v.top_line(), v.head()), (0, text.len()));
        assert!(!v.caret_on && !v.is_blinking());
    });
}
