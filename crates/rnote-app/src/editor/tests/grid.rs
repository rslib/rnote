//! Tables that draw as tables.

use gpui_kit::component::input::{Copy, Cut, Paste, SelectAll, Undo};
use gpui_kit::{Action, ClipboardItem};

use super::super::commands::Format;
use super::super::grid::{Change, ROOM, Side};
use super::*;

const TRIP: &str =
    "Trip\n\n| Item | Who |\n| --- | ---: |\n| **Rope** | [[Mara]] |\n| Tea | Ivo |\n\nEnd";

fn run(action: impl Action, cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.dispatch_action(Box::new(action), cx));
    draw(cx);
}

/// Puts the caret after the first `words` of the note.
fn after(view: &Entity<EditorView>, words: &str, cx: &mut VisualTestContext) {
    let at = text(view, cx).find(words).expect("the words") + words.len();
    select(view, at, at, cx);
    draw(cx);
}

/// The note with a bar at the caret.
fn note(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> String {
    let mut text = text(view, cx);
    let head = head(view, cx);
    text.insert(head, '\u{2503}');
    text
}

fn keys(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(&here(keys));
    draw(cx);
}

fn typed(text: &str, cx: &mut VisualTestContext) {
    cx.simulate_input(text);
    draw(cx);
}

/// What a line shows, cell by cell. `None` for a line that is no row of a drawn table.
fn shown(view: &Entity<EditorView>, ix: usize, cx: &mut VisualTestContext) -> Option<Vec<String>> {
    view.read_with(cx, |v, _| {
        let line = v.frame.lines.iter().find(|l| l.ix == ix)?;
        let cells = line.laid.cells.iter();
        let words: Vec<String> = cells.map(|c| c.laid.wrapped.text.to_string()).collect();
        (!words.is_empty()).then_some(words)
    })
}

/// The middle of a cell in the window.
fn cell(
    view: &Entity<EditorView>,
    ix: usize,
    column: usize,
    cx: &mut VisualTestContext,
) -> Point<Pixels> {
    view.read_with(cx, |v, _| {
        let line = v.frame.lines.iter().find(|l| l.ix == ix).expect("the row");
        v.cell_box(line, column).expect("the cell").center()
    })
}

#[gpui_kit::test]
fn a_table_draws_its_cells_and_the_open_one_shows_its_marks(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    assert_eq!(shown(&view, 2, cx).unwrap(), ["Item", "Who"]);
    assert_eq!(shown(&view, 4, cx).unwrap(), ["Rope", "Mara"]);
    assert_eq!(shown(&view, 3, cx), None, "the separator has no row");
    let at = cell(&view, 4, 0, cx);
    press(cx, at, Modifiers::default(), 1);
    draw(cx);
    assert_eq!(shown(&view, 4, cx).unwrap(), ["**Rope**", "Mara"]);
    assert_eq!(text(&view, cx), TRIP, "a click changes nothing");
}

#[gpui_kit::test]
fn typing_changes_only_the_cell(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    after(&view, "Tea", cx);
    typed(" and a|b", cx);
    let want = TRIP.replace("| Tea |", r"| Tea and a\|b |");
    assert_eq!(text(&view, cx), want);
    assert_eq!(shown(&view, 5, cx).unwrap()[0], r"Tea and a\|b");
    keys("backspace backspace", cx);
    assert_eq!(
        text(&view, cx),
        want.replace(r"\|b", ""),
        "both bytes of the pipe go"
    );
    typed(" ", cx);
    let caret = view.read_with(cx, |v, _| v.head_bounds().unwrap().origin.x);
    let before = head(&view, cx) - 1;
    let end = view.read_with(cx, |v, _| v.caret_bounds(before).unwrap().origin.x);
    assert!(caret > end, "a space at the end moves the caret");
    keys("secondary-z secondary-z secondary-z", cx);
    assert_eq!(text(&view, cx), TRIP);
}

#[gpui_kit::test]
fn a_paste_stays_in_its_cell(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    after(&view, "Tea", cx);
    cx.write_to_clipboard(ClipboardItem::new_string(" one\ntwo | three\n".into()));
    run(Paste, cx);
    let want = TRIP.replace("| Tea |", r"| Tea one two \| three |");
    assert_eq!(text(&view, cx), want);

    let (view, cx) = open(cx, "|a|b|\n|-|-|");
    select(&view, 2, 2, cx);
    typed("\\", cx);
    assert_eq!(
        text(&view, cx),
        "|a\\ |b|\n|-|-|",
        "it does not escape the pipe"
    );
}

#[gpui_kit::test]
fn tab_and_return_go_from_cell_to_cell_and_make_rows(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "| A | B |\n| - | - |\n| 1 |");
    select(&view, 3, 3, cx);
    keys("tab", cx);
    assert_eq!(note(&view, cx), "| A | B\u{2503} |\n| - | - |\n| 1 |");
    keys("tab", cx);
    assert_eq!(note(&view, cx), "| A | B |\n| - | - |\n| 1\u{2503} |");
    keys("tab", cx);
    assert_eq!(
        note(&view, cx),
        "| A | B |\n| - | - |\n| 1 | \u{2503} |",
        "a short row grows"
    );
    keys("tab", cx);
    let rows = "| A | B |\n| - | - |\n| 1 |  |\n";
    assert_eq!(note(&view, cx), format!("{rows}| \u{2503} |  |"));
    keys("shift-tab shift-tab", cx);
    assert_eq!(
        note(&view, cx),
        "| A | B |\n| - | - |\n| 1\u{2503} |  |\n|  |  |"
    );
    keys("enter", cx);
    assert_eq!(note(&view, cx), format!("{rows}| \u{2503} |  |"));
    keys("enter", cx);
    assert_eq!(note(&view, cx), format!("{rows}|  |  |\n| \u{2503} |  |"));
    run(Undo, cx);
    assert_eq!(text(&view, cx), format!("{rows}|  |  |"));
    select(&view, 2, 2, cx);
    keys("shift-tab", cx);
    assert_eq!(head(&view, cx), 2, "there is no cell before the first");
}

