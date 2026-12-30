use std::time::Instant;

use super::*;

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
        ("- a\n  - |b\n    - c", "shift-tab", "- a\n- |b\n  - c"),
        ("1. a\n2. b|\n3. c", "tab", "1. a\n   1. b|\n2. c"),
        ("- a|\n- b", "tab", "- a|\n- b"),
        ("- a\n|- b\n- c|", "tab", "- a\n  |- b\n  - c|"),
        ("- a\n- b|\n  - c", UP, "- b|\n  - c\n- a"),
        ("- a|\n  - c\n- b", DOWN, "- b\n- a|\n  - c"),
        ("1. |a\n2. b", DOWN, "1. b\n2. |a"),
        ("|- a\n|- b\n- c", DOWN, "- b\n|- a\n|- c"),
        ("- a\n- |b\n- c|", UP, "- |b\n- c|\n- a"),
        ("# t\n\n- a\n- b|\n\ntext", UP, "# t\n\n- b|\n- a\n\ntext"),
        ("- a\n- b|", DOWN, "- a\n- b|"),
        ("plain|\n- a", DOWN, "plain|\n- a"),
        ("- a\r\n- b|\r\n", UP, "- b|\r\n- a\r\n"),
        ("- a\r\n- b|", UP, "- b|\r\n- a"),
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
        ("flat numbers stay", "1. a|\n1. b", "1. a\n2. |\n1. b"),
        ("one level up", "- a\n  - b\n  - |", "- a\n  - b\n- |"),
        ("out of the list", "- a\n- |", "- a\n|"),
        (
            "code under it",
            "- a|\n  ```\n  - b\n  ```",
            "- a\n- |\n  ```\n  - b\n  ```",
        ),
        ("in a quote", "> - a|", "> - a\n> |"),
    ] {
        assert_eq!(after(old, "enter", cx), new, "{name}");
    }
    let all = after("- a\n  - b\n    - |", "enter enter enter", cx);
    assert_eq!(all, "- a\n  - b\n|", "each Enter leaves one level");
}

#[gpui_kit::test]
fn an_edit_of_a_long_list_is_fast(cx: &mut TestAppContext) {
    let items = (0..10_000).map(|i| format!("{}{}. x\n", "   ".repeat(i % 5), i % 5 + 1));
    let note: String = items.collect();
    let (view, cx) = open(cx, &note);
    let lines: Vec<usize> = (0..10_000).collect();
    for (name, picked) in [("one", &lines[5_000..5_001]), ("all", &lines[5..])] {
        let took = view.update(cx, |v, _| {
            let start = Instant::now();
            v.level_edit(picked, false, start).expect(name);
            start.elapsed()
        });
        assert!(took < Duration::from_secs(2), "{name}: {took:?}");
    }
}
