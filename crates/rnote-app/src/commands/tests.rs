use std::collections::HashSet;

use gpui_kit::{Keystroke, OperatingSystem, PlatformInfo, TestAppContext};

use super::*;

#[gpui_kit::test]
fn no_key_runs_two_commands_in_one_place(cx: &mut TestAppContext) {
    for os in [OperatingSystem::Mac, OperatingSystem::Linux] {
        on(os, cx);
        cx.update(no_key_runs_two);
    }
}

fn no_key_runs_two(cx: &mut App) {
    crate::actions::bind_keys(cx);
    let keys = bindings(cx);
    assert_eq!(
        keys.len(),
        COMMANDS
            .iter()
            .map(|row| row.keys_on(cx).len())
            .sum::<usize>(),
        "each key and context parses"
    );
    let text = |b: &KeyBinding| {
        let strokes = b
            .keystrokes()
            .iter()
            .map(|key| key.unparse(cx.platform_info().os));
        strokes.collect::<Vec<_>>().join(" ")
    };
    let mut seen = HashSet::new();
    for key in &keys {
        let context = key.predicate().map(|p| p.to_string());
        assert!(
            seen.insert((text(key), context.clone())),
            "{} runs two commands in {context:?}",
            text(key)
        );
        // The tree has its own undo and rename keys, and its keyboard is not in a note.
        if context.is_some() {
            assert!(
                context.as_deref() == Some(TREE) || !seen.contains(&(text(key), None)),
                "{} in {context:?} hides a key of the window",
                text(key)
            );
        }
    }
}

#[test]
fn each_script_name_is_of_one_command() {
    let names: Vec<_> = COMMANDS.iter().filter_map(|row| row.script).collect();
    let once: HashSet<_> = names.iter().collect();
    assert_eq!(names.len(), once.len());
    assert!(
        by_script_name("split-right")
            .unwrap()
            .partial_eq(&SplitRight)
    );
    assert!(by_script_name("stamp").is_none());
}

#[test]
fn a_skin_and_its_types_know_each_script_name() {
    let sorted = |mut names: Vec<&'static str>| {
        names.sort_unstable();
        names
    };
    let names = sorted(COMMANDS.iter().filter_map(|row| row.script).collect());
    assert_eq!(
        sorted(rnote_client::script::theme::COMMANDS.to_vec()),
        names
    );
    let types = include_str!("../../../rnote-ext/assets/rnote.d.ts");
    let (_, types) = types.split_once("export type Command =").unwrap();
    let (types, _) = types.split_once("| `ext:").unwrap();
    let quoted = types.split('"').skip(1).step_by(2).collect();
    assert_eq!(sorted(quoted), names);
}

fn on(os: OperatingSystem, cx: &mut TestAppContext) {
    cx.set_platform_info(PlatformInfo {
        os,
        ..cx.read(|cx| cx.platform_info())
    });
}

#[gpui_kit::test]
fn a_key_has_the_words_of_the_system(cx: &mut TestAppContext) {
    for (key, mac, linux) in [
        ("cmd-alt-\\", "Cmd+Option+\\", "Ctrl+Alt+\\"),
        ("secondary-shift-n", "Cmd+Shift+N", "Ctrl+Shift+N"),
        ("secondary-enter", "Cmd+Return", "Ctrl+Enter"),
        ("super-k", "Cmd+K", "Super+K"),
        ("ctrl--", "Ctrl+-", "Ctrl+-"),
        ("up", "Up", "Up"),
    ] {
        on(OperatingSystem::Mac, cx);
        assert_eq!(cx.read(|cx| spell(key, cx)), mac);
        on(OperatingSystem::Linux, cx);
        assert_eq!(cx.read(|cx| spell(key, cx)), linux);
    }
    assert_eq!(main_key("CMD-j  cmd--"), "secondary-j secondary--");
    assert_eq!(cx.read(|cx| spell("ctrl-cmd-f", cx)), "Ctrl+F");
}

#[gpui_kit::test]
fn shift_with_a_symbol_is_the_key_that_linux_sends(cx: &mut TestAppContext) {
    for (key, sent) in [
        ("secondary-shift-\\", "secondary-|"),
        ("ctrl-Shift-9 shift--", "ctrl-( _"),
        ("ctrl-shift-n", "ctrl-shift-n"),
        ("ctrl-shift-enter", "ctrl-shift-enter"),
        ("ctrl-\\", "ctrl-\\"),
    ] {
        on(OperatingSystem::Mac, cx);
        assert_eq!(cx.read(|cx| as_typed(key, cx)), key);
        on(OperatingSystem::Linux, cx);
        assert_eq!(cx.read(|cx| as_typed(key, cx)), sent);
    }
    cx.read(|cx| {
        assert_eq!(with_shift("|", cx).as_deref(), Some("\\"));
        assert_eq!(with_shift("+", cx), None);
        let split = bindings(cx)
            .into_iter()
            .find(|key| key.action().partial_eq(&SplitDown));
        assert_eq!(split.unwrap().keystrokes()[0].key(), "|");
    });
}