#[gpui_kit::test]
fn the_arrows_walk_in_through_and_out(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    let mark = |words: &str| TRIP.replacen(words, &format!("{words}\u{2503}"), 1);
    select(&view, 5, 5, cx);
    keys("down", cx);
    assert_eq!(note(&view, cx), mark("\n\n| "));
    keys("down", cx);
    assert_eq!(note(&view, cx), mark(": |\n| "), "over the separator");
    keys("down down", cx);
    assert_eq!(note(&view, cx), mark("Ivo |\n"));
    keys("up", cx);
    assert_eq!(note(&view, cx), mark("[[Mara]] |\n| "), "into the last row");
}

#[gpui_kit::test]
fn left_and_right_step_over_the_marks(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    after(&view, "Item", cx);
    keys("right", cx);
    let at = |words: &str| TRIP.find(words).unwrap();
    assert_eq!(head(&view, cx), at("Who"));
    keys("left", cx);
    assert_eq!(head(&view, cx), at("Item") + 4);
    after(&view, "Who", cx);
    keys("right", cx);
    assert_eq!(head(&view, cx), at("**Rope"));
    keys("left", cx);
    assert_eq!(head(&view, cx), at("Who") + 3);
    keys("secondary-left", cx);
    assert_eq!(head(&view, cx), at("Who"));
    keys("secondary-right", cx);
    assert_eq!(head(&view, cx), at("Who") + 3);
    after(&view, "Ivo", cx);
    keys("right", cx);
    assert_eq!(head(&view, cx), at("\nEnd"), "out at the end");
    keys("left", cx);
    assert_eq!(head(&view, cx), at("Ivo") + 3, "and in again");
    keys("alt-left alt-left", cx);
    assert_eq!(head(&view, cx), at("Tea") + 3);
}

#[gpui_kit::test]
fn a_delete_never_takes_a_pipe(cx: &mut TestAppContext) {
    for (words, key) in [
        ("| ", "backspace"),
        ("| ", "alt-backspace"),
        ("| ", "secondary-backspace"),
        ("Item", "delete"),
        ("Item", "alt-delete"),
        ("Ivo", "delete"),
    ] {
        let (view, cx) = open(cx, TRIP);
        after(&view, words, cx);
        keys(key, cx);
        assert_eq!(text(&view, cx), TRIP, "{key} after {words:?}");
    }
    let (view, cx) = open(cx, "ab\n| A |\n| - |\ncd");
    select(&view, 2, 2, cx);
    keys("delete", cx);
    assert_eq!(head(&view, cx), 5, "the caret goes in");
    select(&view, 15, 15, cx);
    keys("backspace", cx);
    assert_eq!(note(&view, cx), "ab\n| A\u{2503} |\n| - |\ncd");
    let (view, cx) = open(cx, "| one two |\n| - |");
    after(&view, "two", cx);
    keys("secondary-backspace", cx);
    assert_eq!(text(&view, cx), "|  |\n| - |");
}

