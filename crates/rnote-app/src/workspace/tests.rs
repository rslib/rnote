use super::saves::{Route, Way, route, ways_out};
use super::{NoteBody, Save, clamp_shown, jump_is_stale, link_target, read_vault_head};

#[test]
fn a_head_read_stops_at_the_cap_and_skips_what_is_not_a_plain_file_in_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("vault");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/A.md"), "abcdef").unwrap();
    assert_eq!(
        read_vault_head(&root, "sub/A.md", 4).as_deref(),
        Some("abcd")
    );
    assert_eq!(
        read_vault_head(&root, "sub/A.md", 100).as_deref(),
        Some("abcdef")
    );
    assert_eq!(read_vault_head(&root, "sub", 100), None, "a folder");
    assert_eq!(read_vault_head(&root, "Gone.md", 100), None);
}

#[cfg(unix)]
#[test]
fn a_head_read_refuses_a_symlink_that_leads_out_of_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("vault");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.md"), "secret").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.md"), root.join("link.md")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("dir")).unwrap();
    std::fs::write(root.join("real.md"), "real").unwrap();
    std::os::unix::fs::symlink(root.join("real.md"), root.join("inner.md")).unwrap();
    assert_eq!(read_vault_head(&root, "link.md", 100), None, "a file link");
    assert_eq!(
        read_vault_head(&root, "dir/secret.md", 100),
        None,
        "a folder link"
    );
    assert_eq!(
        read_vault_head(&root, "inner.md", 100),
        None,
        "any file link"
    );
    assert_eq!(
        read_vault_head(&root, "real.md", 100).as_deref(),
        Some("real")
    );
}

#[test]
fn a_jump_holds_only_while_its_note_is_the_one_shown() {
    let a = "A.md".to_string();
    assert!(!jump_is_stale("A.md", Some(&a), Some(&NoteBody::Loading)));
    assert!(!jump_is_stale("A.md", Some(&a), None));
    assert!(jump_is_stale("B.md", Some(&a), Some(&NoteBody::Loading)));
    assert!(jump_is_stale("A.md", Some(&a), Some(&NoteBody::Gone)));
    assert!(jump_is_stale("A.md", None, None));
}

#[test]
fn the_shown_conflict_stays_in_range() {
    assert_eq!(clamp_shown(None, 3), 0);
    assert_eq!(clamp_shown(Some(1), 3), 1);
    assert_eq!(clamp_shown(Some(1), 1), 0, "one left after a settle");
    assert_eq!(clamp_shown(Some(4), 0), 0);
}

#[test]
fn a_link_uses_the_name_unless_the_name_finds_another_note() {
    let only = |_: &str| Some("Projects/Target.md".to_string());
    assert_eq!(link_target("Projects/Target.md", only).unwrap(), "Target");
    let other = |t: &str| {
        Some(match t {
            "Target" => "Target.md".to_string(),
            _ => "Projects/Target.md".to_string(),
        })
    };
    assert_eq!(
        link_target("Projects/Target.md", other).unwrap(),
        "Projects/Target"
    );
    assert_eq!(link_target("Start.md", |_| None), None);
}

#[test]
fn a_link_never_names_another_note_with_a_similar_name() {
    // `Report` and `Report.md` both find Report.md; only the full path finds the other.
    let resolve = |t: &str| {
        Some(match t {
            "Report.md.md" => "Report.md.md".to_string(),
            _ => "Report.md".to_string(),
        })
    };
    assert_eq!(
        link_target("Report.md.md", resolve).as_deref(),
        Some("Report.md.md")
    );
    assert_eq!(link_target("Report.md", resolve).as_deref(), Some("Report"));
}

#[test]
fn a_link_drops_md_in_any_case() {
    let resolve = |_: &str| Some("Docs/README.MD".to_string());
    assert_eq!(
        link_target("Docs/README.MD", resolve).as_deref(),
        Some("README")
    );
}

#[test]
fn a_link_text_must_parse_back_to_itself() {
    // `[[A#B]]` is heading B of A.md, not the note A#B.md.
    let resolve = |t: &str| Some(format!("{t}.md"));
    assert_eq!(link_target("A#B.md", resolve), None);
    assert_eq!(link_target("A|B.md", resolve), None);
    assert_eq!(link_target("A.md", resolve).as_deref(), Some("A"));
}

#[test]
fn a_pause_with_no_conflict_left_offers_only_to_resume() {
    assert_eq!(ways_out(0), [Way::Resume]);
    assert_eq!(ways_out(1), [Way::Mine, Way::Theirs, Way::Both]);
    assert_eq!(
        ways_out(2),
        [Way::Previous, Way::Next, Way::Mine, Way::Theirs, Way::Both]
    );
}

#[test]
fn a_save_reply_never_merges_into_a_moved_or_orphan_draft() {
    let conflict = || Save::Conflict("t".into(), "h".into());
    assert_eq!(
        route(conflict(), false, false),
        Route::Merge("t".into(), "h".into())
    );
    assert_eq!(
        route(conflict(), false, true),
        Route::Reread,
        "the editor moved on"
    );
    assert_eq!(route(Save::Gone, false, true), Route::Retry);
    assert_eq!(route(Save::Gone, false, false), Route::Gone);
    assert_eq!(route(Save::Failed, false, false), Route::Retry);
    for r in [conflict(), Save::Failed, Save::Gone] {
        assert_eq!(route(r, true, false), Route::Stop, "an orphan stops");
    }
    assert_eq!(
        route(Save::Lossy("x".into()), false, false),
        Route::Lossy("x".into())
    );
    assert_eq!(
        route(Save::Lossy("x".into()), false, true),
        Route::Reread,
        "the lossy read is of the old path"
    );
    assert_eq!(
        route(Save::Saved("h2".into()), true, true),
        Route::Saved("h2".into())
    );
}
