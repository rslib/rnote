use gpui_kit::component::input::EditorState;

use super::*;
use crate::settings_view::{EditKind, kept_texts};

const COLORS: &str = "  yield* theme({ mode: \"dark\" });\n";

/// The settings open on the page with the text of the vault.
fn code(calls: &str, global: &str, cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>) {
    cx.update(|cx| cx.set_global(LastPage(Page::Code)));
    open(calls, global, cx)
}

fn editor(view: &Entity<SettingsView>, cx: &TestAppContext) -> Entity<EditorState> {
    view.read_with(cx, |v, _| v.code_editor())
        .expect("the text")
}

fn text(view: &Entity<SettingsView>, cx: &TestAppContext) -> String {
    editor(view, cx).read_with(cx, |e, _| e.value().to_string())
}

/// Puts the caret after `what` and the keyboard in the text.
fn caret_after(d: &Dir, view: &Entity<SettingsView>, what: &str, cx: &mut TestAppContext) {
    let at = text(view, cx).find(what).expect(what) + what.len();
    let editor = editor(view, cx);
    d.w.update(cx, |_, window, cx| {
        editor.update(cx, |e, cx| {
            e.focus(window, cx);
            e.set_selected_range(at..at, cx);
        });
    })
    .unwrap();
    draw(d.w, cx);
}

fn typed(w: WindowHandle<Shell>, what: &str, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.simulate_input(what);
    draw(w, cx);
}

fn list(view: &Entity<SettingsView>, cx: &TestAppContext) -> Vec<String> {
    view.read_with(cx, |v, _| v.code_items())
}

/// What the line under the text says, and if it is an error.
fn state(view: &Entity<SettingsView>, cx: &TestAppContext) -> (String, bool) {
    view.read_with(cx, |v, cx| v.code_state_now(cx))
}

/// Gives the text a bracket that never closes, and tries to save it.
fn save_bad(d: &Dir, view: &Entity<SettingsView>, cx: &mut TestAppContext) {
    caret_after(d, view, "(function* () {\n", cx);
    typed(d.w, "  nope nope\n", cx);
    keys(d.w, "secondary-s", cx);
    written_or_refused(d, view, cx);
}

fn written_or_refused(d: &Dir, view: &Entity<SettingsView>, cx: &mut TestAppContext) {
    wait(d, cx, "the answer", |cx| {
        view.read_with(cx, |v, _| v.edits.is_empty() && !v.reading)
    });
}

fn kept(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| kept_texts(cx).count())
}

fn change_outside(d: &Dir, view: &Entity<SettingsView>, calls: &str, cx: &mut TestAppContext) {
    write_config(&d.root.join(".rnote"), calls);
    let new = config(d);
    wait(d, cx, "the read", |cx| {
        cx.executor().advance_clock(READ_EVERY);
        view.read_with(cx, |v, _| {
            let file = v.file(ConfigScope::Vault);
            file.is_some_and(|f| f.text == Ok(Some(new.clone())))
        })
    });
    draw(d.w, cx);
}

#[gpui_kit::test]
fn the_page_shows_the_text_of_each_scope(cx: &mut TestAppContext) {
    let (d, view) = code(COLORS, "  yield* hide(\"Own\");\n", cx);
    assert_eq!(text(&view, cx), config(&d));
    assert!(shows(d.w, "code", cx) && shows(d.w, "code-state", cx));
    assert_eq!(state(&view, cx), ("No problems.".into(), false));
    click(d.w, "settings-All vaults", cx);
    assert!(text(&view, cx).contains("hide(\"Own\")"));
    click(d.w, "settings-This vault", cx);
    assert_eq!(text(&view, cx), config(&d));
    click(d.w, "open-file", cx);
    cx.run_until_parked();
    let opened = cx.update(|cx| cx.global::<OpenedFile>().0.clone());
    assert_eq!(opened, d.root.join(".rnote/config.ts"));
}

#[gpui_kit::test]
fn with_no_vault_and_no_file_it_shows_the_starter(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    cx.update(crate::actions::bind_keys);
    let own = crate::test_dir();
    cx.update(|cx| {
        cx.set_global(OwnDir(own.clone()));
        cx.set_global(LastPage(Page::Code));
    });
    let w = cx.add_window(|window, cx| Shell::new(None, None, window, cx));
    let view = open_pane(w, cx);
    cx.run_until_parked();
    draw(w, cx);
    let starter =
        "import { config } from \"rnote\";\n\nexport default config(function* () {\n});\n";
    assert_eq!(text(&view, cx), starter);
    assert!(state(&view, cx).0.starts_with("No file yet."));
    keys(w, "secondary-s", cx);
    cx.run_until_parked();
    assert!(!own.join("config.ts").exists(), "nobody typed");

    let editor = editor(&view, cx);
    w.update(cx, |_, window, cx| {
        editor.update(cx, |e, cx| e.focus(window, cx));
    })
    .unwrap();
    typed(w, "// mine\n", cx);
    assert!(state(&view, cx).0.starts_with("Not saved."));
    keys(w, "secondary-s", cx);
    cx.run_until_parked();
    let saved = std::fs::read_to_string(own.join("config.ts")).unwrap();
    assert_eq!(saved, format!("// mine\n{starter}"));
    assert_eq!(
        state(&view, cx).0,
        "rnote checks this file when a vault opens."
    );
}

