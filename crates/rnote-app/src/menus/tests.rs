use gpui_kit::{Action, OwnedMenu, OwnedMenuItem, TestAppContext, WindowHandle};
use rnote_client::script::CommandKeys;
use rnote_client::script::theme::SkinPart;

use super::*;
use crate::actions::*;
use crate::shell::Shell;
use crate::workspace::windows::{draw, setup, type_in, window};
use crate::workspace::{Walk, Workspace};

fn titles(items: &[OwnedMenuItem]) -> String {
    let title = |item: &OwnedMenuItem| match item {
        OwnedMenuItem::Separator => "-".to_string(),
        OwnedMenuItem::Submenu(menu) => format!("{} >", menu.name),
        OwnedMenuItem::Action { name, .. } => name.to_string(),
        OwnedMenuItem::SystemMenu(menu) => menu.name.to_string(),
    };
    items.iter().map(title).collect::<Vec<_>>().join("|")
}

fn menus(cx: &TestAppContext) -> Vec<OwnedMenu> {
    cx.read(|cx| cx.get_menus()).expect("a menu bar")
}

fn titles_of(name: &str, cx: &TestAppContext) -> String {
    let menus = menus(cx);
    titles(&menus.iter().find(|menu| menu.name == name).unwrap().items)
}

fn sub(menu: &str, name: &str, cx: &TestAppContext) -> String {
    let menus = menus(cx);
    let menu = menus.iter().find(|m| m.name == menu).unwrap();
    let items = menu.items.iter().find_map(|item| match item {
        OwnedMenuItem::Submenu(sub) if sub.name == name => Some(titles(&sub.items)),
        _ => None,
    });
    items.expect("the submenu")
}

fn actions(items: &[OwnedMenuItem], out: &mut Vec<(String, Box<dyn Action>)>) {
    for item in items {
        match item {
            OwnedMenuItem::Action { name, action, .. } => {
                out.push((name.clone(), action.boxed_clone()));
            }
            OwnedMenuItem::Submenu(menu) => actions(&menu.items, out),
            _ => {}
        }
    }
}

fn app(cx: &mut TestAppContext) -> (WindowHandle<Shell>, gpui_kit::Entity<Workspace>) {
    let vault = setup(cx);
    cx.update(|cx| {
        bind_keys(cx);
        crate::shell::on_actions(cx);
    });
    vault.update(cx, |v, _| {
        let files = ["A.md", "B.md", "Templates/Trip.md"];
        v.files = std::sync::Arc::new(files.iter().collect());
        v.config.templates_dir = "templates".into();
        v.config.lock_after_ms = Some(60_000);
    });
    let (win, ws) = window(cx);
    win.update(cx, |_, window, _| window.activate_window())
        .unwrap();
    for note in ["A.md", "B.md", "A.md"] {
        ws.update(cx, |w, cx| w.open_note(note, cx));
        draw(win, cx);
    }
    (win, ws)
}

/// Gives the vault of `app` a skin with high rows.
fn use_skin(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let values = crate::dress::tests::skin(&[("file", serde_json::json!({ "height": 50 }))]);
        let run = crate::theme::next_run(cx);
        crate::theme::set_theme(cx, "/vault".into(), run, values);
    });
}

#[gpui_kit::test]
fn the_skin_turns_off_and_on_and_is_gray_without_one(cx: &mut TestAppContext) {
    let (win, _) = app(cx);
    let runs = |cx: &mut TestAppContext| {
        win.update(cx, |_, window, cx| {
            window.is_action_available(&ToggleSkin, cx)
        })
        .unwrap()
    };
    let is_off = |cx: &TestAppContext| titles_of("View", cx).contains("|Turn On Skin|");
    let height = |cx: &mut TestAppContext| {
        cx.update(|cx| crate::dress::Dress::new(SkinPart::File, cx).height(28.0))
    };
    assert!(!runs(cx));
    use_skin(cx);
    draw(win, cx);
    assert_eq!((runs(cx), is_off(cx), height(cx)), (true, false, 50.0));
    for (off, high) in [(true, 28.0), (false, 50.0)] {
        win.update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(ToggleSkin), cx);
        })
        .unwrap();
        cx.run_until_parked();
        draw(win, cx);
        assert_eq!((runs(cx), is_off(cx), height(cx)), (true, off, high));
    }
}

