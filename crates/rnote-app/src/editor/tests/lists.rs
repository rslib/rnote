use std::time::Instant;

use super::*;
use crate::editor::lists::LEVEL_W;
use crate::editor::markdown_edit::{is_list_line, parse_line_prefix};

const UP: &str = if cfg!(target_os = "macos") {
    "ctrl-cmd-up"
} else {
    "ctrl-shift-up"
};
const DOWN: &str = if cfg!(target_os = "macos") {
    "ctrl-cmd-down"
} else {
    "ctrl-shift-down"
};

/// Linux sends the char of a shifted key.
const OUT: &str = if cfg!(target_os = "macos") {
    "cmd-shift-."
} else {
    "ctrl->"
};

/// Presses `keys` in the note `old`, where `|` is the caret or each end of the selection.
/// Gives the note in the same way.
fn after(old: &str, keys: &str, cx: &mut TestAppContext) -> String {
    let ends: Vec<usize> = old.match_indices('|').map(|(i, _)| i).collect();
    let (view, cx) = open(cx, &old.replace('|', ""));
    let (first, last) = (ends[0], *ends.last().unwrap());
    select(&view, first, last - (ends.len() - 1), cx);
    cx.simulate_keystrokes(keys);
    let mut new = text(&view, cx);
    let selected = sel(&view, cx);
    if !selected.is_empty() {
        new.insert(selected.end, '|');
        new.insert(selected.start, '|');
    } else {
        new.insert(head(&view, cx), '|');
    }
    new
}

#[gpui_kit::test]
fn the_keys_of_a_list_take_all_under_an_item(cx: &mut TestAppContext) {
    for (old, keys, new) in [
        ("- a\n- b|\n  - c", "tab", "- a\n  - b|\n    - c"),
        (
            "- a\n|- b\n\n  text\n- c|",
            "tab",
            "- a\n  |- b\n\n    text\n  - c|",
        ),
        ("- a\n  - |b\n    - c", "shift-tab", "- a\n- |b\n  - c"),
        ("1. a\n2. b|\n3. c", "tab", "1. a\n   1. b|\n2. c"),
        ("- a|\n- b", "tab", "- a|\n- b"),
        // A new line stays in the block that an item opens.
        ("- ```js|", "enter", "- ```js\n  |"),
        (
            "- a\n  1. ```js|\n     b\n     ```",
            "enter",
            "- a\n  1. ```js\n     |\n     b\n     ```",
        ),
        ("- $$|\n- b", "enter", "- $$\n  |\n- b"),
        (
            "- ```\n  a|b\n  ```\n- c",
            "enter",
            "- ```\n  a\n  |b\n  ```\n- c",
        ),
        (
            "- ```\n  |a\n  ```\n- c",
            "enter",
            "- ```\n  \n  |a\n  ```\n- c",
        ),
        ("- $$\n  a|\n  $$", "enter", "- $$\n  a\n  |\n  $$"),
        (
            "- ```\n  a\n  ```|\n- c",
            "enter",
            "- ```\n  a\n  ```\n|\n- c",
        ),
        ("- ```|js", "enter", "- ```\n- |js"),
        // Also while the block has no end yet, but not after its end.
        ("- $$\n  a|", "enter", "- $$\n  a\n  |"),
        ("- $$\n  a\n  |\n- b", "enter", "- $$\n  a\n  \n  |\n- b"),
        (
            "- ```js\n  a\n  |\n- b",
            "enter",
            "- ```js\n  a\n  \n  |\n- b",
        ),
        ("- ```js\n  |\n- b", "enter", "- ```js\n  \n  |\n- b"),
        ("- ```\n\t|a\n  ```", "enter", "- ```\n\t\n\t|a\n  ```"),
        (
            "- ```\n  a\n  ```\n  b|",
            "enter",
            "- ```\n  a\n  ```\n  b\n|",
        ),
        // An item in the code of another block opens nothing.
        (
            "- a\n    ```\n  - ```\n    ```\n    b|",
            "enter",
            "- a\n    ```\n  - ```\n    ```\n    b\n|",
        ),
        ("- $$\n  a\n  $$\n  |", "enter", "- $$\n  a\n  $$\n  \n|"),
        ("- $$\n  - b|", "enter", "- $$\n  - b\n  - |"),
        // A line of math is no item.
        ("$$\n+ b|\n$$", "enter", "$$\n+ b\n|\n$$"),
        (
            "- a\n  $$\n  + b|\n  $$",
            "enter",
            "- a\n  $$\n  + b\n|\n  $$",
        ),
        (
            "- a\n  $$\n  + b|\n  $$",
            "tab",
            "- a\n  $$\n  + b    |\n  $$",
        ),
        ("- a\n|- b\n- c|", "tab", "- a\n  |- b\n  - c|"),
        ("- a\n- b|\n  - c", UP, "- b|\n  - c\n- a"),
        ("- a|\n  - c\n- b", DOWN, "- b\n- a|\n  - c"),
        ("1. |a\n2. b", DOWN, "1. b\n2. |a"),
        ("|- a\n|- b\n- c", DOWN, "- b\n|- a\n|- c"),
        ("- a\n- |b\n- c|", UP, "- |b\n- c|\n- a"),
        ("# t\n\n- a\n- b|\n\ntext", UP, "# t\n\n- b|\n- a\n\ntext"),
        ("- a\n- b|", DOWN, "- a\n- b|"),
        ("plain|\n- a", DOWN, "plain|\n- a"),
        (
            "- a\n  - b|\n    ```make\n    all:\n    \tcc x\n    ```",
            "shift-tab",
            "- a\n- b|\n  ```make\n  all:\n  \tcc x\n  ```",
        ),
        (
            "- a\n- b|\n  ```\n  \t- x\n  ```",
            "tab",
            "- a\n  - b|\n    ```\n    \t- x\n    ```",
        ),
        ("- a\r\n- b|\r\n", UP, "- b|\r\n- a\r\n"),
        ("- a\r\n- b|", UP, "- b|\r\n- a"),
        ("|- a\r\n|- b\r\n", DOWN, "- b\r\n|- a\r\n|"),
        ("|- a\n|- b", DOWN, "- b\n|- a|"),
    ] {
        assert_eq!(after(old, keys, cx), new, "{old:?} {keys}");
        let back = after(old, &format!("{keys} secondary-z"), cx);
        let undone = if new == old { old } else { &back };
        assert_eq!(undone.replace('|', ""), old.replace('|', ""), "one step");
    }
}