#[gpui_kit::test]
fn a_row_keeps_its_cells(cx: &mut TestAppContext) {
    for (old, words, key, want) in [
        (r"|a\\\|b|", r"a\\", "backspace", r"|a\ \|b|"),
        (r"|a\\|b|", r"a\\", "backspace", r"|a\ |b|"),
        ("| 1 | 2", "| 2", "backspace", "| 1 |  |"),
        ("| 1 | 2 |", "| 2", "backspace", "| 1 |  |"),
    ] {
        let head = "| A | B |\n| - | - |\n";
        let (view, cx) = open(cx, &format!("{head}{old}"));
        after(&view, words, cx);
        keys(key, cx);
        assert_eq!(text(&view, cx), format!("{head}{want}"), "{old}");
    }
    let (view, cx) = open(cx, "| A | B\n| - | - |");
    after(&view, "| B", cx);
    keys("backspace", cx);
    assert_eq!(text(&view, cx), "| A |  |\n| - | - |");
    let (view, cx) = open(cx, "| a |b\\|c|\n| - | - |");
    select(&view, 6, 6, cx);
    typed("\\", cx);
    assert_eq!(text(&view, cx), "| a |b\\ \\|c|\n| - | - |");
    typed("n", cx);
    assert_eq!(
        text(&view, cx),
        "| a |b\\n \\|c|\n| - | - |",
        "the space is behind the caret"
    );
}

#[gpui_kit::test]
fn a_selection_over_cells_empties_them_and_keeps_the_table(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    let from = TRIP.find("ope**").unwrap();
    let to = TRIP.find("Ivo").unwrap() + 1;
    let emptied = TRIP.replace("ope** | [[Mara]] |\n| Tea | I", " |  |\n|  | ");
    select(&view, from, to, cx);
    keys("backspace", cx);
    assert_eq!(text(&view, cx), emptied);
    run(Undo, cx);
    select(&view, from, to, cx);
    typed("x", cx);
    assert_eq!(text(&view, cx), emptied.replace("**R |", "**Rx |"));
    run(Undo, cx);
    select(&view, from, to, cx);
    run(Cut, cx);
    assert_eq!(text(&view, cx), emptied);
    let clip = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(clip.as_deref(), Some(&TRIP[from..to]));
    run(Undo, cx);
    select(&view, from, to, cx);
    run(Format::Bold, cx);
    assert_eq!(text(&view, cx), TRIP, "a mark does not go over cells");
}

#[gpui_kit::test]
fn a_selection_that_goes_out_of_a_table_takes_it_whole(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    select(&view, 2, TRIP.find("Tea").unwrap(), cx);
    run(Copy, cx);
    let clip = cx.read_from_clipboard().and_then(|c| c.text());
    assert!(clip.unwrap().ends_with("| Tea | Ivo |"));
    keys("backspace", cx);
    assert_eq!(text(&view, cx), "Tr\n\nEnd");
    run(Undo, cx);
    select(&view, TRIP.len(), TRIP.find("Tea").unwrap(), cx);
    keys("backspace", cx);
    assert_eq!(text(&view, cx), "Trip\n\n");
    run(Undo, cx);
    select(&view, 0, 6, cx);
    keys("backspace", cx);
    assert!(
        text(&view, cx).starts_with("| Item"),
        "a line above leaves it alone"
    );
    run(SelectAll, cx);
    keys("backspace", cx);
    assert_eq!(text(&view, cx), "");
}

