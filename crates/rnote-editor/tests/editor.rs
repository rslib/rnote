use std::time::{Duration, Instant};

use rnote_editor::motion::Motion;
use rnote_editor::{Editor, Selection, Selections};

fn ms(t0: Instant, n: u64) -> Instant {
    t0 + Duration::from_millis(n)
}

fn editor(text: &str, at: usize) -> Editor {
    let mut e = Editor::new(text);
    e.set_selections(Selections::new(vec![Selection::cursor(at)]));
    e
}

fn heads(e: &Editor) -> Vec<usize> {
    e.selections().iter().map(|s| s.head).collect()
}

#[test]
fn insert_types_at_the_cursor() {
    let t0 = Instant::now();
    let mut e = editor("ad", 1);
    assert!(e.insert("bc", t0));
    assert_eq!(e.text(), "abcd");
    assert_eq!(heads(&e), [3]);
}

#[test]
fn insert_replaces_the_selection() {
    let t0 = Instant::now();
    let mut e = Editor::new("hello world");
    e.set_selections(Selections::new(vec![Selection::new(0, 5)]));
    e.insert("bye", t0);
    assert_eq!(e.text(), "bye world");
    assert_eq!(heads(&e), [3]);
}

#[test]
fn insert_at_every_cursor() {
    let t0 = Instant::now();
    let mut e = Editor::new("ab\ncd");
    e.set_selections(Selections::new(vec![
        Selection::cursor(2),
        Selection::cursor(5),
    ]));
    e.insert("!", t0);
    assert_eq!(e.text(), "ab!\ncd!");
    assert_eq!(heads(&e), [3, 7]);
    assert!(e.undo());
    assert_eq!(e.text(), "ab\ncd");
    assert_eq!(heads(&e), [2, 5]);
    assert!(e.redo());
    assert_eq!(e.text(), "ab!\ncd!");
    assert_eq!(heads(&e), [3, 7]);
}

#[test]
fn newline_splits_the_line() {
    let t0 = Instant::now();
    let mut e = editor("ab", 1);
    e.newline(t0);
    assert_eq!(e.text(), "a\nb");
    assert_eq!(heads(&e), [2]);
}

#[test]
fn crlf_moves_and_deletes_as_one_character() {
    let now = Instant::now();
    for sep in ["\r\n", "\n", "\r"] {
        let text = format!("é{sep}b\r\nc");
        let mut e = editor(&text, 2);
        e.move_by(Motion::CharRight);
        assert_eq!(heads(&e), [2 + sep.len()]);
        e.move_by(Motion::CharLeft);
        assert_eq!(heads(&e), [2]);
        e.move_by(Motion::WordRight);
        assert_eq!(heads(&e), [3 + sep.len()]);
        e.move_by(Motion::WordLeft);
        e.extend_by(Motion::CharLeft);
        assert_eq!(e.copy(), sep);
        e.move_by(Motion::CharRight);
        assert!(e.backspace(now));
        assert_eq!(e.text(), "éb\r\nc");
        let mut e = editor(&text, 2);
        assert!(e.delete_forward(now));
        assert_eq!(e.text(), "éb\r\nc");
    }
}

#[test]
fn crlf_cannot_be_split_by_typing_at_a_selection_endpoint() {
    for sel in [
        Selection::cursor(2),
        Selection::new(0, 2),
        Selection::new(2, 0),
    ] {
        let mut e = Editor::new("a\r\nb\r\nc");
        e.set_selections(Selections::new(vec![sel]));
        e.insert("!", Instant::now());
        assert_eq!(
            e.text(),
            if sel.is_empty() {
                "a!\r\nb\r\nc"
            } else {
                "!\r\nb\r\nc"
            }
        );
    }
}

#[test]
fn backspace_removes_one_char() {
    let t0 = Instant::now();
    let mut e = editor("na\u{ed}ve", 4);
    assert!(e.backspace(t0));
    assert_eq!(e.text(), "nave");
    assert_eq!(heads(&e), [2]);
}

#[test]
fn backspace_removes_the_selection() {
    let t0 = Instant::now();
    let mut e = Editor::new("abcdef");
    e.set_selections(Selections::new(vec![Selection::new(4, 1)]));
    e.backspace(t0);
    assert_eq!(e.text(), "aef");
    assert_eq!(heads(&e), [1]);
}

#[test]
fn backspace_at_the_start_does_nothing_and_leaves_no_history() {
    let t0 = Instant::now();
    let mut e = editor("abc", 0);
    assert!(!e.backspace(t0));
    assert_eq!(e.text(), "abc");
    assert!(!e.undo());
}

