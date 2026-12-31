use crate::workspace::wiring_tests::{Dir, dir_vault, wait};
use std::io::{BufRead, Write};
use std::os::unix::net::{UnixListener, UnixStream};

use super::*;

fn key(k: &str) -> PropStep {
    PropStep::Key(k.into())
}

fn text_node(s: &str) -> PropNode {
    PropNode::Scalar(PropScalar::Text(s.into()))
}

#[test]
fn a_status_set_keeps_the_task_rules() {
    let text = "---\nstatus: todo\n---\nbody\n";
    let op = PropOp::Set(vec![key("Status")], text_node(" done "));
    let done = op.apply(text, "2026-12-16");
    assert!(done.contains("status: done\n"), "{done}");
    assert!(
        done.contains("closed: 2026-12-16\n"),
        "closed is stamped: {done}"
    );
    let plain = PropOp::Set(vec![key("status")], text_node("waiting"));
    assert!(
        plain
            .apply(text, "2026-12-16")
            .contains("status: waiting\n")
    );
}

#[test]
fn status_refuses_a_flow_mapping_without_a_fallback_write() {
    let op = PropOp::Set(vec![key("status")], text_node("done"));
    let cell = PropOp::Cell {
        column: "status".into(),
        was: "todo".into(),
        typed: "done".into(),
    };
    for yaml in [
        "{status: todo, project: X}",
        "# task\r\n{'Status': todo, project: {name: café}, empty: }",
    ] {
        let note = format!("\u{feff}---\r\n{yaml}\r\n---\r\nBody");
        let before = rnote_core::parse_front_matter_tree(&note);
        assert!(before.len() >= 2);
        for edit in [&op, &cell] {
            let err = edit.try_apply(&note, "2026-12-16").unwrap_err();
            assert!(err.contains("one property per line"), "{err}");
            let out = edit.apply(&note, "2026-12-16");
            assert_eq!(out, note);
            assert_eq!(rnote_core::parse_front_matter_tree(&out), before);
        }
    }
}

#[test]
fn removing_the_last_property_cannot_hide_the_body() {
    let op = PropOp::Remove(vec![key("tag")]);
    let tree = rnote_core::parse_front_matter_tree;
    for yaml in [
        "tag: old",
        "'tag': café # note",
        "tag: {nested: [x]}",
        "tag:",
    ] {
        let note = format!("\u{feff}---\r\n{yaml}\r\n---\r\n---\r\ntitle: body\r\n---\r\nMore");
        let err = op.try_apply(&note, "2026-12-16").unwrap_err();
        assert!(err.contains("would become front matter"), "{err}");
        assert_eq!(op.apply(&note, "2026-12-16"), note);
        let two = note.replacen(yaml, &format!("{yaml}\r\nproject: {{name: café}}"), 1);
        let out = op.try_apply(&two, "2026-12-16").unwrap();
        assert_eq!(tree(&two).len(), 2);
        assert_eq!(tree(&out), tree(&two)[1..]);
        assert_eq!(
            rnote_core::strip_front_matter(&out),
            rnote_core::strip_front_matter(&note)
        );
    }
    assert_eq!(
        op.try_apply("---\ntag: old\n---\nMore", "2026-12-16")
            .unwrap(),
        "More"
    );
}

#[test]
fn status_edits_check_all_key_spellings_and_stamp_new_blocks() {
    let today = "2026-12-16";
    let add = PropOp::AddEntry(vec![], "status".into(), text_node("done"));
    let set = PropOp::Set(vec![key("status")], text_node("done"));
    let expected = "\u{feff}---\r\nstatus: done\r\nclosed: 2026-12-16\r\n---\r\nBody\r\n";
    for op in [&add, &set] {
        assert_eq!(op.try_apply("\u{feff}Body\r\n", today).unwrap(), expected);
    }
    for yaml in [
        "Status: {reviewer: Alice}",
        "'STATUS': [todo]",
        "status: todo\nStatus: {by: Alice}",
    ] {
        let note = format!("---\n{yaml}\n---\nBody");
        assert!(set.try_apply(&note, today).is_err());
        assert!(add.try_apply(&note, today).is_err());
    }
    let note = "---\n'Status': todo # keep\nClosed: old\n---\nBody";
    assert!(add.try_apply(note, today).is_err());
    assert_eq!(
        set.try_apply(note, today).unwrap(),
        note.replace("todo", "done").replace("old", today)
    );
}

#[test]
fn property_edits_report_refusals_but_accept_equivalent_input() {
    let today = "2026-12-16";
    let note = "---\n{1: a, '1': b, title: old, tags: [one]}\n---\nbody\n";
    for edit in [
        PropOp::Set(vec![key("title")], text_node("new")),
        PropOp::Remove(vec![key("title")]),
        PropOp::PushItem(vec![key("tags")], text_node("two")),
        PropOp::AddEntry(vec![], "extra".into(), text_node("new")),
    ] {
        assert!(edit.try_apply(note, today).is_err(), "{edit:?}");
    }
    for text in ["---\ntitle: old\n---\n", "body\n"] {
        let gone = PropOp::Remove(vec![key("tags")]);
        assert_eq!(gone.try_apply(text, today).unwrap(), text);
    }
    let twice = PropOp::AddEntry(vec![], "title".into(), text_node("new"));
    let err = twice
        .try_apply("---\ntitle: old\n---\n", today)
        .unwrap_err();
    assert!(err.contains("already has"), "{err}");
    let note = "---\nversion: 1.10\nstatus: done\nclosed: 2026-12-16\n---\nbody\n";
    for edit in [
        PropOp::Set(
            vec![key("version")],
            PropNode::Scalar(rnote_core::scalar_from_input("1.10")),
        ),
        PropOp::Set(vec![key("status")], text_node(" done ")),
        PropOp::Cell {
            column: "version".into(),
            was: "1.1".into(),
            typed: "1.10".into(),
        },
    ] {
        assert_eq!(edit.try_apply(note, today).unwrap(), note);
    }
}

#[test]
fn each_prop_op_edits_the_tree() {
    let text = "---\ntags: [a]\nmeta:\n  k: v\n---\nbody\n";
    let today = "2026-12-16";
    let push = PropOp::PushItem(vec![key("tags")], text_node("b")).apply(text, today);
    assert!(push.contains("b"), "{push}");
    let add = PropOp::AddEntry(vec![key("meta")], "n".into(), text_node("1")).apply(text, today);
    assert!(add.contains("n:"), "{add}");
    let gone = PropOp::Remove(vec![key("meta"), key("k")]).apply(text, today);
    assert!(!gone.contains("k: v"), "{gone}");
    let same = PropOp::Remove(vec![key("nope")]).apply(text, today);
    assert_eq!(same, text, "a missing path changes nothing");
}

#[test]
fn a_cell_op_follows_the_task_rules_and_says_why_it_refuses() {
    let cell = |column: &str, was: &str, typed: &str| PropOp::Cell {
        column: column.into(),
        was: was.into(),
        typed: typed.into(),
    };
    let today = "2026-12-16";
    let text = "---\nstatus: todo # now\nyear: 2024\n---\nbody\n";
    let done = cell("status", "todo", "done")
        .try_apply(text, today)
        .unwrap();
    assert_eq!(
        done,
        "---\nstatus: done # now\nyear: 2024\nclosed: 2026-12-16\n---\nbody\n"
    );
    let gone = cell("year", "2024", "").try_apply(text, today).unwrap();
    assert_eq!(gone, "---\nstatus: todo # now\n---\nbody\n");
    let new = cell("status", "", "todo").try_apply("body\n", today);
    assert_eq!(new.unwrap(), "---\nstatus: todo\n---\nbody\n");
    assert!(cell("year", "1999", "2").try_apply(text, today).is_err());
    assert_eq!(cell("year", "1999", "2").apply(text, today), text);
    let broken = "---\na: [\n---\nbody\n";
    assert!(cell("year", "", "2").try_apply(broken, today).is_err());
}