#[gpui_kit::test]
fn enter_keeps_the_items_under_the_right_one(cx: &mut TestAppContext) {
    for (name, old, new) in [
        ("a new first one", "- a|\n  - b", "- a\n  - |\n  - b"),
        (
            "a new first number",
            "1. a|\n   1. b\n   2. c\n2. d",
            "1. a\n   1. |\n   2. b\n   3. c\n2. d",
        ),
        ("the end goes with them", "- a|b\n  - c", "- a\n- |b\n  - c"),
        (
            "the rest counts on",
            "1. a|\n2. b\n3. c",
            "1. a\n2. |\n3. b\n4. c",
        ),
        (
            "a task",
            "- [x] a|\n  - [x] b",
            "- [x] a\n  - [ ] |\n  - [x] b",
        ),
        (
            "flat numbers stay",
            "1. a|\n1. b\n1. c",
            "1. a\n1. |\n1. b\n1. c",
        ),
        (
            "a shorter number before the caret",
            "1. a\n10. b\n11. c|",
            "1. a\n2. b\n3. c\n4. |",
        ),
        ("one level up", "- a\n  - b\n  - |", "- a\n  - b\n- |"),
        ("out of the list", "- a\n- |", "- a\n|"),
        (
            "code under it",
            "- a|\n  ```\n  - b\n  ```",
            "- a\n- |\n  ```\n  - b\n  ```",
        ),
        ("in a quote", "> - a|", "> - a\n> |"),
        ("zeros", "01. a\n02. b|", "01. a\n02. b\n03. |"),
        ("a space at the end", "- a| \n  - b", "- a\n  - | \n  - b"),
    ] {
        assert_eq!(after(old, "enter", cx), new, "{name}");
    }
    let code = "1. a\n   - b\n\n     ```\n     3. x|\n     3. y\n     ```";
    assert_eq!(after(code, DOWN, cx), code, "code has no items");
    let all = after("- a\n  - b\n    - |", "enter enter enter", cx);
    assert_eq!(all, "- a\n  - b\n|", "each Enter leaves one level");
}

#[gpui_kit::test]
fn no_key_loses_text_in_a_random_list(cx: &mut TestAppContext) {
    use rand::{Rng, SeedableRng, rngs::StdRng};

    /// The text of each line with no indent and no mark, and what the caret is in front of.
    fn words(note: &str) -> Vec<&str> {
        let words = note.lines().map(|line| {
            let line = line.trim_start();
            &line[parse_line_prefix(line).map_or(0, |p| p.len)..]
        });
        words.filter(|word| !word.is_empty()).collect()
    }
    let mut rng = StdRng::seed_from_u64(7);
    let (view, cx) = open(cx, "");
    let mut changed = 0;
    for round in 0..1500 {
        let end = if rng.random_bool(0.2) { "\r\n" } else { "\n" };
        let mut lines = Vec::new();
        for n in 0..rng.random_range(1..14) {
            let indent = match rng.random_range(0..6) {
                0 => "\t".repeat(rng.random_range(0..3)),
                _ => " ".repeat(rng.random_range(0..8)),
            };
            let mark = ["- ", "- ", "1. ", "9. ", "10. ", "- [ ] ", ""][rng.random_range(0..7)];
            let word = ["w\u{e9}", "w\u{1f600}x", "w"][rng.random_range(0..3)];
            lines.push(format!("{indent}{mark}{word}<{n}>"));
            if rng.random_bool(0.1) {
                lines.push(String::new());
            }
        }
        let mut note = lines.join(end);
        if rng.random_bool(0.5) {
            note.push_str(end);
        }
        view.update(cx, |v, cx| v.set_text(&note, cx));
        let caret = note.char_indices().map(|(i, _)| i);
        let caret = caret.filter(|&i| !note[i..].starts_with('\n'));
        let caret: Vec<usize> = caret.collect();
        let caret = caret[rng.random_range(0..caret.len())];
        select(&view, caret, caret, cx);
        let rest = |note: &str, at: usize| note[at..].lines().next().unwrap_or("").to_string();
        let key = ["tab", "shift-tab", UP, DOWN, "enter"][rng.random_range(0..5)];
        let start = note[..caret].rfind('\n').map_or(0, |i| i + 1);
        let line = rest(&note, start);
        let mark = parse_line_prefix(&line).filter(|_| is_list_line(&line));
        let is_far = mark.is_some_and(|mark| caret - start >= mark.len);
        if key == "tab" && !is_list_line(&line) || key == "enter" && !is_far {
            continue;
        }
        cx.simulate_keystrokes(key);
        let new = text(&view, cx);
        let (mut old_words, mut new_words) = (words(&note), words(&new));
        if key.ends_with("tab") {
            assert_eq!(new_words, old_words, "{round} {key}: {note:?}");
        }
        if key == "enter" {
            (old_words, new_words) = (vec![], vec![]);
            assert_eq!(
                words(&new).concat(),
                words(&note).concat(),
                "{round}: {note:?}"
            );
        }
        old_words.sort_unstable();
        new_words.sort_unstable();
        assert_eq!(new_words, old_words, "{round} {key}: {note:?}");
        let at = head(&view, cx);
        if rest(&note, caret).contains('w') && !rest(&note, caret).starts_with([' ', '\t']) {
            let after = |rest: String| rest.split_once('w').map(|(_, word)| word.to_string());
            assert_eq!(
                after(rest(&new, at)),
                after(rest(&note, caret)),
                "{round} {key}: {note:?}"
            );
        }
        if new != note {
            changed += 1;
            cx.simulate_keystrokes("secondary-z");
            assert_eq!(text(&view, cx), note, "{round} {key}");
        }
    }
    assert!(changed > 300, "{changed} of 1500");
}