#[gpui_kit::test]
fn escape_leaves_the_table_and_makes_room_under_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    after(&view, "Rope", cx);
    keys("escape", cx);
    assert_eq!(head(&view, cx), TRIP.find("\nEnd").unwrap());
    let table = "| A |\n| - |\n| 1 |";
    for key in ["escape", "down"] {
        let (view, cx) = open(cx, table);
        after(&view, "1", cx);
        keys(key, cx);
        assert_eq!(note(&view, cx), format!("{table}\n\u{2503}"));
        typed("x", cx);
        assert_eq!(text(&view, cx), format!("{table}\n\nx"), "it is no row");
    }
    let (view, cx) = open(cx, table);
    select(&view, 2, 2, cx);
    keys("up", cx);
    assert_eq!(note(&view, cx), format!("\u{2503}\n{table}"));
}

#[gpui_kit::test]
fn a_table_typed_by_hand_draws_after_its_separator(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    typed("| A | B |", cx);
    keys("enter", cx);
    typed("| - | - |", cx);
    assert_eq!(
        shown(&view, 0, cx),
        None,
        "not while the separator is typed"
    );
    keys("enter", cx);
    assert_eq!(note(&view, cx), "| A | B |\n| - | - |\n| \u{2503} |  |");
    assert_eq!(shown(&view, 0, cx).unwrap(), ["A", "B"]);
}

#[gpui_kit::test]
fn the_slash_menu_makes_a_table_and_a_cell_has_no_slash_menu(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    typed("/table", cx);
    keys("enter", cx);
    assert_eq!(note(&view, cx), "| \u{2503} |  |\n| --- | --- |\n|  |  |");
    typed("/", cx);
    assert!(view.read_with(cx, |v, _| v.completion.is_none()));
    run(Format::Heading(1), cx);
    run(Format::Bullets, cx);
    run(Format::Task, cx);
    assert_eq!(text(&view, cx), "| / |  |\n| --- | --- |\n|  |  |");
    run(Format::Block("divider"), cx);
    assert_eq!(text(&view, cx), "| / |  |\n| --- | --- |\n|  |  |\n\n---");
}

#[gpui_kit::test]
fn the_markdown_shows_until_the_caret_leaves(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    after(&view, "Tea", cx);
    let raw = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.show_markdown(cx)));
        draw(cx);
        assert_eq!(shown(&view, 2, cx), None);
        assert_eq!(shown(&view, 5, cx), None);
    };
    raw(cx);
    typed("|", cx);
    assert!(
        text(&view, cx).contains("| Tea| |"),
        "the signs are the user's own"
    );
    keys("backspace", cx);
    keys("escape", cx);
    assert!(shown(&view, 5, cx).is_some(), "Escape draws it again");
    raw(cx);
    select(&view, 0, 0, cx);
    keys("right", cx);
    assert!(shown(&view, 5, cx).is_some());
    cx.update(|_, cx| view.update(cx, |v, cx| v.set_source_mode(true, cx)));
    draw(cx);
    assert_eq!(shown(&view, 5, cx), None);
}

#[gpui_kit::test]
fn a_change_of_the_table_is_one_undo_step(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    after(&view, "Tea", cx);
    let mut change = |change, to, want: &str| {
        cx.update(|_, cx| view.update(cx, |v, cx| v.run_change(5, change, to, cx)));
        draw(cx);
        assert!(note(&view, cx).contains(want), "{}", note(&view, cx));
        run(Undo, cx);
        assert_eq!(text(&view, cx), TRIP);
    };
    change(
        Change::SwapRows(2),
        (2, 0),
        "---: |\n| Tea\u{2503} | Ivo |\n| **Rope**",
    );
    change(Change::AddColumn(1), (0, 1), "| Item | \u{2503} | Who |\n");
    change(Change::DeleteColumn(1), (3, 0), "| Item |\n| --- |\n");
    change(
        Change::Align(0, Side::Center),
        (3, 0),
        "\n| :---: | ---: |\n",
    );
}

#[gpui_kit::test]
fn the_buttons_add_a_row_and_a_column(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, TRIP);
    let at = cell(&view, 5, 0, cx);
    cx.simulate_mouse_move(at, None, Modifiers::default());
    draw(cx);
    let button = cx
        .debug_bounds("table-add-row")
        .expect("a button under the table");
    press(cx, button.center(), Modifiers::default(), 1);
    draw(cx);
    assert!(note(&view, cx).contains("| Tea | Ivo |\n| \u{2503} |  |\n\nEnd"));
    let button = cx
        .debug_bounds("table-add-column")
        .expect("a button beside it");
    press(cx, button.center(), Modifiers::default(), 1);
    draw(cx);
    assert!(note(&view, cx).contains("| Item | Who | \u{2503} |\n"));
    cx.simulate_mouse_move(point(px(5.0), px(5.0)), None, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("table-add-row").is_none());
}

