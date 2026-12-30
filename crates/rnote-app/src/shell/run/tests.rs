use gpui_kit::component::input::{Redo, Undo};
use gpui_kit::{Action, Modifiers, TestAppContext, VisualTestContext, WindowHandle};

use super::*;
use crate::editor::Format;
use crate::workspace::windows::{draw, setup, type_in, window};

fn can(win: WindowHandle<Shell>, action: &dyn Action, cx: &mut TestAppContext) -> bool {
    win.update(cx, |_, window, cx| window.is_action_available(action, cx))
        .unwrap()
}

fn run(win: WindowHandle<Shell>, action: impl Action, cx: &mut TestAppContext) {
    win.update(cx, |_, window, cx| {
        window.dispatch_action(Box::new(action), cx)
    })
    .unwrap();
    draw(win, cx);
}

fn focus(win: WindowHandle<Shell>, ws: &Entity<Workspace>, cx: &mut TestAppContext) {
    win.update(cx, |_, window, cx| {
        ws.update(cx, |w, cx| w.focus_active_editor(window, cx))
    })
    .unwrap();
    draw(win, cx);
}

fn current(ws: &Entity<Workspace>, cx: &TestAppContext) -> Option<String> {
    ws.read_with(cx, |w, _| w.current().map(str::to_string))
}

/// A window on the test vault with `notes` open, the last one with the keyboard.
fn open(notes: &[&str], cx: &mut TestAppContext) -> (WindowHandle<Shell>, Entity<Workspace>) {
    let _vault = setup(cx);
    cx.update(|cx| {
        bind_keys(cx);
        on_actions(cx);
    });
    let (win, ws) = window(cx);
    for note in notes {
        ws.update(cx, |w, cx| w.open_note(note, cx));
        draw(win, cx);
    }
    focus(win, &ws, cx);
    (win, ws)
}

#[gpui_kit::test]
fn the_suggestion_key_explains_an_empty_page_and_the_menu_skips_a_board(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md"], cx);
    cx.simulate_keystrokes(win.into(), "secondary-alt-j");
    draw(win, cx);
    assert!(ws.read_with(cx, |w, cx| {
        w.notice(cx).is_some_and(|n| n.0.contains("suggestion"))
    }));
    ws.update(cx, |w, cx| {
        w.open_note("b.rboard", cx);
        w.vault().clone().update(cx, |v, cx| {
            v.on_event(
                crate::workspace::wiring_tests::suggestions("b.rboard", &[(1, false, "{}")]),
                cx,
            )
        });
    });
    draw(win, cx);
    assert_eq!(current(&ws, cx).as_deref(), Some("b.rboard"));
    assert!(
        !win.update(cx, |s, _, cx| s.can(When::Suggestion, cx))
            .unwrap()
    );
}

#[gpui_kit::test]
fn an_item_is_gray_while_it_has_nothing_to_do(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md"], cx);
    for action in [&Undo as &dyn Action, &Redo, &GoBack, &GoForward, &NextTab] {
        assert!(!can(win, action, cx), "{}", action.name());
    }
    assert!(can(win, &Format::Bold, cx));
    type_in(&ws, "x", cx);
    draw(win, cx);
    assert!(can(win, &Undo, cx) && !can(win, &Redo, cx));
    run(win, Undo, cx);
    assert!(!can(win, &Undo, cx) && can(win, &Redo, cx));
    run(win, Redo, cx);
    assert!(can(win, &Undo, cx) && !can(win, &Redo, cx));

    ws.update(cx, |w, cx| w.open_note("B.md", cx));
    draw(win, cx);
    assert!(can(win, &GoBack, cx) && can(win, &NextTab, cx));

    run(win, OpenPages, cx);
    ws.update(cx, |w, cx| w.open_note("@pages/B.md", cx));
    draw(win, cx);
    assert!(can(win, &OpenHistory, cx) && can(win, &OpenPages, cx));
    assert!(!can(win, &Format::Bold, cx));

    run(win, CloseTab, cx);
    run(win, CloseTab, cx);
    run(win, CloseTab, cx);
    run(win, CloseTab, cx);
    assert_eq!(current(&ws, cx), None);
    for action in [
        &Format::Bold as &dyn Action,
        &RenameFile,
        &TrashFile,
        &OpenHistory,
        &OpenPages,
    ] {
        assert!(!can(win, action, cx), "{}", action.name());
    }
    assert!(!can(win, &CloseTab, cx));
    assert!(can(win, &NewNote, cx) && can(win, &NewWindow, cx));
}