#[gpui_kit::test]
fn an_edit_of_a_long_list_is_fast(cx: &mut TestAppContext) {
    let steps = (0..10_000).map(|i| format!("{}{}. x\n", "   ".repeat(i % 5), i % 5 + 1));
    let flat = (0..10_000).map(|i| format!("{}- x\n", "  ".repeat(i.min(1))));
    let (steps, flat): (String, String) = (steps.collect(), flat.collect());
    let lines: Vec<usize> = (0..10_000).collect();
    for (name, note, picked, outdent) in [
        ("one in", &steps, &lines[5_000..5_001], false),
        ("all in", &steps, &lines[5..], false),
        ("one out", &steps, &lines[5_001..5_002], true),
        ("all out", &steps, &lines[1..], true),
        ("one of many in", &flat, &lines[9_000..9_001], false),
        ("many in", &flat, &lines[2..], false),
        ("one of many out", &flat, &lines[1..2], true),
        ("many out", &flat, &lines[1..], true),
    ] {
        let (view, cx) = open(cx, note);
        let took = view.update(cx, |v, _| {
            let start = Instant::now();
            v.level_edit(picked, outdent, start).expect(name);
            start.elapsed()
        });
        assert!(took < Duration::from_secs(3), "{name}: {took:?}");
    }
}

#[gpui_kit::test]
fn a_level_of_a_list_is_as_wide_as_the_others(cx: &mut TestAppContext) {
    let long = "word ".repeat(60);
    let note =
        format!("- a\n\t- b {long}\n\t  more\n\t\t- c\n10. d\n    ```\n    x\n    ```\n    - e");
    let (view, cx) = open(cx, &note);
    let laid = |ix: usize, cx: &mut VisualTestContext| laid_of(&view, ix, cx);
    let lefts: Vec<f32> = [0, 1, 3, 4, 8].map(|ix| laid(ix, cx).left.as_f32()).into();
    assert_eq!(lefts, [0.0, 24.0, 48.0, 0.0, 24.0]);
    let b = laid(1, cx);
    assert!(b.rows() > 1 && b.hang > px(0.0));
    let words = b.position(3);
    let apart = (b.position(b.starts[1]).x - words.x).abs();
    assert!(apart < px(0.01), "a wrapped row starts at the words");
    let end = b.starts[1] - 1;
    assert_eq!(
        b.hit(b.position(b.starts[1]) + point(px(0.1), px(3.0)), false)
            .0,
        b.starts[1]
    );
    assert!(b.position(end).x <= px(WIDTH));
    assert_eq!(
        laid(2, cx).left,
        words.x.round(),
        "text under an item starts at its words"
    );
    let (d, code) = (laid(4, cx), laid(6, cx));
    assert_eq!(code.left, (d.indent + d.hang).round(), "code too");
    assert_eq!(shown(&view, 6, cx), "x");
}

#[gpui_kit::test]
fn the_caret_skips_the_white_space_that_hides(cx: &mut TestAppContext) {
    for (old, keys, new) in [
        ("- a\n  - |b", "left left", "- a\n  |- b"),
        ("- a\n  |- b", "left", "- a|\n  - b"),
        ("- a|\n  - b", "right", "- a\n  |- b"),
        ("|- a\n  - b", "down", "- a\n  |- b"),
        ("- a\n  - b|", "home", "- a\n  |- b"),
        ("- a\n  |- b\n  - c", "backspace", "- a\n|- b\n  - c"),
        ("- a\n|- b", "backspace", "- a|- b"),
    ] {
        assert_eq!(after(old, keys, cx), new, "{old:?} {keys}");
    }
}

#[gpui_kit::test]
fn a_folded_item_hides_what_is_under_it_through_edits(cx: &mut TestAppContext) {
    let note = "- a\n  - b\n    - c\n- d\n  - e\n\ntext";
    let (view, cx) = open(cx, note);
    let fold = |ix: usize, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(ix, cx)));
        draw(cx);
    };
    fold(0, cx);
    assert_eq!(lines_in_view(&view, cx), [0, 3, 4, 5, 6]);
    let folds: Vec<_> = overlays(&view, cx)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Fold {
                line,
                items,
                folded,
                ..
            } => Some((line, items, folded)),
            _ => None,
        })
        .collect();
    assert_eq!(folds, [(0, Some(2), true), (3, Some(1), false)]);

    // Down and Up step over what the fold hides.
    select(&view, 1, 1, cx);
    cx.simulate_keystrokes("down");
    assert_eq!(cx.update(|_, cx| view.read(cx).caret_line()), 3);
    cx.simulate_keystrokes("up");
    assert_eq!(cx.update(|_, cx| view.read(cx).caret_line()), 0);
    cx.simulate_keystrokes("end right");
    assert_eq!(cx.update(|_, cx| view.read(cx).caret_line()), 3);
    cx.simulate_keystrokes("left");
    assert_eq!(head(&view, cx), 3);

    // Typing, a new item, a move and undo keep the fold.
    cx.simulate_input("!");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("new");
    draw(cx);
    assert_eq!(
        text(&view, cx),
        "- a!\n  - b\n    - c\n- new\n- d\n  - e\n\ntext"
    );
    assert_eq!(lines_in_view(&view, cx), [0, 3, 4, 5, 6, 7]);
    select(&view, 1, 1, cx);
    cx.simulate_keystrokes(DOWN);
    draw(cx);
    assert_eq!(
        text(&view, cx),
        "- new\n- a!\n  - b\n    - c\n- d\n  - e\n\ntext"
    );
    assert_eq!(lines_in_view(&view, cx), [0, 1, 4, 5, 6, 7]);
    cx.simulate_keystrokes("secondary-z");
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 3, 4, 5, 6, 7]);

    // An item that goes under a folded one shows.
    select(&view, 22, 22, cx);
    cx.simulate_keystrokes("tab");
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4, 5, 6, 7]);
}

#[gpui_kit::test]
fn the_fold_keys_take_the_item_around_the_caret(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "# h\n\n- a\n  - b\n    - c\n- d");
    at_end(&view, cx);
    select(&view, 22, 22, cx);
    let mut keys = |keys: &str| {
        cx.simulate_keystrokes(keys);
        draw(cx);
        lines_in_view(&view, cx)
    };
    assert_eq!(keys("secondary-alt-["), [0, 1, 2, 3, 5]);
    assert_eq!(keys("secondary-alt-["), [0, 1, 2, 5]);
    assert_eq!(keys("secondary-alt-["), [0]);
    assert_eq!(keys("secondary-alt-]"), [0, 1, 2, 5]);
}