#[test]
fn delete_forward_removes_one_char() {
    let t0 = Instant::now();
    let mut e = editor("\u{65e5}\u{672c}", 0);
    assert!(e.delete_forward(t0));
    assert_eq!(e.text(), "\u{672c}");
    assert!(!editor("ab", 2).delete_forward(t0));
}

#[test]
fn word_deletes() {
    let t0 = Instant::now();
    let mut e = editor("foo bar", 7);
    e.backspace_word(t0);
    assert_eq!(e.text(), "foo ");
    let mut e = editor("foo bar", 0);
    e.delete_word_forward(t0);
    assert_eq!(e.text(), " bar");
    assert!(!editor("foo", 0).backspace_word(t0));
    assert!(!editor("foo", 3).delete_word_forward(t0));
}

#[test]
fn deletes_that_overlap_merge_into_one() {
    let t0 = Instant::now();
    let mut e = Editor::new("abc def");
    e.set_selections(Selections::new(vec![
        Selection::cursor(5),
        Selection::cursor(7),
    ]));
    e.backspace_word(t0);
    assert_eq!(e.text(), "abc ");
    assert_eq!(heads(&e), [4]);
    e.undo();
    assert_eq!(e.text(), "abc def");
}

#[test]
fn adjacent_cursors_delete_both_chars() {
    let t0 = Instant::now();
    let mut e = Editor::new("abc");
    e.set_selections(Selections::new(vec![
        Selection::cursor(1),
        Selection::cursor(2),
    ]));
    e.backspace(t0);
    assert_eq!(e.text(), "c");
    assert_eq!(heads(&e), [0]);
    e.undo();
    assert_eq!(e.text(), "abc");
    assert_eq!(heads(&e), [1, 2]);
}

#[test]
fn select_all_copy_and_cut() {
    let t0 = Instant::now();
    let mut e = Editor::new("hello world");
    e.select_all();
    assert_eq!(e.copy(), "hello world");
    e.set_selections(Selections::new(vec![Selection::new(0, 5)]));
    assert_eq!(e.cut(t0), "hello");
    assert_eq!(e.text(), " world");
    assert!(e.undo());
    assert_eq!(e.text(), "hello world");
}

#[test]
fn copy_joins_the_selected_ranges_and_skips_cursors() {
    let mut e = Editor::new("abc def ghi");
    e.set_selections(Selections::new(vec![
        Selection::new(0, 3),
        Selection::cursor(5),
        Selection::new(8, 11),
    ]));
    assert_eq!(e.copy(), "abc\nghi");
    e.set_selections(Selections::new(vec![Selection::cursor(2)]));
    assert_eq!(e.copy(), "");
}

#[test]
fn set_selections_clamps_and_snaps_to_chars() {
    let mut e = Editor::new("a\u{3a3}b");
    e.set_selections(Selections::new(vec![Selection::new(2, 99)]));
    let s = e.selections().iter().next().copied().unwrap();
    assert_eq!((s.anchor, s.head), (1, 4));
}

#[test]
fn typing_inside_a_second_is_one_undo_step() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.insert("b", ms(t0, 400));
    e.insert("c", ms(t0, 800));
    assert_eq!(e.text(), "abc");
    assert!(e.undo());
    assert_eq!(e.text(), "");
    assert!(!e.undo());
    assert!(e.redo());
    assert_eq!(e.text(), "abc");
}

#[test]
fn the_pause_is_measured_from_the_last_edit() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.insert("b", ms(t0, 900));
    e.insert("c", ms(t0, 1800));
    assert_eq!(e.text(), "abc");
    e.undo();
    assert_eq!(e.text(), "");
}

#[test]
fn a_pause_of_a_second_starts_a_new_step() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.insert("b", ms(t0, 1000));
    e.insert("c", ms(t0, 1100));
    assert_eq!(e.text(), "abc");
    e.undo();
    assert_eq!(e.text(), "a");
    e.undo();
    assert_eq!(e.text(), "");
}

#[test]
fn a_selection_move_ends_the_step() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.move_by(Motion::CharLeft);
    e.insert("b", ms(t0, 10));
    assert_eq!(e.text(), "ba");
    e.undo();
    assert_eq!(e.text(), "a");
    assert_eq!(heads(&e), [0]);
    e.undo();
    assert_eq!(e.text(), "");
    assert_eq!(heads(&e), [0]);
}

#[test]
fn extending_or_select_all_also_ends_the_step() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.extend_by(Motion::CharLeft);
    e.insert("b", ms(t0, 10));
    assert_eq!(e.text(), "b");
    e.undo();
    assert_eq!(e.text(), "a");

    let mut e = Editor::new("");
    e.insert("a", t0);
    e.select_all();
    e.insert("b", ms(t0, 10));
    e.undo();
    assert_eq!(e.text(), "a");
}

