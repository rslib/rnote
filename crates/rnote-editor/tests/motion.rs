use rnote_editor::motion::{Motion, apply};
use rnote_editor::{Buffer, Selection};

use Motion::*;

const ALL: [Motion; 10] = [
    CharLeft, CharRight, WordLeft, WordRight, LineStart, LineEnd, LineUp, LineDown, DocStart,
    DocEnd,
];

// n a i' v e _ O S _ nichi hon: byte offsets 0 1 2 4 5 6 7 9 11 12 15 18
const MULTI: &str = "na\u{ed}ve \u{39f}\u{3a3} \u{65e5}\u{672c}";

fn head(text: &str, at: usize, m: Motion) -> usize {
    apply(&Buffer::new(text), Selection::cursor(at), m, false).head
}

#[test]
fn every_motion_is_a_no_op_on_empty_text() {
    let b = Buffer::new("");
    for m in ALL {
        let moved = apply(&b, Selection::cursor(0), m, false);
        assert_eq!((moved.anchor, moved.head), (0, 0), "{m:?}");
        let ext = apply(&b, Selection::cursor(0), m, true);
        assert_eq!((ext.anchor, ext.head), (0, 0), "{m:?}");
    }
}

#[test]
fn char_motions_stop_at_the_ends() {
    assert_eq!(head("abc", 0, CharLeft), 0);
    assert_eq!(head("abc", 3, CharRight), 3);
    assert_eq!(head("abc", 1, CharLeft), 0);
    assert_eq!(head("abc", 1, CharRight), 2);
}

#[test]
fn char_motions_step_over_whole_chars() {
    assert_eq!(head(MULTI, 0, CharRight), 1);
    assert_eq!(head(MULTI, 2, CharRight), 4);
    assert_eq!(head(MULTI, 4, CharLeft), 2);
    assert_eq!(head(MULTI, 7, CharRight), 9);
    assert_eq!(head(MULTI, 12, CharRight), 15);
    assert_eq!(head(MULTI, 15, CharLeft), 12);
    assert_eq!(head(MULTI, 18, CharLeft), 15);
}

#[test]
fn word_right_skips_a_word_and_what_precedes_it() {
    assert_eq!(head(MULTI, 0, WordRight), 6);
    assert_eq!(head(MULTI, 6, WordRight), 11);
    assert_eq!(head(MULTI, 11, WordRight), 18);
    assert_eq!(head(MULTI, 18, WordRight), 18);
    assert_eq!(head(MULTI, 2, WordRight), 6);
}

#[test]
fn word_left_skips_a_word_and_what_follows_it() {
    assert_eq!(head(MULTI, 18, WordLeft), 12);
    assert_eq!(head(MULTI, 12, WordLeft), 7);
    assert_eq!(head(MULTI, 7, WordLeft), 0);
    assert_eq!(head(MULTI, 0, WordLeft), 0);
    assert_eq!(head(MULTI, 15, WordLeft), 12);
}

#[test]
fn punctuation_is_its_own_word() {
    assert_eq!(head("foo, bar", 0, WordRight), 3);
    assert_eq!(head("foo, bar", 3, WordRight), 4);
    assert_eq!(head("foo, bar", 4, WordRight), 8);
    assert_eq!(head("foo, bar", 8, WordLeft), 5);
    assert_eq!(head("foo, bar", 5, WordLeft), 3);
    assert_eq!(head("foo, bar", 3, WordLeft), 0);
}

#[test]
fn words_cross_line_breaks() {
    assert_eq!(head("ab\n\ncd", 2, WordRight), 6);
    assert_eq!(head("ab\n\ncd", 4, WordLeft), 0);
}

#[test]
fn line_start_and_end() {
    let t = "ab\ncdef\n\nxyz";
    assert_eq!(head(t, 1, LineStart), 0);
    assert_eq!(head(t, 1, LineEnd), 2);
    assert_eq!(head(t, 5, LineStart), 3);
    assert_eq!(head(t, 5, LineEnd), 7);
    assert_eq!(head(t, 8, LineStart), 8);
    assert_eq!(head(t, 8, LineEnd), 8);
    assert_eq!(head(t, 10, LineStart), 9);
    assert_eq!(head(t, 10, LineEnd), 12);
}