#[gpui_kit::test]
fn a_save_writes_once_and_changes_the_controls(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    let before = config(&d);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "  yield* daily({ dir: \"Log\" });\n", cx);
    assert_eq!(config(&d), before, "not while someone types");
    let writes = view.read_with(cx, |v, _| v.writes);
    keys(d.w, "secondary-s", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("yield* daily({ dir: \"Log\" });"));
    assert_eq!(config(&d), text(&view, cx));
    assert_eq!(view.read_with(cx, |v, _| v.writes), writes + 2);
    let said = "Saved in .rnote/config.ts".to_string();
    assert_eq!(toast(&view, cx), Some((said, false)));
    click(d.w, "nav-Notes", cx);
    assert_eq!(says(&view, DAILY_DIR, cx), "Log*");

    input(d.w, &view, DAILY_DIR, "Diary", cx);
    keys(d.w, "enter", cx);
    written(&d, &view, cx);
    click(d.w, "nav-Configuration", cx);
    assert!(text(&view, cx).contains("daily({ dir: \"Diary\" })"));
}

#[gpui_kit::test]
fn a_save_changes_nothing_that_nobody_typed(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    let theirs = format!("\u{feff}{}", config(&d).replace('\n', "\r\n"));
    std::fs::write(d.root.join(".rnote/config.ts"), &theirs).unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "their text", |cx| text(&view, cx).contains('\r'));
    caret_after(&d, &view, "(function* () {\r\n", cx);
    typed(d.w, "ab", cx);
    keys(d.w, "backspace backspace", cx);
    assert_eq!(state(&view, cx).0, "No problems.");
    typed(d.w, "/* a */", cx);
    keys(d.w, "secondary-s", cx);
    written(&d, &view, cx);
    assert_eq!(config(&d), theirs.replace("() {\r\n", "() {\r\n/* a */"));
}

