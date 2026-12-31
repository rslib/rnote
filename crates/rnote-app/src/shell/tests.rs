use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, px, size};

use super::*;
use crate::vault::{NoteBody, PathChange, VaultEvent, text_hash};
use crate::workspace::windows::{draw, setup, window};
use crate::workspace::wiring_tests::dir_vault;

const C: &str = "# C\n\ngamma\n";

/// A window `w` by 820 px on the test vault, showing `Docs/C.md`, after a frame.
fn window_at(w: f32, cx: &mut TestAppContext) -> (WindowHandle<Shell>, Entity<Workspace>) {
    let vault = setup(cx);
    vault.update(cx, |v, _| {
        v.files = Arc::new(["A.md", "B.md", "Docs/C.md"].iter().collect());
        v.notes.insert(
            "Docs/C.md".into(),
            NoteBody::Text(C.into(), text_hash(C).into()),
        );
    });
    let (win, ws) = window(cx);
    cx.simulate_window_resize(win.into(), size(px(w), px(820.)));
    ws.update(cx, |w, cx| w.open_note("Docs/C.md", cx));
    draw(win, cx);
    (win, ws)
}

/// A click on `Docs` in the path above the title of `win`.
fn click_crumb(win: WindowHandle<Shell>, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let at = vcx.debug_bounds("crumb-Docs").expect("the crumb").center();
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
    draw(win, cx);
}