fn rec(seq: Option<i64>) -> ChangeRecord {
    ChangeRecord {
        id: 1,
        group: None,
        kind: "move".into(),
        path: "A.md".into(),
        path2: Some("B.md".into()),
        parent: None,
        new: None,
        writer: "agent:x".into(),
        reason: None,
        time_ms: 0,
        state: "done".into(),
        seq,
    }
}

#[test]
fn a_record_at_or_before_the_cursor_is_not_played_again() {
    assert!(is_new(None, &rec(Some(3))));
    assert!(is_new(Some(3), &rec(Some(4))));
    assert!(!is_new(Some(3), &rec(Some(3))));
    assert!(!is_new(Some(3), &rec(Some(2))));
    assert!(is_new(Some(3), &rec(None)), "no cursor: play it");
}

fn seqs(rs: &[ChangeRecord]) -> Vec<Option<i64>> {
    rs.iter().map(|r| r.seq).collect()
}

#[test]
fn a_second_lag_keeps_held_records_past_history_for_the_next_read() {
    let rows = vec![rec(Some(99)), rec(Some(100))];
    let held = vec![rec(Some(100)), rec(Some(102))];
    let play = to_play(rows.clone(), held.clone(), true, 90);
    assert_eq!(
        seqs(&play),
        [Some(99), Some(100)],
        "102 waits: the stream may have missed 101"
    );
    let play = to_play(rows, held, false, 90);
    assert_eq!(seqs(&play), [Some(99), Some(100), Some(102)]);
    let play = to_play(Vec::new(), vec![rec(Some(91)), rec(Some(95))], true, 90);
    assert!(play.is_empty(), "history ended at the cursor");
}

pub(crate) fn sync(v: &mut Vault) {
    (v.live, v.synced, v.start) = (true, true, Baseline::Known(0));
}

pub(crate) fn change(seq: i64, kind: &str, path: &str, path2: Option<&str>) -> ChangeRecord {
    ChangeRecord {
        kind: kind.into(),
        path: path.into(),
        path2: path2.map(str::to_string),
        ..rec(Some(seq))
    }
}

#[test]
fn the_baseline_is_the_newest_seq_and_zero_only_for_no_record() {
    assert_eq!(baseline(&[rec(Some(7)), rec(Some(3))]), 7);
    assert_eq!(baseline(&[]), 0);
    assert_eq!(
        baseline(&[rec(None)]),
        0,
        "only pending records: none final"
    );
}

#[test]
fn an_aborted_record_has_no_effect() {
    let mut r = change(4, "move", "A.md", Some("B.md"));
    assert!(has_effect(&r));
    r.state = "aborted".into();
    assert!(!has_effect(&r));
}

#[test]
fn a_catch_up_rereads_written_and_moved_notes_at_their_final_path() {
    let open = ["A.md".to_string(), "C.md".to_string(), "D.md".to_string()];
    let rows = [
        change(1, "write", "A.md", None),
        change(2, "move", "A.md", Some("B.md")),
        change(3, "write", "Z.md", None),
        change(4, "write", "D.md", None),
        change(5, "delete", "D.md", None),
    ];
    assert_eq!(rereads(&rows, &open), ["B.md"]);
    let mut aborted = change(6, "move", "C.md", Some("E.md"));
    aborted.state = "aborted".into();
    assert!(rereads(&[aborted], &open).is_empty());
    assert_eq!(
        rereads(&[change(7, "move", "C.md", Some("E.md"))], &open),
        ["E.md"],
        "a moved note may still wait for its first read"
    );
    assert_eq!(
        rereads(&[change(8, "move", "X.md", Some("C.md"))], &open),
        ["C.md"],
        "a note moved over a loaded one replaces its text"
    );
}

#[test]
fn a_record_from_both_history_and_the_stream_is_played_and_reread_once() {
    let open = ["A.md".to_string(), "C.md".to_string()];
    let moves = vec![
        change(5, "move", "A.md", Some("B.md")),
        change(6, "move", "C.md", Some("A.md")),
    ];
    let play = to_play(moves.clone(), moves, false, 4);
    assert_eq!(seqs(&play), [Some(5), Some(6)]);
    assert_eq!(rereads(&play, &open), ["B.md", "A.md"]);
    let play = to_play(vec![change(5, "write", "A.md", None)], Vec::new(), false, 5);
    assert!(play.is_empty(), "at the cursor: played before");
}

#[test]
fn a_refresh_asked_for_during_a_list_runs_once_after_it() {
    let mut r = Refresh::default();
    assert!(r.begin(), "the first list runs");
    assert!(!r.begin(), "a move during the list waits");
    assert!(!r.begin(), "two moves still make one more list");
    assert!(r.end(), "the reply is stale: list again");
    assert!(r.begin());
    assert!(!r.end(), "nothing came meanwhile");
    assert!(r.begin(), "the next refresh runs at once");
}

#[test]
fn a_failed_history_read_lets_notes_load_and_reload_once_it_works() {
    let mut b = Baseline::default();
    assert!(!b.lets_read(), "no read before the baseline");
    assert_eq!(b.seq(), None);
    assert!(b.failed(), "the first failure starts the reads");
    assert!(b.lets_read());
    assert!(!b.failed(), "a retry that fails again changes nothing");
    assert_eq!(b.seq(), None);
    assert!(b.known(7), "reads ran before the baseline: run them again");
    assert_eq!(b.seq(), Some(7));
    assert!(!b.failed(), "a known baseline stays");
    let mut b = Baseline::default();
    assert!(!b.known(0), "no read ran before it");
    assert_eq!(b.seq(), Some(0));
}

#[test]
fn the_oldest_texts_leave_once_the_cache_is_full() {
    let mut t = Texts::default();
    t.keep("big", "x".repeat(TEXT_MAX + 1).into());
    assert!(t.by_hash.is_empty(), "a huge note is not kept");
    let one = SharedString::from("x".repeat(TEXT_MAX));
    for i in 0..=TEXTS_MAX / TEXT_MAX {
        t.keep(&i.to_string(), one.clone());
        t.keep(&i.to_string(), one.clone());
    }
    assert!(t.bytes <= TEXTS_MAX, "{}", t.bytes);
    assert!(!t.by_hash.contains_key("0"));
    assert!(t.by_hash.contains_key("1"));
}

#[test]
fn history_pages_until_a_short_page() {
    assert_eq!(next_page(&[rec(Some(5)), rec(Some(6))], 2), Some(6));
    assert_eq!(next_page(&[rec(Some(5))], 2), None);
    assert_eq!(next_page(&[], 2), None);
    assert_eq!(next_page(&[rec(None), rec(None)], 2), None, "no cursor");
}

#[test]
fn paths_change_only_with_a_live_stream_and_a_known_cursor() {
    assert!(
        !in_sync(true, false, false, Baseline::Known(5)),
        "the first catch-up is not done"
    );
    assert!(!in_sync(true, true, false, Baseline::Waiting));
    assert!(
        !in_sync(true, true, false, Baseline::Degraded),
        "no cursor: an old engine"
    );
    assert!(in_sync(true, true, false, Baseline::Known(0)));
}