#[gpui_kit::test]
fn leaving_the_page_the_scope_or_the_pane_saves(cx: &mut TestAppContext) {
    let (d, view) = code("", "  yield* hide(\"Own\");\n", cx);
    for (word, leave) in [
        ("One", "nav-Notes"),
        ("Two", "settings-All vaults"),
        ("Three", "settings-close"),
    ] {
        caret_after(&d, &view, "(function* () {\n", cx);
        typed(d.w, &format!("  // {word}\n"), cx);
        assert!(!config(&d).contains(word));
        click(d.w, leave, cx);
        wait(&d, cx, "the write", |_| config(&d).contains(word));
        if word != "Three" {
            written(&d, &view, cx);
            click(d.w, "nav-Configuration", cx);
            click(d.w, "settings-This vault", cx);
        }
    }
    wait(&d, cx, "the close", |cx| pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn a_text_that_does_not_compile_stays_and_says_its_line(cx: &mut TestAppContext) {
    let (d, view) = code(COLORS, "", cx);
    let before = config(&d);
    save_bad(&d, &view, cx);
    assert_eq!(config(&d), before);
    let (said, is_error) = state(&view, cx);
    assert!(
        is_error && said.starts_with("Line 4: ") && said.ends_with("Your last good settings stay."),
        "{said}"
    );
    assert_eq!(view.read_with(cx, |v, _| v.code_marks()), (None, Some(3)));
    assert!(text(&view, cx).contains("nope nope"));

    click(d.w, "nav-Notes", cx);
    click(d.w, "nav-Configuration", cx);
    assert!(
        text(&view, cx).contains("nope nope"),
        "another page keeps it"
    );
    caret_after(&d, &view, "nope nope", cx);
    typed(d.w, "!", cx);
    assert!(!state(&view, cx).1, "the text is another one now");
    assert_eq!(view.read_with(cx, |v, _| v.code_marks()), (None, None));
}

#[gpui_kit::test]
fn a_close_asks_about_a_text_that_cannot_be_saved(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    let before = config(&d);
    save_bad(&d, &view, cx);
    keys(d.w, "secondary-,", cx);
    written_or_refused(&d, &view, cx);
    assert!(shows(d.w, "code-asks", cx));
    keys(d.w, "escape", cx);
    assert!(!shows(d.w, "code-asks", cx) && pane(d.w, cx).is_some());

    click(d.w, "nav-Notes", cx);
    keys(d.w, "secondary-,", cx);
    written_or_refused(&d, &view, cx);
    assert!(shows(d.w, "code-asks", cx), "it goes to the page and asks");
    click(d.w, "Keep editing", cx);
    assert!(text(&view, cx).contains("nope nope"));

    keys(d.w, "secondary-,", cx);
    written_or_refused(&d, &view, cx);
    click(d.w, "Close without saving", cx);
    assert!(pane(d.w, cx).is_none());
    assert_eq!(config(&d), before);
}

#[gpui_kit::test]
fn a_pane_that_must_close_keeps_the_text_for_the_next_time(cx: &mut TestAppContext) {
    let (d, view) = code(COLORS, "", cx);
    save_bad(&d, &view, cx);
    let bad = text(&view, cx);
    d.w.update(cx, |s, window, cx| s.show_notes(window, cx))
        .unwrap();
    wait(&d, cx, "the refusal", |cx| kept(cx) == 1);
    let said = d.ws.read_with(cx, |w, cx| w.notice(cx).map(|n| n.0));
    let said = said.unwrap_or_default();
    assert!(
        said.contains("It waits in Settings, Configuration of the vault "),
        "{said}"
    );

    let view = open_pane(d.w, cx);
    wait(&d, cx, "the files", |cx| {
        view.read_with(cx, |v, _| v.settled)
    });
    draw(d.w, cx);
    assert_eq!(text(&view, cx), bad);
    assert!(state(&view, cx).0.starts_with("Not saved."));
    assert_eq!(kept(cx), 0);
    caret_after(&d, &view, "yield*", cx);
    typed(d.w, " ", cx);
    assert!(
        !list(&view, cx).is_empty(),
        "the first letter opens the list"
    );
}

#[gpui_kit::test]
fn a_quit_warns_about_a_text_that_cannot_be_saved(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    save_bad(&d, &view, cx);
    assert!(!VisualTestContext::from_window(d.w.into(), cx).simulate_close());
    let warns = |cx: &TestAppContext| {
        toast(&view, cx).is_some_and(|(said, _)| said.contains("Edits in config.ts are not saved"))
    };
    for _ in 0..200 {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(5));
        if warns(cx) {
            break;
        }
    }
    assert!(warns(cx), "{:?}", toast(&view, cx));
    assert!(!VisualTestContext::from_window(d.w.into(), cx).simulate_close());
    for _ in 0..200 {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(5));
        if d.w.read_with(cx, |_, _| ()).is_err() {
            return;
        }
    }
    panic!("the second close closes");
}

#[gpui_kit::test]
fn a_vault_stays_open_with_a_text_that_cannot_be_saved(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    save_bad(&d, &view, cx);
    let path = d.root.to_string_lossy().into_owned();
    d.w.update(cx, |shell, window, cx| shell.close_vault(path, window, cx))
        .unwrap();
    wait(&d, cx, "the answer", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        toast(&view, cx).is_some_and(|(said, _)| said.ends_with("The vault stays open."))
    });
    assert_eq!(
        toast(&view, cx).unwrap().0,
        "Edits in config.ts are not saved. The vault stays open."
    );
    assert_eq!(kept(cx), 0);
    assert!(text(&view, cx).contains("nope nope"));
    let has_vault = |shell: &Shell, _: &gpui_kit::App| shell.workspace().is_some();
    assert!(d.w.read_with(cx, has_vault).unwrap());
}

#[gpui_kit::test]
fn a_change_outside_shows_when_nobody_typed(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    change_outside(&d, &view, COLORS, cx);
    assert_eq!(text(&view, cx), config(&d));
    assert!(!shows(d.w, "code-conflict", cx));
}

#[gpui_kit::test]
fn a_change_outside_never_loses_a_typed_text(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    for keeps in [false, true] {
        caret_after(&d, &view, "(function* () {\n", cx);
        typed(d.w, "  // mine\n", cx);
        let folder = if keeps { "A" } else { "B" };
        let calls = format!("  yield* hide(\"{folder}\");\n");
        change_outside(&d, &view, &calls, cx);
        let theirs = config(&d);
        assert!(text(&view, cx).contains("// mine"));
        assert!(shows(d.w, "code-conflict", cx));

        keys(d.w, "secondary-s", cx);
        written(&d, &view, cx);
        assert_eq!(config(&d), theirs, "no write over it without a word");
        if keeps {
            click(d.w, "Keep mine", cx);
            keys(d.w, "secondary-s", cx);
            written(&d, &view, cx);
            assert!(config(&d).contains("// mine"));
            assert!(!config(&d).contains(folder));
        } else {
            click(d.w, "Take the new text", cx);
            assert_eq!(text(&view, cx), theirs);
            keys(d.w, "secondary-z", cx);
            assert!(text(&view, cx).contains("// mine"), "undo brings it back");
            keys(d.w, "secondary-shift-z", cx);
            assert_eq!(text(&view, cx), theirs);
        }
        assert!(!shows(d.w, "code-conflict", cx));
    }
}