/// Clicks `count` times on the tree row `row`, such as `row-A.md`, in `win`.
fn click_row(win: WindowHandle<Shell>, row: &'static str, count: usize, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let at = vcx.debug_bounds(row).expect("the row").center();
    for click_count in 1..=count {
        vcx.simulate_event(gpui_kit::MouseDownEvent {
            button: gpui_kit::MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        vcx.simulate_event(gpui_kit::MouseUpEvent {
            button: gpui_kit::MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
    vcx.run_until_parked();
    draw(win, cx);
}

#[gpui_kit::test]
fn a_rest_on_a_tree_row_shows_the_card_of_its_note(cx: &mut TestAppContext) {
    let (win, _ws) = window_at(1280.0, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let at = vcx.debug_bounds("row-B.md").expect("the row").center();
    vcx.simulate_mouse_move(at, None, Modifiers::none());
    let early = Duration::from_millis(100);
    vcx.executor().advance_clock(crate::peek::LIST_PEEK - early);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("peek-B.md").is_none(),
        "not before the rest"
    );
    vcx.executor().advance_clock(early);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("peek-B.md").is_some(), "after a rest");
}

#[gpui_kit::test]
fn a_row_click_opens_a_preview_that_a_double_click_keeps(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    let pane = |cx: &mut TestAppContext| {
        let p = ws.read_with(cx, |w, _| w.layout().focused_pane().clone());
        (p.tabs, p.preview)
    };
    click_row(win, "row-A.md", 1, cx);
    assert_eq!(
        pane(cx),
        (vec!["Docs/C.md".into(), "A.md".into()], Some("A.md".into()))
    );
    click_row(win, "row-B.md", 1, cx);
    assert_eq!(
        pane(cx),
        (vec!["Docs/C.md".into(), "B.md".into()], Some("B.md".into())),
        "B takes the preview's place"
    );
    click_row(win, "row-B.md", 2, cx);
    assert_eq!(
        pane(cx),
        (vec!["Docs/C.md".into(), "B.md".into()], None),
        "kept"
    );
    click_row(win, "row-A.md", 1, cx);
    assert_eq!(pane(cx).0, ["Docs/C.md", "B.md", "A.md"]);
}

fn overlay(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
    win.read_with(cx, |s, _| s.overlay).unwrap()
}

#[gpui_kit::test]
fn a_folder_click_shows_a_hidden_sidebar_beside_a_wide_page(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    ws.update(cx, |w, cx| w.set_sidebar_hidden(true, cx));
    draw(win, cx);
    click_crumb(win, cx);
    assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
    assert!(!overlay(win, cx));
    assert!(
        !ws.read_with(cx, |w, _| w.focus_note),
        "the tree takes the keyboard"
    );
    click_crumb(win, cx);
    assert!(
        !ws.read_with(cx, |w, _| w.sidebar_hidden()),
        "a second click keeps it"
    );
}

#[gpui_kit::test]
fn a_folder_click_on_a_narrow_window_shows_the_sidebar_over_the_page(cx: &mut TestAppContext) {
    let (win, ws) = window_at(800.0, cx);
    assert!(!overlay(win, cx));
    click_crumb(win, cx);
    assert!(overlay(win, cx));
    assert!(
        !ws.read_with(cx, |w, _| w.focus_note),
        "the tree takes the keyboard"
    );
    // The sidebar now covers the crumb, so the second reveal comes as the click sends it.
    ws.update(cx, |_, cx| {
        cx.emit(WorkspaceEvent::RevealFolder("Docs".into()))
    });
    cx.run_until_parked();
    assert!(overlay(win, cx), "a second click keeps it");
}

fn draft(id: u64, rev: u64) -> Draft {
    Draft {
        id: (EntityId::from(id), rev),
        name: format!("{id}.md"),
    }
}

#[test]
fn a_dropped_tab_opens_its_window_under_the_pointer_and_on_the_display() {
    let win = size(px(800.), px(600.));
    let display = Some(Bounds::new(
        point(px(0.), px(0.)),
        size(px(1920.), px(1080.)),
    ));
    let grip = point(px(200.), px(20.));
    let at = |x: f32, y: f32| dropped_bounds(win, point(px(x), px(y)), grip, display).origin;
    assert_eq!(at(500., 300.), point(px(500.), px(300.)) - grip);
    assert_eq!(
        at(1900., 1070.),
        point(px(1120.), px(480.)),
        "moved in from the far corner"
    );
    assert_eq!(
        at(10., 5.),
        point(px(0.), px(0.)),
        "moved in from the near corner"
    );
    assert_eq!(
        at(500., -80.).y,
        px(0.),
        "a drop above the display stays on it"
    );
    let free = dropped_bounds(win, point(px(-300.), px(50.)), grip, None);
    assert_eq!(free.origin, point(px(-300.), px(50.)) - grip);
}

#[test]
fn a_moved_window_opens_offset_only_while_it_stays_on_the_display() {
    let b = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let display = b(0.0, 0.0, 1000.0, 800.0);
    let at = b(100.0, 100.0, 600.0, 400.0);
    let off = b(132.0, 132.0, 600.0, 400.0);
    assert_eq!(moved_bounds(at, Some(display)), off);
    assert_eq!(moved_bounds(at, None), off);
    let right = b(390.0, 100.0, 600.0, 400.0);
    assert_eq!(moved_bounds(right, Some(display)), right);
    let low = b(100.0, 390.0, 600.0, 400.0);
    assert_eq!(moved_bounds(low, Some(display)), low);
    let edge = b(368.0, 368.0, 600.0, 400.0);
    assert_eq!(
        moved_bounds(edge, Some(display)),
        b(400.0, 400.0, 600.0, 400.0),
        "it may touch the display's edge"
    );
}

#[gpui_kit::test]
fn cmd_k_lists_the_move_only_with_a_tab_to_move(cx: &mut TestAppContext) {
    let names = |has_tab| -> Vec<String> {
        cx.read(|cx| commands(has_tab, &[], cx))
            .iter()
            .map(|c| c.name.to_string())
            .collect()
    };
    assert!(names(true).iter().any(|n| n == "Move tab to new window"));
    assert!(!names(false).iter().any(|n| n == "Move tab to new window"));
}

#[gpui_kit::test]
fn cmd_k_lists_source_mode_daily_note_template_and_config(cx: &mut TestAppContext) {
    let names: Vec<String> = cx
        .read(|cx| commands(false, &[], cx))
        .iter()
        .map(|c| c.name.to_string())
        .collect();
    for n in [
        "Toggle Source Mode",
        "Open Daily Note",
        "Insert Template",
        "Open Config",
    ] {
        assert!(names.iter().any(|x| x == n), "{n} is missing");
    }
}

#[gpui_kit::test]
fn cmd_k_lists_search_in_vault_and_toggle_right_panel(cx: &mut TestAppContext) {
    let list = cx.read(|cx| commands(false, &[], cx));
    let key = |n: &str| {
        list.iter()
            .find(|c| c.name == n)
            .map(|c| c.key_hint.to_string())
    };
    assert_eq!(
        key("Search in Vault").as_deref(),
        Some(
            cx.read(|cx| crate::commands::spell("cmd-shift-f", cx))
                .as_str()
        )
    );
    assert_eq!(
        key("Toggle Right Panel").as_deref(),
        Some(
            cx.read(|cx| crate::commands::spell("cmd-alt-\\", cx))
                .as_str()
        )
    );
}

#[gpui_kit::test]
fn cmd_k_shows_a_key_of_the_config_on_its_command_alone(cx: &mut TestAppContext) {
    let set = [rnote_client::script::CommandKeys {
        command: "open-graph".into(),
        keys: vec!["secondary-n".into()],
    }];
    let mut list = cx.read(|cx| commands(false, &[], cx));
    let key = cx.read(|cx| crate::commands::spell("cmd-n", cx));
    cx.update(|cx| hint_set_keys(&mut list, &set, cx));
    let with_key: Vec<_> = list.iter().filter(|c| c.key_hint == key).collect();
    assert_eq!(with_key.len(), 1);
    assert!(with_key[0].action.partial_eq(&crate::actions::OpenGraph));
    let spelled = |key: &str| cx.read(|cx| crate::commands::spell(key, cx));
    for key in ["Shift-CMD-f", "secondary-F"] {
        assert_eq!(spelled(key), spelled("secondary-shift-f"));
    }
}

#[gpui_kit::test]
fn cmd_k_lists_the_board_commands(cx: &mut TestAppContext) {
    let names: Vec<String> = cx
        .read(|cx| commands(false, &[], cx))
        .iter()
        .map(|c| c.name.to_string())
        .collect();
    for n in ["New Board", "Import Canvas or Excalidraw"] {
        assert!(names.iter().any(|x| x == n), "{n} is missing");
    }
}

#[gpui_kit::test]
fn cmd_k_lists_open_graph_view(cx: &mut TestAppContext) {
    let list = cx.read(|cx| commands(false, &[], cx));
    let graph = list.iter().find(|c| c.name == "Open Graph View");
    assert_eq!(
        graph.map(|c| c.key_hint.to_string()).as_deref(),
        Some(
            cx.read(|cx| crate::commands::spell("cmd-alt-g", cx))
                .as_str()
        )
    );
}

#[gpui_kit::test]
fn open_graph_view_shows_the_tab_and_never_reads_its_path(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    dispatch(win, crate::actions::OpenGraph, cx);
    assert_eq!(
        ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("@graph")
    );
    let vault = win
        .read_with(cx, |s, _| s.open.as_ref().unwrap().vault.clone())
        .unwrap();
    vault.update(cx, |v, cx| {
        assert!(!v.notes.contains_key("@graph"));
        assert_ne!(v.state.last_note.as_deref(), Some("@graph"));
        assert!(v.backlinks("@graph", cx).is_empty());
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    assert!(vcx.debug_bounds("graph-canvas").is_some(), "the pane draws");
}

#[gpui_kit::test]
fn the_local_graph_links_to_the_full_graph(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    right_panel(win, cx).update(cx, |p, cx| p.set_tab(crate::panel::PanelTab::Graph, cx));
    draw(win, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let at = vcx
        .debug_bounds("open-full-graph")
        .expect("the link")
        .center();
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("@graph")
    );
}

#[gpui_kit::test]
fn cmd_k_lists_open_note_history(cx: &mut TestAppContext) {
    let names: Vec<String> = cx
        .read(|cx| commands(false, &[], cx))
        .iter()
        .map(|c| c.name.to_string())
        .collect();
    assert!(names.iter().any(|n| n == "Open Note History"));
}

#[gpui_kit::test]
fn open_note_history_shows_the_tab_and_never_reads_its_path(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    dispatch(win, crate::actions::OpenHistory, cx);
    let current =
        |cx: &mut TestAppContext| ws.read_with(cx, |w, _| w.current().map(str::to_string));
    assert_eq!(current(cx).as_deref(), Some("@history/Docs/C.md"));
    dispatch(win, crate::actions::OpenHistory, cx);
    assert_eq!(current(cx).as_deref(), Some("@history/Docs/C.md"));
    let vault = win
        .read_with(cx, |s, _| s.open.as_ref().unwrap().vault.clone())
        .unwrap();
    vault.read_with(cx, |v, _| {
        assert!(!v.notes.keys().any(|p| p.starts_with("@history/")));
    });
    vault.update(cx, |_, cx| {
        cx.emit(VaultEvent::Path(PathChange::Moved(
            "Docs/C.md".into(),
            "Docs/D.md".into(),
        )));
    });
    cx.run_until_parked();
    assert_eq!(current(cx).as_deref(), Some("@history/Docs/D.md"));
}

#[gpui_kit::test]
fn diff_on_a_recent_row_opens_the_history_with_that_change(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    let vault = win
        .read_with(cx, |s, _| s.open.as_ref().unwrap().vault.clone())
        .unwrap();
    let record = |id: i64, parent: &str, new: &str| rnote_client::proto::ChangeRecord {
        id,
        group: None,
        kind: "write".into(),
        path: "Docs/C.md".into(),
        path2: None,
        parent: Some(text_hash(parent)),
        new: Some(text_hash(new)),
        writer: "agent:x".into(),
        reason: Some("tidy".into()),
        time_ms: id,
        state: "done".into(),
        seq: Some(id),
    };
    let rows = vec![record(8, C, "# C\n"), record(7, "old\n", C)];
    vault.update(cx, |v, cx| {
        v.took_save("Docs/C.md", "old\n".into());
        v.took_save("Docs/C.md", C.into());
        v.recent = rows
            .iter()
            .filter_map(crate::sidebar::recent::entry)
            .collect();
        v.set_history("Docs/C.md", rows.clone());
        cx.notify();
    });
    sidebar_of(win, cx).update(cx, |s, cx| {
        s.show_recent(cx);
    });
    draw(win, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let at = vcx.debug_bounds("diff-7").expect("the Diff link").center();
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
    draw(win, cx);
    assert_eq!(
        ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("@history/Docs/C.md"),
        "the row under the link does not open the note"
    );
    assert_eq!(
        ws.read_with(cx, |w, _| w.history_pick("Docs/C.md")),
        Some(7)
    );
    for (width, side_by_side) in [(1280.0, true), (700.0, false)] {
        cx.simulate_window_resize(win.into(), size(px(width), px(820.)));
        draw(win, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let list = vcx.debug_bounds("history-list").expect("the list");
        let detail = vcx.debug_bounds("history-detail").expect("the diff");
        assert!(detail.size.height > px(300.), "{width}: {detail:?}");
        assert!(detail.size.width > px(300.), "{width}: {detail:?}");
        assert!(list.size.height > px(50.), "{width}: {list:?}");
        assert_eq!(
            list.right() <= detail.left(),
            side_by_side,
            "{width}: {list:?} {detail:?}"
        );
    }
}

fn right_panel(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> Entity<RightPanel> {
    win.read_with(cx, |s, _| s.open.as_ref().unwrap().right_panel.clone())
        .unwrap()
}

fn panel_open(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
    win.read_with(cx, |s, _| s.right_panel_open).unwrap()
}

fn dispatch(win: WindowHandle<Shell>, action: impl gpui_kit::Action, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.dispatch_action(action);
    vcx.run_until_parked();
    draw(win, cx);
}

#[gpui_kit::test]
fn the_right_panel_starts_closed_and_toggles_and_takes_the_keyboard(cx: &mut TestAppContext) {
    let (win, _) = window_at(1280.0, cx);
    assert!(!panel_open(win, cx));
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert!(panel_open(win, cx));
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert!(!panel_open(win, cx));
    dispatch(win, crate::actions::FocusRightPanel, cx);
    assert!(panel_open(win, cx), "the focus opens it");
    let panel = right_panel(win, cx);
    let focused = win
        .update(cx, |_, window, cx| {
            panel.read(cx).focus_handle(cx).is_focused(window)
        })
        .unwrap();
    assert!(focused);
}

#[gpui_kit::test]
fn the_right_panel_takes_room_beside_a_wide_page_and_floats_over_a_narrow_one(
    cx: &mut TestAppContext,
) {
    let (win, ws) = window_at(1280.0, cx);
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert_eq!(ws.read_with(cx, |w, _| w.right_inset()), PANEL_W);
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert_eq!(ws.read_with(cx, |w, _| w.right_inset()), 0.0);

    let (win, ws) = window_at(700.0, cx);
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert!(panel_open(win, cx));
    assert_eq!(
        ws.read_with(cx, |w, _| w.right_inset()),
        0.0,
        "no room beside the panes: the panel floats"
    );
}

fn sidebar_of(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> Entity<Sidebar> {
    win.read_with(cx, |s, _| s.open.as_ref().unwrap().sidebar.clone())
        .unwrap()
}

fn hide_sidebar(win: WindowHandle<Shell>, ws: &Entity<Workspace>, cx: &mut TestAppContext) {
    ws.update(cx, |w, cx| w.set_sidebar_hidden(true, cx));
    draw(win, cx);
}

fn editor_focused(
    win: WindowHandle<Shell>,
    ws: &Entity<Workspace>,
    cx: &mut TestAppContext,
) -> bool {
    let ed = ws.read_with(cx, |w, _| w.focused_editor()).unwrap();
    win.update(cx, |_, window, cx| ed.focus_handle(cx).is_focused(window))
        .unwrap()
}

#[gpui_kit::test]
fn sealing_drops_finder_previews_and_search_snippets(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    let vault = ws.read_with(cx, |w, _| w.vault().clone());
    let sidebar = sidebar_of(win, cx);
    let call: crate::finder::EngineCall = Rc::new(|_| {
        Box::pin(async { Ok(serde_json::json!([{"path":"A.md", "line":3, "snippet":"alpha"}])) })
    });
    win.update(cx, |_, window, cx| {
        sidebar.update(cx, |s, cx| {
            s.use_search_call(call, window, cx);
            s.open_search(Some("alpha"), window, cx);
        });
    })
    .unwrap();
    draw(win, cx);
    let snippet = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(win.into(), cx)
            .debug_bounds("search-line-0")
            .is_some()
    };
    assert!(snippet(cx));
    win.update(cx, |shell, window, cx| {
        let paths = Arc::new(["A.md"].iter().collect());
        let read: crate::finder::EngineCall =
            Rc::new(|_| Box::pin(async { Ok(serde_json::json!({"text":"alpha","hash":"base"})) }));
        let finder = cx.new(|cx| Finder::new(paths, vec![], read, window, cx));
        shell.show_finder(finder, window, cx);
    })
    .unwrap();
    draw(win, cx);
    assert!(win.read_with(cx, |s, _| s.finder.is_some()).unwrap());
    vault.update(cx, |v, cx| v.finish_conversion("A.md", "armor".into(), cx));
    draw(win, cx);
    assert!(win.read_with(cx, |s, _| s.finder.is_none()).unwrap());
    assert!(!snippet(cx));
}

#[gpui_kit::test]
fn open_search_shows_a_hidden_sidebar_on_the_search_tab(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    hide_sidebar(win, &ws, cx);
    dispatch(win, crate::actions::OpenSearch, cx);
    assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
    let sidebar = sidebar_of(win, cx);
    assert_eq!(
        sidebar.read_with(cx, |s, cx| s.search_query(cx)),
        Some(String::new())
    );
}

#[gpui_kit::test]
fn focus_sidebar_shows_a_hidden_sidebar_and_focus_editor_returns_to_the_note(
    cx: &mut TestAppContext,
) {
    let (win, ws) = window_at(1280.0, cx);
    hide_sidebar(win, &ws, cx);
    dispatch(win, crate::actions::FocusSidebar, cx);
    assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
    assert!(!ws.read_with(cx, |w, _| w.focus_note));
    assert!(!editor_focused(win, &ws, cx));
    dispatch(win, crate::actions::FocusEditor, cx);
    assert!(editor_focused(win, &ws, cx), "the note has the keyboard");
}

fn shell_focused(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
    win.update(cx, |s, window, cx| s.focus.contains_focused(window, cx))
        .unwrap()
}

fn close_every_tab(win: WindowHandle<Shell>, ws: &Entity<Workspace>, cx: &mut TestAppContext) {
    ws.update(cx, |w, cx| w.close_tab(cx));
    draw(win, cx);
    assert!(ws.read_with(cx, |w, _| w.focused_editor().is_none()));
    win.update(cx, |s, window, cx| window.focus(&s.focus, cx))
        .unwrap();
    draw(win, cx);
}

#[test]
fn a_tag_with_a_space_is_quoted_in_its_search() {
    assert_eq!(tag_query("rust"), "tag:rust");
    assert_eq!(tag_query("to do"), "tag:\"to do\"");
}

#[gpui_kit::test]
fn shortcuts_survive_a_closed_right_panel_with_no_open_note(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    close_every_tab(win, &ws, cx);
    dispatch(win, crate::actions::FocusRightPanel, cx);
    assert!(panel_open(win, cx));
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert!(!panel_open(win, cx));
    assert!(shell_focused(win, cx), "the shell keeps the keyboard");
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert!(panel_open(win, cx), "the shortcut still works");
}

#[gpui_kit::test]
fn shortcuts_survive_a_hidden_sidebar_with_no_open_note(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    close_every_tab(win, &ws, cx);
    dispatch(win, crate::actions::OpenSearch, cx);
    assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
    dispatch(win, crate::actions::ToggleSidebar, cx);
    assert!(ws.read_with(cx, |w, _| w.sidebar_hidden()));
    assert!(shell_focused(win, cx), "the shell keeps the keyboard");
    dispatch(win, crate::actions::ToggleSidebar, cx);
    assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()), "reopens");
}

#[gpui_kit::test]
fn hiding_the_sidebar_or_the_right_panel_returns_the_keyboard_to_the_note(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    dispatch(win, crate::actions::FocusSidebar, cx);
    assert!(!editor_focused(win, &ws, cx));
    dispatch(win, crate::actions::ToggleSidebar, cx);
    assert!(ws.read_with(cx, |w, _| w.sidebar_hidden()));
    assert!(editor_focused(win, &ws, cx));
    dispatch(win, crate::actions::FocusRightPanel, cx);
    assert!(!editor_focused(win, &ws, cx));
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert!(!panel_open(win, cx));
    assert!(editor_focused(win, &ws, cx));
}

#[gpui_kit::test]
fn the_outline_follows_typing_in_the_active_editor(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    assert!(vcx.debug_bounds("outline-item-0").is_some());
    assert!(vcx.debug_bounds("outline-item-1").is_none());
    let panel = right_panel(win, cx);
    let before = panel.read_with(cx, |p, _| p.parsed_key()).expect("parsed");

    let notified = Rc::new(RefCell::new(0));
    let count = notified.clone();
    let _sub = cx.update(|cx| cx.observe(&panel, move |_, _| *count.borrow_mut() += 1));
    let view = ws.read_with(cx, |w, _| w.focused_editor()).unwrap();
    view.update(cx, |e, cx| e.insert_at(0, "## New\n", cx));
    cx.run_until_parked();
    assert!(*notified.borrow() > 0, "the panel hears the edit itself");
    draw(win, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    assert!(
        vcx.debug_bounds("outline-item-1").is_some(),
        "the heading shows with no other change"
    );
    assert_ne!(panel.read_with(cx, |p, _| p.parsed_key()).unwrap(), before);

    // The second edit comes while the parse of the first one runs.
    for _ in 0..2 {
        view.update(cx, |e, cx| e.insert_at(0, "## More\n", cx));
        cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }
    cx.run_until_parked();
    draw(win, cx);
    let stamp = view.read_with(cx, |e, _| e.edit_gen());
    assert_eq!(panel.read_with(cx, |p, _| p.parsed_key()).unwrap().1, stamp);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    assert!(vcx.debug_bounds("outline-item-3").is_some());

    // With no outline to show, the panel holds none and no parse runs.
    let parsed = |cx: &TestAppContext| panel.read_with(cx, |p, _| p.parsed_key());
    let edit = |cx: &mut TestAppContext| {
        view.update(cx, |e, cx| e.insert_at(0, "## Unread\n", cx));
        draw(win, cx);
        cx.run_until_parked();
    };
    panel.update(cx, |p, cx| p.set_tab(crate::panel::PanelTab::Tags, cx));
    edit(cx);
    assert_eq!(parsed(cx), None);
    panel.update(cx, |p, cx| p.set_tab(crate::panel::PanelTab::Outline, cx));
    draw(win, cx);
    assert_eq!(parsed(cx).unwrap().1, stamp + 1);
    dispatch(win, crate::actions::ToggleRightPanel, cx);
    assert!(!panel_open(win, cx));
    edit(cx);
    assert_eq!(parsed(cx), None);
}

#[gpui_kit::test]
fn escape_closes_a_floating_right_panel_and_returns_the_keyboard(cx: &mut TestAppContext) {
    let (win, ws) = window_at(700.0, cx);
    dispatch(win, crate::actions::FocusRightPanel, cx);
    assert!(panel_open(win, cx));
    assert!(!editor_focused(win, &ws, cx));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!panel_open(win, cx));
    assert!(editor_focused(win, &ws, cx));
}

#[gpui_kit::test]
fn escape_closes_a_floating_right_panel_with_no_open_note(cx: &mut TestAppContext) {
    let (win, ws) = window_at(700.0, cx);
    close_every_tab(win, &ws, cx);
    dispatch(win, crate::actions::FocusRightPanel, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!panel_open(win, cx));
    assert!(shell_focused(win, cx));
}

#[gpui_kit::test]
fn escape_leaves_a_docked_right_panel_open(cx: &mut TestAppContext) {
    let (win, _) = window_at(1280.0, cx);
    dispatch(win, crate::actions::FocusRightPanel, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(panel_open(win, cx));
}

#[gpui_kit::test]
fn escape_closes_the_sidebar_overlay_and_returns_the_keyboard(cx: &mut TestAppContext) {
    let (win, ws) = window_at(800.0, cx);
    dispatch(win, crate::actions::FocusSidebar, cx);
    assert!(overlay(win, cx));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!overlay(win, cx));
    assert!(editor_focused(win, &ws, cx));
}

#[gpui_kit::test]
fn right_panel_events_reach_the_sidebar_and_the_workspace(cx: &mut TestAppContext) {
    let (win, ws) = window_at(1280.0, cx);
    let panel = right_panel(win, cx);
    let sidebar = sidebar_of(win, cx);
    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = asked.clone();
    let call: crate::finder::EngineCall = Rc::new(move |op| {
        log.borrow_mut().push(format!("{op:?}"));
        Box::pin(async { Ok(serde_json::json!([])) })
    });
    win.update(cx, |_, window, cx| {
        sidebar.update(cx, |s, cx| s.use_search_call(call, window, cx));
    })
    .unwrap();

    hide_sidebar(win, &ws, cx);
    panel.update(cx, |_, cx| {
        cx.emit(RightPanelEvent::SearchTag("rust".into()))
    });
    draw(win, cx);
    assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
    assert_eq!(
        sidebar.read_with(cx, |s, cx| s.search_query(cx)).as_deref(),
        Some("tag:rust")
    );
    assert_eq!(asked.borrow().len(), 1, "one search for the tag");

    panel.update(cx, |_, cx| cx.emit(RightPanelEvent::JumpToLine(2)));
    draw(win, cx);
    let ed = ws.read_with(cx, |w, _| w.focused_editor()).unwrap();
    assert_eq!(
        ed.read_with(cx, |e, _| e.selection_range().unwrap().start),
        C.find("gamma").unwrap()
    );
    assert!(
        editor_focused(win, &ws, cx),
        "the jump gives the note the keyboard"
    );

    panel.update(cx, |_, cx| cx.emit(RightPanelEvent::OpenLink("B".into())));
    draw(win, cx);
    assert_eq!(
        ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("B.md")
    );
}

#[test]
fn a_second_quit_goes_ahead_only_for_the_drafts_it_warned_about() {
    let w = vec![draft(1, 10).id, draft(2, 20).id];
    assert!(!warned_of(&[draft(1, 10)], None), "no warning yet");
    assert!(warned_of(&[draft(1, 10)], Some(&w)));
    assert!(warned_of(&[], Some(&w)));
    assert!(
        !warned_of(&[draft(3, 30)], Some(&w)),
        "another editor's draft"
    );
    assert!(
        !warned_of(&[draft(1, 11)], Some(&w)),
        "the same editor typed since"
    );
}

fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

fn screen(uuid: Option<&str>, id: u64, bounds: Bounds<Pixels>) -> Screen {
    Screen {
        uuid: uuid.map(String::from),
        id,
        bounds,
    }
}

/// Saved state in a fresh data folder with real vault folders `one` and `two`.
fn saved_with(windows: &[(&str, [f32; 4])]) -> (tempfile::TempDir, Saved, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut saved = Saved::load_from(dir.path().join("data"));
    let [one, two] = ["one", "two"].map(|n| {
        std::fs::create_dir(dir.path().join(n)).unwrap();
        vault::folder_key(&dir.path().join(n).to_string_lossy())
    });
    saved.app.recent = vec![two.clone(), one.clone()];
    for (name, bounds) in windows {
        let vault = match *name {
            "one" => one.clone(),
            "two" => two.clone(),
            gone => gone.to_string(),
        };
        let mut layout = Layout::default();
        layout.open("A.md");
        saved.app.windows.push(SavedWindow {
            vault,
            bounds: *bounds,
            layout,
            sidebar_hidden: true,
            display: None,
        });
    }
    (dir, saved, one, two)
}

#[test]
fn a_start_restores_the_saved_windows_whose_folders_still_exist() {
    let display = [screen(None, 1, b(0., 0., 1440., 900.))];
    let fresh = b(80., 40., 1280., 820.);
    let (_dir, saved, one, two) = saved_with(&[
        ("one", [100., 50., 900., 700.]),
        ("/no/such/vault", [0., 0., 900., 700.]),
        ("two", [1300., 850., 3000., 200.]),
    ]);
    let plan = plan_start(None, &saved, &display, fresh);
    assert_eq!(plan.len(), 2, "the window on a gone folder stays closed");
    assert_eq!(plan[0].vault.as_deref(), Some(&*one));
    assert_eq!(plan[0].bounds, b(100., 50., 900., 700.));
    let (layout, hidden) = plan[0].restore.clone().unwrap();
    assert_eq!(layout.paths(), ["A.md"]);
    assert!(hidden);
    assert_eq!(plan[1].vault.as_deref(), Some(&*two));
    assert_eq!(
        plan[1].bounds,
        b(0., 500., 1440., 400.),
        "cut to the display and moved onto it"
    );
    // A folder named on the command line opens alone, as before.
    let asked = plan_start(Some(one.clone()), &saved, &display, fresh);
    assert_eq!(
        asked,
        [Opening {
            vault: Some(one),
            bounds: fresh,
            display: None,
            restore: None
        }]
    );
}

#[test]
fn a_saved_window_opens_on_its_own_display_when_it_is_there() {
    let fresh = b(80., 40., 1280., 820.);
    let (_dir, mut saved, ..) = saved_with(&[
        ("one", [100., 50., 2000., 700.]),
        ("two", [100., 50., 2000., 700.]),
    ]);
    saved.app.windows[0].display = Some("side".into());
    saved.app.windows[1].display = Some("gone".into());
    let screens = [
        screen(Some("main"), 1, b(0., 0., 1440., 900.)),
        screen(Some("side"), 2, b(0., 0., 2560., 1440.)),
    ];
    let plan = plan_start(None, &saved, &screens, fresh);
    assert_eq!(plan[0].display, Some(2));
    assert_eq!(
        plan[0].bounds,
        b(100., 50., 2000., 700.),
        "fits the side display"
    );
    assert_eq!(plan[1].display, None, "a gone display gives the main one");
    assert_eq!(plan[1].bounds, b(0., 50., 1440., 700.));
}

#[test]
fn a_start_plan_with_nothing_saved_names_the_newest_vault_once() {
    let display = [screen(None, 1, b(0., 0., 1440., 900.))];
    let fresh = b(80., 40., 1280., 820.);
    let (_dir, saved, _one, two) = saved_with(&[]);
    let plan = plan_start(None, &saved, &display, fresh);
    assert_eq!(
        plan,
        [Opening {
            vault: Some(two.clone()),
            bounds: fresh,
            display: None,
            restore: None
        }]
    );
}

#[gpui_kit::test]
fn the_session_saves_each_open_window_and_a_restore_shows_it(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (wa, a) = window(cx);
    let (_wb, b) = window(cx);
    a.update(cx, |w, cx| w.open_note("A.md", cx));
    b.update(cx, |w, cx| {
        w.open_note("B.md", cx);
        w.set_sidebar_hidden(true, cx);
    });
    cx.update(|cx| save_session(None, cx));
    let windows = cx.update(|cx| cx.global::<Saved>().app.windows.clone());
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].layout.paths(), ["A.md"]);
    assert_eq!(windows[1].layout.paths(), ["A.md", "B.md"]);
    assert!(windows[1].sidebar_hidden);
    assert!(
        windows[0].display.is_some(),
        "the display goes in the session"
    );
    let shell_a = wa.update(cx, |_, _, cx| cx.entity_id()).unwrap();
    cx.update(|cx| save_session(Some(shell_a), cx));
    let windows = cx.update(|cx| cx.global::<Saved>().app.windows.clone());
    assert_eq!(windows.len(), 1, "a closed window leaves the session");
    // A restore shows the saved panes and sidebar in a window.
    let saved = windows[0].clone();
    wa.update(cx, |s, _, cx| {
        s.restore(saved.layout, saved.sidebar_hidden, cx)
    })
    .unwrap();
    let paths = a.read_with(cx, |w, _| w.layout().paths().join(","));
    assert_eq!(paths, "A.md,B.md");
    assert!(a.read_with(cx, |w, _| w.sidebar_hidden()));
}

#[gpui_kit::test]
fn the_planned_windows_open_in_order_with_their_panes(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let mut two = Layout::default();
    two.open("B.md");
    let at = b(0., 0., 900., 700.);
    let plan = vec![
        Opening {
            vault: Some(crate::workspace::windows::VAULT.into()),
            bounds: at,
            display: None,
            restore: None,
        },
        Opening {
            vault: Some(crate::workspace::windows::VAULT.into()),
            bounds: at,
            display: None,
            restore: Some((two, true)),
        },
    ];
    let before = cx.update(|cx| cx.windows().len());
    let task = cx.update(|cx| open_planned(plan, cx));
    cx.run_until_parked();
    drop(task);
    let shells: Vec<Entity<Shell>> = cx.update(|cx| {
        cx.global::<Shells>()
            .0
            .iter()
            .filter_map(WeakEntity::upgrade)
            .collect()
    });
    assert_eq!(cx.update(|cx| cx.windows().len()), before + 2);
    let ws = |s: &Entity<Shell>, cx: &mut TestAppContext| {
        s.read_with(cx, |s, _| s.workspace().cloned()).unwrap()
    };
    let second = ws(&shells[1], cx);
    let paths = second.read_with(cx, |w, _| w.layout().paths().join(","));
    assert_eq!(paths, "B.md", "the saved panes, not the vault's first note");
    assert!(second.read_with(cx, |w, _| w.sidebar_hidden()));
    assert!(
        ws(&shells[0], cx).read_with(cx, |w, cx| w.is_main(cx)),
        "the first is the main one"
    );
}

#[gpui_kit::test]
fn a_closed_window_leaves_the_session_but_the_last_one_stays(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (wa, _a) = window(cx);
    let (wb, _b) = window(cx);
    let saved = |cx: &mut TestAppContext| cx.update(|cx| cx.global::<Saved>().app.windows.len());
    cx.update(|cx| save_session(None, cx));
    assert_eq!(saved(cx), 2);
    let close = |w: WindowHandle<Shell>, cx: &mut TestAppContext| {
        assert!(VisualTestContext::from_window(w.into(), cx).simulate_close());
        // The test window only asks; the app removes a window that may close.
        w.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
    };
    close(wa, cx);
    assert_eq!(saved(cx), 1, "the closed window goes");
    // A window on no vault does not count as another window.
    let empty = cx.add_window(|window, cx| Shell::new(None, None, window, cx));
    close(wb, cx);
    assert_eq!(
        saved(cx),
        1,
        "the last vault window stays for the next start"
    );
    cx.update(|cx| save_session(None, cx));
    assert_eq!(
        saved(cx),
        1,
        "a quit with no vault window keeps the session"
    );
    close(empty, cx);
    assert_eq!(saved(cx), 1, "a window on no vault keeps the session");
}

#[gpui_kit::test]
fn the_running_app_saves_its_windows_now_and_then(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (_w, ws) = window(cx);
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    let _keep = cx.update(keep_session);
    let paths = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.global::<Saved>()
                .app
                .windows
                .iter()
                .map(|w| w.layout.paths().join(","))
                .collect::<Vec<_>>()
        })
    };
    assert!(paths(cx).is_empty());
    cx.executor().advance_clock(SESSION_EVERY);
    cx.run_until_parked();
    assert_eq!(paths(cx), ["A.md"]);
    ws.update(cx, |w, cx| w.open_note("B.md", cx));
    cx.executor().advance_clock(SESSION_EVERY);
    cx.run_until_parked();
    assert_eq!(paths(cx), ["A.md,B.md"], "a change saves at the next tick");
}

#[gpui_kit::test]
fn only_a_run_that_is_not_scripted_saves_its_windows_now_and_then(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let opening = || Opening {
        vault: Some(crate::workspace::windows::VAULT.into()),
        bounds: b(0., 0., 900., 700.),
        display: None,
        restore: None,
    };
    let saved = |cx: &mut TestAppContext| cx.update(|cx| cx.global::<Saved>().app.windows.len());
    cx.update(|cx| cx.set_global(Scripted::Clear));
    let _first = cx.update(|cx| open_planned(vec![opening()], cx));
    cx.run_until_parked();
    cx.executor().advance_clock(SESSION_EVERY);
    cx.run_until_parked();
    assert_eq!(saved(cx), 0, "a scripted run keeps the user's session");
    cx.update(|cx| save_session(None, cx));
    assert_eq!(saved(cx), 0, "also at its quit");
    cx.update(|cx| cx.remove_global::<Scripted>());
    let _second = cx.update(|cx| open_planned(vec![opening()], cx));
    cx.run_until_parked();
    cx.executor().advance_clock(SESSION_EVERY);
    cx.run_until_parked();
    assert_eq!(saved(cx), 2);
}

#[gpui_kit::test]
fn a_window_that_did_not_open_is_named_in_the_first_one(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (w, ws) = window(cx);
    let shell = w.update(cx, |_, _, cx| cx.entity()).unwrap();
    let notice = |cx: &mut TestAppContext| ws.read_with(cx, |w, cx| w.notice(cx).map(|n| n.0));
    cx.update(|cx| tell_failed(&shell, 0, cx));
    assert_eq!(notice(cx), None);
    cx.update(|cx| tell_failed(&shell, 2, cx));
    assert_eq!(
        notice(cx).as_deref(),
        Some("2 windows of the last session did not open.")
    );
}

fn conflicting_pdf(hold: bool, cx: &mut TestAppContext) -> crate::workspace::wiring_tests::Dir {
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, highlight};
    let side = rnote_pdf::sidecar_path("doc.pdf");
    let before = rnote_pdf::serialize_highlights(&[highlight("hl-1", 1, "first")]);
    let d = dir_vault(&[(&side, &before)], cx);
    std::fs::write(d.root.join(side), r#"{"highlights":[]}"#).unwrap();
    if hold {
        std::fs::write(d.root.join("hold-conflict"), "").unwrap();
    }
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = d.ws.read_with(cx, |w, _| w.active_pdf().unwrap());
    view.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
    assert!(d.ws.read_with(cx, |w, cx| w.saving(cx)));
    d
}

#[gpui_kit::test]
fn a_pdf_conflict_stops_only_the_current_close_or_quit(cx: &mut TestAppContext) {
    for (quitting, switch) in [(false, false), (true, false), (false, true), (true, true)] {
        let d = conflicting_pdf(switch, cx);
        if quitting {
            cx.update(quit);
        } else {
            assert!(!VisualTestContext::from_window(d.w.into(), cx).simulate_close());
        }
        if switch {
            cx.run_until_parked();
            std::fs::remove_file(d.root.join("hold-conflict")).unwrap();
        }
        crate::workspace::wiring_tests::wait(&d, cx, "the refused save", |cx| {
            !d.ws.read_with(cx, |w, cx| w.saving(cx))
        });
        if switch {
            let other = crate::test_dir().to_string_lossy().into_owned();
            let vault = cx.new(|cx| crate::vault::Vault::bare(other.clone(), cx));
            cx.update(|cx| crate::vault::share(&vault, cx));
            d.w.update(cx, |s, window, cx| {
                assert!(s.was_refused(cx));
                s.open_vault(other, None, window, cx);
                assert!(s.was_refused(cx));
                assert!(
                    s.workspace()
                        .unwrap()
                        .read(cx)
                        .notice(cx)
                        .unwrap()
                        .0
                        .contains("not saved")
                );
            })
            .unwrap();
        }
        cx.executor().advance_clock(SAVE_POLL);
        cx.run_until_parked();
        d.w.read_with(cx, |s, cx| {
            assert!(!s.close.busy);
            assert!(!cx.try_global::<QuitAttempt>().is_some_and(|q| q.0.busy));
            assert!(d.ws.read(cx).notice(cx).unwrap().0.contains("not saved"));
        })
        .unwrap();
        assert!(VisualTestContext::from_window(d.w.into(), cx).simulate_close());
    }
}

#[gpui_kit::test]
fn a_pdf_conflict_after_a_switch_reaches_the_open_window(cx: &mut TestAppContext) {
    let d = conflicting_pdf(false, cx);
    let other = crate::test_dir().to_string_lossy().into_owned();
    let vault = cx.new(|cx| crate::vault::Vault::bare(other.clone(), cx));
    cx.update(|cx| crate::vault::share(&vault, cx));
    d.w.update(cx, |s, window, cx| s.open_vault(other, None, window, cx))
        .unwrap();
    crate::workspace::wiring_tests::wait(&d, cx, "the old vault", |cx| {
        d.w.read_with(cx, |s, _| s.closing.is_empty()).unwrap()
    });
    d.w.read_with(cx, |s, cx| {
        let message = s.workspace().unwrap().read(cx).notice(cx).unwrap().0;
        assert!(
            message.contains("doc.pdf") && message.contains("not saved"),
            "{message}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_close_that_waits_on_an_edit_keeps_the_session(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (_wa, _a) = window(cx);
    let (wb, b) = window(cx);
    crate::workspace::windows::draw(wb, cx);
    crate::workspace::windows::type_in(&b, "x", cx);
    cx.update(|cx| save_session(None, cx));
    assert!(!VisualTestContext::from_window(wb.into(), cx).simulate_close());
    assert_eq!(
        cx.update(|cx| cx.global::<Saved>().app.windows.len()),
        2,
        "a close that may yet be cancelled saves nothing"
    );
}

#[gpui_kit::test]
fn cmd_1_2_3_switches_tabs_across_tasks_and_notes_without_losing_focus(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    cx.update(crate::actions::bind_keys);
    ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note(crate::tasks_view::TasksKind::Today.path(), cx);
        w.open_note("B.md", cx);
        w.select_tab(1, cx);
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("A.md")
    );

    vcx.simulate_keystrokes("secondary-2");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some(crate::tasks_view::TasksKind::Today.path())
    );

    vcx.simulate_keystrokes("secondary-3");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("B.md"),
        "secondary-3 must still work after switching onto a Tasks tab"
    );

    vcx.simulate_keystrokes("secondary-1");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("A.md"),
        "secondary-1 must switch back to tab 1"
    );
}

#[test]
fn vault_monogram_formats_multi_word_and_single_word_names() {
    assert_eq!(vault_monogram(std::path::Path::new("rnote-ext-demo")), "RE");
    assert_eq!(vault_monogram(std::path::Path::new("notes")), "NO");
    assert_eq!(vault_monogram(std::path::Path::new("")), "V");
}

#[gpui_kit::test]
fn vault_rail_auto_shows_with_two_vaults_and_toggles_via_action(cx: &mut TestAppContext) {
    let (win, _ws) = window_at(1280.0, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    assert!(
        vcx.debug_bounds("vault-rail").is_none(),
        "hidden with 1 vault"
    );

    vcx.update(|window, cx| {
        cx.global_mut::<Saved>().app.recent = vec!["/vault".into(), "/tmp/rnote-ext-demo".into()];
        window.draw(cx).clear(cx);
    });
    assert!(
        vcx.debug_bounds("vault-rail").is_some(),
        "visible with 2 vaults"
    );

    vcx.dispatch_action(crate::actions::ToggleVaultRail);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("vault-rail").is_none(),
        "ToggleVaultRail hides it"
    );

    vcx.dispatch_action(crate::actions::ToggleVaultRail);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("vault-rail").is_some(),
        "ToggleVaultRail shows it again"
    );
}