#[test]
fn a_dropped_or_lagging_stream_is_not_in_sync() {
    let mut live = false;
    live = live_after(live, &Feed::Connected);
    assert!(in_sync(live, true, false, Baseline::Known(5)));
    assert!(
        !in_sync(live, true, true, Baseline::Known(5)),
        "a lag catch-up runs"
    );
    live = live_after(live, &Feed::Event(Event::Lagged));
    assert!(live, "a lag keeps the stream");
    live = live_after(live, &Feed::Dropped);
    assert!(!in_sync(live, true, false, Baseline::Known(5)), "dropped");
    live = live_after(live, &Feed::Event(Event::Agents { agents: vec![] }));
    assert!(!live, "only a new connection makes it live");
    assert!(live_after(live, &Feed::Connected));
}

#[test]
fn a_hold_taken_before_a_drop_ends_on_the_replay_after_it() {
    let mut h = Holds::default();
    h.hold("A.md");
    // The stream dropped before the move record came; the catch-up after the
    // reconnect replays it from the cursor.
    let mut moved = rec(Some(6));
    moved.writer = "app".into();
    for r in to_play(vec![moved], Vec::new(), false, 5) {
        h.record(&r);
    }
    assert!(!h.holds("A.md"));
}

#[test]
fn a_lost_reply_holds_the_moved_path_until_the_last_replay() {
    let mut h = Holds::default();
    let held = h.hold("A.md");
    h.refused(
        &held,
        &EngineError {
            kind: None,
            message: "lost".into(),
        },
    );
    h.record(&change(1, "move", "A.md", Some("B.md")));
    assert!(h.holds("B.md"));
    h.hold("C.md");
    assert!(h.replayed());
    assert!(!h.holds("B.md"));
    assert!(h.holds("C.md"));
}

#[test]
fn a_lost_rename_does_not_hide_the_delete_of_its_destination() {
    let mut h = Holds::default();
    let rename = h.hold("A.md");
    h.hold("B.md");
    h.refused(
        &rename,
        &EngineError {
            kind: None,
            message: "lost".into(),
        },
    );
    h.record(&change(1, "move", "A.md", Some("B.md")));
    h.record(&change(2, "delete", "B.md", None));
    assert!(h.holds("B.md"));
    assert!(h.replayed());
    assert!(!h.holds("B.md"));
}

#[test]
fn an_undo_that_stopped_halfway_holds_its_path_until_the_replay() {
    let mut holds = Holds::default();
    let held = holds.hold("B.md");
    let e = EngineError {
        kind: Some(ErrorKind::Io),
        message: "io: Could not undo B.md. Could not restore A.md".into(),
    };
    holds.refused(&held, &e);
    assert!(holds.holds("B.md"));
    assert!(holds.replayed());
    assert!(!holds.holds("B.md"));
}

#[test]
fn every_lost_hold_follows_a_move_during_replay() {
    let mut h = Holds::default();
    for path in ["A.md", "B.md"] {
        let held = h.hold(path);
        h.refused(
            &held,
            &EngineError {
                kind: None,
                message: "lost".into(),
            },
        );
    }
    h.record(&change(1, "move", "A.md", Some("B.md")));
    h.record(&change(2, "move", "B.md", Some("C.md")));
    assert!(!h.holds("B.md"));
    assert!(h.holds("C.md"));
}

#[test]
fn a_pdf_hold_covers_its_highlights_until_the_pdf_moves() {
    let mut h = Holds::default();
    h.hold("sub/P.PDF");
    assert!(h.holds("sub/.P.PDF.highlights.json"));
    assert!(!h.holds(".P.PDF.highlights.json"));
    h.record(&change(1, "move", "sub/P.PDF", Some("q.pdf")));
    assert!(!h.holds("sub/.P.PDF.highlights.json"));
}

#[test]
fn saves_at_a_renamed_path_wait_for_its_stream_record() {
    let mut h = Holds::default();
    h.hold("Work");
    assert!(h.holds("Work/A.md") && !h.holds("Worker/A.md"));
    h.hold("A.md");
    assert!(h.holds("A.md") && !h.holds("B.md"));
    h.record(&change(1, "write", "A.md", None));
    assert!(h.holds("A.md"), "a write does not end it");
    h.record(&change(2, "move", "A.md", Some("B.md")));
    assert!(!h.holds("A.md"), "the move landed");
    h.hold("C.md");
    h.hold("C.md");
    h.record(&change(3, "delete", "C.md", None));
    assert!(h.holds("C.md"), "one record ends one hold");
    h.release("C.md", None);
    assert!(!h.holds("C.md"), "a refused change ends its hold");
    h.release("C.md", None);
    let mut aborted = change(4, "move", "D.md", Some("E.md"));
    aborted.state = "aborted".into();
    h.hold("D.md");
    h.record(&aborted);
    assert!(h.holds("D.md"), "an aborted record changed nothing");
}

#[test]
fn a_selection_follows_moves_and_drops_on_a_delete() {
    let moved = [PathChange::Moved("d".into(), "e".into())];
    assert_eq!(followed("d/a.md", &moved).as_deref(), Some("e/a.md"));
    assert_eq!(followed("x.md", &moved).as_deref(), Some("x.md"));
    let gone = [
        PathChange::Moved("A.md".into(), "B.md".into()),
        PathChange::Deleted("B.md".into()),
    ];
    assert_eq!(followed("A.md", &gone), None);
}

#[test]
fn a_read_of_a_moved_or_older_path_is_dropped() {
    let mut r = Reads::default();
    let a = r.start("A.md", false);
    r.forget("A.md");
    assert_eq!(r.finish("A.md", a), None, "the note moved away");
    let old = r.start("B.md", true);
    let new = r.start("B.md", false);
    assert_eq!(r.finish("B.md", old), None, "a newer read is on the way");
    assert_eq!(
        r.finish("B.md", new),
        Some(true),
        "the newest read takes over the editors' wish"
    );
    assert_eq!(r.finish("B.md", new), None);
    let c = r.start("dir/C.md", false);
    r.forget("dir");
    assert_eq!(r.finish("dir/C.md", c), None, "its folder moved");
}

#[test]
fn a_lossy_read_shows_read_only_and_never_reaches_an_editor() {
    let read = |lossy: bool| Read {
        text: "a\u{fffd}b".into(),
        hash: "h1".into(),
        lossy: Some(lossy),
    };
    let (body, to_editors) = read_body(read(true));
    assert_eq!(body, NoteBody::Lossy("a\u{fffd}b".into()));
    assert_eq!(to_editors, None);
    let (body, to_editors) = read_body(read(false));
    assert_eq!(body, NoteBody::Text("a\u{fffd}b".into(), "h1".into()));
    assert_eq!(to_editors, Some(("a\u{fffd}b".into(), "h1".into())));
}

#[test]
fn a_reply_with_no_lossy_field_is_checked_against_its_hash() {
    let hex = |t: &str| String::from_utf8(rnote_core::hash(t.as_bytes()).hex().to_vec()).unwrap();
    let read = |text: &str, hash: String| Read {
        text: text.into(),
        hash,
        lossy: None,
    };
    let (body, _) = read_body(read("ab", hex("ab")));
    assert_eq!(body, NoteBody::Text("ab".into(), hex("ab").into()));
    let (body, to_editors) = read_body(read("a\u{fffd}", hex("a\u{ff}")));
    assert_eq!(
        body,
        NoteBody::Lossy("a\u{fffd}".into()),
        "the text is not the bytes"
    );
    assert_eq!(to_editors, None);
}