#[gpui_kit::test]
fn an_error_of_the_load_shows_at_its_line(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "  yield* theme({\n    modes: 1 });\n", cx);
    keys(d.w, "secondary-s", cx);
    wait(&d, cx, "the wrong name", |cx| state(&view, cx).1);
    let (said, _) = state(&view, cx);
    assert!(
        said.starts_with("Line 5: theme has no \"modes\"") || said.starts_with("Line 4: theme"),
        "{said}"
    );

    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "  nothing();\n", cx);
    assert!(!state(&view, cx).1, "the lines moved");
    keys(d.w, "secondary-s", cx);
    wait(&d, cx, "the failed load", |cx| state(&view, cx).1);
    let (said, _) = state(&view, cx);
    assert!(
        said.starts_with("Line 4: ") && said.contains("nothing"),
        "{said}"
    );
    assert_eq!(view.read_with(cx, |v, _| v.code_marks()), (None, Some(3)));
}

#[gpui_kit::test]
fn a_link_goes_to_its_line(cx: &mut TestAppContext) {
    let calls =
        "  const d = \"J\";\n".repeat(80) + "  yield* hide(\"A\");\n  yield* hide(\"B\");\n";
    let calls = calls.replacen("const d", "const x", 1);
    let calls = calls.replace("  const d = \"J\";\n", "  // more\n");
    let (d, view) = open(&calls, "", cx);
    click(d.w, "nav-Agents", cx);
    click(d.w, "control-hide", cx);
    assert_eq!(view.read_with(cx, |v, _| v.page()), Page::Code);
    let editor = editor(&view, cx);
    let row = 84;
    assert_eq!(editor.read_with(cx, |e, _| e.cursor_position().line), row);
    assert_eq!(
        view.read_with(cx, |v, _| v.code_marks()),
        (Some(row as usize), None)
    );
    draw(d.w, cx);
    let seen = editor.read_with(cx, |e, _| e.visible_row_range()).unwrap();
    assert!(seen.contains(&(row as usize)), "{seen:?}");
    typed(d.w, " ", cx);
    assert_eq!(view.read_with(cx, |v, _| v.code_marks()), (None, None));
}

#[gpui_kit::test]
fn open_configuration_shows_the_page(cx: &mut TestAppContext) {
    let (d, _) = open(COLORS, "", cx);
    keys(d.w, "escape", cx);
    assert!(pane(d.w, cx).is_none());
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.dispatch_action(crate::actions::OpenVaultConfig);
    draw(d.w, cx);
    let view = pane(d.w, cx).expect("the settings");
    wait(&d, cx, "the files", |cx| {
        view.read_with(cx, |v, _| v.settled)
    });
    draw(d.w, cx);
    assert_eq!(view.read_with(cx, |v, _| v.page()), Page::Code);
    assert_eq!(text(&view, cx), config(&d));
    let focused = view.read_with(cx, |v, cx| v.code_focus(cx)).unwrap();
    assert!(
        d.w.update(cx, |_, window, _| focused.is_focused(window))
            .unwrap()
    );
}