#[gpui_kit::test]
fn a_vault_closes_from_the_rail_and_the_next_one_shows(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "x")], cx);
    std::fs::write(d.root.join("A.md"), "x").unwrap();
    let first = d.root.to_string_lossy().into_owned();
    let folder = || {
        let dir = crate::test_dir().canonicalize().unwrap();
        dir.to_string_lossy().into_owned()
    };
    let (second, third) = (folder(), folder());
    cx.update(|cx| {
        cx.global_mut::<Saved>().app.recent = vec![first.clone(), second.clone(), third.clone()];
    });
    let recent = |cx: &mut TestAppContext| cx.read(|cx| cx.global::<Saved>().app.recent.clone());
    let shown = |cx: &mut TestAppContext| {
        let root = d.w.read_with(cx, |shell, cx| shell.vault_root(cx)).unwrap();
        root.map(|root| root.to_string_lossy().into_owned())
    };
    let close = |item: &'static str, cx: &mut TestAppContext| {
        draw(d.w, cx);
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        let at = vcx.debug_bounds(item).unwrap().center();
        vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        draw(d.w, cx);
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        let at = vcx.debug_bounds("menu-Close Vault").unwrap().center();
        vcx.simulate_click(at, Modifiers::none());
        draw(d.w, cx);
        draw(d.w, cx);
    };
    close("vault-rail-item-1", cx);
    assert_eq!(recent(cx), [first.clone(), third.clone()]);
    assert_eq!(shown(cx), Some(first.clone()), "the open one stays");
    close("vault-rail-item-0", cx);
    assert_eq!(shown(cx), Some(third.clone()));
    assert_eq!(recent(cx), [third]);
    assert!(d.root.join("A.md").exists(), "no file goes");
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    assert!(vcx.debug_bounds("vault-rail").is_none());
    vcx.dispatch_action(crate::actions::CloseVault);
    draw(d.w, cx);
    assert_eq!((shown(cx), recent(cx).len()), (None, 0), "the start page");
}