#[gpui_kit::test]
fn a_line_joins_what_is_under_an_item(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- a\n  - b\n    - c\n\n  - d\n- e\n  text\n\nend");
    let guides = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let frame = &view.read(cx).frame;
            let y = |ix: usize| frame.lines.iter().find(|l| l.ix == ix).map(|l| l.y);
            let ends = |g: &Guide| (Some(g.top) == y(g.item + 1), g.bottom);
            let of = |g: &Guide| (g.item, f32::from(g.x), ends(g).0, Some(ends(g).1) == y(5));
            frame.guides.iter().map(of).collect::<Vec<_>>()
        })
    };
    assert_eq!(guides(cx), [(0, 3.0, true, true), (1, 27.0, true, false)]);

    let at = cx.update(|_, cx| {
        let rects: Vec<_> = view.read(cx).guide_rects().collect();
        rects[1].center()
    });
    cx.simulate_mouse_move(at, None, Modifiers::default());
    assert_eq!(cx.update(|_, cx| view.read(cx).hover_guide), Some(1));
    cx.simulate_click(at, Modifiers::default());
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 3, 4, 5, 6, 7, 8]);
    assert_eq!(guides(cx).len(), 1);
}

/// Where the dot of line `ix` is.
fn dot(view: &Entity<EditorView>, ix: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.update(|_, cx| view.read(cx).handle_of(ix).unwrap().center())
}

#[gpui_kit::test]
fn a_click_on_a_dot_shows_only_that_item(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- a\n  - *b*\n    - c\n  - d\n\n- e");
    let lefts = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let lines = &view.read(cx).frame.lines;
            let left = |l: &FrameLine| (l.ix, f32::from(l.laid.left));
            lines.iter().map(left).collect::<Vec<_>>()
        })
    };
    let at = dot(&view, 1, cx);
    cx.simulate_click(at, Modifiers::default());
    draw(cx);
    assert_eq!(lefts(cx), [(1, 0.0), (2, 0.0)]);
    let title = cx.update(|_, cx| {
        let view = view.read(cx);
        view.frame.lines[0].laid.row_h == view.style.title_size * view.style.title_line_height
    });
    assert!(title);

    // Out goes to the item above, then to the note.
    cx.simulate_keystrokes(OUT);
    draw(cx);
    assert_eq!(
        lefts(cx),
        [(0, 0.0), (1, 0.0), (2, 24.0), (3, 0.0), (4, 0.0)]
    );
    cx.simulate_keystrokes(OUT);
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4, 5]);

    // In goes on from the item in view, and the caret stays.
    select(&view, 8, 8, cx);
    for ix in [0, 1] {
        cx.update(|_, cx| view.update(cx, |v, cx| v.zoom_to(Some(ix), cx)));
        draw(cx);
        assert_eq!(lines_in_view(&view, cx)[0], ix);
        assert_eq!(head(&view, cx), 8);
    }
    cx.update(|_, cx| view.update(cx, |v, cx| v.zoom_to(None, cx)));

    // In takes the item of the caret, and the path goes back.
    select(&view, 16, 16, cx);
    cx.simulate_keystrokes("secondary-.");
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [2]);
    let at = cx.debug_bounds("zoom-step-1").unwrap().center();
    cx.simulate_click(at, Modifiers::default());
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4]);
}

#[gpui_kit::test]
fn the_keys_stay_in_the_item_in_view(cx: &mut TestAppContext) {
    // `|` is the caret, and the item of line 1 is in view.
    for (old, keys, new) in [
        // The words of the item go on under it.
        ("- a\n  - b|\n- e", "enter", "- a\n  - b\n    - |\n- e"),
        (
            "- a\n  - b1|b2\n    - c\n- e",
            "enter",
            "- a\n  - b1\n    - |b2\n    - c\n- e",
        ),
        // Nothing goes out of view.
        (
            "- a\n  - b\n    - c|\n- e",
            "shift-tab",
            "- a\n  - b\n    - c|\n- e",
        ),
        (
            "- a\n  - b|\n    - c\n- e",
            "tab",
            "- a\n  - b|\n    - c\n- e",
        ),
        ("- a\n  - b\n  - c|", DOWN, "- a\n  - b|\n  - c"),
        (
            "- a\n  - b\n    - |\n- e",
            "enter",
            "- a\n  - b\n    - |\n- e",
        ),
        ("- a\n  - b\n    - |\n- e", "backspace", "- a\n  - b|\n- e"),
        ("- a\n  - |b\n- e", "backspace", "- a\n  - |b\n- e"),
        (
            "- a\n  - b\n    - c|\n- e",
            "down right",
            "- a\n  - b\n    - c|\n- e",
        ),
        (
            "- a\n  - b|\n    - c\n- e",
            "home up left",
            "- a\n  - |b\n    - c\n- e",
        ),
    ] {
        let at = old.find('|').unwrap();
        let (view, cx) = open(cx, &old.replace('|', ""));
        cx.update(|_, cx| view.update(cx, |v, cx| v.zoom_to(Some(1), cx)));
        select(&view, at, at, cx);
        draw(cx);
        cx.simulate_keystrokes(keys);
        draw(cx);
        let mut got = text(&view, cx);
        got.insert(head(&view, cx), '|');
        assert_eq!(got, new, "{keys} in {old:?}");
        assert_eq!(lines_in_view(&view, cx)[0], 1, "{keys} in {old:?}");
    }

    // Undo and redo of a break in the title.
    let (view, cx) = open(cx, "- a\n  - b1b2\n    - c");
    cx.update(|_, cx| view.update(cx, |v, cx| v.zoom_to(Some(1), cx)));
    select(&view, 10, 10, cx);
    draw(cx);
    cx.simulate_keystrokes("enter secondary-z secondary-shift-z");
    draw(cx);
    assert_eq!(text(&view, cx), "- a\n  - b1\n    - b2\n    - c");
    assert_eq!(lines_in_view(&view, cx), [1, 2, 3]);

    let word = if cfg!(target_os = "macos") {
        "alt-delete"
    } else {
        "ctrl-delete"
    };
    for (note, keys, new) in [
        ("- a\n  - b\n\n- e", word, "- a\n  - b\n- e"),
        ("- a\n  - b\n- e", word, "- a\n  - b\n- e"),
        ("- a\n  - b\n- e", "delete", "- a\n  - b\n- e"),
        // The text of the item goes with it, so it stays too.
        (
            "- a\n  - b\n    text\n  - c",
            &format!("down {DOWN}"),
            "- a\n  - b\n    text\n  - c",
        ),
        (
            "- a\n  - b\n    - c",
            "secondary-alt-[",
            "- a\n  - b\n    - c",
        ),
    ] {
        let (view, cx) = open(cx, note);
        cx.update(|_, cx| view.update(cx, |v, cx| v.zoom_to(Some(1), cx)));
        cx.simulate_keystrokes("home end");
        cx.simulate_keystrokes(keys);
        draw(cx);
        assert_eq!(text(&view, cx), new, "{keys} in {note:?}");
        assert_eq!(lines_in_view(&view, cx)[0], 1, "{keys} in {note:?}");
    }
}