#[gpui_kit::test]
fn the_list_opens_while_someone_types(cx: &mut TestAppContext) {
    let (d, view) = code("\n", "", cx);
    cx.update(|cx| crate::fonts::tests::install(&["Georgia", "Menlo"], &["Menlo"], cx));
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "  yield* com", cx);
    assert_eq!(list(&view, cx), ["command"]);
    assert!(shows(d.w, "code-list", cx) && shows(d.w, "item-0", cx));
    keys(d.w, "tab", cx);
    let now = text(&view, cx);
    assert!(
        now.starts_with("import { attachments, command, config,"),
        "{now}"
    );
    assert!(
        now.contains("  yield* command(\"\", function* () {});\n"),
        "{now}"
    );
    typed(d.w, "x", cx);
    assert!(
        text(&view, cx).contains("command(\"x\","),
        "the caret is in the name"
    );
    keys(d.w, "secondary-z secondary-z", cx);
    let now = text(&view, cx);
    assert!(now.starts_with("import { attachments, config,"), "{now}");
    assert!(now.contains("  yield* com"), "{now}");

    caret_after(&d, &view, "yield* com", cx);
    keys(d.w, "backspace backspace backspace", cx);
    typed(d.w, "the", cx);
    keys(d.w, "enter", cx);
    assert!(
        list(&view, cx).contains(&"base".into()),
        "the fields come next"
    );
    typed(d.w, "ba", cx);
    keys(d.w, "enter", cx);
    assert_eq!(
        list(&view, cx),
        ["rnote", "Paper", "Forest", "Ocean", "High contrast"]
    );
    keys(d.w, "down down enter", cx);
    let now = text(&view, cx);
    assert!(now.contains("yield* theme({ base: \"Forest\" });"), "{now}");
    assert_eq!(list(&view, cx), [""; 0]);
    typed(d.w, ", ", cx);
    assert!(!list(&view, cx).contains(&"base".into()));
    keys(d.w, "up", cx);
    typed(d.w, "x", cx);
    assert_eq!(list(&view, cx), [""; 0]);
}

#[gpui_kit::test]
fn escape_closes_the_list_then_leaves_the_text(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "yield* ", cx);
    assert!(list(&view, cx).len() > 5);
    keys(d.w, "escape", cx);
    assert_eq!(list(&view, cx), [""; 0]);
    let in_text = |cx: &mut TestAppContext| {
        d.w.update(cx, |_, window, cx| view.read(cx).code_has_focus(window, cx))
            .unwrap()
    };
    assert!(in_text(cx));
    keys(d.w, "ctrl-space", cx);
    assert!(list(&view, cx).len() > 5);
    keys(d.w, "left", cx);
    assert_eq!(list(&view, cx), [""; 0], "another place has another list");
    keys(d.w, "escape", cx);
    assert!(!in_text(cx) && pane(d.w, cx).is_some());
    keys(d.w, "/", cx);
    let searches = |cx: &mut TestAppContext| {
        d.w.update(cx, |_, window, cx| {
            view.read(cx).search.focus_handle(cx).is_focused(window)
        })
        .unwrap()
    };
    assert!(searches(cx), "the keys of the pane work again");
}

#[gpui_kit::test]
fn a_click_takes_an_item_and_a_string_has_no_list(cx: &mut TestAppContext) {
    let (d, view) = code("\n", "", cx);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "yield* encr", cx);
    click(d.w, "item-0", cx);
    assert!(text(&view, cx).contains("yield* encryption();\n"));
    typed(d.w, "\n// yield* the", cx);
    assert_eq!(list(&view, cx), [""; 0]);
    typed(d.w, "\nyield* hide(\"yield* the", cx);
    assert_eq!(list(&view, cx), [""; 0]);
}

#[gpui_kit::test]
fn the_keys_of_the_editor_work(cx: &mut TestAppContext) {
    let (d, view) = code(COLORS, "", cx);
    let line = |cx: &TestAppContext| text(&view, cx).lines().nth(3).unwrap().to_string();
    caret_after(&d, &view, "  yield* theme", cx);
    keys(d.w, "secondary-/", cx);
    assert_eq!(line(cx), "  // yield* theme({ mode: \"dark\" });");
    keys(d.w, "secondary-/", cx);
    assert_eq!(line(cx), "  yield* theme({ mode: \"dark\" });");
    caret_after(&d, &view, "{\n", cx);
    keys(d.w, "tab", cx);
    assert_eq!(line(cx), "    yield* theme({ mode: \"dark\" });");
    keys(d.w, "shift-tab", cx);
    assert_eq!(line(cx), "  yield* theme({ mode: \"dark\" });");
    keys(d.w, "secondary-z secondary-shift-z", cx);
    assert_eq!(line(cx), "  yield* theme({ mode: \"dark\" });");
    // A quote closes itself in code, and not in a comment or in a text.
    caret_after(&d, &view, "{\n", cx);
    typed(d.w, "a(\"b\") // don't\n", cx);
    assert_eq!(line(cx), "a(\"b\") // don't");

    keys(d.w, "secondary-f", cx);
    let session = |cx: &TestAppContext| {
        editor(&view, cx).read_with(cx, |e, _| e.search_session().is_active())
    };
    let in_search = |cx: &mut TestAppContext| {
        let handle = view.read_with(cx, |v, cx| v.search.focus_handle(cx));
        d.w.update(cx, |_, window, _| handle.is_focused(window))
            .unwrap()
    };
    assert!(session(cx), "the find panel of the text");
    keys(d.w, "secondary-f", cx);
    assert!(session(cx) && !in_search(cx), "it stays in the find panel");
    keys(d.w, "secondary-s", cx);
    written_or_refused(&d, &view, cx);
    assert_eq!(config(&d), text(&view, cx), "the find field saves too");
    typed(d.w, "/", cx);
    assert!(!in_search(cx), "a slash is a letter in the find field");
    keys(d.w, "escape", cx);
    assert!(!session(cx) && pane(d.w, cx).is_some());
}

