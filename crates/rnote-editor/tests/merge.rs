use rnote_editor::{Pick, merge3, resolve};

const BASE: &str = "# T\n\nalpha\n\nbeta\n\ngamma\n";

fn swap(from: &str, to: &str) -> String {
    BASE.replace(from, to)
}

#[test]
fn no_change() {
    let m = merge3(BASE, BASE, BASE);
    assert_eq!(m.text, BASE);
    assert!(m.conflicts.is_empty());
}

#[test]
fn empty_notes() {
    let m = merge3("", "", "");
    assert_eq!(m.text, "");
    assert!(m.conflicts.is_empty());
    let m = merge3("", "a\n", "");
    assert_eq!(m.text, "a\n");
}

#[test]
fn only_mine_changed() {
    let mine = swap("beta", "BETA");
    let m = merge3(BASE, &mine, BASE);
    assert_eq!(m.text, mine);
    assert!(m.conflicts.is_empty());
}

#[test]
fn only_theirs_changed() {
    let theirs = swap("beta", "Beta");
    let m = merge3(BASE, BASE, &theirs);
    assert_eq!(m.text, theirs);
    assert!(m.conflicts.is_empty());
}

#[test]
fn both_changed_the_same_way() {
    let both = swap("beta", "BETA");
    let m = merge3(BASE, &both, &both);
    assert_eq!(m.text, both);
    assert!(m.conflicts.is_empty());
}

#[test]
fn changes_in_different_blocks_both_apply() {
    let mine = swap("alpha", "ALPHA");
    let theirs = swap("gamma", "GAMMA");
    let m = merge3(BASE, &mine, &theirs);
    assert_eq!(m.text, "# T\n\nALPHA\n\nbeta\n\nGAMMA\n");
    assert!(m.conflicts.is_empty());
}

#[test]
fn both_changed_differently_is_a_conflict() {
    let mine = swap("beta", "BETA");
    let theirs = swap("beta", "Beta");
    let m = merge3(BASE, &mine, &theirs);
    assert_eq!(m.text, mine);
    assert_eq!(m.conflicts.len(), 1);
    let c = &m.conflicts[0];
    assert_eq!(c.mine, "BETA\n\n");
    assert_eq!(c.theirs, "Beta\n\n");
    assert_eq!(c.base, "beta\n\n");
    assert_eq!(&m.text[c.range_in_merged.clone()], "BETA\n\n");
}

#[test]
fn a_conflict_does_not_hide_a_clean_change_next_to_it() {
    let mine = swap("alpha", "ALPHA").replace("beta", "BETA");
    let theirs = swap("beta", "Beta").replace("gamma", "GAMMA");
    let m = merge3(BASE, &mine, &theirs);
    assert_eq!(m.text, "# T\n\nALPHA\n\nBETA\n\nGAMMA\n");
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(&m.text[m.conflicts[0].range_in_merged.clone()], "BETA\n\n");
}

#[test]
fn the_same_insert_on_both_sides_lands_once() {
    let both = swap("alpha\n\n", "alpha\n\nnew\n\n");
    let m = merge3(BASE, &both, &both);
    assert_eq!(m.text, both);
    assert!(m.conflicts.is_empty());
}

#[test]
fn different_inserts_at_the_same_place_conflict() {
    let mine = swap("alpha\n\n", "alpha\n\none\n\n");
    let theirs = swap("alpha\n\n", "alpha\n\ntwo\n\n");
    let m = merge3(BASE, &mine, &theirs);
    assert_eq!(m.conflicts.len(), 1);
    let c = &m.conflicts[0];
    assert_eq!(c.base, "");
    assert_eq!(c.mine, "one\n\n");
    assert_eq!(c.theirs, "two\n\n");
    assert_eq!(m.text, mine);
}

#[test]
fn an_insert_on_one_side_keeps_changes_on_the_other() {
    let mine = swap("alpha\n\n", "alpha\n\nnew\n\n");
    let theirs = swap("gamma", "GAMMA");
    let m = merge3(BASE, &mine, &theirs);
    assert_eq!(m.text, "# T\n\nalpha\n\nnew\n\nbeta\n\nGAMMA\n");
    assert!(m.conflicts.is_empty());
}

