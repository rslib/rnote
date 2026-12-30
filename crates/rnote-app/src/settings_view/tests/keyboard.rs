use super::*;
use crate::key_list::key_text;

/// The settings on the Keyboard page.
fn open_keys(calls: &str, global: &str, cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>) {
    let (d, view) = open(calls, global, cx);
    d.w.update(cx, |_, window, _| window.activate_window())
        .unwrap();
    click(d.w, "nav-Keyboard", cx);
    (d, view)
}

/// The keys of a command. A `*` marks changed ones.
fn line(view: &Entity<SettingsView>, name: &str, cx: &TestAppContext) -> String {
    let said = view.read_with(cx, |v, _| {
        v.items.iter().find_map(|item| match item {
            Item::Key(row) if row.name() == name => Some(row.says()),
            _ => None,
        })
    });
    said.unwrap_or_else(|| "no row".into())
}

fn text(key: &str, cx: &TestAppContext) -> String {
    cx.read(|cx| key_text(key, cx).to_string())
}

/// The names in the list, with the titles.
fn list(view: &Entity<SettingsView>, cx: &TestAppContext) -> Vec<String> {
    view.read_with(cx, |v, _| {
        let names = v.items.iter().filter_map(|item| match item {
            Item::Title(title) => Some(format!("# {title}")),
            Item::Key(row) => Some(row.name().to_string()),
            _ => None,
        });
        names.collect()
    })
}

#[gpui_kit::test]
fn the_page_shows_each_command_with_its_keys(cx: &mut TestAppContext) {
    let calls = "  yield* keys({ \"new-note\": \"cmd-shift-9\", \"open-tasks\": \"cmd-k\" });\n";
    let (d, view) = open_keys(calls, "", cx);
    let names = list(&view, cx);
    assert_eq!(names[..3], ["# File", "New note", "New secret note"]);
    let view_group = names.iter().position(|name| name == "# View").unwrap();
    assert_eq!(names[view_group + 1], "Open anything");
    assert_eq!(line(&view, "New note", cx), text("cmd-shift-9", cx) + "*");
    assert_eq!(line(&view, "Settings", cx), text("cmd-,", cx));
    assert_eq!(line(&view, "New Board", cx), "");
    let taken = format!("({} Open Tasks)", text("cmd-k", cx));
    assert_eq!(line(&view, "Open anything", cx), taken);
    assert!(shows(d.w, "row-fixed", cx), "the keys of Copy stay");
    assert!(!names.contains(&"Tab 2".into()));
}

#[gpui_kit::test]
fn pressed_keys_replace_the_old_ones_at_once(cx: &mut TestAppContext) {
    let (d, view) = open_keys("", "", cx);
    click(d.w, "key-new-note-0", cx);
    assert!(shows(d.w, "keys-press", cx));
    keys(d.w, "secondary-j", cx);
    assert!(!shows(d.w, "keys-press", cx));
    assert_eq!(line(&view, "New note", cx), text("cmd-j", cx) + "*");
    written(&d, &view, cx);
    let said = config(&d);
    assert!(
        said.contains("yield* keys({ \"new-note\": \"cmd-j\" });"),
        "{said}"
    );

    click(d.w, "key-new-note-add", cx);
    keys(d.w, "f5", cx);
    written(&d, &view, cx);
    let both = format!("{} F5*", text("cmd-j", cx));
    assert_eq!(line(&view, "New note", cx), both);
    assert!(config(&d).contains("\"new-note\": [\"cmd-j\", \"f5\"]"));

    click(d.w, "keys-back", cx);
    written(&d, &view, cx);
    assert_eq!(line(&view, "New note", cx), text("cmd-n", cx));
    assert!(!config(&d).contains("yield*"));
    click(d.w, "undo", cx);
    written(&d, &view, cx);
    assert_eq!(line(&view, "New note", cx), both);
}