#[gpui_kit::test]
fn a_large_file_stays_fast_and_an_idle_frame_does_nothing(cx: &mut TestAppContext) {
    let line = "  // A line that says nothing and is as long as a line of a config is.\n";
    let (d, view) = code(&line.repeat(200 * 1024 / line.len()), "", cx);
    draw(d.w, cx);
    let counts =
        |cx: &mut TestAppContext| view.read_with(cx, |v, _| (v.code_reads(), v.built, v.draws));
    let before = counts(cx);
    for _ in 0..5 {
        cx.run_until_parked();
    }
    assert_eq!(counts(cx), before, "nothing changed");
    draw(d.w, cx);
    assert_eq!(counts(cx).0, before.0, "a draw reads no text");
    caret_after(&d, &view, "(function* () {\n", cx);
    let start = std::time::Instant::now();
    for _ in 0..10 {
        typed(d.w, "a", cx);
    }
    let each = start.elapsed() / 10;
    let after = counts(cx);
    assert_eq!(after.0, before.0 + 10, "one read for each change");
    assert_eq!(after.1, before.1, "the rows of the other pages stay");
    // A build with no optimization is some 20 times slower than the app.
    assert!(each < Duration::from_millis(400), "{each:?}");
}

#[gpui_kit::test]
fn a_quit_names_the_text_of_a_vault_that_no_window_shows(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    save_bad(&d, &view, cx);
    d.w.update(cx, |s, window, cx| s.show_notes(window, cx))
        .unwrap();
    wait(&d, cx, "the refusal", |cx| kept(cx) == 1);
    let w = cx.add_window(|window, cx| Shell::new(None, None, window, cx));
    let other = open_pane(w, cx);
    cx.update(crate::shell::quit);
    wait(&d, cx, "the warning", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        toast(&other, cx).is_some()
    });
    let (said, _) = toast(&other, cx).expect("a warning");
    let vault = d.root.file_name().unwrap().to_string_lossy().into_owned();
    assert!(said.contains(&format!("config.ts of {vault}")), "{said}");
    assert!(
        VisualTestContext::from_window(w.into(), cx).simulate_close(),
        "the text stays in the memory of the app"
    );
}

#[gpui_kit::test]
fn a_close_without_saving_asks_about_each_file(cx: &mut TestAppContext) {
    let (d, view) = code("", COLORS, cx);
    save_bad(&d, &view, cx);
    click(d.w, "settings-All vaults", cx);
    save_bad(&d, &view, cx);
    keys(d.w, "secondary-,", cx);
    written_or_refused(&d, &view, cx);
    assert!(shows(d.w, "code-asks", cx));
    click(d.w, "Close without saving", cx);
    assert!(shows(d.w, "code-asks", cx), "the other file has a text too");
    assert!(text(&view, cx).contains("nope nope"));
    click(d.w, "Close without saving", cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn a_save_back_to_the_original_text_survives_close(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    let original = config(&d);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "// one\n", cx);
    d.w.update(cx, |_, window, cx| {
        let editor = view.read(cx).code_editor().unwrap();
        view.update(cx, |v, cx| v.save_code(true, window, cx));
        editor.update(cx, |e, cx| e.replace_all(original.clone(), window, cx));
    })
    .unwrap();
    d.w.update(cx, |s, window, cx| {
        view.update(cx, |v, cx| {
            assert_eq!(v.edits.len(), 1);
            v.save_code(true, window, cx);
        });
        s.show_notes(window, cx);
    })
    .unwrap();
    written_or_refused(&d, &view, cx);
    assert_eq!(config(&d), original);
}

#[gpui_kit::test]
fn two_refused_saves_after_undo_follow_the_new_file(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    let original = config(&d);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "// mine\n", cx);
    write_config(&d.root.join(".rnote"), COLORS);
    let external = config(&d);
    d.w.update(cx, |_, window, cx| {
        let editor = view.read(cx).code_editor().unwrap();
        view.update(cx, |v, cx| v.save_code(true, window, cx));
        editor.update(cx, |e, cx| e.replace_all(original, window, cx));
    })
    .unwrap();
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.save_code(true, window, cx);
            assert_eq!(v.edits.len(), 2);
        });
    })
    .unwrap();
    written_or_refused(&d, &view, cx);
    draw(d.w, cx);
    assert_eq!(config(&d), external);
    assert_eq!(text(&view, cx), external);
    assert!(!shows(d.w, "code-conflict", cx));
    assert!(view.read_with(cx, |v, _| v.unsaved_code().next().is_none()));
}