#[test]
fn a_lossy_read_after_a_refused_save_stops_the_save() {
    let read = |lossy: bool| Read {
        text: "t".into(),
        hash: "h".into(),
        lossy: Some(lossy),
    };
    assert_eq!(
        after_refusal(read(false)),
        Save::Conflict("t".into(), "h".into())
    );
    assert_eq!(after_refusal(read(true)), Save::Lossy("t".into()));
}

#[test]
fn a_delete_refused_for_a_changed_note_says_why() {
    let e = |kind| EngineError {
        kind,
        message: "x".into(),
    };
    assert_eq!(
        delete_error("A.md", &e(Some(ErrorKind::Conflict))),
        "A.md changed. Check it before you try again."
    );
    assert_eq!(
        delete_error("A.md", &e(None)),
        "Could not verify the move. Check the vault and Trash."
    );
    let unsent = EngineError::from(rnote_client::CallError::Unsent(std::io::Error::other(
        "offline",
    )));
    assert_eq!(
        delete_error("A.md", &unsent),
        "Cannot move A.md to Trash. The request was not sent. offline"
    );
    let refused = EngineError {
        kind: Some(ErrorKind::Io),
        message: "io: Cannot move A.md to Trash. The file is still in the vault. Permission denied"
            .into(),
    };
    assert_eq!(
        delete_error("sub/A.md", &refused),
        "Cannot move A.md to Trash. The file is still in the vault. Permission denied"
    );
}

#[test]
fn a_hidden_highlight_delete_never_offers_an_undo_for_an_unresolved_pdf() {
    let mut side = change(1, "delete", ".a.pdf.highlights.json", None);
    side.writer = "agent:x".into();
    side.group = Some(7);
    assert!(recent_entry(&side, &[]).is_none());
    side.kind = "write".into();
    assert!(recent_entry(&side, &[]).is_some());
}

#[test]
fn recent_offers_the_highlights_alone_when_the_pdf_delete_is_kept() {
    for writer in ["app", "agent:x"] {
        let mut side = change(1, "delete", ".a.pdf.highlights.json", None);
        side.writer = writer.into();
        side.group = Some(7);
        let mut pdf = change(2, "delete", "a.pdf", None);
        pdf.id = 2;
        pdf.group = side.group;
        pdf.writer = writer.into();
        pdf.state = "kept".into();
        let rows = [pdf, side];
        let entries: Vec<_> = rows.iter().filter_map(|r| recent_entry(r, &rows)).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, 1);
        assert_eq!(entries[0].title, "a.pdf highlights");
        assert_eq!(entries[0].group, None);
        let mut restored = rows[1].clone();
        restored.kind = "create".into();
        restored.seq = Some(3);
        assert!(recent_entry(&rows[1], &[rows[0].clone(), restored]).is_none());
    }
}

#[gpui_kit::test]
fn a_restore_removes_the_highlights_rollback_from_recent(cx: &mut gpui_kit::TestAppContext) {
    let vault = crate::workspace::windows::setup(cx);
    vault.update(cx, |v, cx| {
        let path = ".a.pdf.highlights.json";
        let mut side = change(1, "delete", path, None);
        side.group = Some(7);
        let mut pdf = change(2, "delete", "a.pdf", None);
        pdf.group = side.group;
        pdf.state = "kept".into();
        v.recent.push(recent_entry(&side, &[pdf]).unwrap());
        let mut restored = change(3, "create", path, None);
        restored.id = 3;
        restored.writer = "app".into();
        v.on_change(restored, true, cx);
        assert!(!v.recent.iter().any(|r| r.id == side.id));
    });
}

fn slow_vault(cx: &mut gpui_kit::TestAppContext) -> (Dir, UnixListener, UnixStream) {
    let d = dir_vault(&[("A.md", "one"), ("sub/A.md", "two")], cx);
    let socket = d.root.join("sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let engine = Arc::new(Engine::connected_to(&socket));
    let (main, _) = listener.accept().unwrap();
    listener.set_nonblocking(true).unwrap();
    cx.executor().allow_parking();
    d.vault.update(cx, |v, _| {
        v.use_engine(engine);
        sync(v);
    });
    (d, listener, main)
}

fn move_request(
    d: &Dir,
    listener: &UnixListener,
    op: &str,
    cx: &mut gpui_kit::TestAppContext,
) -> (UnixStream, serde_json::Value) {
    let mut connected = None;
    wait(d, cx, "separate connection", |_| {
        connected = listener.accept().ok();
        connected.is_some()
    });
    let (stream, _) = connected.unwrap();
    stream.set_nonblocking(false).unwrap();
    let id = request_id(&stream, op);
    (stream, id)
}

fn request_id(stream: &UnixStream, op: &str) -> serde_json::Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(stream)
        .read_line(&mut line)
        .unwrap();
    let req: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(req["op"], op);
    req["id"].clone()
}

fn tree_undo_request(
    d: &Dir,
    listener: &UnixListener,
    cx: &mut gpui_kit::TestAppContext,
) -> (UnixStream, serde_json::Value) {
    d.vault.update(cx, |v, cx| {
        v.renamed("A.md");
        v.undo_rename(cx);
    });
    move_request(d, listener, "rollback", cx)
}

#[gpui_kit::test]
fn a_second_rename_cannot_hold_the_same_path(cx: &mut gpui_kit::TestAppContext) {
    let (d, _listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.rename_note("A.md", "B.md", cx);
        v.rename_note("A.md", "C.md", cx);
        assert_eq!(v.notice.as_deref(), Some(NOT_IN_SYNC));
        v.on_change(change(1, "move", "A.md", Some("B.md")), true, cx);
        assert!(!v.holds_saves("A.md"));
    });
}

#[gpui_kit::test]
fn a_rollback_waits_if_a_rename_holds_any_path_in_the_group(cx: &mut gpui_kit::TestAppContext) {
    let (d, _listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        let mut first = change(1, "create", "sub/A.md", None);
        first.group = Some(7);
        let mut second = change(2, "create", "A.md", None);
        second.id = 2;
        second.group = first.group;
        v.set_history("A.md", vec![first, second]);
        v.rename_note("A.md", "B.md", cx);
        v.rollback(1, cx);
        assert_eq!(v.notice.as_deref(), Some(NOT_IN_SYNC));
        assert!(!v.holds_saves("sub/A.md"));
        v.on_change(change(3, "move", "A.md", Some("B.md")), true, cx);
        assert!(!v.holds_saves("A.md"));
    });
}

#[gpui_kit::test]
fn a_catch_up_without_a_cursor_releases_only_lost_holds(cx: &mut gpui_kit::TestAppContext) {
    let (d, _listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.start = Baseline::Degraded;
        v.seq = None;
        let held = v.holds.hold("A.md");
        v.holds.hold("sub/A.md");
        v.move_failed(
            &[held],
            &EngineError {
                kind: None,
                message: "lost".into(),
            },
            cx,
        );
        assert!(!v.holds_saves("A.md"));
        assert!(v.holds_saves("sub/A.md"));
    });
}

#[gpui_kit::test]
fn tree_undo_cannot_run_the_previous_rename_while_a_new_one_waits(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (d, _listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.renamed("sub/A.md");
        v.rename_note("A.md", "B.md", cx);
        assert!(!v.can_undo_rename());
        v.undo_rename(cx);
        assert!(!v.holds_saves("sub/A.md"));
    });
}

#[gpui_kit::test]
fn tree_undo_keeps_the_rename_while_a_delete_holds_its_path(cx: &mut gpui_kit::TestAppContext) {
    let (d, _listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.renamed("A.md");
        v.delete_note("A.md", Some(text_hash("one")), vec![], cx)
            .detach();
        v.undo_rename(cx);
        assert_eq!(v.notice.as_deref(), Some(NOT_IN_SYNC));
        assert!(v.can_undo_rename());
        v.on_change(change(1, "delete", "A.md", None), true, cx);
        assert!(!v.holds_saves("A.md"));
    });
}