#[gpui_kit::test]
fn enter_on_a_folded_item_of_code_makes_the_next_item(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- ```js\n  a\n  ```\n- b");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    select(&view, 7, 7, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&view, cx), "- ```js\n  a\n  ```\n- \n- b");
}

#[gpui_kit::test]
fn no_key_deletes_text_that_a_fold_hides(cx: &mut TestAppContext) {
    let (del, back) = match cfg!(target_os = "macos") {
        true => ("alt-delete", "alt-backspace"),
        false => ("ctrl-delete", "ctrl-backspace"),
    };
    // Line 0 is folded, and `|` is the caret.
    for (old, keys, new, shown) in [
        (
            "- a|\n  - b\n  - c\n- d",
            "delete",
            "- a|\n  - b\n  - c\n- d",
            4,
        ),
        (
            "- a|\n  beta\n  - c\n- d",
            del,
            "- a|\n  beta\n  - c\n- d",
            4,
        ),
        ("- a\n  - b\n\n|text", back, "- a\n  - b\n\n|text", 4),
        // The selection holds all that the fold hides.
        ("- a|\n  - b\n  - c\n- d", "shift-down backspace", "- a|", 1),
        (
            "- a|\n  - b\n  - c",
            "shift-down backspace",
            "- |\n  - b\n  - c",
            1,
        ),
        (
            "- a|\n  - b\n- c",
            "enter secondary-z",
            "- a|\n  - b\n- c",
            2,
        ),
    ] {
        let at = old.find('|').unwrap();
        let (view, cx) = open(cx, &old.replace('|', ""));
        cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
        select(&view, at, at, cx);
        draw(cx);
        cx.simulate_keystrokes(keys);
        draw(cx);
        let mut got = text(&view, cx);
        got.insert(head(&view, cx), '|');
        assert_eq!(got, new, "{keys} in {old:?}");
        assert_eq!(lines_in_view(&view, cx).len(), shown, "{keys} in {old:?}");
    }

    // An item that goes a level up takes `b`, which stays in view.
    let (view, cx) = open(cx, "- p\n  - a\n    - x\n  - b");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(1, cx)));
    select(&view, 9, 9, cx);
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 3]);
    cx.simulate_keystrokes("shift-tab");
    draw(cx);
    assert_eq!(text(&view, cx), "- p\n- a\n  - x\n  - b");
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3]);

    // `b` goes up too, so the fold stays.
    let (view, cx) = open(cx, "- p\n  - a\n    - x\n  - b");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(1, cx)));
    select(&view, 9, 21, cx);
    draw(cx);
    cx.simulate_keystrokes("shift-tab");
    draw(cx);
    assert_eq!(text(&view, cx), "- p\n- a\n  - x\n- b");
    assert_eq!(lines_in_view(&view, cx), [0, 1, 3]);

    // Another program puts the item of the caret under a folded one.
    let (view, cx) = open(cx, "- a\n  - b\n- d");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    select(&view, 13, 13, cx);
    draw(cx);
    let new = "- a\n  - b\n  - d";
    cx.update(|_, cx| view.update(cx, |v, cx| v.disk_changed(new.into(), "h".into(), cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2]);

    // Items that go under a folded one show.
    let (view, cx) = open(cx, "- a\n  - b\n- c\n- d");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    select(&view, 10, 17, cx);
    draw(cx);
    cx.simulate_keystrokes("tab");
    draw(cx);
    assert_eq!(text(&view, cx), "- a\n  - b\n  - c\n  - d");
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3]);
}

#[gpui_kit::test]
fn a_fold_finds_its_item_among_others_with_the_same_words(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- Task\n  - one\n- Task\n  - two");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    select(&view, 6, 6, cx);
    draw(cx);
    cx.simulate_keystrokes(DOWN);
    draw(cx);
    assert_eq!(text(&view, cx), "- Task\n  - two\n- Task\n  - one");
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2]);
    cx.simulate_keystrokes("secondary-z");
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 2, 3]);

    // New words of the item go with the fold.
    select(&view, 6, 6, cx);
    cx.simulate_input("!");
    cx.simulate_keystrokes(DOWN);
    draw(cx);
    assert_eq!(text(&view, cx), "- Task\n  - two\n- Task!\n  - one");
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2]);
    cx.simulate_keystrokes("secondary-z secondary-z");
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 2, 3]);

    // Unfold leaves the items out of view.
    select(&view, 21, 21, cx);
    cx.simulate_keystrokes("secondary-. secondary-alt-]");
    cx.simulate_keystrokes(OUT);
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 2, 3]);

    // An item with the same words and the same item under it keeps its own fold.
    let (twins, cx) = open(cx, "- Mon\n  - run\n- Mon\n  - run");
    for ix in [0, 2] {
        cx.update(|_, cx| twins.update(cx, |v, cx| v.toggle_fold(ix, cx)));
    }
    select(&twins, 5, 5, cx);
    draw(cx);
    cx.simulate_keystrokes(DOWN);
    draw(cx);
    assert_eq!(lines_in_view(&twins, cx), [0, 2]);
}

