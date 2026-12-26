//! Cursor motions. Each one has a move form and an extend form.

use ropey::Rope;

use crate::{Buffer, Selection};

/// Where a motion goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    CharLeft,
    CharRight,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    LineUp,
    LineDown,
    DocStart,
    DocEnd,
}

#[derive(PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Other,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() {
        Class::Word
    } else {
        Class::Other
    }
}

/// Moves `sel` by `motion`. With `extend` the anchor stays; otherwise the
/// selection collapses to the new head. Left and right collapse a range to its edge.
pub fn apply(buf: &Buffer, sel: Selection, motion: Motion, extend: bool) -> Selection {
    let rope = buf.rope();
    // A caller may pass offsets past the end or inside a char; snap them first.
    let mut sel = sel;
    (sel.anchor, sel.head) = (buf.caret(sel.anchor), buf.caret(sel.head));
    let head = sel.head;
    let mut goal = None;
    let to = match motion {
        Motion::CharLeft if !extend && !sel.is_empty() => sel.start(),
        Motion::CharRight if !extend && !sel.is_empty() => sel.end(),
        Motion::CharLeft => {
            let c = rope.byte_to_char(head);
            let at = rope.char_to_byte(c.saturating_sub(1));
            at - usize::from(buf.inside_crlf(at))
        }
        Motion::CharRight => {
            let c = rope.byte_to_char(head);
            let at = rope.char_to_byte((c + 1).min(rope.len_chars()));
            at + usize::from(buf.inside_crlf(at))
        }
        Motion::WordLeft => word_left(rope, head),
        Motion::WordRight => word_right(rope, head),
        Motion::LineStart => line_bounds(buf, head).0,
        Motion::LineEnd => line_bounds(buf, head).1,
        Motion::DocStart => 0,
        Motion::DocEnd => buf.len(),
        Motion::LineUp | Motion::LineDown => {
            let (to, g) = vertical(buf, head, sel.goal, motion == Motion::LineDown);
            goal = Some(g);
            to
        }
    };
    let mut out = if extend {
        Selection::new(sel.anchor.min(buf.len()), to)
    } else {
        Selection::cursor(to)
    };
    out.goal = goal;
    out
}

fn word_right(rope: &Rope, byte: usize) -> usize {
    let n = rope.len_chars();
    let mut c = rope.byte_to_char(byte);
    while c < n && class(rope.char(c)) == Class::Space {
        c += 1;
    }
    if c < n {
        let k = class(rope.char(c));
        while c < n && class(rope.char(c)) == k {
            c += 1;
        }
    }
    rope.char_to_byte(c)
}

fn word_left(rope: &Rope, byte: usize) -> usize {
    let mut c = rope.byte_to_char(byte);
    while c > 0 && class(rope.char(c - 1)) == Class::Space {
        c -= 1;
    }
    if c > 0 {
        let k = class(rope.char(c - 1));
        while c > 0 && class(rope.char(c - 1)) == k {
            c -= 1;
        }
    }
    rope.char_to_byte(c)
}

/// The start of the line that holds `byte` and the end of its text, before a `\n` or `\r\n`.
fn line_bounds(buf: &Buffer, byte: usize) -> (usize, usize) {
    let line = buf.byte_to_line(byte);
    let start = buf.line_to_byte(line);
    let mut end = buf.line_to_byte(line + 1);
    let rope = buf.rope();
    let mut c = rope.byte_to_char(end);
    let floor = rope.byte_to_char(start);
    if line + 1 < buf.line_count() && c > floor && rope.char(c - 1) == '\n' {
        c -= 1;
        if c > floor && rope.char(c - 1) == '\r' {
            c -= 1;
        }
        end = rope.char_to_byte(c);
    }
    (start, end)
}

fn vertical(buf: &Buffer, head: usize, goal: Option<usize>, down: bool) -> (usize, usize) {
    let rope = buf.rope();
    let line = buf.byte_to_line(head);
    let (start, _) = line_bounds(buf, head);
    let col = goal.unwrap_or_else(|| rope.byte_to_char(head) - rope.byte_to_char(start));
    let target = if down {
        if line + 1 >= buf.line_count() {
            return (buf.len(), col);
        }
        line + 1
    } else {
        if line == 0 {
            return (0, col);
        }
        line - 1
    };
    let at = buf.line_to_byte(target);
    let (s, e) = line_bounds(buf, at);
    let width = rope.byte_to_char(e) - rope.byte_to_char(s);
    (
        rope.char_to_byte(rope.byte_to_char(s) + col.min(width)),
        col,
    )
}