#[gpui_kit::test]
fn a_new_window_shows_the_same_vault(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md"], cx);
    cx.simulate_keystrokes(win.into(), "secondary-shift-n");
    cx.run_until_parked();
    let other = cx.read(|cx| cx.windows().into_iter().find(|w| *w != win.into()));
    let other = other.expect("a second window");
    draw(other, cx);
    let vault = ws.read_with(cx, |w, _| w.vault().clone());
    let new = vault.read_with(cx, |v, _| v.windows().find(|w| *w != ws));
    let new = new.expect("the same vault has a second window");
    assert!(current(&new, cx).is_some());

    cx.update_window(other, |_, window, cx| {
        window.dispatch_action(Box::new(CloseWindow), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| cx.windows()), [win.into()]);
}

#[gpui_kit::test]
fn a_new_window_opens_with_no_window_in_front(cx: &mut TestAppContext) {
    let vault = setup(cx);
    cx.update(|cx| {
        on_actions(cx);
        vault.update(cx, |v, cx| v.touch_recent(cx));
    });
    for action in [&NewWindow as &dyn Action, &OpenVault, &OpenRecent(0)] {
        assert!(cx.update(|cx| cx.is_action_available(action)));
    }
    cx.update(|cx| cx.dispatch_action(&NewWindow));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| cx.windows().len()), 1);
}

#[gpui_kit::test]
fn the_window_menu_steps_through_the_tabs(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md", "B.md"], cx);
    run(win, NextTab, cx);
    assert_eq!(current(&ws, cx).as_deref(), Some("A.md"), "round the end");
    run(win, PreviousTab, cx);
    assert_eq!(current(&ws, cx).as_deref(), Some("B.md"));
}

#[gpui_kit::test]
fn the_text_size_changes_until_the_app_quits(cx: &mut TestAppContext) {
    let (win, _ws) = open(&["A.md"], cx);
    let size = |cx: &TestAppContext| cx.read(|cx| cx.global::<Look>().sizes.text_size);
    let normal = size(cx);
    cx.simulate_keystrokes(win.into(), "secondary-+ secondary-=");
    assert_eq!(size(cx), normal + 2.0);
    cx.simulate_keystrokes(win.into(), "secondary-0 secondary--");
    assert_eq!(size(cx), normal - 1.0);
    for _ in 0..100 {
        run(win, SmallerText, cx);
    }
    let smallest = size(cx);
    run(win, BiggerText, cx);
    assert_eq!(size(cx), smallest + 1.0, "the way back has no dead steps");
    run(win, ActualSize, cx);
    assert_eq!(size(cx), normal);
}