#[gpui_kit::test]
fn the_fold_of_a_list_waits_while_the_raw_text_shows(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- Task\n  - two\n- Task\n  - one");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    select(&view, 21, 21, cx);

    // The raw text shows all, and the fold waits for the note.
    let source = |on: bool, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.set_source_mode(on, cx)));
        draw(cx);
    };
    source(true, cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3]);
    cx.simulate_input("x");
    draw(cx);
    source(false, cx);
    assert_eq!(lines_in_view(&view, cx), [0, 2, 3]);
    source(true, cx);
    select(&view, 11, 11, cx);
    source(false, cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3], "the caret shows");
}

/// Drags the dot of `line` to the middle of the dot of `to`, moved by `(x, y)`.
fn drag(
    view: &Entity<EditorView>,
    line: usize,
    to: usize,
    by: (f32, f32),
    cx: &mut VisualTestContext,
) {
    let to = dot(view, to, cx) + point(px(by.0), px(by.1));
    drag_to(view, line, to, cx);
}

fn drag_to(view: &Entity<EditorView>, line: usize, to: Point<Pixels>, cx: &mut VisualTestContext) {
    let from = dot(view, line, cx);
    cx.simulate_mouse_move(from, None, Modifiers::default());
    draw(cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for at in [from + point(px(4.0), px(4.0)), to, to] {
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
        draw(cx);
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    draw(cx);
}

#[gpui_kit::test]
fn a_dragged_item_goes_where_the_line_shows(cx: &mut TestAppContext) {
    let level = LEVEL_W as f32;
    for (note, line, to, by, new) in [
        ("- a\n- b\n- c", 2, 0, (0.0, -8.0), "- c\n- a\n- b"),
        ("- a\n  - x\n- b", 0, 2, (0.0, 8.0), "- b\n- a\n  - x"),
        ("- a\n  - x\n- b", 0, 2, (level, 8.0), "- b\n  - a\n    - x"),
        // As deep as the item above lets it, and no less deep than the one below.
        ("- a\n- b\n- c", 2, 0, (level * 5.0, 8.0), "- a\n  - c\n- b"),
        ("- a\n  - x\n- b", 2, 0, (0.0, 8.0), "- a\n  - b\n  - x"),
        ("- [ ] a\n- [x] b", 1, 0, (0.0, -8.0), "- [x] b\n- [ ] a"),
        // On itself nothing changes.
        ("- a\n  - x\n- b", 0, 1, (0.0, 0.0), "- a\n  - x\n- b"),
        // The text of an item stays with it.
        (
            "- a\n  text\n- b\n- c",
            3,
            0,
            (0.0, 8.0),
            "- a\n  text\n- c\n- b",
        ),
    ] {
        let (view, cx) = open(cx, note);
        draw(cx);
        drag(&view, line, to, by, cx);
        assert_eq!(text(&view, cx), new, "{line} to {to} by {by:?} in {note:?}");
        cx.simulate_keystrokes("secondary-z");
        assert_eq!(text(&view, cx), note, "one step of undo");
    }
}

#[gpui_kit::test]
fn a_dragged_item_goes_to_another_list_or_to_the_text(cx: &mut TestAppContext) {
    // The item goes to the top or the bottom half of the line `to`.
    for (note, line, to, is_top, new) in [
        // Into a list that numbers its items, and the old one counts again.
        (
            "1. a\n2. b\n3. c\n\ntext\n\n1. x\n2. y",
            1,
            6,
            false,
            "1. a\n2. c\n\ntext\n\n1. x\n2. b\n3. y",
        ),
        (
            "- x\n\ntext\n\n- a\n  - b\n- c",
            4,
            0,
            true,
            "- a\n  - b\n- x\n\ntext\n\n- c",
        ),
        // Over the paragraph in front of its own list.
        (
            "one\nmore\n\n1. a\n2. b\n3. c",
            5,
            0,
            false,
            "one\nmore\n\n1. c\n2. a\n3. b",
        ),
        (
            "one\nmore\n\n1. a\n2. b\n3. c",
            4,
            0,
            false,
            "one\nmore\n\n1. b\n2. a\n3. c",
        ),
        // Math ends the paragraph above it and the one below it.
        (
            "p\nq\n$$\nx\n$$\nr\n\n- a\n- b",
            7,
            0,
            false,
            "p\nq\n\n- a\n\n$$\nx\n$$\nr\n\n- b",
        ),
        (
            "p\n$$x$$\nr\n\n- a\n- b",
            4,
            0,
            false,
            "p\n\n- a\n\n$$x$$\nr\n\n- b",
        ),
        // The math under an item stays in one block.
        (
            "- a\n  $$\n  + b\n  $$\n- c\n- d",
            5,
            0,
            false,
            "- a\n  $$\n  + b\n  $$\n- d\n- c",
        ),
        // The first line of the list goes on with the text above it.
        (
            "Foo\n    bar\n- a\n  - b",
            3,
            1,
            false,
            "Foo\n    bar\n- b\n- a",
        ),
        (
            "one\nmore\n1. a\n\n2. b\n3. c",
            4,
            0,
            false,
            "one\nmore\n1. b\n2. a\n\n3. c",
        ),
        (
            "one\nmore\n1. a\n2. b",
            3,
            0,
            false,
            "one\nmore\n1. b\n2. a",
        ),
        // Between two paragraphs, and no paragraph is cut in two.
        (
            "one\n\ntwo\n\n- a\n- b",
            5,
            2,
            true,
            "one\n\n- b\n\ntwo\n\n- a",
        ),
        (
            "one\nmore\n\n- a\n- b",
            4,
            0,
            false,
            "one\nmore\n\n- b\n- a",
        ),
        ("# T\none\n\n- a", 3, 1, true, "# T\n- a\n\none\n"),
        // The last item of a list takes its empty lines away.
        ("- a\n\none\n\ntwo", 0, 4, false, "one\n\ntwo\n\n- a"),
        (
            "- a\n\n```\ncode\n```\nend",
            0,
            3,
            false,
            "```\ncode\n```\n\n- a\n\nend",
        ),
    ] {
        let (view, cx) = open(cx, note);
        draw(cx);
        let place = view.read_with(cx, |v, _| {
            let row = v.frame.lines.iter().find(|row| row.ix == to).unwrap();
            let y = row.y + row.laid.height() * if is_top { 0.25 } else { 0.75 };
            v.frame.bounds.origin + point(px(2.0), y)
        });
        drag_to(&view, line, place, cx);
        assert_eq!(text(&view, cx), new, "{line} to {to} in {note:?}");
        cx.simulate_keystrokes("secondary-z");
        assert_eq!(text(&view, cx), note, "one step of undo");
    }
}

#[gpui_kit::test]
fn a_drop_at_the_edge_goes_where_the_note_scrolled_to(cx: &mut TestAppContext) {
    let note: String = (0..60).map(|i| format!("- {i}\n")).collect();
    let (view, cx) = open(cx, &note);
    draw(cx);
    let bounds = view.read_with(cx, |v, _| v.frame.bounds);
    let from = dot(&view, 0, cx);
    let edge = point(from.x, bounds.bottom() - px(4.0));
    cx.simulate_mouse_move(from, None, Modifiers::default());
    draw(cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for at in [from + point(px(4.0), px(4.0)), edge] {
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
        draw(cx);
    }
    let last = |cx: &mut VisualTestContext| *lines_in_view(&view, cx).last().unwrap();
    let before = last(cx);
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        draw(cx);
    }
    let after = last(cx);
    assert!(after > before, "{before} {after}");
    cx.simulate_mouse_up(edge, MouseButton::Left, Modifiers::default());
    draw(cx);
    let new = text(&view, cx);
    let at = new.lines().position(|line| line == "- 0").unwrap();
    assert!(at.abs_diff(after) <= 1, "{at} {after}");
}

#[gpui_kit::test]
fn a_drag_loses_no_words_in_a_random_note(cx: &mut TestAppContext) {
    use rand::{Rng, SeedableRng, rngs::StdRng};

    let mut rng = StdRng::seed_from_u64(7);
    let (view, cx) = open(cx, "");
    let words = |text: &str| {
        let words = text
            .split_whitespace()
            .filter(|w| w.ends_with(char::is_numeric));
        let mut words: Vec<String> = words.map(String::from).collect();
        words.sort_unstable();
        words
    };
    let mut moved = 0;
    for _ in 0..400 {
        let mut lines: Vec<String> = Vec::new();
        let mut depth = 0;
        for n in 0..rng.random_range(3..14) {
            // Under a text or a block, a deep item is only more text.
            if !lines.last().is_some_and(|line| is_list_line(line)) {
                depth = 0;
            }
            match rng.random_range(0..12) {
                0 => lines.push(format!("w{n}")),
                1 => lines.extend([String::new(), format!("w{n}"), String::new()]),
                kind @ (2 | 3) => {
                    let (fence, words) = [("```", "- code"), ("$$", "+ math")][kind - 2];
                    let is_under = lines.last().is_some_and(|line| is_list_line(line));
                    let most = if is_under { depth + 1 } else { 0 };
                    let lead = "   ".repeat(rng.random_range(0..=most));
                    let block = [fence.into(), format!("{words}{n}"), fence.into()];
                    if rng.random_bool(0.3) {
                        // On the line of an item.
                        lines.push(format!("{lead}- {fence}"));
                        let under = block.into_iter().skip(1);
                        lines.extend(under.map(|line| format!("{lead}  {line}")));
                    } else {
                        lines.extend(block.map(|line: String| format!("{lead}{line}")));
                    }
                }
                4 => lines.push(String::new()),
                5 => lines.push(format!("# w{n}")),
                _ => {
                    depth = rng.random_range(0..=depth + 1).min(3);
                    let mark = ["-", "1.", "9.", "- [ ]"][rng.random_range(0..4)];
                    lines.push(format!("{}{mark} w{n}", "   ".repeat(depth)));
                }
            }
        }
        let note = lines.join("\n");
        cx.update(|_, cx| view.update(cx, |v, cx| v.set_text(&note, cx)));
        select(&view, 0, 0, cx);
        draw(cx);
        let (handles, bounds) = view.read_with(cx, |v, _| {
            let lines = v.frame.lines.iter().map(|line| line.ix);
            let handles = lines.filter(|ix| v.handle_of(*ix).is_some());
            (handles.collect::<Vec<_>>(), v.frame.bounds)
        });
        if handles.is_empty() {
            continue;
        }
        let line = handles[rng.random_range(0..handles.len())];
        let (x, y) = (rng.random_range(0.0..90.0), rng.random_range(0.0..450.0));
        let to = bounds.origin + point(px(x), px(y));
        drag_to(&view, line, to, cx);
        let new = text(&view, cx);
        assert_eq!(
            words(&new),
            words(&note),
            "{line} to {y}:\n{note}\n---\n{new}"
        );
        if new != note {
            moved += 1;
            let blocks = |text: &str| {
                let lines: Vec<_> = text.lines().map(str::trim_start).collect();
                let text = lines.join("\n");
                let block = |mark: &str| text.matches(mark).count();
                (block("```\n- code"), block("$$\n+ math"))
            };
            assert_eq!(
                blocks(&new),
                blocks(&note),
                "{line} to {y}:\n{note}\n---\n{new}"
            );
            cx.simulate_keystrokes("secondary-z");
            assert_eq!(text(&view, cx), note);
        }
    }
    assert!(moved > 150, "{moved}");
}

#[gpui_kit::test]
fn an_item_goes_between_a_text_and_a_secret_part(cx: &mut TestAppContext) {
    let armor = include_str!("../../../../rnote-seal/tests/armor_scrypt.txt");
    let part = format!("```secret\n{armor}```\n");
    let (view, cx) = open(cx, &format!("text\n\n{part}\n- a\n- b\n"));
    draw(cx);
    let line = 2 + part.lines().count() + 1;
    let place = view.read_with(cx, |v, _| {
        let row = v.frame.lines.iter().find(|row| row.ix == 1).unwrap();
        v.frame.bounds.origin + point(px(2.0), row.y + row.laid.height() * 0.75)
    });
    drag_to(&view, line, place, cx);
    let new = format!("text\n\n- a\n\n{part}\n- b\n");
    assert_eq!(text(&view, cx), new);
    // Nothing of the drag is left for the next one, such as of a tab.
    view.read_with(cx, |v, _| {
        assert!(v.dragged.is_none() && v.drag_at.is_none());
    });
}

#[gpui_kit::test]
fn a_dragged_item_keeps_its_fold_and_the_caret_in_another_list(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- a\n  - b\n- c\n\ntext\n\n- x\n- y");
    cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(0, cx)));
    select(&view, 3, 3, cx);
    draw(cx);
    drag(&view, 0, 6, (0.0, 8.0), cx);
    assert_eq!(text(&view, cx), "- c\n\ntext\n\n- x\n- a\n  - b\n- y");
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3, 4, 5, 7]);
    cx.simulate_input("!");
    assert_eq!(text(&view, cx), "- c\n\ntext\n\n- x\n- a!\n  - b\n- y");
}