#[gpui_kit::test]
fn a_symbol_of_the_config_shows_as_the_user_wrote_it(cx: &mut TestAppContext) {
    on(OperatingSystem::Linux, cx);
    cx.update(|cx| {
        crate::actions::bind_keys(cx);
        let spec = |key: &str| rnote_client::script::KeyBindingSpec {
            key: key.into(),
            command: "new-note".into(),
            when: None,
        };
        for (key, has_shift) in [("cmd-)", false), ("cmd-shift-9", true), ("cmd-|", false)] {
            let set = [spec(key)];
            crate::actions::apply_ext_keymap(cx, "/vault".into(), &set);
            let list = crate::actions::key_list(&[], &set, cx);
            let line = list.iter().find(|line| line.name == "New note").unwrap();
            let shown = line
                .keys
                .iter()
                .any(|k| k.contains(key.chars().last().unwrap()));
            assert!(shown, "{key}: {:?}", line.keys);
            let shift =
                gpui_kit::component::kbd::Kbd::format(&Keystroke::parse("shift-a").unwrap());
            let shift = shift.trim_end_matches('A');
            assert_eq!(
                line.keys.iter().any(|k| k.contains(shift)),
                has_shift,
                "{key}"
            );
            assert_eq!(
                crate::actions::takes_key(&SplitDown, &set, cx),
                key == "cmd-|"
            );
        }
    });
}

/// An app key wins over the same key of a text field, so the two must not meet by accident.
#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn a_text_field_keeps_its_keys(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::component::init(cx);
        let map = cx.key_bindings();
        let map = map.borrow();
        let text = |b: &KeyBinding| b.keystrokes()[0].unparse(OperatingSystem::Linux);
        let of_field = map.bindings().filter(|b| {
            let context = b.predicate().map(|p| p.to_string());
            context.as_deref() == Some("Input")
        });
        let field: HashSet<_> = of_field.map(text).collect();
        let app = bindings(cx);
        let app = app.iter().filter(|b| b.predicate().is_none());
        let both: Vec<_> = app.map(text).filter(|key| field.contains(key)).collect();
        // The panes take these on purpose, as Cmd+Option and an arrow on macOS.
        let panes = ["left", "right", "up", "down"].map(|side| format!("alt-shift-{side}"));
        assert_eq!(both, panes);
    });
}

#[cfg(target_os = "macos")]
mod docs {
    use std::collections::BTreeSet;

    use super::*;

    const DOCS: &str = include_str!("../../../../docs/keys.md");

    /// The keys that the note reads itself, in `on_key` and `handle_key`.
    const RAW: [&str; 10] = [
        "Cmd+Left",
        "Cmd+Right",
        "Cmd+Up",
        "Cmd+Down",
        "Cmd+Backspace",
        "Cmd+Option+[",
        "Cmd+Option+]",
        "Cmd+G",
        "Cmd+Shift+G",
        // The finder lists it, and the page says what it opens.
        "Cmd+K",
    ];

    /// The keys in the first column of the first table under `heading`.
    fn keys_under(heading: &str) -> BTreeSet<String> {
        let page = DOCS.split(&format!("\n## {heading}\n")).nth(1).unwrap();
        let rows = page.lines().skip_while(|line| !line.starts_with('|'));
        let rows = rows.take_while(|line| line.starts_with('|')).skip(2);
        let mut keys = BTreeSet::new();
        for row in rows {
            let cell = row.trim_start_matches("| ").split(" | ").next().unwrap();
            for part in cell.split(" or ").flat_map(|part| part.split(", ")) {
                match part.split_once(" to ") {
                    Some(("Cmd+1", "Cmd+8")) => {
                        keys.extend((1..=8).map(|n| format!("Cmd+{n}")));
                    }
                    _ => {
                        keys.insert(part.trim().to_string());
                    }
                }
            }
        }
        keys
    }

    fn keys_of(context: Option<&str>, cx: &App) -> BTreeSet<String> {
        let rows = COMMANDS.iter().filter(|row| row.context == context);
        rows.flat_map(|row| row.keys)
            .map(|key| spell(key, cx))
            .collect()
    }

    #[gpui_kit::test]
    fn the_page_and_the_list_have_the_same_keys(cx: &mut TestAppContext) {
        for (heading, context) in [
            ("Anywhere in the window", None),
            ("In a note", Some(EDITOR_CONTEXT)),
            ("In the Files tree", Some(TREE)),
        ] {
            let (page, list) = (keys_under(heading), cx.read(|cx| keys_of(context, cx)));
            let missing: Vec<_> = list.difference(&page).collect();
            assert!(missing.is_empty(), "not under {heading:?}: {missing:?}");
            let is_key = |key: &&String| key.starts_with("Cmd+") || key.starts_with("Ctrl+");
            let extra = page.difference(&list).filter(is_key);
            let extra: Vec<_> = extra.filter(|key| !RAW.contains(&key.as_str())).collect();
            assert!(
                extra.is_empty(),
                "under {heading:?} with no command: {extra:?}"
            );
        }
    }

    #[gpui_kit::test]
    fn the_page_has_the_keys_that_only_linux_has(cx: &mut TestAppContext) {
        let page = DOCS.split("\n## On Linux\n").nth(1).unwrap();
        let page = page.split("\n## ").next().unwrap();
        on(OperatingSystem::Linux, cx);
        for key in COMMANDS.iter().filter_map(|row| row.others).flatten() {
            let key = cx.read(|cx| spell(key, cx));
            assert!(page.contains(&key), "{key} is not on the page");
        }
    }

    #[test]
    fn the_page_names_each_item_of_the_menu_bar() {
        let page = DOCS.split("\n## The menu bar\n").nth(1).unwrap();
        let page = page.split("\n## ").next().unwrap();
        for place in COMMANDS.iter().filter_map(|row| row.menu) {
            let title = place.sub.unwrap_or(place.title).trim_end_matches("...");
            assert!(page.contains(title), "{title} is not on the page");
        }
    }
}
