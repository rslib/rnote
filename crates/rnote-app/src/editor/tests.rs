use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    Entity, Modifiers, MouseButton, MouseDownEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    TestAppContext, TestDispatcher, VisualTestContext, point, px,
};

use super::bench::bench_key;
use super::layout::LaidLine;
use super::*;

const WIDTH: f32 = 640.0;

fn open<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<EditorView>, &'a mut VisualTestContext) {
    let text = text.to_string();
    let (view, cx) = cx.add_window_view(|window, cx| {
        EditorView::new(
            &text,
            "h0".into(),
            EditorStyle::default_light(),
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

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// A context with the real text system and Literata on macOS, so wrap and hit tests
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
        LaidLine::shape(&line, None, px(100_000.0), &style, window)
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
    assert_eq!(size(0, cx), px(40.0));
    assert_eq!(size(1, cx), px(17.5));
    assert_eq!(size(2, cx), px(24.0));
    assert_eq!(size(3, cx), px(19.5));
    assert_eq!(size(4, cx), px(17.5));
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
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(text(&view, cx), "caf\u{e9}");
    assert_eq!(head(&view, cx), 5);
    cx.simulate_keystrokes("cmd-shift-z");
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
    cx.simulate_keystrokes("cmd-down");
    assert_eq!(head(&view, cx), 13);
    cx.simulate_keystrokes("alt-left");
    assert_eq!(head(&view, cx), 8);
    cx.simulate_keystrokes("shift-cmd-right");
    let sel = cx.update(|_, cx| view.read(cx).selections().as_slice()[0].range());
    assert_eq!(sel, 8..13);
    cx.simulate_keystrokes("cmd-x");
    assert_eq!(text(&view, cx), "one two\n");
    cx.simulate_keystrokes("cmd-up cmd-v");
    assert_eq!(text(&view, cx), "threeone two\n");
    cx.simulate_keystrokes("cmd-a delete");
    assert_eq!(text(&view, cx), "");
}

#[gpui_kit::test]
fn ime_marked_text_is_replaced_on_commit(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "a");
    cx.simulate_keystrokes("cmd-right");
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
    press(cx, in_link, Modifiers::command(), 1);
    let split = Modifiers {
        platform: true,
        alt: true,
        ..Default::default()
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
    press(cx, outside, Modifiers::command(), 1);
    assert_eq!(log.borrow().len(), 2);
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
    cx.simulate_keystrokes("cmd-down");
    draw(cx);
    let end = note.len();
    assert!(cx.update(|_, cx| view.read(cx).caret_bounds(end)).is_some());
    cx.simulate_keystrokes("cmd-up");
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
    cx.simulate_keystrokes("cmd-down");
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
    cx.simulate_keystrokes("cmd-up cmd-right");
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
    cx.simulate_keystrokes("cmd-down");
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
    assert!(cx.update(|_, cx| view.read(cx).is_autosave_paused()));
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
    let style = EditorStyle::default_light();
    let m = super::layout::marks(text);
    let (_, _, runs) = super::layout::runs(text, &m, marked, &style);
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
    let s = EditorStyle::default_light();
    let text = "## A **bold** and *em* `code` [[Target|alias]]";
    let b = styled(text, None);
    assert_eq!(b.len(), text.len());
    let at = |needle: &str| text.find(needle).expect("needle in text");
    let color = |i: usize| b[i].0;
    for i in 0..3 {
        assert_eq!(color(i), s.muted, "heading mark {i}");
    }
    assert_eq!(color(at("A")), s.ink);
    let bold = at("**bold");
    assert_eq!(color(bold), s.muted);
    assert_eq!(color(bold + 2), s.ink);
    assert_eq!(b[bold + 2].2.weight, s.strong_weight);
    let em = at("*em");
    assert_eq!(color(em), s.muted);
    assert_eq!(b[em + 1].2.style, gpui_kit::FontStyle::Italic);
    let code = at("`code");
    assert_eq!(color(code), s.muted);
    assert_eq!(color(code + 1), s.ink);
    let link = at("[[");
    assert_eq!((color(link), b[link].1), (s.muted, None));
    assert_eq!((color(link + 2), b[link + 2].1), (s.ink, Some(s.link_line)));
    let bar = at("|");
    assert_eq!((color(bar), b[bar].1), (s.muted, None));
    assert_eq!(b[bar + 1].1, Some(s.link_line));
    assert_eq!(color(text.len() - 1), s.muted);

    let marked = styled("abc", Some(1..2));
    assert_eq!(marked[1].1, Some(s.ink));
    assert_eq!(marked[0].1, None);
}

#[test]
fn a_selection_over_a_wrapped_line_covers_each_row() {
    let mut cx = text_cx();
    let line = "Two levels of aggregation cut opens by a lot in the second figure. ".repeat(4);
    let note = format!("{line}\nnext");
    let (view, cx) = open(&mut cx, &note);
    cx.simulate_keystrokes("cmd-a");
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