#[test]
fn a_wide_table_scrolls_to_the_side_and_the_caret_stays_in_view() {
    let mut cx = text_cx();
    let row = |word: &str| format!("|{}\n", format!(" {word} |").repeat(9));
    let table = row("Measurements") + &row("---") + &row("1,204");
    let (view, cx) = open(&mut cx, &table);
    let dx = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.frame.lines[0].dx);
    assert_eq!(dx(cx), px(0.0));
    let at = cell(&view, 2, 1, cx);
    let wheel = |x: f32, y: f32, cx: &mut VisualTestContext| {
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            ..Default::default()
        });
        draw(cx);
    };
    wheel(-60.0, 5.0, cx);
    assert_eq!(dx(cx), px(60.0));
    let last = table.len() - 3;
    select(&view, last, last, cx);
    draw(cx);
    let caret = view.read_with(cx, |v, _| v.head_bounds().unwrap());
    let right = view.read_with(cx, |v, _| v.frame.bounds.left() + v.laid_width);
    assert!(dx(cx) > px(60.0) && caret.left() < right);
    let (hit, _) = view.read_with(cx, |v, _| v.hit_at(caret.center(), false));
    assert_eq!(hit, last, "a click hits what shows");
}

#[test]
fn long_words_wrap_in_a_column_and_the_table_fills_the_text_width() {
    let mut cx = text_cx();
    let long = "Enough for twelve days and one more day to be safe on the way back ".repeat(3);
    let (view, cx) = open(
        &mut cx,
        &format!("| Item | Notes |\n| - | -: |\n| Tea | {long}|\n"),
    );
    let (width, rows, at) = view.read_with(cx, |v, _| {
        let row = &v.frame.lines[2].laid;
        let last = &row.cells[1];
        (last.x + last.w, last.laid.rows(), last.start)
    });
    assert_eq!(width, px(WIDTH));
    assert!(rows > 1);
    let start = view.read_with(cx, |v, _| v.frame.lines[2].start);
    for byte in [0, 20, 70, 150] {
        let at = start + at + byte;
        let caret = view.read_with(cx, |v, _| v.caret_bounds(at).unwrap());
        let point = point(caret.left(), caret.center().y);
        let hit = view.read_with(cx, |v, _| v.hit_at(point, false).0);
        assert_eq!(hit, at, "a click and a caret agree on the right side too");
    }
}

#[gpui_kit::test]
fn lines_with_pipes_that_are_no_table_stay_as_typed(cx: &mut TestAppContext) {
    let (view, cx) = open(
        cx,
        "| a | b |\n| - |\n\n```\n| a |\n| - |\n```\n\n| x |\n| y |\n| - |\n",
    );
    for ix in [0, 1, 4, 5, 8] {
        assert_eq!(shown(&view, ix, cx), None, "line {ix}");
    }
    assert_eq!(
        shown(&view, 9, cx).unwrap(),
        ["y"],
        "the line over the separator is the head"
    );
    let extra = view.read_with(cx, |v, _| {
        let head = v.frame.lines.iter().find(|l| l.ix == 9);
        head.unwrap().laid.extra
    });
    assert_eq!(extra, ROOM, "a head alone is the last row");
}

#[gpui_kit::test]
fn a_long_table_shapes_only_the_rows_in_view(cx: &mut TestAppContext) {
    let rows: String = (0..5000).map(|i| format!("| row {i} | {i} |\n")).collect();
    let (view, cx) = open(cx, &format!("| A | B |\n| - | - |\n{rows}"));
    let before = view.read_with(cx, |v, _| v.shaped_lines());
    assert!(before < 60, "{before}");
    after(&view, "row 3", cx);
    typed("x", cx);
    let shaped = view.read_with(cx, |v, _| v.shaped_lines()) - before;
    assert!(shaped < 6, "a key shapes its row, not the table: {shaped}");
}