#[gpui_kit::test]
fn a_skin_that_loads_while_it_is_off_can_turn_on(cx: &mut TestAppContext) {
    let (win, ws) = app(cx);
    cx.update(|cx| crate::theme::turn_skin(true, cx));
    draw(win, cx);
    use_skin(cx);
    ws.update(cx, |_, cx| cx.emit(crate::workspace::WorkspaceEvent::Theme));
    cx.run_until_parked();
    draw(win, cx);
    assert!(titles_of("View", cx).contains("|Turn On Skin|"));
    let runs = win.update(cx, |_, window, cx| {
        window.is_action_available(&ToggleSkin, cx)
    });
    assert!(runs.unwrap());
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn the_menu_bar_is_the_one_of_the_drawing(cx: &mut TestAppContext) {
    app(cx);
    let names: Vec<_> = menus(cx).iter().map(|m| m.name.to_string()).collect();
    assert_eq!(
        names,
        ["rnote", "File", "Edit", "Format", "View", "Window", "Help"]
    );
    for (menu, want) in [
        (
            "rnote",
            "About rnote|Check for Updates...|-|Settings...|Open Configuration|-|Services >|-|Hide rnote|Hide Others|Show All|-|Quit rnote",
        ),
        (
            "File",
            "New Note|New Secret Note|New Board|New from Template >|Today's Note|-|New Window|Open Vault...|Open Recent Vault >|Close Vault|-|Close Tab|Close Window|-|Rename...|Move To...|Show in Finder|Pages and PDF...|-|Move to Trash...",
        ),
        (
            "Edit",
            "Undo|Redo|-|Cut|Copy|Paste|Paste as Plain Text|Select All|-|Find in Note...|Find in All Notes...",
        ),
        (
            "Format",
            "Bold|Italic|Strikethrough|Highlight|Code|Link...|-|Heading >|List >|Move to Its Own Note...|Bring Back Into This Note|Task|Quote|-|Insert Table|Insert Block >|Make Part Secret",
        ),
        (
            "View",
            "Hide Sidebar|Show Right Panel|Show Markdown Source|-|Commands...|Graph|Tasks|Note History|-|Back|Forward|-|Split Right|Split Down|-|Bigger Text|Smaller Text|Actual Size|Turn Off Skin|-|Lock Secret Notes|Enter Full Screen",
        ),
        (
            "Window",
            "Minimize|Zoom|-|Next Tab|Previous Tab|-|Bring All to Front",
        ),
        (
            "Help",
            "rnote Help|Keyboard Shortcuts|What's New|-|Report a Problem...",
        ),
    ] {
        assert_eq!(titles_of(menu, cx), want);
    }
}

#[gpui_kit::test]
fn each_item_has_something_that_runs_it(cx: &mut TestAppContext) {
    let (win, ws) = app(cx);
    ws.update(cx, |w, cx| w.walk(Walk::Back, cx));
    draw(win, cx);
    // Two undo steps, one of them undone, so both ways are open.
    for text in ["x", "y"] {
        type_in(&ws, text, cx);
        win.update(cx, |_, window, cx| {
            ws.update(cx, |w, cx| w.focus_active_editor(window, cx))
        })
        .unwrap();
        draw(win, cx);
        cx.simulate_keystrokes(win.into(), "left");
    }
    cx.simulate_keystrokes(win.into(), "secondary-z secondary-a");
    draw(win, cx);
    use_skin(cx);
    draw(win, cx);
    let mut all = Vec::new();
    for menu in menus(cx) {
        actions(&menu.items, &mut all);
    }
    assert!(all.len() > 60);
    for (name, action) in all {
        // `lock_command_works_after_the_last_secret_tab_closes` has the state for this one.
        if action.partial_eq(&LockSecretNotes) {
            continue;
        }
        let runs = win.update(cx, |_, window, cx| window.is_action_available(&*action, cx));
        assert!(runs.unwrap(), "nothing runs {name}");
    }
}

#[gpui_kit::test]
fn the_lists_follow_the_vault_and_the_saved_state(cx: &mut TestAppContext) {
    let (win, ws) = app(cx);
    assert_eq!(sub("File", "New from Template", cx), "Trip");
    assert_eq!(sub("File", "Open Recent Vault", cx), "vault");
    let vault = ws.read_with(cx, |w, _| w.vault().clone());
    vault.update(cx, |v, cx| {
        v.files = std::sync::Arc::new(["A.md"].iter().collect());
        v.tree_rev += 1;
        cx.notify();
    });
    draw(win, cx);
    assert_eq!(sub("File", "New from Template", cx), "No Templates");
    let mut all = Vec::new();
    actions(&menus(cx)[1].items, &mut all);
    let none = all.iter().find(|(name, _)| name == "No Templates").unwrap();
    let runs = win.update(cx, |_, window, cx| window.is_action_available(&*none.1, cx));
    assert!(!runs.unwrap(), "the item is gray");
}

#[gpui_kit::test]
fn a_closed_vault_leaves_the_menu(cx: &mut TestAppContext) {
    let (win, _) = app(cx);
    let other = "/nowhere/other".to_string();
    cx.update(|cx| {
        let saved = cx.global_mut::<crate::state::Saved>();
        saved.app.recent.push(other.clone());
    });
    win.update(cx, |shell, window, cx| {
        shell.toggle_sidebar(window, cx);
    })
    .unwrap();
    draw(win, cx);
    assert_eq!(sub("File", "Open Recent Vault", cx), "vault|other");
    win.update(cx, |shell, window, cx| shell.close_vault(other, window, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(sub("File", "Open Recent Vault", cx), "vault");
}

#[gpui_kit::test]
fn the_menu_bar_is_made_again_only_when_it_changes(cx: &mut TestAppContext) {
    let (win, ws) = app(cx);
    let before = cx.read(built);
    win.update(cx, |_, window, cx| {
        ws.update(cx, |w, cx| w.focus_active_editor(window, cx))
    })
    .unwrap();
    draw(win, cx);
    cx.simulate_keystrokes(win.into(), "a b backspace secondary-z");
    draw(win, cx);
    assert_eq!(cx.read(built), before, "keys and frames make no menu");
    cx.simulate_keystrokes(win.into(), "secondary-shift-s");
    draw(win, cx);
    assert_eq!(cx.read(built), before + 1);
    assert!(titles_of("View", cx).starts_with("Show Sidebar|Show Right Panel"));
    cx.simulate_keystrokes(win.into(), "secondary-alt-\\ secondary-shift-e");
    draw(win, cx);
    assert!(
        titles_of("View", cx).starts_with("Show Sidebar|Hide Right Panel|Hide Markdown Source")
    );
}

fn key(key: &str, command: &str) -> CommandKeys {
    CommandKeys {
        command: command.into(),
        keys: vec![key.into()],
    }
}

/// The key gpui shows beside the item of `action`: the first one in the keymap.
fn shown_key(action: &dyn Action, cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| {
        let map = cx.key_bindings();
        let map = map.borrow();
        let first = map.bindings_for_action(action).next()?;
        let key = first.keystrokes()[0].unparse(cx.platform_info().os);
        Some(key.replace("ctrl", "cmd"))
    })
}

#[gpui_kit::test]
fn the_keys_of_the_config_show_in_the_menu(cx: &mut TestAppContext) {
    let (win, ws) = app(cx);
    let before = cx.read(built);
    let keys = [
        key("cmd-shift-j", "new-note"),
        key("cmd-b", "toggle-sidebar"),
    ];
    cx.update(|cx| apply_ext_keymap(cx, "/vault".into(), &keys));
    assert_eq!(cx.read(built), before + 1);
    assert_eq!(shown_key(&NewNote, cx).as_deref(), Some("cmd-shift-j"));
    assert_eq!(shown_key(&ToggleSidebar, cx).as_deref(), Some("cmd-b"));
    assert_eq!(
        shown_key(&crate::editor::Format::Bold, cx),
        None,
        "its key runs the other command"
    );
    win.update(cx, |_, window, cx| {
        ws.update(cx, |w, cx| w.focus_active_editor(window, cx))
    })
    .unwrap();
    draw(win, cx);
    cx.simulate_keystrokes(win.into(), "secondary-b");
    assert!(ws.read_with(cx, |w, _| w.sidebar_hidden()));

    cx.update(|cx| apply_ext_keymap(cx, "/vault".into(), &keys));
    assert_eq!(cx.read(built), before + 2, "one more for the sidebar alone");
    cx.update(|cx| clear_ext_keymap_for(cx, std::path::Path::new("/vault")));
    assert_eq!(shown_key(&NewNote, cx).as_deref(), Some("cmd-n"));
    assert!(shown_key(&crate::editor::Format::Bold, cx).is_some());
}

#[gpui_kit::test]
fn a_list_of_keys_replaces_the_usual_ones(cx: &mut TestAppContext) {
    app(cx);
    let of = |command: &str, keys: &[&str]| CommandKeys {
        command: command.into(),
        keys: keys.iter().map(ToString::to_string).collect(),
    };
    let mut shown = |keys: &[CommandKeys], action: &dyn Action| {
        cx.update(|cx| apply_ext_keymap(cx, "/vault".into(), keys));
        shown_key(action, cx)
    };
    assert_eq!(shown(&[of("new-note", &[])], &NewNote), None);
    let usual = shown(&[of("new-note", &["cmd-"])], &NewNote);
    assert_eq!(usual.as_deref(), Some("cmd-n"), "it has no key to use");
    let usual = shown(&[of("new-note", &["n"])], &NewNote);
    assert_eq!(usual.as_deref(), Some("cmd-n"), "the key types text");
    let one = shown(&[of("new-note", &["cmd-", "cmd-j"])], &NewNote);
    assert_eq!(one.as_deref(), Some("cmd-j"));

    let both = [
        of("new-note", &["cmd-j", "cmd-shift-j"]),
        of("toggle-sidebar", &["cmd-j"]),
    ];
    assert_eq!(shown(&both, &ToggleSidebar).as_deref(), Some("cmd-j"));
    let left = shown(&both, &NewNote);
    assert_eq!(left.as_deref(), Some("cmd-shift-j"), "the later one has it");
}

#[gpui_kit::test]
fn a_key_of_the_config_runs_in_a_text_field_too(cx: &mut TestAppContext) {
    let (win, ws) = app(cx);
    let keys = [key("cmd-z", "toggle-sidebar")];
    cx.update(|cx| apply_ext_keymap(cx, "/vault".into(), &keys));
    #[cfg(target_os = "macos")]
    assert_eq!(
        shown_key(&gpui_kit::component::input::Undo, cx),
        None,
        "the menu shows the key once"
    );
    win.update(cx, |_, window, cx| {
        ws.update(cx, |w, cx| w.focus_active_editor(window, cx))
    })
    .unwrap();
    draw(win, cx);
    cx.simulate_keystrokes(win.into(), "secondary-f");
    draw(win, cx);
    let in_field = win.update(cx, |_, window, _| {
        let path = window.context_stack();
        path.iter().any(|c| c.contains("Input"))
    });
    assert!(in_field.unwrap(), "the find bar has the keyboard");
    cx.simulate_keystrokes(win.into(), "secondary-z");
    assert!(ws.read_with(cx, |w, _| w.sidebar_hidden()));
}