#[test]
fn line_end_stops_before_a_crlf() {
    assert_eq!(head("ab\r\nc", 0, LineEnd), 2);
}

#[test]
fn line_motions_on_multibyte_lines() {
    assert_eq!(head(MULTI, 4, LineStart), 0);
    assert_eq!(head(MULTI, 4, LineEnd), 18);
}

#[test]
fn vertical_motion_keeps_the_goal_column() {
    let b = Buffer::new("abcdef\nab\nabcdef");
    let s = Selection::cursor(5);
    let s = apply(&b, s, LineDown, false);
    assert_eq!(s.head, 9);
    let s = apply(&b, s, LineDown, false);
    assert_eq!(s.head, 15);
    let s = apply(&b, s, LineUp, false);
    assert_eq!(s.head, 9);
    let s = apply(&b, s, LineUp, false);
    assert_eq!(s.head, 5);
}

#[test]
fn a_horizontal_move_resets_the_goal_column() {
    let b = Buffer::new("abcdef\nab\nabcdef");
    let s = apply(&b, Selection::cursor(5), LineDown, false);
    let s = apply(&b, s, CharLeft, false);
    assert_eq!(s.head, 8);
    let s = apply(&b, s, LineDown, false);
    assert_eq!(s.head, 11);
}

#[test]
fn the_goal_column_counts_chars() {
    let b = Buffer::new("\u{65e5}\u{672c}\u{8a9e}x\nab\n\u{65e5}\u{672c}\u{8a9e}x");
    let s = apply(&b, Selection::cursor(9), LineDown, false);
    assert_eq!(s.head, 11 + 2);
    let s = apply(&b, s, LineDown, false);
    assert_eq!(s.head, 14 + 9);
}

#[test]
fn up_on_the_first_line_goes_to_the_start_and_down_on_the_last_to_the_end() {
    assert_eq!(head("ab\ncd", 1, LineUp), 0);
    assert_eq!(head("ab\ncd", 4, LineDown), 5);
}

#[test]
fn document_start_and_end() {
    assert_eq!(head(MULTI, 7, DocStart), 0);
    assert_eq!(head(MULTI, 7, DocEnd), 18);
}

#[test]
fn extending_keeps_the_anchor() {
    let b = Buffer::new("abc def");
    let s = apply(&b, Selection::cursor(1), WordRight, true);
    assert_eq!((s.anchor, s.head), (1, 3));
    let s = apply(&b, s, DocEnd, true);
    assert_eq!((s.anchor, s.head), (1, 7));
    let s = apply(&b, s, DocStart, true);
    assert_eq!((s.anchor, s.head), (1, 0));
}

#[test]
fn moving_collapses_a_range() {
    let b = Buffer::new("abcdef");
    let s = Selection::new(2, 5);
    assert_eq!(apply(&b, s, CharLeft, false).head, 2);
    assert_eq!(apply(&b, s, CharRight, false).head, 5);
    let back = Selection::new(5, 2);
    assert_eq!(apply(&b, back, CharLeft, false).head, 2);
    assert_eq!(apply(&b, back, CharRight, false).head, 5);
    let moved = apply(&b, s, DocEnd, false);
    assert_eq!((moved.anchor, moved.head), (6, 6));
}

#[test]
fn offsets_past_the_end_or_inside_a_char_snap_first() {
    let b = Buffer::new("\u{1f642}");
    let right = apply(&b, Selection::new(1, 50), Motion::CharRight, false);
    let left = apply(&b, Selection::new(1, 50), Motion::CharLeft, false);
    for s in [right, left] {
        assert!(s.anchor <= b.len() && s.head <= b.len());
        assert!(b.is_char_boundary(s.anchor) && b.is_char_boundary(s.head));
    }
    assert_eq!(right.head, 4);
    assert_eq!(left.head, 0);
}