#[gpui_kit::test]
fn two_quick_saves_write_both_texts(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "// one\n", cx);
    view.read_with(cx, |v, _| assert!(v.edits.is_empty()));
    d.w.update(cx, |_, window, cx| {
        let editor = view.read(cx).code_editor().unwrap();
        view.update(cx, |v, cx| v.save_code(true, window, cx));
        editor.update(cx, |e, cx| e.insert("// two\n", window, cx));
    })
    .unwrap();
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            assert_eq!(v.edits.len(), 1, "the first write still runs");
            v.save_code(true, window, cx);
        });
    })
    .unwrap();
    written_or_refused(&d, &view, cx);
    assert!(config(&d).contains("// two"), "{:?}", state(&view, cx));
    assert_eq!(state(&view, cx).0, "No problems.");
}

#[gpui_kit::test]
fn the_code_page_lists_each_theme_problem_in_its_file(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ light: { page: 'bad page', text: 'bad text' } });\n";
    let (d, view) = code(calls, COLORS, cx);
    wait(&d, cx, "both problems", |cx| {
        view.read_with(cx, |v, _| v.facts.theme_problems.len() == 2)
    });
    let (said, error) = state(&view, cx);
    assert!(
        error && said.contains("bad page") && said.contains("bad text"),
        "{said}"
    );
    assert_eq!(said.matches("Line 4:").count(), 2);
    click(d.w, "settings-All vaults", cx);
    assert_eq!(state(&view, cx), ("No problems.".into(), false));
}

#[gpui_kit::test]
fn a_click_on_the_second_problem_goes_to_its_line(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ light: { page: 'bad page' } });\n  yield* theme({ light: { text: 'bad text' } });\n";
    let (d, view) = code(calls, "", cx);
    wait(&d, cx, "both problems", |cx| {
        view.read_with(cx, |v, _| v.facts.theme_problems.len() == 2)
    });
    click(d.w, "code-problem-1", cx);
    let editor = editor(&view, cx);
    assert_eq!(editor.read_with(cx, |e, _| e.cursor_position().line), 4);
    let marked = view.read_with(cx, |v, _| v.code_problem_rows());
    assert_eq!(marked, [3, 4]);

    draw(d.w, cx);
    d.w.update(cx, |_, window, cx| window.focus_next(cx))
        .unwrap();
    draw(d.w, cx);
    keys(d.w, "enter", cx);
    assert_eq!(editor.read_with(cx, |e, _| e.cursor_position().line), 3);
}

#[gpui_kit::test]
fn an_error_goes_away_with_its_line(cx: &mut TestAppContext) {
    let (d, view) = code("  yield* theme({ modes: 1 });\n", "", cx);
    wait(&d, cx, "the error", |cx| state(&view, cx).1);
    let line = "  yield* theme({ modes: 1 });\n";
    let at = text(&view, cx).find(line).unwrap();
    let editor = editor(&view, cx);
    d.w.update(cx, |_, window, cx| {
        editor.update(cx, |e, cx| {
            e.focus(window, cx);
            e.set_selected_range(at..at + line.len(), cx);
            e.replace("", window, cx);
        });
    })
    .unwrap();
    draw(d.w, cx);
    keys(d.w, "secondary-s", cx);
    written(&d, &view, cx);
    wait(&d, cx, "the load", |cx| {
        view.read_with(cx, |v, _| v.settled)
    });
    let facts = d.ws.read_with(cx, |w, cx| w.script_facts(cx));
    assert_eq!(facts.theme_problems, [""; 0]);
    assert_eq!(state(&view, cx), ("No problems.".into(), false));
}

#[gpui_kit::test]
fn a_save_works_with_the_keyboard_out_of_the_text(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "// one\n", cx);
    keys(d.w, "escape", cx);
    keys(d.w, "secondary-s", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("// one"));
}

#[gpui_kit::test]
fn the_list_draws_the_rows_that_show(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "yield* ", cx);
    let count = list(&view, cx).len();
    assert!(count > 12, "{count}");
    let last = format!("item-{}", count - 1).leak();
    assert!(shows(d.w, "item-0", cx) && !shows(d.w, last, cx));
    keys(d.w, "up", cx);
    assert!(shows(d.w, last, cx) && !shows(d.w, "item-0", cx));
}