#[gpui_kit::test]
fn a_click_on_a_vault_in_the_rail_does_not_move_it(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "x")], cx);
    let first = d.root.to_string_lossy().into_owned();
    let second = crate::test_dir().canonicalize().unwrap();
    let second = second.to_string_lossy().into_owned();
    cx.update(|cx| {
        cx.global_mut::<Saved>().app.recent = vec![first.clone(), second.clone()];
    });
    for (item, open) in [
        ("vault-rail-item-1", &second),
        ("vault-rail-item-0", &first),
    ] {
        draw(d.w, cx);
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        let at = vcx.debug_bounds(item).unwrap().center();
        vcx.simulate_click(at, Modifiers::none());
        draw(d.w, cx);
        let (shown, rail) =
            d.w.read_with(cx, |s, cx| (s.vault_root(cx), s.rail_vaults(cx)))
                .unwrap();
        assert_eq!(shown, Some(PathBuf::from(open)));
        assert_eq!(rail, [&first, &second].map(PathBuf::from));
        let recent = cx.read(|cx| cx.global::<Saved>().app.recent.clone());
        assert_eq!(&recent[0], open);
    }
}

#[gpui_kit::test]
fn after_a_close_the_vault_used_last_shows(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "x")], cx);
    let [open, last, top] = [d.root.clone(), crate::test_dir(), crate::test_dir()]
        .map(|dir| dir.canonicalize().unwrap().to_string_lossy().into_owned());
    cx.update(|cx| {
        let app = &mut cx.global_mut::<Saved>().app;
        app.recent = vec![open.clone(), last.clone(), top.clone()];
        app.rail = vec![top, last.clone(), open.clone()];
    });
    d.w.update(cx, |s, window, cx| s.close_vault(open, window, cx))
        .unwrap();
    draw(d.w, cx);
    let shown = d.w.read_with(cx, |s, cx| s.vault_root(cx)).unwrap();
    assert_eq!(shown, Some(PathBuf::from(last)));
}

