use rnote_editor::{Buffer, EditError};

#[test]
fn counts_bytes_and_lines() {
    let b = Buffer::new("a\nbc\n");
    assert_eq!(b.len(), 5);
    assert_eq!(b.line_count(), 3);
    assert_eq!(b.line_to_byte(0), 0);
    assert_eq!(b.line_to_byte(1), 2);
    assert_eq!(b.line_to_byte(2), 5);
    assert_eq!(b.byte_to_line(0), 0);
    assert_eq!(b.byte_to_line(1), 0);
    assert_eq!(b.byte_to_line(2), 1);
    assert_eq!(b.byte_to_line(5), 2);
}

#[test]
fn empty_buffer_has_one_line() {
    let b = Buffer::new("");
    assert!(b.is_empty());
    assert_eq!(b.line_count(), 1);
    assert_eq!(b.line_to_byte(0), 0);
    assert_eq!(b.byte_to_line(0), 0);
    assert_eq!(b.text(), "");
}

#[test]
fn line_and_byte_lookups_clamp() {
    let b = Buffer::new("a\nb");
    assert_eq!(b.line_to_byte(99), 3);
    assert_eq!(b.byte_to_line(99), 1);
}

#[test]
fn only_lf_breaks_a_line() {
    let b = Buffer::new("a\rb\u{2028}c\r\nd");
    assert_eq!(b.line_count(), 2);
}

#[test]
fn edit_inserts_replaces_and_deletes() {
    let mut b = Buffer::new("hello world");
    b.edit(5..5, ",").unwrap();
    assert_eq!(b.text(), "hello, world");
    b.edit(0..5, "bye").unwrap();
    assert_eq!(b.text(), "bye, world");
    b.edit(3..5, "").unwrap();
    assert_eq!(b.text(), "byeworld");
    assert_eq!(b.len(), 8);
}

#[test]
fn edit_works_on_multibyte_text() {
    let mut b = Buffer::new("a\u{3a3}b");
    b.edit(1..3, "\u{65e5}").unwrap();
    assert_eq!(b.text(), "a\u{65e5}b");
    assert_eq!(b.len(), 5);
}

#[test]
fn edit_rejects_bad_ranges_and_changes_nothing() {
    let mut b = Buffer::new("a\u{3a3}b");
    assert_eq!(b.edit(2..3, "x"), Err(EditError::NotCharBoundary));
    assert_eq!(b.edit(0..2, "x"), Err(EditError::NotCharBoundary));
    assert_eq!(b.edit(0..9, "x"), Err(EditError::OutOfRange));
    #[allow(clippy::reversed_empty_ranges)]
    let backwards = 3..1;
    assert_eq!(b.edit(backwards, "x"), Err(EditError::OutOfRange));
    assert_eq!(b.text(), "a\u{3a3}b");
}

#[test]
fn snapshot_keeps_the_old_text() {
    let mut b = Buffer::new("one");
    let snap = b.snapshot();
    b.edit(3..3, " two").unwrap();
    assert_eq!(snap.to_string(), "one");
    assert_eq!(b.text(), "one two");
    assert_eq!(b.snapshot().to_string(), "one two");
}

#[test]
fn slice_reads_a_range() {
    let b = Buffer::new("a\u{3a3}b");
    assert_eq!(b.slice(1..3).as_deref(), Some("\u{3a3}"));
    assert_eq!(b.slice(2..3), None);
    assert_eq!(b.slice(0..9), None);
}