/// What keys and commands do beside a table: it stays a table and takes no text as a row.
#[gpui_kit::test]
fn an_edit_beside_a_table_keeps_it(cx: &mut TestAppContext) {
    const T: &str = "| A |\n| - |\n| b |";
    let end = T.len();
    for (old, at, key, want, caret) in [
        ("\n\nEnd", end + 2, "alt-backspace", "\n\nEnd", end + 1),
        ("\n\n\nEnd", end + 3, "alt-backspace", "\n\nEnd", end + 2),
        ("\n\nEnd", end + 2, "backspace", "\n\nEnd", end + 1),
        ("\n\nEnd", end + 1, "backspace", "\n\nEnd", end - 2),
        ("\n\nEnd", end + 1, "delete", "\n\nEnd", end + 2),
        ("\n\n\nEnd", end + 1, "delete", "\n\nEnd", end + 1),
        ("\n", end + 1, "backspace", "", end - 2),
        (
            "\n\nEnd",
            end + 2,
            "secondary-backspace",
            "\n\nEnd",
            end + 1,
        ),
    ] {
        let (view, cx) = open(cx, &format!("{T}{old}"));
        select(&view, at, at, cx);
        keys(key, cx);
        assert_eq!(text(&view, cx), format!("{T}{want}"), "{key} at {at}");
        assert_eq!(head(&view, cx), caret, "{key} at {at} of {old:?}");
    }
    let (view, cx) = open(cx, &format!("Trip\n\n{T}"));
    select(&view, 4, 4, cx);
    keys("alt-delete", cx);
    assert_eq!(text(&view, cx), format!("Trip\n{T}"));
    for (old, from, to, key, want) in [
        (format!("ab\n{T}"), 0, 3, "x", format!("x\n{T}")),
        (format!("ab\n{T}"), 1, 3, "backspace", format!("a\n{T}")),
        (format!("ab\n{T}"), 0, 3, "backspace", T.to_string()),
        (
            format!("{T}\n\nEnd"),
            end + 1,
            end + 3,
            "x",
            format!("{T}\n\nxnd"),
        ),
        (
            format!("{T}\n\n{T}"),
            end + 1,
            end + 2,
            "backspace",
            format!("{T}\n\n{T}"),
        ),
        (
            format!("{T}\nabc\n{T}"),
            end + 1,
            end + 5,
            "backspace",
            format!("{T}\n\n{T}"),
        ),
        (
            "| A |\n| - |\n| 1 \\|\n\nEnd".into(),
            18,
            20,
            "backspace",
            "End".into(),
        ),
        (T.into(), 11, 12, "backspace", T.into()),
        (T.into(), 11, 15, "x", "| A |\n| - |\n| x |".into()),
    ] {
        let (view, cx) = open(cx, &old);
        select(&view, from, to, cx);
        keys(key, cx);
        assert_eq!(text(&view, cx), want, "{key} over {from}..{to}");
    }
    let (view, cx) = open(cx, "ab\n| A |\n| - |");
    select(&view, 2, 2, cx);
    keys("shift-right secondary-backspace", cx);
    assert_eq!(text(&view, cx), "ab", "all of what is selected goes");
    const NEW: &str = "|  |  |\n| --- | --- |\n|  |  |";
    for (old, at, want) in [
        (format!("{T}\n"), end + 1, format!("{T}\n\n{NEW}")),
        (format!("\n{T}"), 0, format!("{NEW}\n\n{T}")),
    ] {
        let (view, cx) = open(cx, &old);
        select(&view, at, at, cx);
        run(Format::Block("table"), cx);
        assert_eq!(text(&view, cx), want);
    }
    let (view, cx) = open(cx, &format!("\n{T}"));
    typed("/table", cx);
    keys("enter", cx);
    assert_eq!(text(&view, cx), format!("{NEW}\n\n{T}"));
}

#[gpui_kit::test]
fn the_first_key_goes_in_a_cell(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "| A | B |\n| - | - |");
    typed("x", cx);
    assert_eq!(text(&view, cx), "| xA | B |\n| - | - |");
    let (indented, cx) = open(cx, "  | A |\n  | - |");
    typed("(", cx);
    assert_eq!(text(&indented, cx), "  | (A |\n  | - |");
    let (view, cx) = open(cx, "| xA | B |\n| - | - |");
    view.update(cx, |v, cx| v.set_source_mode(true, cx));
    select(&view, 0, 0, cx);
    view.update(cx, |v, cx| v.set_source_mode(false, cx));
    draw(cx);
    typed("y", cx);
    assert_eq!(text(&view, cx), "| yxA | B |\n| - | - |");
}