#[gpui_kit::test]
fn an_error_of_the_file_of_all_vaults_shows_there(cx: &mut TestAppContext) {
    let (d, view) = code(COLORS, "  theme({ mode: \"dark\" });\n", cx);
    click(d.w, "settings-All vaults", cx);
    wait(&d, cx, "the error", |cx| state(&view, cx).1);
    let (said, _) = state(&view, cx);
    assert!(
        said.starts_with("Line 4: not added: theme (global:config.ts:4)"),
        "{said}"
    );
    click(d.w, "settings-This vault", cx);
    assert_eq!(state(&view, cx), ("No problems.".into(), false));

    std::fs::write(
        cx.update(|cx| cx.global::<OwnDir>().0.join("config.ts")),
        "export default 1;\n",
    )
    .unwrap();
    cx.update(crate::shell::reload_scripts);
    click(d.w, "settings-All vaults", cx);
    wait(&d, cx, "the other error", |cx| {
        cx.executor().advance_clock(READ_EVERY);
        state(&view, cx).0.contains("must export one function*")
    });
    let (said, _) = state(&view, cx);
    assert!(said.starts_with("config.ts must export"), "{said}");
    click(d.w, "settings-This vault", cx);
    assert_eq!(state(&view, cx), ("No problems.".into(), false));

    let own = cx.update(|cx| cx.global::<OwnDir>().0.clone());
    write_config(&own, "");
    std::fs::write(d.root.join(".rnote/config.ts"), "export default 1;\n").unwrap();
    cx.update(crate::shell::reload_scripts);
    wait(&d, cx, "the error of the vault", |cx| {
        cx.executor().advance_clock(READ_EVERY);
        state(&view, cx).0.contains("must export one function*")
    });
    click(d.w, "settings-All vaults", cx);
    assert_eq!(state(&view, cx), ("No problems.".into(), false));
}

#[gpui_kit::test]
fn an_undo_never_makes_the_text_of_a_file_a_new_one(cx: &mut TestAppContext) {
    let (d, view) = code(COLORS, "", cx);
    let old = text(&view, cx);
    std::fs::remove_file(d.root.join(".rnote/config.ts")).unwrap();
    wait(&d, cx, "the read", |cx| {
        cx.executor().advance_clock(READ_EVERY);
        text(&view, cx) != old
    });
    let editor = editor(&view, cx);
    d.w.update(cx, |_, window, cx| {
        editor.update(cx, |e, cx| e.focus(window, cx))
    })
    .unwrap();
    draw(d.w, cx);
    keys(d.w, "secondary-z", cx);
    assert_eq!(text(&view, cx), old);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            let edits = v.edits.len();
            v.writes += 1;
            v.save_code(true, window, cx);
            v.writes -= 1;
            assert_eq!(v.edits.len(), edits + 1);
            let is_new = matches!(
                v.edits.back().map(|e| &e.kind),
                Some(EditKind::Code { is_new: true, .. })
            );
            assert!(!is_new, "the user did not write it");
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_question_goes_away_with_its_page(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    save_bad(&d, &view, cx);
    let ask = |cx: &mut TestAppContext| {
        keys(d.w, "secondary-,", cx);
        written_or_refused(&d, &view, cx);
        assert!(shows(d.w, "code-asks", cx));
    };
    ask(cx);
    click(d.w, "settings-All vaults", cx);
    assert!(!shows(d.w, "code-asks", cx), "that file has no typed text");
    ask(cx);
    keys(d.w, "secondary-s", cx);
    written_or_refused(&d, &view, cx);
    assert!(!shows(d.w, "code-asks", cx) && pane(d.w, cx).is_some());
    ask(cx);
    click(d.w, "nav-Notes", cx);
    keys(d.w, "escape", cx);
    written_or_refused(&d, &view, cx);
    let page = view.read_with(cx, |v, _| v.page);
    assert!(
        page == Page::Code && shows(d.w, "code-asks", cx),
        "a new close"
    );
}

#[gpui_kit::test]
fn an_undo_and_a_paste_open_no_list(cx: &mut TestAppContext) {
    let (d, view) = code("", "", cx);
    caret_after(&d, &view, "(function* () {\n", cx);
    typed(d.w, "yield* the", cx);
    assert!(!list(&view, cx).is_empty());
    keys(d.w, "escape backspace", cx);
    assert!(!text(&view, cx).contains("yield* the"));
    keys(d.w, "secondary-z", cx);
    assert!(text(&view, cx).contains("yield* the"));
    assert_eq!(list(&view, cx), [""; 0]);
    keys(d.w, "backspace", cx);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("e".into()));
    keys(d.w, "secondary-v", cx);
    assert!(text(&view, cx).contains("yield* the"));
    assert_eq!(list(&view, cx), [""; 0]);
    typed(d.w, "m", cx);
    assert_eq!(list(&view, cx), ["theme"]);
}