#[test]
fn commit_ends_the_step() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.commit();
    e.insert("b", ms(t0, 10));
    e.undo();
    assert_eq!(e.text(), "a");
}

#[test]
fn undo_restores_the_selections_from_before_the_edit() {
    let t0 = Instant::now();
    let mut e = Editor::new("hello");
    e.set_selections(Selections::new(vec![Selection::new(1, 4)]));
    e.insert("X", t0);
    assert_eq!(e.text(), "hXo");
    e.undo();
    assert_eq!(e.text(), "hello");
    let s = e.selections().iter().next().copied().unwrap();
    assert_eq!((s.anchor, s.head), (1, 4));
    e.redo();
    assert_eq!(heads(&e), [2]);
}

#[test]
fn a_new_edit_clears_redo() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.undo();
    e.insert("b", ms(t0, 10));
    assert!(!e.redo());
    assert_eq!(e.text(), "b");
}

#[test]
fn a_selection_move_keeps_redo() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.undo();
    e.move_by(Motion::DocEnd);
    assert!(e.redo());
    assert_eq!(e.text(), "a");
}

#[test]
fn undo_and_redo_on_a_fresh_editor_do_nothing() {
    let mut e = Editor::new("abc");
    assert!(!e.undo());
    assert!(!e.redo());
    assert_eq!(e.text(), "abc");
}

#[test]
fn undo_closes_the_open_step_first() {
    let t0 = Instant::now();
    let mut e = Editor::new("");
    e.insert("a", t0);
    e.commit();
    e.insert("b", ms(t0, 10));
    assert!(e.undo());
    assert!(e.undo());
    assert_eq!(e.text(), "");
    assert!(e.redo());
    assert!(e.redo());
    assert_eq!(e.text(), "ab");
}

#[test]
fn move_by_and_extend_by_change_the_selection() {
    let mut e = Editor::new("abc def");
    e.move_by(Motion::WordRight);
    assert_eq!(heads(&e), [3]);
    e.extend_by(Motion::WordRight);
    let s = e.selections().iter().next().copied().unwrap();
    assert_eq!((s.anchor, s.head), (3, 7));
}

#[test]
fn a_remote_change_is_not_an_undo_step() {
    let t0 = Instant::now();
    let mut e = editor("one\n\ntwo\n", 3);
    e.insert(" mine", t0);
    let edits = e.apply_remote("one mine\n\nTWO\n");
    assert_eq!(edits, vec![(10..13, 3)]);
    assert_eq!(e.text(), "one mine\n\nTWO\n");
    assert!(e.undo(), "the local edit is still there to undo");
    assert_eq!(e.text(), "one\n\nTWO\n", "undo keeps the remote change");
    assert!(!e.undo(), "the remote change is no step");
    assert!(e.redo());
    assert_eq!(e.text(), "one mine\n\nTWO\n");
}

#[test]
fn a_remote_change_closes_the_open_step() {
    let t0 = Instant::now();
    let mut e = editor("ab\ncd\n", 2);
    e.insert("1", t0);
    e.apply_remote("ab1\ncd\nef\n");
    e.insert("2", ms(t0, 10));
    assert!(e.undo());
    assert_eq!(
        e.text(),
        "ab1\ncd\nef\n",
        "the edit after it is its own step"
    );
    assert!(e.undo());
    assert_eq!(e.text(), "ab\ncd\nef\n");
}

#[test]
fn a_remote_change_before_an_edit_shifts_its_undo() {
    let t0 = Instant::now();
    let mut e = editor("aa\nbb\n", 5);
    e.insert("X", t0);
    e.commit();
    e.apply_remote("zzz\naa\nbbX\n");
    assert_eq!(heads(&e), [10], "the cursor moves with the text");
    assert!(e.undo());
    assert_eq!(e.text(), "zzz\naa\nbb\n");
    assert_eq!(heads(&e), [9], "the selection before the edit moves too");
}

#[test]
fn a_remote_change_over_an_edit_drops_it_and_older_steps() {
    let t0 = Instant::now();
    let mut e = editor("aa\nbb\n", 0);
    e.insert("1", t0);
    e.commit();
    e.set_selections(Selections::new(vec![Selection::cursor(5)]));
    e.insert("2", ms(t0, 10));
    e.commit();
    e.set_selections(Selections::new(vec![Selection::cursor(8)]));
    e.insert("3", ms(t0, 20));
    e.commit();
    assert_eq!(e.text(), "1aa\nb2b\n3");
    e.apply_remote("1aa\nBB\n3");
    assert!(e.undo(), "the step after the remote change stays");
    assert_eq!(e.text(), "1aa\nBB\n");
    assert!(!e.undo(), "the step under it and the older ones go");
    assert_eq!(e.text(), "1aa\nBB\n");
}