#[gpui_kit::test]
fn an_input_method_stays_in_its_cell(cx: &mut TestAppContext) {
    let compose = |view: &Entity<EditorView>, cx: &mut VisualTestContext| {
        for (word, is_end) in [("n", false), ("ni", false), ("\u{4f60}", true)] {
            cx.update(|window, cx| {
                view.update(cx, |v, cx| match is_end {
                    true => v.replace_text_in_range(None, word, window, cx),
                    false => v.replace_and_mark_text_in_range(None, word, None, window, cx),
                });
            });
            draw(cx);
        }
    };
    let (view, cx) = open(cx, TRIP);
    let (from, to) = (TRIP.find("ope**").unwrap(), TRIP.find("Ivo").unwrap() + 1);
    select(&view, from, to, cx);
    compose(&view, cx);
    let want = TRIP.replace("ope** | [[Mara]] |\n| Tea | I", "\u{4f60} |  |\n|  | ");
    assert_eq!(text(&view, cx), want);
    let (view, cx) = open(cx, "| a\\|b |\n| - |\n\nEnd");
    select(&view, 4, 4, cx);
    compose(&view, cx);
    assert_eq!(text(&view, cx), "| a\u{4f60}\\|b |\n| - |\n\nEnd");
    let (view, cx) = open(cx, "| a |\n| - |\n");
    select(&view, 12, 12, cx);
    compose(&view, cx);
    assert_eq!(text(&view, cx), "| a |\n| - |\n\n\u{4f60}");
}

#[gpui_kit::test]
fn the_last_pipe_of_a_row_is_not_selected(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "| A |\n| - |\n|a.|");
    select(&view, 13, 16, cx);
    keys("backspace", cx);
    assert_eq!(text(&view, cx), "| A |\n| - |\n||");
    let (view, cx) = open(cx, "| A |\n| - |\n| x\\|");
    select(&view, 14, 17, cx);
    typed("y", cx);
    assert_eq!(text(&view, cx), "| A |\n| - |\n| y |");
}