#[test]
fn an_item_goes_to_the_end_of_a_note_that_is_not_open() {
    use crate::editor::carry::{as_note, with_item_at_end};

    let item = ["- a", "  - b"].map(String::from);
    for (note, new) in [
        ("", "- a\n  - b\n"),
        ("text\n", "text\n\n- a\n  - b\n"),
        (
            "- x\n\n$$\na\n+ b\n$$\n",
            "- x\n- a\n  - b\n\n$$\na\n+ b\n$$\n",
        ),
        ("1. x\n2. y\n\nend\n", "1. x\n2. y\n3. a\n   - b\n\nend\n"),
        ("- x\n  - y\n", "- x\n  - y\n- a\n  - b\n"),
        (
            "---\ntags:\n- z\n---\n```\n- no\n```\n",
            "---\ntags:\n- z\n---\n```\n- no\n```\n\n- a\n  - b\n",
        ),
        ("- x\r\nend\r\n", "- x\r\n- a\r\n  - b\r\nend\r\n"),
    ] {
        assert_eq!(with_item_at_end(note, &item), new, "{note:?}");
    }

    let item = "- [ ] a *b*\n  text\n\n  1. c\n     - d";
    let item: Vec<String> = item.split('\n').map(String::from).collect();
    assert_eq!(as_note(&item, "a b"), "a *b*\n\ntext\n\n1. c\n   - d\n");
    assert_eq!(as_note(&["- a".to_string()], "a"), "");
}