#[gpui_kit::test]
fn help_opens_the_pages_and_the_keyboard_page(cx: &mut TestAppContext) {
    let (win, _ws) = open(&["A.md"], cx);
    for (action, url) in [
        (Box::new(OpenHelp) as Box<dyn Action>, DOCS),
        (Box::new(WhatsNew), RELEASES),
        (Box::new(ReportProblem), ISSUES),
    ] {
        win.update(cx, |_, window, cx| window.dispatch_action(action, cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.opened_url().as_deref(), Some(url));
    }
    run(win, KeyboardShortcuts, cx);
    let page = win.read_with(cx, |s, cx| s.settings().map(|v| v.read(cx).page()));
    assert_eq!(page.unwrap(), Some(Page::Keyboard));
}

#[gpui_kit::test]
fn the_menu_of_a_file_renames_that_file(cx: &mut TestAppContext) {
    let (win, _) = open(&["A.md", "B.md"], cx);
    draw(win, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let row = vcx.debug_bounds("row-A.md").expect("the row").center();
    vcx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_keystrokes("down enter");
    vcx.run_until_parked();
    let renames = win.read_with(&vcx, |s, cx| {
        let sidebar = &s.open.as_ref().unwrap().sidebar;
        sidebar.read(cx).renames().map(str::to_string)
    });
    assert_eq!(renames.unwrap().as_deref(), Some("A.md"));
}

#[gpui_kit::test]
fn rename_puts_the_keyboard_in_the_name_of_the_open_file(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md", "B.md"], cx);
    ws.update(cx, |w, cx| w.set_sidebar_hidden(true, cx));
    draw(win, cx);
    run(win, RenameFile, cx);
    let (renames, hidden) = win
        .read_with(cx, |s, cx| {
            let o = s.open.as_ref().unwrap();
            let path = o.sidebar.read(cx).renames().map(str::to_string);
            (path, s.sidebar_hidden(cx))
        })
        .unwrap();
    assert_eq!((renames.as_deref(), hidden), (Some("B.md"), false));
}

#[gpui_kit::test]
fn rename_says_when_the_tree_has_no_row_for_the_file(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md"], cx);
    let vault = ws.read_with(cx, |w, _| w.vault().clone());
    vault.update(cx, |v, _| {
        v.files = std::sync::Arc::new(["A.md", "attachments/b.md"].iter().collect());
        v.tree_rev += 1;
    });
    ws.update(cx, |w, cx| w.open_note("attachments/b.md", cx));
    draw(win, cx);
    focus(win, &ws, cx);
    ws.update(cx, |w, cx| w.set_sidebar_hidden(true, cx));
    run(win, RenameFile, cx);
    let renames = win.read_with(cx, |s, cx| {
        let o = s.open.as_ref().unwrap();
        o.sidebar.read(cx).renames().map(str::to_string)
    });
    assert_eq!(renames.unwrap(), None);
    assert!(ws.read_with(cx, |w, _| w.sidebar_hidden()));
    let notice = ws.read_with(cx, |w, cx| w.notice(cx)).unwrap();
    assert!(notice.0.contains("attachments folder"), "{}", notice.0);
}

#[gpui_kit::test]
fn close_tab_closes_an_empty_pane(cx: &mut TestAppContext) {
    let (win, ws) = open(&[], cx);
    assert!(!can(win, &CloseTab, cx));
    run(win, SplitRight, cx);
    assert_eq!(ws.read_with(cx, |w, _| w.pane_count()), 2);
    run(win, CloseTab, cx);
    assert_eq!(ws.read_with(cx, |w, _| w.pane_count()), 1);
}

#[gpui_kit::test]
fn undo_in_the_tree_takes_back_a_rename(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md"], cx);
    let vault = ws.read_with(cx, |w, _| w.vault().clone());
    run(win, FocusSidebar, cx);
    assert!(!can(win, &Undo, cx));
    vault.update(cx, |v, cx| {
        v.renamed("A.md");
        cx.notify();
    });
    draw(win, cx);
    assert!(can(win, &Undo, cx));
    run(win, Undo, cx);
    // The vault of a test has no engine, so it answers that it is not in sync.
    assert!(vault.read_with(cx, |v, _| v.notice.is_some()));
}

#[gpui_kit::test]
fn a_move_stays_in_the_vault(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let away = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("Work/Old")).unwrap();
    std::fs::create_dir_all(root.path().join(".rnote")).unwrap();
    let to = |folder: &Path| moved_to(root.path(), folder, "Docs/C.md");
    assert_eq!(
        to(&root.path().join("Work/Old")).as_deref(),
        Some("Work/Old/C.md")
    );
    assert_eq!(to(root.path()).as_deref(), Some("C.md"));
    assert_eq!(to(&root.path().join(".rnote")), None);
    assert_eq!(to(away.path()), None);

    let (win, ws) = open(&["A.md"], cx);
    run(win, MoveFile, cx);
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![away.path().to_path_buf()]));
    cx.run_until_parked();
    let notice = cx.read(|cx| ws.read(cx).notice(cx).map(|n| n.0));
    assert_eq!(notice.as_deref(), Some("Pick a folder in this vault."));
}

#[gpui_kit::test]
fn an_item_follows_the_vault_while_the_settings_are_open(cx: &mut TestAppContext) {
    let (win, ws) = open(&["A.md"], cx);
    run(win, ToggleSettings, cx);
    assert!(can(win, &RenameFile, cx));
    let vault = ws.read_with(cx, |w, _| w.vault().clone());
    vault.update(cx, |v, cx| {
        v.files = std::sync::Arc::new(["B.md"].iter().collect());
        cx.notify();
    });
    // No `draw` here: it draws also when nothing asked for a frame.
    cx.run_until_parked();
    assert!(!can(win, &RenameFile, cx));
}