#[test]
fn a_remote_change_rebases_redo() {
    let t0 = Instant::now();
    let mut e = editor("aa\nbb\n", 4);
    e.insert("X", t0);
    assert!(e.undo());
    e.apply_remote("zz\naa\nbb\n");
    assert!(e.redo());
    assert_eq!(e.text(), "zz\naa\nbXb\n");
    assert!(e.undo());
    e.apply_remote("zz\naa\nBB\n");
    assert!(!e.redo(), "a remote change where the redo goes drops it");
    assert_eq!(e.text(), "zz\naa\nBB\n");
}

#[test]
fn undo_cannot_take_back_a_change_both_sides_made() {
    let t0 = Instant::now();
    let mut e = editor("one\n", 3);
    e.insert("!", t0);
    let edits = e.apply_merge("one!\n", "one\n", "one!\n");
    assert!(edits.is_empty(), "the merge moved no byte");
    assert!(
        !e.undo(),
        "the other writer made the same edit, so undo must not drop it"
    );
    assert_eq!(e.text(), "one!\n");
}

#[test]
fn a_merge_keeps_undo_of_an_edit_the_other_side_did_not_touch() {
    let t0 = Instant::now();
    let mut e = editor("one\n\ntwo\n", 3);
    e.insert("!", t0);
    e.apply_merge("one!\n\nTWO\n", "one\n\ntwo\n", "one\n\nTWO\n");
    assert!(e.undo());
    assert_eq!(e.text(), "one\n\nTWO\n");
}

#[test]
fn undo_cannot_bring_back_text_both_sides_deleted() {
    let t0 = Instant::now();
    let mut e = editor("ABC\n", 2);
    assert!(e.backspace(t0));
    assert_eq!(e.text(), "AC\n");
    let edits = e.apply_merge("AC\n", "ABC\n", "AC\n");
    assert!(edits.is_empty(), "the merge moved no byte");
    assert!(
        !e.undo(),
        "the other writer deleted B too, so undo must not bring it back"
    );
    assert_eq!(e.text(), "AC\n");
}

#[test]
fn a_merge_keeps_undo_of_a_delete_next_to_an_insert() {
    let t0 = Instant::now();
    let mut e = editor("ABC\n", 2);
    e.backspace(t0);
    e.apply_merge("AXC\n", "ABC\n", "ABXC\n");
    assert!(
        e.undo(),
        "an insert by the other writer is no shared delete"
    );
    assert_eq!(e.text(), "AXBC\n");
}

#[test]
fn replace_is_its_own_step_and_keeps_the_selections_through_undo_and_redo() {
    let t0 = Instant::now();
    let mut e = editor("ab [ ] cd", 1);
    e.insert("y", t0);
    assert!(e.replace(5..6, "x", ms(t0, 10)));
    assert_eq!(e.text(), "ayb [x] cd");
    assert_eq!(heads(&e), [2]);
    assert!(e.undo());
    assert_eq!(e.text(), "ayb [ ] cd");
    assert_eq!(heads(&e), [2]);
    assert!(e.redo());
    assert_eq!(e.text(), "ayb [x] cd");
    assert_eq!(heads(&e), [2]);
    assert!(e.undo());
    assert!(e.undo());
    assert_eq!(
        e.text(),
        "ab [ ] cd",
        "the typing before is a step of its own"
    );
}

#[test]
fn replace_maps_a_selection_after_the_range() {
    let t0 = Instant::now();
    let mut e = editor("[ ] abc", 6);
    assert!(e.replace(1..2, "xy", t0));
    assert_eq!(e.text(), "[xy] abc");
    assert_eq!(heads(&e), [7]);
    assert!(
        !e.replace(20..21, "x", t0),
        "a range past the end changes nothing"
    );
}

#[test]
fn a_refused_or_empty_replace_keeps_the_typing_step_open() {
    let t0 = Instant::now();
    let mut e = editor("", 0);
    e.insert("a", t0);
    e.insert("b", ms(t0, 10));
    assert!(!e.replace(0..1, "a", ms(t0, 20)), "no change");
    assert!(!e.replace(5..6, "x", ms(t0, 30)), "out of the text");
    e.insert("c", ms(t0, 40));
    assert_eq!(e.text(), "abc");
    assert!(e.undo());
    assert_eq!(e.text(), "", "the typing is one step");
}