#[gpui_kit::test]
fn a_table_in_a_list_cuts_the_lines_of_its_items(cx: &mut TestAppContext) {
    let table = "      | name | y |\n      |---|---|\n      | 1 | 2 |";
    let note = format!("- a\n  - b\n    - c\n\n{table}\n    - d\n");
    let (view, cx) = open(cx, &note);
    draw(cx);
    view.read_with(cx, |v, _| {
        let lines = &v.frame.lines;
        let row = lines.iter().find(|line| line.ix == 4).unwrap();
        let is_over = |g: &&Guide| g.top <= row.y && row.y < g.bottom;
        assert_eq!(v.frame.guides.iter().filter(is_over).count(), 0);
        let of_a = v.frame.guides.iter().filter(|g| g.item == 0);
        assert_eq!(of_a.count(), 2, "above the table and under it");
    });
}

#[gpui_kit::test]
fn the_zoom_ends_when_its_item_is_gone_or_the_caret_leaves(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "- a\n  - b\n- e\n- f");
    let zoom = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.zoom_to(Some(0), cx)));
        draw(cx);
        assert_eq!(lines_in_view(&view, cx), [0, 1]);
    };
    zoom(cx);
    cx.update(|_, cx| view.update(cx, |v, cx| v.go_to_line(2, cx)));
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1, 2, 3]);

    zoom(cx);
    cx.simulate_keystrokes("secondary-a");
    assert_eq!(sel(&view, cx), 2..9);
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.disk_changed("- e\n- f".into(), "new".into(), cx);
        });
    });
    draw(cx);
    assert_eq!(lines_in_view(&view, cx), [0, 1]);
}

#[gpui_kit::test]
fn a_list_of_10k_items_folds_and_zooms_fast(cx: &mut TestAppContext) {
    let item = |i: usize| format!("{}- Item {i}\n", "  ".repeat(i % 5));
    let note: String = (0..10_000).map(item).collect();
    let (view, cx) = open(cx, &note);
    let mut time = |what: &str, run: &mut dyn FnMut(&mut VisualTestContext)| {
        let mut times = Vec::new();
        for _ in 0..20 {
            let start = Instant::now();
            run(cx);
            draw(cx);
            times.push(start.elapsed());
        }
        times.sort();
        println!(
            "{what}: median {:?}, p95 {:?}",
            times[10],
            p95(times.clone())
        );
        assert!(times[10] < Duration::from_millis(300), "{what}");
    };
    time("fold", &mut |cx| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.toggle_fold(5000, cx)));
    });
    time("a key", &mut |cx| cx.simulate_input("x"));
    let mut to = Some(5000);
    time("zoom", &mut |cx| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.zoom_to(to, cx)));
        to = to.xor(Some(5000));
    });
    // Each first level folded: 8,000 lines hide.
    cx.update(|_, cx| {
        view.update(cx, |v, _| {
            let kept: Vec<_> = (0..2000)
                .map(|i| (i * 5, format!("Item {}", i * 5)))
                .collect();
            v.fold_again(&kept);
        });
    });
    let mut time = |what: &str, run: &mut dyn FnMut(&mut VisualTestContext)| {
        let start = Instant::now();
        run(cx);
        draw(cx);
        println!("{what}: {:?}", start.elapsed());
    };
    time("the first frame of 2,000 folds", &mut |cx| {
        cx.update(|window, _| window.refresh());
    });
    time("a key with 2,000 folds", &mut |cx| cx.simulate_input("x"));
    // Each kept fold is some lines off, so each must be found by its words.
    let text = format!("New\n\n{}", note.replace("Item", " Item"));
    time("a new text with 2,000 folds", &mut |cx| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.set_text(&text, cx)));
    });
}