#[gpui_kit::test]
fn the_new_keys_run_the_command_when_the_settings_close(cx: &mut TestAppContext) {
    let (d, view) = open_keys("", "", cx);
    let split = |cx: &mut TestAppContext| d.ws.read_with(cx, |w, _| w.ext_keys().len());
    click(d.w, "key-toggle-settings-0", cx);
    keys(d.w, "secondary-alt-9", cx);
    written(&d, &view, cx);
    wait(&d, cx, "the keys", |cx| split(cx) == 1);
    keys(d.w, "secondary-,", cx);
    assert!(pane(d.w, cx).is_some(), "the old keys do nothing");
    keys(d.w, "secondary-alt-9", cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn keys_of_another_command_ask_first(cx: &mut TestAppContext) {
    let (d, view) = open_keys("", "", cx);
    let (n, k) = (text("cmd-n", cx), text("cmd-k", cx));
    click(d.w, "key-open-finder-0", cx);
    keys(d.w, "secondary-n", cx);
    assert!(shows(d.w, "keys-note", cx));
    assert_eq!(line(&view, "New note", cx), n, "nothing changed yet");
    click(d.w, "keys-swap", cx);
    written(&d, &view, cx);
    assert_eq!(line(&view, "New note", cx), format!("{k}*"));
    assert_eq!(line(&view, "Open anything", cx), format!("{n}*"));

    view.update(cx, |v, _| v.scroll.set_offset(Default::default()));
    click(d.w, "key-new-note-0", cx);
    keys(d.w, "secondary-o", cx);
    click(d.w, "keys-take", cx);
    written(&d, &view, cx);
    assert_eq!(line(&view, "New note", cx), text("cmd-o", cx) + "*");
    assert_eq!(line(&view, "Open vault", cx), "*", "it has no keys now");
    assert!(config(&d).contains("\"open-vault\": []"));

    click(d.w, "key-new-board-add", cx);
    keys(d.w, "secondary-o", cx);
    assert!(!shows(d.w, "keys-swap", cx), "there is nothing to swap");
    keys(d.w, "escape", cx);
    assert!(!shows(d.w, "keys-press", cx));
    assert!(pane(d.w, cx).is_some(), "Escape stops only the wait");
}

#[gpui_kit::test]
fn some_keys_are_refused_with_the_reason(cx: &mut TestAppContext) {
    let (d, view) = open_keys("", "", cx);
    let why = |cx: &mut TestAppContext| view.read_with(cx, |v, _| v.refused_keys());
    click(d.w, "key-new-note-0", cx);
    for (pressed, part) in [
        ("secondary-c", "Copy always has"),
        ("secondary-q", "Quit always has"),
        ("j", "types in a note"),
        ("shift-j", "types in a note"),
        ("secondary-2", "Tab 2 always has"),
    ] {
        keys(d.w, pressed, cx);
        let said = why(cx).unwrap_or_default();
        assert!(said.contains(part), "{pressed}: {said}");
        assert!(!shows(d.w, "keys-take", cx));
    }
    click(d.w, "keys-remove", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("keys({ \"new-note\": [] })"));
    assert_eq!(line(&view, "New note", cx), "*");
}

#[gpui_kit::test]
fn a_command_is_found_by_its_name_and_by_its_keys(cx: &mut TestAppContext) {
    let (d, view) = open_keys("  yield* keys({ \"new-board\": \"f6\" });\n", "", cx);
    click(d.w, "keys-find", cx);
    keys(d.w, "secondary-k", cx);
    assert_eq!(list(&view, cx), ["# View", "Open anything"]);
    assert!(pane(d.w, cx).is_some_and(|_| shows(d.w, "settings", cx)));
    keys(d.w, "escape", cx);
    assert!(list(&view, cx).len() > 50);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("daily");
    assert_eq!(list(&view, cx), ["# File", "Open Daily Note"]);
    keys(d.w, "escape", cx);
    click(d.w, "keys-changed", cx);
    assert_eq!(list(&view, cx), ["# File", "New Board"]);
    click(d.w, "keys-back", cx);
    written(&d, &view, cx);
    assert!(shows(d.w, "settings-nothing", cx));
}

#[gpui_kit::test]
fn a_vault_goes_over_all_vaults(cx: &mut TestAppContext) {
    let global = "  yield* keys({ \"new-note\": \"cmd-j\" });\n";
    let (d, view) = open_keys("", global, cx);
    let j = text("cmd-j", cx);
    assert_eq!(line(&view, "New note", cx), j);
    click(d.w, "key-new-note-0", cx);
    keys(d.w, "secondary-u", cx);
    written(&d, &view, cx);
    assert_eq!(line(&view, "New note", cx), text("cmd-u", cx) + "*");
    click(d.w, "settings-All vaults", cx);
    assert_eq!(line(&view, "New note", cx), format!("{j}*"));
    click(d.w, "settings-This vault", cx);
    click(d.w, "key-new-note-0", cx);
    keys(d.w, "secondary-j", cx);
    written(&d, &view, cx);
    assert_eq!(line(&view, "New note", cx), j);
    assert!(
        !config(&d).contains("yield*"),
        "the line of all vaults is enough"
    );
    // The usual keys of rnote are a change here.
    click(d.w, "key-new-note-0", cx);
    keys(d.w, "secondary-n", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("\"new-note\": \"cmd-n\""));
}

#[gpui_kit::test]
fn keys_from_code_have_a_link_to_the_code(cx: &mut TestAppContext) {
    let calls = "  const mine = \"cmd-j\";\n  yield* keys({ \"new-note\": mine });\n";
    let (d, view) = open_keys(calls, "", cx);
    let said = line(&view, "New note", cx);
    assert_eq!(said, text("cmd-j", cx) + "Set by code, line 5");
    assert!(!shows(d.w, "key-new-note-0", cx));
    click(d.w, "key-new-board-add", cx);
    keys(d.w, "secondary-j", cx);
    let why = view.read_with(cx, |v, _| v.refused_keys()).unwrap();
    assert!(why.starts_with("New note has"), "{why}");
    keys(d.w, "escape", cx);
    click(d.w, "keys-link", cx);
    assert!(view.read_with(cx, |v, _| v.page == Page::Code));
}

#[gpui_kit::test]
fn the_keyboard_answers_the_question_about_a_key(cx: &mut TestAppContext) {
    let (d, view) = open_keys("", "", cx);
    click(d.w, "key-open-finder-0", cx);
    keys(d.w, "secondary-n", cx);
    keys(d.w, "tab", cx);
    assert!(shows(d.w, "keys-swap", cx), "Tab goes to the buttons");
    keys(d.w, "tab enter", cx);
    written(&d, &view, cx);
    let k = text("cmd-k", cx) + "*";
    assert_eq!(line(&view, "New note", cx), k, "Cancel, then Swap the two");
}

#[gpui_kit::test]
fn tab_reaches_a_key_and_leaves_the_question_for_a_field(cx: &mut TestAppContext) {
    let (d, view) = open_keys("", "", cx);
    click(d.w, "keys-find", cx);
    let asks = |cx: &mut TestAppContext| view.read_with(cx, |v, _| v.keys.waits());
    for _ in 0..6 {
        keys(d.w, "tab enter", cx);
        if asks(cx) {
            break;
        }
    }
    assert!(asks(cx), "Enter on the first key asks for a new one");
    keys(d.w, "ctrl-pause", cx);
    let why = view.read_with(cx, |v, _| v.refused_keys());
    assert!(why.unwrap().contains("does not work here"));
    let find = view.read_with(cx, |v, _| v.keys.find.clone());
    d.w.update(cx, |_, window, cx| {
        find.update(cx, |find, cx| find.focus(window, cx));
    })
    .unwrap();
    keys(d.w, "n", cx);
    assert!(!asks(cx), "the field takes the letters");
}

#[gpui_kit::test]
fn a_lost_key_is_not_there_to_swap(cx: &mut TestAppContext) {
    let calls = "  yield* keys({ \"new-board\": \"cmd-k\", \"open-tasks\": \"cmd-k\" });\n";
    let (d, view) = open_keys(calls, "", cx);
    click(d.w, "key-new-board-0", cx);
    keys(d.w, "secondary-n", cx);
    assert!(shows(d.w, "keys-take", cx) && !shows(d.w, "keys-swap", cx));
    keys(d.w, "escape", cx);
    click(d.w, "key-open-daily-note-add", cx);
    keys(d.w, "secondary-k", cx);
    click(d.w, "keys-take", cx);
    written(&d, &view, cx);
    let k = text("cmd-k", cx) + "*";
    assert!(line(&view, "Open Daily Note", cx).ends_with(&k));
    assert_eq!(line(&view, "Open Tasks", cx), "*");
    assert_eq!(line(&view, "New Board", cx), "", "it does not come back");
}

#[gpui_kit::test]
fn the_arrows_go_past_the_keys_that_stay(cx: &mut TestAppContext) {
    let (d, view) = open_keys("", "", cx);
    click(d.w, "keys-find", cx);
    let count = view.read_with(cx, |v, _| v.items.iter().filter(|i| i.is_row()).count());
    for _ in 1..count {
        keys(d.w, "down", cx);
    }
    let last = d.w.update(cx, |_, window, cx| {
        let v = view.read(cx);
        v.focused_item(window, cx) == v.items.iter().rposition(Item::is_row)
    });
    assert!(last.unwrap());
}

#[gpui_kit::test]
fn pressed_keys_find_each_spelling(cx: &mut TestAppContext) {
    let (d, view) = open_keys("  yield* keys({ \"new-board\": \"cmd-(\" });\n", "", cx);
    click(d.w, "keys-find", cx);
    keys(d.w, "secondary-(", cx);
    assert_eq!(list(&view, cx), ["# File", "New Board"]);

    let calls = "  yield* keys({ \"new-board\": \"cmd-j r\", \"ext:gone\": \"cmd-n\" });\n";
    let (d, view) = open_keys(calls, "", cx);
    assert_eq!(
        line(&view, "New note", cx),
        text("cmd-n", cx),
        "nothing took it"
    );
    click(d.w, "keys-find", cx);
    keys(d.w, "secondary-j", cx);
    assert_eq!(
        list(&view, cx),
        ["# File", "New Board"],
        "the start is enough"
    );
}