#[test]
fn a_delete_on_one_side_only_applies() {
    let mine = swap("beta\n\n", "");
    let m = merge3(BASE, &mine, BASE);
    assert_eq!(m.text, mine);
    assert!(m.conflicts.is_empty());
    let m = merge3(BASE, BASE, &mine);
    assert_eq!(m.text, mine);
}

#[test]
fn a_delete_against_a_change_is_a_conflict() {
    let mine = swap("beta\n\n", "");
    let theirs = swap("beta", "Beta");
    let m = merge3(BASE, &mine, &theirs);
    assert_eq!(m.text, mine);
    assert_eq!(m.conflicts.len(), 1);
    let c = &m.conflicts[0];
    assert_eq!(c.mine, "");
    assert_eq!(c.theirs, "Beta\n\n");
    assert_eq!(c.base, "beta\n\n");
    assert!(c.range_in_merged.is_empty());
}

#[test]
fn front_matter_and_body_merge_apart() {
    let base = "---\ntitle: x\n---\n\nbody\n";
    let mine = base.replace("title: x", "title: y");
    let theirs = base.replace("body", "text");
    let m = merge3(base, &mine, &theirs);
    assert_eq!(m.text, "---\ntitle: y\n---\n\ntext\n");
    assert!(m.conflicts.is_empty());
}

#[test]
fn text_before_the_first_block_is_its_own_unit() {
    let base = "<!-- note -->\n\npara\n";
    let mine = "<!-- mine -->\n\npara\n";
    let theirs = "<!-- note -->\n\nPARA\n";
    let m = merge3(base, mine, theirs);
    assert_eq!(m.text, "<!-- mine -->\n\nPARA\n");
    assert!(m.conflicts.is_empty());
}

fn two_conflicts() -> rnote_editor::Merged {
    let base = "a\n\nb\n\nc\n";
    let mine = "A1\n\nb\n\nC1\n";
    let theirs = "A22\n\nb\n\nC2\n";
    merge3(base, mine, theirs)
}

#[test]
fn two_conflicts_are_found_in_order() {
    let m = two_conflicts();
    assert_eq!(m.text, "A1\n\nb\n\nC1\n");
    assert_eq!(m.conflicts.len(), 2);
    assert_eq!(&m.text[m.conflicts[0].range_in_merged.clone()], "A1\n\n");
    assert_eq!(&m.text[m.conflicts[1].range_in_merged.clone()], "C1\n");
}

#[test]
fn resolve_as_mine_keeps_the_text() {
    let m = two_conflicts();
    let r = resolve(&m, 0, Pick::Mine).unwrap();
    assert_eq!(r.text, m.text);
    assert_eq!(r.conflicts.len(), 1);
    assert_eq!(r.conflicts[0].theirs, "C2\n");
    assert_eq!(&r.text[r.conflicts[0].range_in_merged.clone()], "C1\n");
}

#[test]
fn resolve_as_theirs_moves_the_other_conflict() {
    let m = two_conflicts();
    let r = resolve(&m, 0, Pick::Theirs).unwrap();
    assert_eq!(r.text, "A22\n\nb\n\nC1\n");
    assert_eq!(r.conflicts.len(), 1);
    assert_eq!(&r.text[r.conflicts[0].range_in_merged.clone()], "C1\n");
    let r = resolve(&r, 0, Pick::Theirs).unwrap();
    assert_eq!(r.text, "A22\n\nb\n\nC2\n");
    assert!(r.conflicts.is_empty());
}

#[test]
fn resolving_a_later_conflict_leaves_earlier_ranges_alone() {
    let m = two_conflicts();
    let r = resolve(&m, 1, Pick::Theirs).unwrap();
    assert_eq!(r.text, "A1\n\nb\n\nC2\n");
    assert_eq!(
        r.conflicts[0].range_in_merged,
        m.conflicts[0].range_in_merged
    );
}