#[gpui_kit::test]
fn tree_undo_retries_a_disk_error_unless_a_newer_rename_took_its_place(
    cx: &mut gpui_kit::TestAppContext,
) {
    for newer in [false, true] {
        let (d, listener, _main) = slow_vault(cx);
        let (mut stream, id) = tree_undo_request(&d, &listener, cx);
        if newer {
            d.vault.update(cx, |v, _| v.renamed("sub/A.md"));
        }
        writeln!(
            stream,
            "{}",
            serde_json::json!({"id": id, "error":{"kind":"io","message":"io: disk full"}})
        )
        .unwrap();
        wait(&d, cx, "disk error", |cx| {
            d.vault.read_with(cx, |v, _| v.error.is_some())
        });
        d.vault.read_with(cx, |v, _| {
            assert!(v.can_undo_rename());
            assert_eq!(
                v.undo.as_ref().unwrap().to,
                if newer { "sub/A.md" } else { "A.md" }
            );
            assert_eq!(
                v.error.as_deref(),
                Some("Cannot undo the rename. disk full")
            );
        });
    }
}

#[gpui_kit::test]
fn a_late_disk_error_cannot_enable_tree_undo_during_a_new_rename(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (d, listener, _main) = slow_vault(cx);
    let (mut stream, id) = tree_undo_request(&d, &listener, cx);
    d.vault
        .update(cx, |v, cx| v.rename_note("sub/A.md", "sub/B.md", cx));
    let _pending = move_request(&d, &listener, "rename", cx);
    writeln!(
        stream,
        "{}",
        serde_json::json!({"id": id, "error":{"kind":"io","message":"io: disk full"}})
    )
    .unwrap();
    wait(&d, cx, "late error", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    assert!(!d.vault.read_with(cx, |v, _| v.can_undo_rename()));
}

#[gpui_kit::test]
fn tree_undo_shows_the_files_a_failed_rollback_could_not_restore(
    cx: &mut gpui_kit::TestAppContext,
) {
    for (kind, message, expected) in [
        (
            "conflict",
            "conflict: Could not undo A.md. conflict: changed. Could not restore B.md, C.md",
            "The note was renamed again, a file changed or the rename was already undone. Could not restore B.md, C.md",
        ),
        (
            "not_found",
            "not found: change 1",
            "It is no longer in the history.",
        ),
        (
            "conflict",
            "conflict: Could not undo B.md. conflict: A.md: a file with this name exists. Could not check A.md, B.md, Ref.md. sqlite: database is locked",
            "The note was renamed again, a file changed or the rename was already undone. Could not check A.md, B.md, Ref.md. database is locked",
        ),
        (
            "not_found",
            "not found: Could not undo B.md. not found: B.md. Could not check A.md, B.md. sqlite: database is locked",
            "It is no longer in the history. Could not check A.md, B.md. database is locked",
        ),
        ("bad", "bad request: invalid path", "invalid path"),
    ] {
        let (d, listener, _main) = slow_vault(cx);
        let (mut stream, id) = tree_undo_request(&d, &listener, cx);
        writeln!(
            stream,
            "{}",
            serde_json::json!({"id": id, "error":{"kind":kind,"message":message}})
        )
        .unwrap();
        wait(&d, cx, "rollback error", |cx| {
            d.vault.read_with(cx, |v, _| v.error.is_some())
        });
        d.vault.read_with(cx, |v, _| {
            assert_eq!(
                v.error.as_ref().unwrap(),
                &format!("Cannot undo the rename. {expected}")
            );
            assert!(!v.can_undo_rename());
        });
    }
}

#[test]
fn tree_undo_keeps_the_disk_error_without_the_engine_prefixes() {
    let e = EngineError {
        kind: Some(ErrorKind::Io),
        message: "io: Could not undo B.md. io: No space left on device (os error 28). Could not restore Ref.md".into(),
    };
    assert_eq!(
        undo_rename_error(&e),
        "Cannot undo the rename. Could not undo B.md. No space left on device (os error 28). Could not restore Ref.md"
    );
}

#[test]
fn tree_undo_omits_database_and_rule_error_prefixes() {
    for (kind, message, why) in [
        (
            ErrorKind::Io,
            "sqlite: database is locked",
            "database is locked",
        ),
        (ErrorKind::Denied, "denied: read only", "read only"),
        (
            ErrorKind::NeedsApproval,
            "needs approval: ask first",
            "ask first",
        ),
        (
            ErrorKind::NotFound,
            "not found: the vault folder is missing",
            "The vault folder is missing.",
        ),
    ] {
        let e = EngineError {
            kind: Some(kind),
            message: message.into(),
        };
        assert_eq!(
            undo_rename_error(&e),
            format!("Cannot undo the rename. {why}")
        );
    }
}

#[gpui_kit::test]
fn a_lost_dismissal_reply_does_not_claim_the_suggestion_was_refused(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (d, _listener, main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| v.reject_suggestion(42, cx));
    request_id(&main, "reject_suggestion");
    drop(main);
    wait(&d, cx, "lost dismissal", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    assert_eq!(
        d.vault.read_with(cx, |v, _| v.error.clone()).as_deref(),
        Some("Could not check whether the suggestion was dismissed. Check the suggestions.")
    );
}

#[gpui_kit::test]
fn a_lost_accept_suggestion_reply_replays_the_change(cx: &mut gpui_kit::TestAppContext) {
    let (d, listener, mut main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| v.accept_suggestion(42, cx));
    drop(move_request(&d, &listener, "accept_suggestion", cx));
    wait(&d, cx, "lost acceptance", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    assert!(d.vault.read_with(cx, |v, _| v.catching.is_some()));
    let id = request_id(&main, "history");
    writeln!(
        main,
        "{}",
        serde_json::json!({"id":id,"ok":[change(1,"move","A.md",Some("B.md"))]})
    )
    .unwrap();
    wait(&d, cx, "accepted rename", |cx| {
        d.vault.read_with(cx, |v, _| v.catching.is_none())
    });
    d.vault.read_with(cx, |v, _| {
        assert!(v.files.contains("B.md") && !v.files.contains("A.md"));
        assert_eq!(
            v.error.as_deref(),
            Some("Could not check whether the suggestion was applied. Look at the note and the file tree.")
        );
    });
}

#[gpui_kit::test]
fn a_lost_rename_reply_keeps_the_save_held_until_history_recovers(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (d, listener, main) = slow_vault(cx);
    d.vault
        .update(cx, |v, cx| v.rename_note("A.md", "B.md", cx));
    request_id(&main, "rename");
    drop(main);
    wait(&d, cx, "lost rename", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    assert_eq!(
        d.vault.read_with(cx, |v, _| v.error.clone()).as_deref(),
        Some("Could not check whether A.md was renamed. Look at the file tree.")
    );
    assert!(d.vault.read_with(cx, |v, _| v.holds_saves("A.md")));
    drop(move_request(&d, &listener, "history", cx));
    let mut retry = None;
    wait(&d, cx, "history retry", |cx| {
        cx.executor().advance_clock(CATCH_UP_RETRY);
        assert!(d.vault.read_with(cx, |v, _| v.holds_saves("A.md")));
        retry = listener.accept().ok();
        retry.is_some()
    });
    let (mut stream, _) = retry.unwrap();
    stream.set_nonblocking(false).unwrap();
    let id = request_id(&stream, "history");
    writeln!(
        stream,
        "{}",
        serde_json::json!({"id":id,"ok":[change(1,"move","A.md",Some("B.md"))]})
    )
    .unwrap();
    wait(&d, cx, "replayed rename", |cx| {
        d.vault.read_with(cx, |v, _| v.catching.is_none())
    });
    d.vault.read_with(cx, |v, _| {
        assert!(v.files.contains("B.md"));
        assert!(!v.holds_saves("A.md"));
        assert!(!v.holds_saves("B.md"));
    });
}

#[gpui_kit::test]
fn tree_undo_keeps_a_lost_reply_held_through_a_second_lag(cx: &mut gpui_kit::TestAppContext) {
    let (d, listener, mut main) = slow_vault(cx);
    drop(tree_undo_request(&d, &listener, cx));
    wait(&d, cx, "lost reply", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    d.vault.update(cx, |v, _| {
        assert!(v.holds_saves("A.md"));
        assert_eq!(
            v.error.as_deref(),
            Some("Could not check whether the rename was undone. Look at the file tree.")
        );
        v.catching.as_mut().unwrap().1 = true;
    });
    let id = request_id(&main, "history");
    writeln!(main, "{}", serde_json::json!({"id":id,"ok":[]})).unwrap();
    wait(&d, cx, "second replay", |cx| {
        d.vault
            .read_with(cx, |v, _| matches!(v.catching, Some((_, false))))
    });
    assert!(d.vault.read_with(cx, |v, _| v.holds_saves("A.md")));
    let id = request_id(&main, "history");
    writeln!(main, "{}", serde_json::json!({"id":id,"ok":[]})).unwrap();
    wait(&d, cx, "empty replay", |cx| {
        d.vault.read_with(cx, |v, _| v.catching.is_none())
    });
    assert!(!d.vault.read_with(cx, |v, _| v.holds_saves("A.md")));
}

#[gpui_kit::test]
fn a_slow_rollback_shows_progress_then_returns_the_previous_notice(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (d, listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.notice = Some("History is unavailable.".into());
        v.error = Some("Old error".into());
        v.set_history("A.md", vec![change(1, "create", "A.md", None)]);
        v.rollback(1, cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let notice = |cx: &mut gpui_kit::TestAppContext| d.ws.read_with(cx, |w, cx| w.notice(cx));
    assert_eq!(
        notice(cx),
        Some(("Moving A.md to Trash...".to_string(), false))
    );
    let (mut stream, id) = move_request(&d, &listener, "rollback", cx);
    writeln!(stream, "{}", serde_json::json!({"id": id, "ok": []})).unwrap();
    wait(&d, cx, "the previous notice", |cx| {
        notice(cx) == Some(("History is unavailable.".to_string(), false))
    });
}

#[gpui_kit::test]
fn two_slow_moves_of_the_same_name_keep_separate_notices(cx: &mut gpui_kit::TestAppContext) {
    let (d, listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.delete_note("A.md", Some(text_hash("one")), vec![], cx)
            .detach();
    });
    let (first, _) = move_request(&d, &listener, "delete", cx);
    d.vault.update(cx, |v, cx| {
        v.delete_note("sub/A.md", Some(text_hash("two")), vec![], cx)
            .detach()
    });
    let (_second, _) = move_request(&d, &listener, "delete", cx);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    drop(first);
    wait(&d, cx, "one reply", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    let notice = d.ws.read_with(cx, |w, cx| w.notice(cx));
    assert_eq!(notice, Some(("Moving A.md to Trash...".into(), false)));
    d.vault.update(cx, |v, cx| {
        v.error = None;
        assert!(
            !v.may_move("A.md", cx),
            "the lost reply can still have a pending record"
        );
    });
    assert_eq!(
        d.ws.read_with(cx, |w, cx| w.notice(cx)),
        Some(("Moving A.md to Trash...".into(), false))
    );
}

#[gpui_kit::test]
fn a_slow_trash_call_shows_progress_and_a_kept_reply_ends_only_one_hold(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (d, listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.delete_note("A.md", Some(text_hash("one")), vec![], cx)
            .detach();
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(990));
    assert!(d.ws.read_with(cx, |w, cx| w.notice(cx)).is_none());
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();
    assert_eq!(
        d.ws.read_with(cx, |w, cx| w.notice(cx).map(|n| n.0))
            .as_deref(),
        Some("Moving A.md to Trash...")
    );
    let (mut slow, id) = move_request(&d, &listener, "delete", cx);
    d.vault.update(cx, |v, cx| {
        let mut kept = change(1, "delete", "A.md", None);
        kept.state = "kept".into();
        v.on_change(kept, false, cx);
        assert!(!v.holds_saves("A.md"));
        v.holds.hold("A.md");
    });
    writeln!(slow, "{}", serde_json::json!({"id": id, "error":{"kind":"io","message":"io: Could not verify the move. Check the vault and Trash."}})).unwrap();
    wait(&d, cx, "reply", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    d.vault.read_with(cx, |v, _| {
        assert!(v.notice.is_none() && v.moving.is_empty());
        assert!(v.holds_saves("A.md"));
    });
}

#[gpui_kit::test]
fn a_broken_delete_reply_cannot_end_the_next_hold(cx: &mut gpui_kit::TestAppContext) {
    let (d, listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.delete_note("A.md", Some(text_hash("one")), vec![], cx)
            .detach();
    });
    let (socket, _) = move_request(&d, &listener, "delete", cx);
    d.vault.update(cx, |v, cx| {
        v.on_change(change(1, "delete", "A.md", None), true, cx);
        assert!(!v.holds_saves("A.md"));
        v.holds.hold("A.md");
    });
    drop(socket);
    wait(&d, cx, "broken socket", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    assert!(d.vault.read_with(cx, |v, _| v.holds_saves("A.md")));
}

#[gpui_kit::test]
fn a_lost_recent_undo_reply_warns_in_the_notice(cx: &mut gpui_kit::TestAppContext) {
    let (d, listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| v.undo_change(1, cx));
    drop(move_request(&d, &listener, "rollback", cx));
    wait(&d, cx, "lost undo", |cx| {
        d.vault.read_with(cx, |v, _| v.notice.is_some())
    });
    assert_eq!(
        d.ws.read_with(cx, |w, cx| w.notice(cx)),
        Some((
            "Could not check whether the change was undone. Look at the note and the file tree."
                .into(),
            false
        ))
    );
}

#[gpui_kit::test]
fn a_lost_reply_of_a_rename_rollback_reads_the_history_before_the_next_move(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (d, listener, _main) = slow_vault(cx);
    d.vault.update(cx, |v, cx| {
        v.on_change(change(1, "move", "B.md", Some("A.md")), true, cx);
        v.rollback(1, cx);
    });
    drop(move_request(&d, &listener, "rollback", cx));
    wait(&d, cx, "broken socket", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    assert!(d.vault.read_with(cx, |v, _| v.catching.is_some()));
    assert!(d.vault.read_with(cx, |v, _| v.holds_saves("A.md")));
    assert_eq!(
        d.vault.read_with(cx, |v, _| v.error.clone()).as_deref(),
        Some("Could not check whether the change was undone. Look at the note and the file tree.")
    );
}

#[gpui_kit::test]
fn a_kept_delete_releases_saves_and_rereads_the_live_note(cx: &mut gpui_kit::TestAppContext) {
    let vault = crate::workspace::windows::setup(cx);
    vault.update(cx, |v, cx| {
        for replay in [false, true] {
            let mut r = change(if replay { 2 } else { 1 }, "delete", "A.md", None);
            r.state = "kept".into();
            v.holds.hold("A.md");
            v.on_change(r.clone(), replay, cx);
            assert!(!v.holds_saves("A.md"));
            assert!(v.files.contains("A.md"));
            assert!(v.notes.contains_key("A.md"));
            assert_eq!(rereads(&[r], &["A.md".into()]), ["A.md"]);
        }
    });
}

#[gpui_kit::test]
fn reopening_a_pdf_retries_a_failed_read_once_per_open(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, highlight, wait};

    let side = rnote_pdf::sidecar_path("doc.pdf");
    let d = dir_vault(&[], cx);
    let text = rnote_pdf::serialize_highlights(&[highlight("hl-1", 1, "confirmed")]);
    std::fs::write(d.root.join(&side), &text).unwrap();
    std::fs::write(d.root.join("offline"), "").unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| sync(v));
    let first = d.vault.read_with(cx, |v, _| v.reads.last);
    for attempt in 1..=2 {
        d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
        draw(d.w, cx);
        assert_eq!(d.vault.read_with(cx, |v, _| v.reads.last), first + attempt);
        wait(&d, cx, "the sidecar read", |cx| {
            d.vault
                .read_with(cx, |v, _| !v.reads.open.contains_key(&side))
        });
        for _ in 0..4 {
            d.ws.update(cx, |_, cx| cx.notify());
            draw(d.w, cx);
        }
        assert_eq!(d.vault.read_with(cx, |v, _| v.reads.last), first + attempt);
        let read = d.vault.read_with(
            cx,
            |v, _| matches!(&v.notes[&side], NoteBody::Text(t, _) if t.as_ref() == text),
        );
        assert_eq!(read, attempt == 2);
        d.ws.update(cx, |w, cx| w.close_tab(cx));
        draw(d.w, cx);
        if attempt == 1 {
            std::fs::remove_file(d.root.join("offline")).unwrap();
        }
    }
}

#[gpui_kit::test]
fn a_failed_write_and_read_keep_the_last_pdf_list(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, highlight, wait};

    let side = rnote_pdf::sidecar_path("doc.pdf");
    let list = [highlight("hl-1", 1, "confirmed")];
    let text = rnote_pdf::serialize_highlights(&list);
    let d = dir_vault(&[(&side, &text)], cx);
    std::fs::write(d.root.join(&side), &text).unwrap();
    std::fs::write(d.root.join("offline"), "").unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| sync(v));
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = d.ws.read_with(cx, |w, _| w.active_pdf().unwrap());
    let reads = d.vault.read_with(cx, |v, _| v.reads.last);
    view.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
    wait(&d, cx, "the failed read", |cx| {
        !d.ws.read_with(cx, |w, cx| w.saving(cx))
            && d.vault.read_with(cx, |v, _| {
                v.reads.last > reads && !v.reads.open.contains_key(&side)
            })
    });
    draw(d.w, cx);
    view.read_with(cx, |v, _| assert_eq!(v.highlights(), list));

    std::fs::remove_file(d.root.join("offline")).unwrap();
    std::fs::remove_file(d.root.join(&side)).unwrap();
    d.vault.update(cx, |v, cx| v.load_note(&side, cx));
    wait(&d, cx, "a real missing file", |cx| {
        d.vault
            .read_with(cx, |v, _| v.notes.get(&side) == Some(&NoteBody::Gone))
    });
    draw(d.w, cx);
    assert!(view.read_with(cx, |v, _| v.highlights().is_empty()));
}

#[gpui_kit::test]
fn every_window_sees_a_rename_and_an_outside_edit(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::{draw, editor_text, setup, window};
    let vault = setup(cx);
    let (wa, a) = window(cx);
    let (wb, b) = window(cx);
    for w in [&a, &b] {
        w.update(cx, |w, cx| w.open_note("A.md", cx));
    }
    draw(wa, cx);
    draw(wb, cx);
    let c = (0, "C.md".to_string());
    vault.update(cx, |v, cx| {
        v.on_change(change(1, "move", "A.md", Some("C.md")), false, cx)
    });
    cx.run_until_parked();
    for w in [&a, &b] {
        let now = w.read_with(cx, |w, _| w.current().map(str::to_string));
        assert_eq!(now.as_deref(), Some("C.md"), "the tab followed");
        assert!(
            cx.read(|cx| editor_text(w, &c, cx)).is_some(),
            "the editor followed"
        );
    }
    let text = "# A\n\nalpha, from outside\n";
    vault.update(cx, |v, cx| {
        let id = v.reads.start("C.md", true);
        let read = Read {
            text: text.into(),
            hash: text_hash(text),
            lossy: Some(false),
        };
        v.read_done("C.md", id, Ok(read), cx);
    });
    cx.run_until_parked();
    for w in [&a, &b] {
        assert_eq!(cx.read(|cx| editor_text(w, &c, cx)).as_deref(), Some(text));
    }
}

#[gpui_kit::test]
fn the_history_keeps_no_broken_text_of_a_locked_note(cx: &mut gpui_kit::TestAppContext) {
    let vault = crate::workspace::windows::setup(cx);
    vault.update(cx, |v, cx| {
        for (hash, lossy) in [("broken", true), ("whole", false)] {
            let id = v.reads.start("a.md.enc", false);
            let read = Read {
                text: "sealed".into(),
                hash: hash.into(),
                lossy: Some(lossy),
            };
            v.read_done("a.md.enc", id, Ok(read), cx);
            assert_eq!(v.texts.by_hash.contains_key(hash), !lossy);
        }
    });
}

#[gpui_kit::test]
fn a_dead_first_window_does_not_stop_the_next_one_from_being_main(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::workspace::windows::{setup, window};
    let vault = setup(cx);
    let (_, a) = window(cx);
    let dead = cx.update(|cx| {
        let other = cx.new(|cx| Vault::bare("/other".into(), cx));
        cx.new(|cx| Workspace::new(other, cx)).downgrade()
    });
    cx.run_until_parked();
    assert!(dead.upgrade().is_none());
    vault.update(cx, |v, _| v.windows.insert(0, dead));
    assert_eq!(
        vault.read_with(cx, |v, _| v.main_window()),
        Some(a.entity_id())
    );
    assert!(cx.read(|cx| a.read(cx).is_main(cx)));
}

#[test]
fn a_read_of_the_agents_that_an_event_overtook_is_dropped() {
    let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut a = Agents::default();
    let first = a.registered();
    assert!(
        a.event(l(&["agent:b"])),
        "an event came before the read's reply"
    );
    assert!(!a.reply(first, l(&["agent:a"])), "the reply is older");
    assert_eq!(a.list, l(&["agent:b"]));
    let again = a.registered();
    assert!(!a.reply(first, l(&[])), "a read of an earlier stream");
    assert!(
        a.reply(again, l(&[])),
        "the stream came back: its read counts"
    );
    assert!(a.list.is_empty());
    assert!(!a.event(l(&[])), "no change");
}

#[gpui_kit::test]
fn each_live_change_requests_tasks_once(cx: &mut gpui_kit::TestAppContext) {
    let vault = crate::workspace::windows::setup(cx);
    vault.update(cx, |v, cx| {
        sync(v);
        v.name = Some("test".into());
        v.task_requests = Some(0);
        assert!(v.refresh.begin());
        v.on_change(change(1, "create", "C.md", None), false, cx);
        assert_eq!(v.task_requests, Some(1));
        assert!(!v.tasks_refresh.again);
        v.on_change(change(2, "move", "C.md", Some("D.md")), false, cx);
        assert!(v.tasks_refresh.end());
        v.refresh_tasks(cx);
        assert_eq!(v.task_requests, Some(2));
        assert!(!v.tasks_refresh.end());
        v.on_change(change(3, "write", "D.md", None), false, cx);
        assert_eq!(v.task_requests, Some(3));
        assert!(!v.tasks_refresh.end());
        v.on_change(change(4, "delete", "D.md", None), false, cx);
        assert_eq!(v.task_requests, Some(4));
        assert!(!v.tasks_refresh.end());
        v.on_change(change(5, "write", "A.md", None), true, cx);
        assert_eq!(v.task_requests, Some(4));
    });
}

#[gpui_kit::test]
fn closing_the_last_tab_cancels_its_read_and_releases_sealed_text(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::workspace::windows::{setup, window};
    let v = setup(cx);
    let (_, w) = window(cx);
    w.update(cx, |w, cx| w.open_note("S.md.enc", cx));
    let id = v.update(cx, |v, _| {
        v.took_save("S.md.enc", "armor".into());
        v.reads.start("S.md.enc", true)
    });
    w.update(cx, |w, cx| w.close_tab(cx));
    cx.run_until_parked();
    v.update(cx, |v, _| {
        assert!(!v.notes.contains_key("S.md.enc"));
        assert_eq!(v.reads.finish("S.md.enc", id), None);
    });
}

#[gpui_kit::test]
fn closing_during_a_move_releases_the_new_path(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::{setup, window};
    let v = setup(cx);
    let (_, w) = window(cx);
    w.update(cx, |w, cx| w.open_note("A.md", cx));
    cx.update(|cx| {
        v.update(cx, |v, cx| v.moved("A.md", "Moved.md", false, cx));
        w.update(cx, |w, cx| w.close_tab(cx));
    });
    cx.run_until_parked();
    assert!(!v.read_with(cx, |v, _| v.notes.contains_key("Moved.md")));
}

#[gpui_kit::test]
fn the_folds_of_a_note_follow_its_file(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::setup;
    let v = setup(cx);
    let folds = |v: &Vault| v.state.folds.keys().cloned().collect::<Vec<_>>();
    cx.update(|cx| {
        v.update(cx, |v, cx| {
            for path in ["A.md", "Sea/B.md", "Sea/C.md"] {
                v.keep_folds(path, vec![(0, "Item".into())], cx);
            }
            v.moved("A.md", "D.md", false, cx);
            v.moved("Sea", "Reef", false, cx);
            assert_eq!(folds(v), ["D.md", "Reef/B.md", "Reef/C.md"]);
            v.forget("D.md", cx);
            v.moved("Reef/B.md", "Reef/B.md.enc", false, cx);
            assert_eq!(folds(v), ["Reef/C.md"]);
        });
    });
}

#[gpui_kit::test]
fn sealing_from_the_sidebar_leaves_no_body(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::{setup, window};
    let v = setup(cx);
    let _win = window(cx);
    v.update(cx, |v, cx| v.finish_conversion("B.md", "armor".into(), cx));
    cx.run_until_parked();
    assert!(!v.read_with(cx, |v, _| v.notes.contains_key("B.md.enc")));
}

#[gpui_kit::test]
fn releasing_the_last_body_is_not_an_edit(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::{setup, window};
    let v = setup(cx);
    let (_, w) = window(cx);
    w.update(cx, |w, cx| w.open_note("A.md", cx));
    let rev = v.read_with(cx, |v, _| v.content_rev());
    w.update(cx, |w, cx| w.close_tab(cx));
    cx.run_until_parked();
    v.read_with(cx, |v, _| {
        assert!(!v.notes.contains_key("A.md"));
        assert_eq!(v.content_rev(), rev);
    });
}

#[gpui_kit::test]
fn opening_a_tree_checks_each_child_folder_once(cx: &mut gpui_kit::TestAppContext) {
    let d = crate::workspace::wiring_tests::dir_vault(&[], cx);
    d.vault.update(cx, |v, cx| {
        v.files = Arc::new((0..10_000).map(|i| format!("P/{i:04}/a.md")).collect());
        FOLDER_CHECKS.set(0);
        v.toggle_folder("P", true, cx);
        assert_eq!(v.state.open_folders.len(), 10_001);
        assert_eq!(FOLDER_CHECKS.get(), 10_000);
        v.toggle_folder("P", true, cx);
        assert!(v.state.open_folders.is_empty());
    });
}

#[gpui_kit::test]
fn an_oversized_note_keeps_the_read_error(cx: &mut gpui_kit::TestAppContext) {
    let vault = crate::workspace::windows::setup(cx);
    vault.update(cx, |v, cx| {
        let path = "large.md";
        v.notes.insert(path.into(), NoteBody::Loading);
        let id = v.reads.start(path, false);
        let error = EngineError {
            kind: Some(rnote_client::proto::ErrorKind::Bad),
            message: "bad request: This file exceeds 64 MiB.".into(),
        };
        v.read_done(path, id, Err(error.clone()), cx);
        assert_eq!(
            v.notes[path],
            NoteBody::Unreadable("This file exceeds 64 MiB.".into())
        );
        let side = ".a.pdf.highlights.json";
        v.notes.insert(side.into(), NoteBody::Loading);
        let id = v.reads.start(side, false);
        v.read_done(side, id, Err(error.clone()), cx);
        assert!(matches!(v.notes[side], NoteBody::Unreadable(_)));
        let sealed = "large.md.enc";
        v.notes.insert(sealed.into(), NoteBody::Loading);
        let id = v.reads.start(sealed, false);
        v.read_done(sealed, id, Err(error), cx);
        assert_eq!(v.notes[sealed], NoteBody::Gone);
    });
}

#[gpui_kit::test]
fn the_party_follows_a_rename_and_drops_what_is_gone(cx: &mut gpui_kit::TestAppContext) {
    let d = dir_vault(&[("A.md", "a"), ("B.md", "b")], cx);
    let party = |cx: &mut gpui_kit::TestAppContext| {
        d.vault.read_with(cx, |v, _| {
            let all = v.party().map(|p| format!("{} {}", p.agent, p.path));
            all.collect::<Vec<_>>()
        })
    };
    let seen = |agent: &str, path: &str| Presence {
        agent: agent.into(),
        path: path.into(),
        kind: "read".into(),
        line: None,
        time_ms: 0,
        left: false,
    };
    let presence = vec![seen("a", "A.md"), seen("b", "B.md"), seen("c", "A.md")];
    d.vault.update(cx, |v, cx| {
        v.on_event(Event::Presence { presence }, cx);
        let agents = vec!["a".into(), "b".into()];
        v.on_event(Event::Agents { agents }, cx);
    });
    assert_eq!(party(cx), ["a A.md", "b B.md"]);
    d.vault.update(cx, |v, cx| {
        v.moved("A.md", "Sea/A.md", false, cx);
        v.forget("B.md", cx);
    });
    assert_eq!(party(cx), ["a Sea/A.md"]);
    d.vault.read_with(cx, |v, _| {
        assert_eq!(v.presence_for("Sea/A.md").len(), 2);
    });
    // The file that comes back is another one.
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(["B.md", "Sea/A.md"].iter().collect())
    });
    assert_eq!(party(cx), ["a Sea/A.md"]);
    // What the engine still knows of `a` is from before it left.
    let old = Presence {
        left: true,
        ..seen("a", "Sea/A.md")
    };
    let presence = vec![old, seen("b", "B.md")];
    d.vault
        .update(cx, |v, cx| v.on_event(Event::Presence { presence }, cx));
    assert_eq!(party(cx), ["b B.md"]);
}
