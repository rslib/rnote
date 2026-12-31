use super::*;
use gpui_kit::component::input::{Redo, Undo};
use gpui_kit::{MouseButton, Pixels, Point, point, px};

fn row(path: &str, vcx: &mut VisualTestContext) -> Point<Pixels> {
    let bounds = vcx.debug_bounds(format!("row-{path}").leak());
    bounds.unwrap_or_else(|| panic!("a row of {path}")).center()
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, vcx: &mut VisualTestContext) {
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    vcx.simulate_mouse_move(from, None, Modifiers::default());
    draw(vcx);
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for at in [from + point(px(4.0), px(4.0)), to, to] {
        vcx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
        draw(vcx);
    }
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    draw(vcx);
}

/// The vault `notes` on the disk too, with `A.md` open.
fn open_vault(notes: &[(&str, &str)], cx: &mut TestAppContext) -> (Dir, Entity<EditorView>) {
    let d = dir_vault(notes, cx);
    for (path, text) in notes {
        let path = d.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        crate::vault::tests::sync(v);
        v.name = Some("t".into());
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let view = editor(&d, 0, "A.md", cx);
    (d, view)
}

fn dot(view: &Entity<EditorView>, line: usize, cx: &mut TestAppContext) -> Point<Pixels> {
    view.read_with(cx, |v, _| v.handle_of(line).unwrap().center())
}

fn on_disk(d: &Dir, path: &str) -> String {
    std::fs::read_to_string(d.root.join(path)).unwrap_or_default()
}

#[gpui_kit::test]
fn an_item_dropped_on_a_note_goes_to_its_last_list(cx: &mut TestAppContext) {
    let notes = [
        ("A.md", "1. a\n2. b\n   - c\n3. d\n"),
        ("B.md", "# B\n\n- x\n\nend\n"),
        ("Z.png", ""),
    ];
    let (d, view) = open_vault(&notes, cx);
    let from = dot(&view, 1, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    for path in ["A.md", "Z.png"] {
        let to = row(path, vcx);
        drag(from, to, vcx);
        assert_eq!(text(&view, vcx), notes[0].1, "{path} takes no item");
    }
    let to = row("B.md", vcx);
    drag(from, to, vcx);
    wait(&d, vcx, "the item to go", |cx| {
        text(&view, cx) == "1. a\n2. d\n"
    });
    assert_eq!(on_disk(&d, "B.md"), "# B\n\n- x\n- b\n   - c\n\nend\n");
    assert_eq!(notice(&d, vcx).as_deref(), Some("Moved to B."));

    // An open note takes it in its editor.
    d.ws.update(vcx, |w, cx| {
        w.open_note("B.md", cx);
        w.open_note("A.md", cx);
    });
    draw(d.w, vcx);
    let view = editor(&d, 0, "A.md", vcx);
    let from = dot(&view, 0, vcx);
    drag(from, to, vcx);
    let other = d.ws.read_with(vcx, |w, _| {
        let found = w.eds.open.get(&(0, "B.md".to_string()));
        found.map(|ed| ed.view.clone())
    });
    wait(&d, vcx, "the second item to go", |cx| {
        text(&view, cx) == "1. d\n"
    });
    let new = match &other {
        Some(other) => text(other, vcx),
        None => on_disk(&d, "B.md"),
    };
    assert_eq!(new, "# B\n\n- x\n- b\n   - c\n- a\n\nend\n");
}

#[gpui_kit::test]
fn a_note_with_its_folder_is_one_row(cx: &mut TestAppContext) {
    let notes = [
        ("A.md", "a"),
        ("X.md", "x"),
        ("X/a.md", "in"),
        ("z.md", "z"),
    ];
    let (d, _) = open_vault(&notes, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    let current = |vcx: &mut VisualTestContext| {
        d.ws.read_with(vcx, |w, _| w.layout.current().map(str::to_string))
    };
    let click_at = |at: Point<Pixels>, vcx: &mut VisualTestContext| {
        vcx.simulate_click(at, Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    assert!(vcx.debug_bounds("row-X").is_none(), "the folder has no row");
    let fold = vcx.debug_bounds("fold-X.md").unwrap().center();
    click_at(fold, vcx);
    assert!(vcx.debug_bounds("row-X/a.md").is_some());
    assert_eq!(
        current(vcx).as_deref(),
        Some("A.md"),
        "the arrow opens no note"
    );
    click_at(fold, vcx);
    assert!(vcx.debug_bounds("row-X/a.md").is_none());
    let name = row("X.md", vcx);
    click_at(name, vcx);
    assert_eq!(current(vcx).as_deref(), Some("X.md"));
    // The note does not go into its own folder, and another one does.
    drag(name, fold, vcx);
    let from = row("z.md", vcx);
    drag(from, name, vcx);
    wait(&d, vcx, "the note to move", |_| {
        on_disk(&d, "X/z.md") == "z"
    });
    assert_eq!(on_disk(&d, "X.md"), "x");
}

#[gpui_kit::test]
fn a_note_goes_with_its_folder(cx: &mut TestAppContext) {
    let notes = [("A.md", "a"), ("X.md", "x"), ("X/a.md", "in")];
    let (d, _) = open_vault(&notes, cx);
    d.vault
        .update(cx, |v, cx| v.rename_note("X.md", "Y.md", cx));
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    wait(&d, vcx, "the rename", |cx| {
        d.vault.read_with(cx, |v, _| v.can_undo_rename())
    });
    assert_eq!(on_disk(&d, "Y/a.md"), "in");
    // The engine did not say that the file moved, so its saves go on.
    assert!(!d.vault.read_with(vcx, |v, _| v.holds_saves("X/a.md")));
}

#[gpui_kit::test]
fn a_delete_asks_what_to_do_with_the_notes_in_the_folder(cx: &mut TestAppContext) {
    for (answer, stays) in [
        ("Cancel", [true, true]),
        ("Keep the Note", [false, true]),
        ("Move All to Trash", [false, false]),
    ] {
        let notes = [("A.md", "a"), ("X.md", "x"), ("X/a.md", "in")];
        let (d, _) = open_vault(&notes, cx);
        let sidebar = d.ws.read_with(cx, |_, _| d.vault.clone());
        let (sidebar, vcx) = cx.add_window_view(|_, cx| Sidebar::new(sidebar, d.ws.clone(), cx));
        vcx.update(|window, cx| sidebar.update(cx, |s, cx| s.ask_delete("X.md", window, cx)));
        vcx.run_until_parked();
        let (title, detail) = vcx.pending_prompt().unwrap();
        assert_eq!(title, "Move X to Trash?");
        assert!(
            detail.starts_with("It has 1 note of its own. It stays"),
            "{detail}"
        );
        vcx.simulate_prompt_answer(answer);
        let there = || ["X.md", "X/a.md"].map(|path| d.root.join(path).exists());
        wait(&d, vcx, answer, |_| there() == stays);
        assert_eq!(there(), stays, "{answer}");
    }
}

#[gpui_kit::test]
fn a_file_that_was_gone_before_the_delete_saves_again(cx: &mut TestAppContext) {
    let notes = [
        ("A.md", "a"),
        ("X.md", "x"),
        ("X/a.md", "in"),
        ("X/b.md", ""),
    ];
    let (d, _) = open_vault(&notes, cx);
    let with = vec!["X/a.md".to_string(), "X/b.md".to_string()];
    std::fs::remove_file(d.root.join("X/a.md")).unwrap();
    let base = Some(crate::vault::text_hash("x"));
    d.vault
        .update(cx, |v, cx| v.delete_note("X.md", base, with, cx))
        .detach();
    assert!(d.vault.read_with(cx, |v, _| v.holds_saves("X/a.md")));
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    wait(&d, vcx, "the hold to end", |cx| {
        !d.vault.read_with(cx, |v, _| v.holds_saves("X/a.md"))
    });
    // Its record did not come yet.
    assert!(d.vault.read_with(vcx, |v, _| v.holds_saves("X/b.md")));
}

#[gpui_kit::test]
fn an_item_dropped_on_a_folder_is_a_note_there(cx: &mut TestAppContext) {
    let notes = [
        ("A.md", "- a\n- [ ] do *b*\n  - c\n- [[Old]]\n"),
        ("In/do b.md", ""),
        ("Old.md", "old"),
    ];
    let (d, view) = open_vault(&notes, cx);
    let from = dot(&view, 1, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    let to = row("In", vcx);
    drag(from, to, vcx);
    let new = "- a\n- [ ] [[do b 2]]\n- [[Old]]\n";
    wait(&d, vcx, "the link", |cx| text(&view, cx) == new);
    assert_eq!(on_disk(&d, "In/do b 2.md"), "do *b*\n\n- c\n");

    // The note of an item that is only a link goes there.
    let from = dot(&view, 2, vcx);
    drag(from, to, vcx);
    wait(&d, vcx, "the note to move", |_| {
        on_disk(&d, "In/Old.md") == "old"
    });
    assert_eq!(text(&view, vcx), new);
}

#[gpui_kit::test]
fn a_note_dragged_in_the_list_goes_to_the_folder(cx: &mut TestAppContext) {
    let notes = [
        ("A.md", "a"),
        ("In/A.md", "taken"),
        ("In/c.md", "c"),
        ("b.md", "b"),
    ];
    let (d, _) = open_vault(&notes, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    let (from, to) = (row("A.md", vcx), row("In", vcx));
    drag(from, to, vcx);
    let why = "In already has a file named A.md.";
    assert_eq!(notice(&d, vcx).as_deref(), Some(why));
    assert_eq!(on_disk(&d, "A.md"), "a");
    let from = row("b.md", vcx);
    drag(from, to, vcx);
    wait(&d, vcx, "the note to move", |_| {
        on_disk(&d, "In/b.md") == "b"
    });
}

#[gpui_kit::test]
fn an_item_goes_to_the_note_beside_and_never_twice(cx: &mut TestAppContext) {
    let notes = [("A.md", "- a\n  - b\n- c\n"), ("B.md", "- x\n- y\n")];
    let (d, view) = open_vault(&notes, cx);
    emit(&view, link("B", true), cx);
    draw(d.w, cx);
    let other = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    assert_eq!(text(&other, cx), notes[1].1);
    view.update(cx, |v, cx| v.toggle_fold(0, cx));
    draw(d.w, cx);
    let (from, to) = (dot(&view, 0, cx), dot(&other, 0, cx));
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    drag(from, to + point(px(0.0), px(8.0)), vcx);
    assert_eq!(text(&view, vcx), "- c\n");
    assert_eq!(text(&other, vcx), "- x\n- a\n  - b\n- y\n");
    let folds = other.read_with(vcx, |v, _| v.kept_folds());
    assert_eq!(folds, [(1, "a".to_string())], "the fold comes along");

    // The same note in both panes stays one note.
    emit(&view, link("A", true), vcx);
    draw(d.w, vcx);
    let twin = d.ws.read_with(vcx, |w, _| w.focused_editor().unwrap());
    assert_ne!(twin, view);
    assert_eq!(
        text(&twin, vcx),
        notes[0].1,
        "it shows the text on the disk"
    );
    let (from, to) = (dot(&view, 0, vcx), dot(&twin, 0, vcx));
    drag(from, to + point(px(0.0), px(8.0)), vcx);
    assert_eq!(text(&twin, vcx), notes[0].1);
    assert_eq!(text(&view, vcx), "- c\n");
}

#[gpui_kit::test]
fn a_folder_opens_again_after_a_drag_that_ended_with_escape(cx: &mut TestAppContext) {
    let notes = [("A.md", "- a\n- b\n"), ("In/c.md", "c")];
    let (d, view) = open_vault(&notes, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    let to = row("In", vcx);
    let step = |at: Point<Pixels>, vcx: &mut VisualTestContext| {
        vcx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    for wait in [300, 700] {
        let from = dot(&view, 0, vcx);
        vcx.simulate_mouse_move(from, None, Modifiers::default());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        step(from + point(px(4.0), px(4.0)), vcx);
        // Only one move over the folder, so it opens because of this drag.
        vcx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        assert!(vcx.update(|_, cx| cx.has_active_drag()));
        vcx.executor().advance_clock(Duration::from_millis(wait));
        vcx.run_until_parked();
        let is_open = d
            .vault
            .read_with(vcx, |v, _| v.state.open_folders.contains("In"));
        assert_eq!(is_open, wait == 700);
        vcx.simulate_keystrokes("escape");
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(!vcx.update(|_, cx| cx.has_active_drag()));
        vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        vcx.executor().advance_clock(Duration::from_millis(700));
        vcx.run_until_parked();
    }
    assert_eq!(text(&view, vcx), "- a\n- b\n");
}

#[gpui_kit::test]
fn a_closed_folder_opens_under_a_dragged_note(cx: &mut TestAppContext) {
    let notes = [("A.md", "a"), ("In/c.md", "c"), ("b.md", "b")];
    let (d, _) = open_vault(&notes, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    let (from, to) = (row("b.md", vcx), row("In", vcx));
    let step = |at: Point<Pixels>, vcx: &mut VisualTestContext| {
        vcx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    step(from + point(px(4.0), px(4.0)), vcx);
    step(to, vcx);
    let is_open = |vcx: &mut VisualTestContext| {
        d.vault
            .read_with(vcx, |v, _| v.state.open_folders.contains("In"))
    };
    vcx.executor().advance_clock(Duration::from_millis(300));
    vcx.run_until_parked();
    assert!(!is_open(vcx));
    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    assert!(is_open(vcx));
    step(to, vcx);
    // A note in the folder stands for the folder.
    let to = row("In/c.md", vcx);
    step(to, vcx);
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    wait(&d, vcx, "the note to move", |_| {
        on_disk(&d, "In/b.md") == "b"
    });
}

/// Runs the editor command `act` with the caret on `line`.
fn own_note(
    view: &Entity<EditorView>,
    line: usize,
    act: crate::editor::OwnNote,
    vcx: &mut VisualTestContext,
) {
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.go_to_line(line, cx));
        window.focus(&view.focus_handle(cx), cx);
        window.draw(cx).clear(cx);
        window.dispatch_action(Box::new(act), cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn wait_on_disk(d: &Dir, path: &str, want: Option<&str>, vcx: &mut VisualTestContext) {
    wait(d, vcx, path, |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        std::fs::read_to_string(d.root.join(path)).ok().as_deref() == want
    });
}

#[gpui_kit::test]
fn an_item_moves_to_its_own_note_and_one_undo_takes_it_back(cx: &mut TestAppContext) {
    use crate::editor::OwnNote;
    let old = "- a\n  - Method\n    - b ![](pic.png)\n- c\n";
    let notes = [("A.md", old), ("A/method.md", "taken"), ("pic.png", "")];
    let (d, view) = open_vault(&notes, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    own_note(&view, 1, OwnNote::Move, vcx);
    let asked = d.ws.read_with(vcx, |w, cx| w.asked_name(cx)).unwrap();
    assert_eq!(asked, "Method 2", "a free name, all of it selected");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(d.ws.read_with(vcx, |w, cx| w.asked_name(cx)).is_none());

    own_note(&view, 1, OwnNote::Move, vcx);
    vcx.simulate_input("How");
    vcx.simulate_keystrokes("enter");
    let new = "- a\n  - [[How]]\n- c\n";
    wait(&d, vcx, "the link", |cx| text(&view, cx) == new);
    let made = "Method\n\n- b ![](../pic.png)\n";
    assert_eq!(on_disk(&d, "A/How.md"), made);

    wait(&d, vcx, "the keyboard", |cx| {
        cx.update_window(d.w.into(), |_, window, cx| {
            view.focus_handle(cx).is_focused(window)
        })
        .unwrap()
    });
    vcx.dispatch_action(Undo);
    assert_eq!(text(&view, vcx), old);
    wait_on_disk(&d, "A/How.md", None, vcx);
    assert_eq!(on_disk(&d, "A.md"), old, "the text is safe first");
    vcx.dispatch_action(Redo);
    assert_eq!(text(&view, vcx), new);
    wait_on_disk(&d, "A/How.md", Some(made), vcx);
}

#[gpui_kit::test]
fn an_undo_keeps_the_new_note_that_changed(cx: &mut TestAppContext) {
    let old = "text\n## Plan ##\n\nwords\n\n### Part\n\n## End\n";
    let (d, view) = open_vault(&[("A.md", old)], cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    own_note(&view, 1, crate::editor::OwnNote::Move, vcx);
    vcx.simulate_keystrokes("enter");
    let new = "text\n\n[[Plan]]\n\n## End\n";
    wait(&d, vcx, "the link", |cx| text(&view, cx) == new);
    assert_eq!(on_disk(&d, "A/Plan.md"), "words\n\n## Part\n");
    std::fs::write(d.root.join("A/Plan.md"), "more").unwrap();
    vcx.run_until_parked();
    vcx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.dispatch_action(Undo);
    let why = "The note Plan stays, because it changed.";
    wait(&d, vcx, "the notice", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        notice(&d, cx).as_deref() == Some(why)
    });
    assert_eq!(text(&view, vcx), old);
    assert_eq!(on_disk(&d, "A/Plan.md"), "more");
}

#[gpui_kit::test]
fn a_note_comes_back_in_the_place_of_its_link(cx: &mut TestAppContext) {
    use crate::editor::OwnNote;
    let old = "# A\n\n[[Plan]]\n\n- x\n  - [ ] [[Two|both]]\n    - y\n- [[None]]\n- see [[Two]]\n";
    let notes = [
        ("A.md", old),
        ("A/Plan.md", "words\n\n## Part\n"),
        ("A/Two.md", "---\nk: 1\n---\ntext ![](../p.png)\n\n- z\n"),
        ("p.png", ""),
        ("links", ""),
    ];
    let (d, view) = open_vault(&notes, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    for (line, why) in [
        (7, "This link does not go to another note."),
        (8, "Put the cursor on a line that is only a link to a note."),
        (4, "Put the cursor on a line that is only a link to a note."),
    ] {
        own_note(&view, line, OwnNote::BringBack, vcx);
        assert_eq!(notice(&d, vcx).as_deref(), Some(why), "{line}");
    }
    own_note(&view, 7, OwnNote::Move, vcx);
    let why = "This is a link to a note already.";
    assert_eq!(notice(&d, vcx).as_deref(), Some(why));

    own_note(&view, 2, OwnNote::BringBack, vcx);
    wait_on_disk(&d, "A/Plan.md", None, vcx);
    let new = old.replace("[[Plan]]", "## Plan\n\nwords\n\n### Part");
    assert_eq!(text(&view, vcx), new);
    assert_eq!(on_disk(&d, "A.md"), new);
    vcx.dispatch_action(Undo);
    assert_eq!(text(&view, vcx), old);
    wait_on_disk(&d, "A/Plan.md", Some(notes[1].1), vcx);

    // It has properties, so rnote asks.
    for answer in ["Cancel", "Bring Back"] {
        own_note(&view, 5, OwnNote::BringBack, vcx);
        wait(&d, vcx, "the question", |cx| {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.has_pending_prompt()
        });
        let (title, detail) = vcx.pending_prompt().unwrap();
        assert_eq!(title, "Bring Two back into A?");
        let why = "Its properties do not come along. Two goes to Trash.";
        assert_eq!(detail, why);
        vcx.simulate_prompt_answer(answer);
        vcx.run_until_parked();
    }
    wait_on_disk(&d, "A/Two.md", None, vcx);
    let two = "[ ] both\n\n    text ![](p.png)\n\n    - z\n    - y";
    assert_eq!(
        text(&view, vcx),
        old.replace("[ ] [[Two|both]]\n    - y", two)
    );
}

#[gpui_kit::test]
fn the_folder_above_a_small_note_opens_its_big_note(cx: &mut TestAppContext) {
    let notes = [("A.md", "a"), ("X.md", "x"), ("X/a.md", "in")];
    let (d, _) = open_vault(&notes, cx);
    d.ws.update(cx, |w, cx| w.open_note("X/a.md", cx));
    draw(d.w, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    let at = vcx.debug_bounds("crumb-X").unwrap().center();
    vcx.simulate_click(at, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(current(&d, vcx).as_deref(), Some("X.md"));
}

#[gpui_kit::test]
fn a_text_that_looks_like_properties_is_not_lost(cx: &mut TestAppContext) {
    use crate::editor::OwnNote;
    let old = "> [[Bad]]\r\n\r\n## Rule\r\n---\r\nwords\r\n\r\n---\r\n";
    let notes = [
        ("A.md", old),
        ("Bad.md", "---\nwords\n---\n"),
        ("links", ""),
    ];
    let (d, view) = open_vault(&notes, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    own_note(&view, 0, OwnNote::BringBack, vcx);
    let why = "Put the cursor on a line that is only a link to a note.";
    assert_eq!(notice(&d, vcx).as_deref(), Some(why), "in a quote");

    own_note(&view, 2, OwnNote::Move, vcx);
    vcx.simulate_keystrokes("enter");
    let new = "> [[Bad]]\r\n\r\n[[Rule]]\r\n";
    wait(&d, vcx, "the link", |cx| text(&view, cx) == new);
    let made = on_disk(&d, "A/Rule.md");
    assert_eq!(rnote_core::strip_front_matter(&made), made);

    view.update(vcx, |v, cx| {
        v.set_text("[[Bad]]\r\nend\r\n", cx);
        assert_eq!(v.lone_link_at(0), None, "in a paragraph");
    });
    view.update(vcx, |v, cx| v.set_text("[[Bad]]\r\n\r\nend\r\n", cx));
    own_note(&view, 0, OwnNote::BringBack, vcx);
    wait(&d, vcx, "the question", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.has_pending_prompt()
    });
    vcx.simulate_prompt_answer("Bring Back");
    wait_on_disk(&d, "Bad.md", None, vcx);
    assert_eq!(text(&view, vcx), "## Bad\r\n\r\nend\r\n");
}

#[gpui_kit::test]
fn the_steps_of_one_small_note_do_not_mix(cx: &mut TestAppContext) {
    use crate::editor::OwnNote;
    let old = "# A\n\n## Plan\n\n[[#Plan]] me\n";
    let (d, view) = open_vault(&[("A.md", old), ("links", "")], cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    own_note(&view, 2, OwnNote::Move, vcx);
    vcx.simulate_keystrokes("enter");
    let with_link = "# A\n\n[[Plan]]\n";
    wait(&d, vcx, "the link", |cx| text(&view, cx) == with_link);
    wait_on_disk(&d, "A/Plan.md", Some("[[Plan]] me\n"), vcx);
    own_note(&view, 2, OwnNote::BringBack, vcx);
    wait_on_disk(&d, "A/Plan.md", None, vcx);
    assert_eq!(text(&view, vcx), old);
    let steps = |vcx: &mut VisualTestContext| d.ws.read_with(vcx, |w, _| w.own_notes.len());
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(5));
        draw(d.w, vcx);
        vcx.run_until_parked();
    }
    assert_eq!(steps(vcx), 1, "only the last step counts");
    vcx.dispatch_action(Undo);
    assert_eq!(text(&view, vcx), with_link);
    wait_on_disk(&d, "A/Plan.md", Some("[[Plan]] me\n"), vcx);
}