#[test]
fn resolve_as_both_with_a_blank_line_between() {
    let m = merge3("a\n\nb", "a\n\nX", "a\n\nY");
    assert_eq!(m.text, "a\n\nX");
    let r = resolve(&m, 0, Pick::Both).unwrap();
    assert_eq!(r.text, "a\n\nX\n\nY");
    assert!(r.conflicts.is_empty());
}

#[test]
fn resolve_as_both_adds_one_newline_after_a_line_end() {
    let m = merge3("a\n\nb\n", "a\n\nX\n", "a\n\nY\n");
    let r = resolve(&m, 0, Pick::Both).unwrap();
    assert_eq!(r.text, "a\n\nX\n\nY\n");
}

#[test]
fn resolve_as_both_adds_nothing_after_a_blank_line() {
    let m = merge3(BASE, &swap("beta", "BETA"), &swap("beta", "Beta"));
    let r = resolve(&m, 0, Pick::Both).unwrap();
    assert_eq!(r.text, "# T\n\nalpha\n\nBETA\n\nBeta\n\ngamma\n");
}

#[test]
fn resolve_as_both_with_an_empty_side_adds_no_separator() {
    let m = merge3(BASE, &swap("beta\n\n", ""), &swap("beta", "Beta"));
    let r = resolve(&m, 0, Pick::Both).unwrap();
    assert_eq!(r.text, swap("beta", "Beta"));
}

#[test]
fn resolve_with_a_bad_index_gives_none() {
    let m = two_conflicts();
    assert!(resolve(&m, 2, Pick::Mine).is_none());
    assert!(resolve(&merge3(BASE, BASE, BASE), 0, Pick::Mine).is_none());
}

#[test]
fn a_shared_insert_seen_as_a_replace_lands_once() {
    let m = merge3("a\n\nb\n\nc\n", "a\n\nx\n\nb\n\nc\n", "a\n\nx\n\nB\n\nc\n");
    assert_eq!(m.text, "a\n\nx\n\nB\n\nc\n");
    assert!(m.conflicts.is_empty());
}

#[test]
fn a_lone_carriage_return_and_an_emoji_do_not_panic() {
    let text = "\r\u{e9}\n\n ^\n\u{1f642}";
    let m = merge3(text, text, "edited");
    assert_eq!(m.text, "edited");
}

#[test]
fn an_indent_change_against_a_delete_is_a_conflict() {
    let m = merge3("a\n\nb\n\nc\n", "a\n\n b\n\nc\n", "a\n\nc\n");
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.conflicts[0].mine, " b\n\n");
    assert_eq!(m.conflicts[0].theirs, "");
    assert_eq!(m.text, "a\n\n b\n\nc\n");
}

#[test]
fn resolve_as_both_keeps_crlf_line_ends() {
    let m = merge3("A\r\n", "X\r\n", "Y\r\n");
    let r = resolve(&m, 0, Pick::Both).unwrap();
    assert_eq!(r.text, "X\r\n\r\nY\r\n");
}

#[test]
fn a_shared_block_next_to_a_repeated_block_is_not_doubled() {
    let m = merge3("a\n\na\n\nend", "M\n\nX\n\na\n\nend", "a\n\nX\n\nT\n\nend");
    assert_eq!(m.text.matches('X').count(), 1, "{:?}", m.text);
}

#[test]
fn an_indent_change_against_a_delete_conflicts_with_lone_cr() {
    let m = merge3("a\r\rb\r\rc\r", "a\r\r b\r\rc\r", "a\r\rc\r");
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.text, "a\r\r b\r\rc\r");
}

#[test]
fn resolve_as_both_keeps_crlf_without_a_final_line_end() {
    let m = merge3("a\r\n\r\nb", "a\r\n\r\nX", "a\r\n\r\nY");
    let r = resolve(&m, 0, Pick::Both).unwrap();
    assert_eq!(r.text, "a\r\n\r\nX\r\n\r\nY");
}