/// Keys at random in a table leave each row its cells, and undo gives the first text back.
#[gpui_kit::test]
fn no_key_breaks_a_table(cx: &mut TestAppContext) {
    use rand::{Rng, SeedableRng, rngs::StdRng};
    const TABLES: &[&str] = &[
        "ab\n\n| It\u{e9} | Who |\n| --- | :-: |\n| **R\u{4f60}** | a\\|b |\n|x|\n| `c` | [[Mara]] | more\n\ncd",
        "|a|Who|\n|-|-|\n|a\\\\|b\\|c|\n|||",
        "ab\n  | A | Who\n  | - | -\n  | 1 | 2\n\ncd",
        "| Who |\n| - |\n| 1 |\n\n\n| A | B |\n| - | - |",
    ];
    const KEYS: &[&str] = &[
        "left",
        "right",
        "up",
        "down",
        "shift-left",
        "shift-right",
        "shift-up",
        "shift-down",
        "backspace",
        "delete",
        "alt-backspace",
        "alt-delete",
        "secondary-backspace",
        "alt-left",
        "alt-right",
        "secondary-left",
        "secondary-right",
        "tab",
        "shift-tab",
        "enter",
        "shift-enter",
        "secondary-b",
        "secondary-e",
        "secondary-enter",
        "secondary-z",
        "secondary-shift-z",
        "escape",
    ];
    const WORDS: &[&str] = &[
        "a",
        " ",
        "|",
        "\\",
        "*",
        "`",
        "[",
        "\u{4f60}",
        "\u{1f600}",
        "/",
        "#",
        "-",
    ];
    // Such a table shows its Markdown, and the keys do there what they do in any text.
    let on_separator = |v: &EditorView| {
        let ix = v.editor.buffer().byte_to_line(v.head());
        let grid = v.grid_at(ix).filter(|grid| grid.separator() == ix);
        grid.is_some() && v.drawn_grid(ix).is_none()
    };
    // How many cells each row of each table has.
    let tables = |v: &EditorView| -> Vec<Vec<usize>> {
        let mut out: Vec<Vec<usize>> = Vec::new();
        let mut last = None;
        for ix in 0..v.editor.buffer().line_count() {
            let Some(grid) = v.grid_at(ix) else {
                continue;
            };
            if last.replace(grid.lines.start) != Some(grid.lines.start) {
                out.push(Vec::new());
            }
            let count = super::super::grid::cells(&v.line_text(ix)).len();
            out.last_mut().unwrap().push(count);
        }
        out
    };
    for seed in 0..24 {
        let mut rng = StdRng::seed_from_u64(seed);
        let table = TABLES[seed as usize % TABLES.len()];
        let (view, cx) = open(cx, table);
        if seed % 2 == 0 {
            after(&view, "Who", cx);
        }
        let mut log = Vec::new();
        for _ in 0..60 {
            let old = text(&view, cx);
            let (is_checked, is_cell, was) = view.read_with(cx, |v, _| {
                let s = v.editor.selections().iter().next().unwrap();
                let buf = v.editor.buffer();
                let mut lines = buf.byte_to_line(s.start())..=buf.byte_to_line(s.end());
                let grid = v.spot(s.start()).map(|spot| spot.grid);
                let all = grid.map(|grid| v.lines_bytes(&grid.lines));
                let is_in = v.spot(s.end()).is_some() && all.is_some_and(|all| all != s.range());
                let is_out = lines.all(|ix| v.grid_at(ix).is_none());
                let is_typed = on_separator(v);
                let is_cell = v.spot(s.start()).is_some();
                (
                    !is_typed && (is_in || is_out || s.is_empty()),
                    is_cell,
                    tables(v),
                )
            });
            match rng.random_range(0..10) {
                0..6 => {
                    let key = KEYS[rng.random_range(0..KEYS.len())];
                    log.push(key);
                    keys(key, cx);
                }
                6 => {
                    log.push("compose");
                    for word in ["n", "\u{4f60}"] {
                        cx.update(|window, cx| {
                            view.update(cx, |v, cx| {
                                v.replace_and_mark_text_in_range(None, word, None, window, cx);
                            });
                        });
                        draw(cx);
                    }
                    cx.update(|window, cx| view.update(cx, |v, cx| v.unmark_text(window, cx)));
                }
                7..9 => {
                    let word = WORDS[rng.random_range(0..WORDS.len())];
                    log.push(word);
                    typed(word, cx);
                }
                _ => {
                    log.push("paste");
                    cx.write_to_clipboard(ClipboardItem::new_string("p\n| q |\\".into()));
                    run(Paste, cx);
                }
            }
            let new = text(&view, cx);
            let last = *log.last().unwrap();
            // A code fence over a table makes it code, and a pipe makes a text line a row.
            let is_checked = is_checked
                && (last != "|" || is_cell)
                && !last.ends_with('z')
                && !new.contains("```");
            if is_checked && new != old {
                let now = view.read_with(cx, |v, _| tables(v));
                let is_fill = last == "tab" || last.ends_with("enter");
                let is_kept = |(was, now): (&Vec<usize>, &Vec<usize>)| {
                    let mut rows = was.iter().zip(now);
                    was.len() <= now.len() && rows.all(|(was, now)| was == now || is_fill)
                };
                assert!(
                    was.len() <= now.len() && was.iter().zip(&now).all(is_kept),
                    "seed {seed}, {log:?}\n{old}\n-- {last}\n{new}"
                );
            }
            view.read_with(cx, |v, _| {
                if is_checked {
                    assert!(
                        !on_separator(v),
                        "seed {seed}, {log:?}\n{old}\n-- {last}\n{new}"
                    );
                }
                for s in v.editor.selections().iter().filter(|s| s.is_empty()) {
                    if let Some(spot) = v.spot(s.head) {
                        assert!(spot.at >= spot.words().start, "seed {seed}, {log:?}\n{new}");
                    }
                }
            });
        }
        for _ in 0..200 {
            keys("secondary-z", cx);
        }
        assert_eq!(text(&view, cx), table, "seed {seed}, {log:?}");
    }
}
