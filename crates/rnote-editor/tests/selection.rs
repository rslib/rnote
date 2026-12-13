use rnote_editor::{Selection, Selections};

fn pairs(s: &Selections) -> Vec<(usize, usize)> {
    s.iter().map(|r| (r.anchor, r.head)).collect()
}

#[test]
fn sorts_ranges() {
    let s = Selections::new(vec![Selection::new(5, 8), Selection::new(0, 2)]);
    assert_eq!(pairs(&s), [(0, 2), (5, 8)]);
}

#[test]
fn merges_overlapping_ranges() {
    let s = Selections::new(vec![
        Selection::new(5, 8),
        Selection::new(0, 2),
        Selection::new(1, 3),
        Selection::new(7, 10),
    ]);
    assert_eq!(pairs(&s), [(0, 3), (5, 10)]);
}

#[test]
fn merge_keeps_the_direction_of_the_first_range() {
    let s = Selections::new(vec![Selection::new(3, 0), Selection::new(1, 5)]);
    assert_eq!(pairs(&s), [(5, 0)]);
}

#[test]
fn merges_equal_cursors() {
    let s = Selections::new(vec![Selection::cursor(4), Selection::cursor(4)]);
    assert_eq!(pairs(&s), [(4, 4)]);
}

#[test]
fn merges_a_cursor_that_touches_a_range() {
    let s = Selections::new(vec![Selection::new(1, 3), Selection::cursor(3)]);
    assert_eq!(pairs(&s), [(1, 3)]);
    let s = Selections::new(vec![Selection::cursor(1), Selection::new(1, 3)]);
    assert_eq!(pairs(&s), [(1, 3)]);
}

#[test]
fn keeps_ranges_that_only_touch() {
    let s = Selections::new(vec![Selection::new(0, 2), Selection::new(2, 4)]);
    assert_eq!(pairs(&s), [(0, 2), (2, 4)]);
}

#[test]
fn empty_input_gives_one_cursor_at_zero() {
    let s = Selections::new(Vec::new());
    assert_eq!(pairs(&s), [(0, 0)]);
    assert_eq!(s.len(), 1);
}

#[test]
fn range_helpers() {
    let back = Selection::new(5, 2);
    assert_eq!((back.start(), back.end()), (2, 5));
    assert!(!back.is_empty());
    assert!(Selection::cursor(3).is_empty());
}

#[test]
fn an_insert_moves_later_offsets() {
    let mut s = Selections::new(vec![Selection::cursor(1), Selection::cursor(5)]);
    s.map_edit(3..3, 2);
    assert_eq!(pairs(&s), [(1, 1), (7, 7)]);
}

#[test]
fn a_delete_pulls_later_offsets_back() {
    let mut s = Selections::new(vec![Selection::cursor(3), Selection::cursor(6)]);
    s.map_edit(2..4, 0);
    assert_eq!(pairs(&s), [(2, 2), (4, 4)]);
}

#[test]
fn a_replace_moves_inner_offsets_after_the_new_text() {
    let mut s = Selections::new(vec![Selection::cursor(3)]);
    s.map_edit(2..4, 5);
    assert_eq!(pairs(&s), [(7, 7)]);
}

#[test]
fn an_edit_inside_a_range_resizes_it() {
    let mut s = Selections::new(vec![Selection::new(1, 6)]);
    s.map_edit(2..4, 0);
    assert_eq!(pairs(&s), [(1, 4)]);
}

#[test]
fn an_edit_can_make_two_ranges_merge() {
    let mut s = Selections::new(vec![Selection::cursor(2), Selection::cursor(3)]);
    s.map_edit(2..3, 0);
    assert_eq!(pairs(&s), [(2, 2)]);
}