#[gpui_kit::test]
fn a_vault_with_an_edit_that_cannot_save_stays_open(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "x")], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    crate::workspace::windows::type_in(&d.ws, "typed", cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.dispatch_action(crate::actions::CloseVault);
    for _ in 0..=SAVE_POLLS {
        cx.executor().advance_clock(SAVE_POLL);
    }
    draw(d.w, cx);
    let open = d.w.read_with(cx, |shell, cx| shell.vault_root(cx)).unwrap();
    assert_eq!(open, Some(d.root.clone()));
    let (said, _) = d.ws.read_with(cx, |w, cx| w.notice(cx)).unwrap();
    assert!(said.ends_with("The vault stays open."), "{said}");

    // The edit it keeps does not hold the next vault.
    let next = crate::test_dir().canonicalize().unwrap();
    let path = next.to_string_lossy().into_owned();
    d.w.update(cx, |shell, window, cx| {
        shell.open_vault(path.clone(), None, window, cx);
        shell.close_vault(path.clone(), window, cx);
    })
    .unwrap();
    draw(d.w, cx);
    let open = d.w.read_with(cx, |shell, cx| shell.vault_root(cx)).unwrap();
    assert_eq!(open, Some(d.root.clone()));
    let recent = cx.read(|cx| cx.global::<Saved>().app.recent.clone());
    assert!(!recent.contains(&path), "{recent:?}");
}

#[gpui_kit::test]
fn a_vault_closes_in_all_windows(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "x")], cx);
    let first = d.root.to_string_lossy().into_owned();
    let (other, _) = crate::workspace::windows::window_at(&first, cx);
    let next = crate::test_dir().canonicalize().unwrap();
    cx.update(|cx| {
        let next = next.to_string_lossy().into_owned();
        cx.global_mut::<Saved>().app.recent = vec![first.clone(), next];
    });
    d.w.update(cx, |shell, window, cx| shell.close_vault(first, window, cx))
        .unwrap();
    draw(d.w, cx);
    for w in [d.w, other] {
        let open = w.read_with(cx, |shell, cx| shell.vault_root(cx)).unwrap();
        assert_eq!(open, Some(next.clone()));
    }
    let recent = cx.read(|cx| cx.global::<Saved>().app.recent.clone());
    assert_eq!(recent, [next.to_string_lossy()]);
}

#[gpui_kit::test]
fn the_settings_close_the_menu_of_a_vault(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "x")], cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.dispatch_action(crate::actions::ToggleVaultRail);
    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let before = vcx.update(|window, cx| window.focused(cx));
    let at = vcx.debug_bounds("vault-rail-item-0").unwrap().center();
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    draw(d.w, cx);
    for has_settings in [true, false] {
        d.w.update(cx, |shell, window, cx| shell.toggle_settings(window, cx))
            .unwrap();
        draw(d.w, cx);
        let state = |s: &Shell, _: &App| (s.settings().is_some(), s.menu.is_none());
        assert_eq!(d.w.read_with(cx, state).unwrap(), (has_settings, true));
    }
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    assert_eq!(vcx.update(|window, cx| window.focused(cx)), before);
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    d.w.update(cx, |shell, window, cx| {
        assert!(shell.menu.is_some());
        shell.on_open_recent(&OpenRecent(9), window, cx);
        assert!(shell.menu.is_none());
    })
    .unwrap();
}

#[test]
fn macos_leaves_the_clicks_in_the_header_to_rnote() {
    assert!(window_options(Bounds::default(), None, false).app_owns_titlebar_drag);
}
