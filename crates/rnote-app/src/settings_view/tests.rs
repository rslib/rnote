use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{
    Entity, Focusable, Global, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext,
    WindowHandle, px, size,
};
use rnote_client::script::ConfigScope;
use rnote_client::script::settings::{
    ATTACHMENTS, DAILY_DIR, ENCRYPTION, HIDE, LOCK_AFTER, TEMPLATES, setting,
};
use rnote_client::trust::CodeTrust;

use super::rows::{Control, Item, Row};
use super::{LastPage, Menu, Page, READ_EVERY, SettingsView};
use crate::shell::Shell;
use crate::workspace::in_process;
use crate::workspace::windows::{draw, setup, type_in};
use crate::workspace::wiring_tests::{Dir, answer_with, dir_vault, wait};

mod remember;
mod updates;

pub struct OwnDir(pub PathBuf);
impl Global for OwnDir {}

pub struct OpenedFile(pub PathBuf);
impl Global for OpenedFile {}

fn write_config(dir: &Path, calls: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let cmd = if calls.contains("cmd(") { "cmd, " } else { "" };
    let text = format!(
        "import {{ attachments, {cmd}config, daily, encryption, hide, key, templates, theme }} from \"rnote\";\n\nexport default config(function* () {{\n{calls}}});\n"
    );
    std::fs::write(dir.join("config.ts"), text).unwrap();
}

fn config(d: &Dir) -> String {
    std::fs::read_to_string(d.root.join(".rnote/config.ts")).unwrap()
}

/// A window on a vault with `calls` in its config, `global` in the one for all vaults and the
/// settings open.
fn open(calls: &str, global: &str, cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>) {
    cx.executor().allow_parking();
    let own = crate::test_dir();
    cx.update(|cx| cx.set_global(OwnDir(own.clone())));
    let d = dir_vault(&[("A.md", "alpha")], cx);
    cx.update(crate::actions::bind_keys);
    write_config(&d.root.join(".rnote"), calls);
    if !global.is_empty() {
        write_config(&own, global);
    }
    let trust = CodeTrust::new(None);
    trust.allow_always(&d.root).unwrap();
    answer_with(&d, trust, &own, cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the scripts", |cx| {
        d.ws.read_with(cx, |w, cx| w.script().is_ok() && w.script_facts(cx).runs)
    });
    let view = open_pane(d.w, cx);
    wait(&d, cx, "the files", |cx| {
        view.read_with(cx, |v, _| v.settled)
    });
    (d, view)
}

/// The settings open on the page of the last time, or on the notes when no test says one.
fn open_pane(w: WindowHandle<Shell>, cx: &mut TestAppContext) -> Entity<SettingsView> {
    cx.update(|cx| {
        if !cx.has_global::<LastPage>() {
            cx.set_global(LastPage(Page::Notes));
        }
    });
    w.update(cx, |_, window, _| window.activate_window())
        .unwrap();
    keys(w, "secondary-,", cx);
    pane(w, cx).expect("the settings")
}

fn pane(w: WindowHandle<Shell>, cx: &mut TestAppContext) -> Option<Entity<SettingsView>> {
    w.read_with(cx, |s, _| s.settings().cloned()).unwrap()
}

/// Presses `keys` and lets the last one go.
fn keys(w: WindowHandle<Shell>, keys: &'static str, cx: &mut TestAppContext) {
    draw(w, cx);
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.simulate_keystrokes(keys);
    let last = keys.split(' ').next_back().unwrap();
    if matches!(last, "enter" | "space") {
        let keystroke = Keystroke::parse(last).unwrap();
        vcx.simulate_event(KeyUpEvent { keystroke });
    }
    draw(w, cx);
}

fn click(w: WindowHandle<Shell>, what: &'static str, cx: &mut TestAppContext) {
    draw(w, cx);
    scroll_into_panel(w, what, cx);
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    let at = vcx.debug_bounds(what).expect(what).center();
    vcx.simulate_click(at, Modifiers::none());
    draw(w, cx);
}

/// Scrolls the page when `what` is under the end of the panel.
fn scroll_into_panel(w: WindowHandle<Shell>, what: &'static str, cx: &mut TestAppContext) {
    scroll_above(w, what, 0., cx);
}

/// Scrolls the page when `what` is less than `room` over the end of the panel.
fn scroll_above(w: WindowHandle<Shell>, what: &'static str, room: f32, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    let at = vcx.debug_bounds(what).expect(what).center().y;
    let end = vcx
        .debug_bounds("settings")
        .map(|panel| panel.bottom() - px(room));
    let Some((view, end)) = pane(w, cx).zip(end).filter(|(_, end)| at > *end) else {
        return;
    };
    view.update(cx, |v, cx| {
        let mut offset = v.scroll.offset();
        // Not higher, as the sample at the top of a page covers what scrolls under it.
        offset.y -= at - end + px(200. - room);
        v.scroll.set_offset(offset);
        cx.notify();
    });
    draw(w, cx);
}

/// Clicks beside the panel, under the row that moves the window.
fn click_outside(w: WindowHandle<Shell>, cx: &mut TestAppContext) {
    draw(w, cx);
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    let panel = vcx.debug_bounds("settings").expect("the panel");
    let at = panel.origin + gpui_kit::point(px(-10.), px(100.));
    vcx.simulate_click(at, Modifiers::none());
    draw(w, cx);
}

fn shows(w: WindowHandle<Shell>, what: &'static str, cx: &mut TestAppContext) -> bool {
    draw(w, cx);
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.debug_bounds(what).is_some()
}

fn input(
    w: WindowHandle<Shell>,
    view: &Entity<SettingsView>,
    path: &str,
    text: &str,
    cx: &mut TestAppContext,
) {
    w.update(cx, |_, window, cx| fill_in(view, path, text, window, cx))
        .unwrap();
    draw(w, cx);
}

fn fill_in(
    view: &Entity<SettingsView>,
    path: &str,
    text: &str,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) {
    view.update(cx, |v, cx| {
        let field = v.fields.iter().find(|f| f.setting.path == path).unwrap();
        let input = field.input.clone();
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |i, cx| i.replace_all(text.to_owned(), window, cx));
    });
}

fn row<R>(
    view: &Entity<SettingsView>,
    id: &str,
    cx: &TestAppContext,
    f: impl Fn(&Row) -> R,
) -> Option<R> {
    view.read_with(cx, |v, _| {
        v.items.iter().find_map(|item| match item {
            Item::Row(row) if row.id == id => Some(f(row)),
            _ => None,
        })
    })
}

/// What the control of a row says. A `*` marks a changed row.
fn says(view: &Entity<SettingsView>, id: &str, cx: &TestAppContext) -> String {
    let text = view.read_with(cx, |v, cx| {
        let field = v.fields.iter().find(|f| f.setting.path == id);
        field.map(|f| f.input.read(cx).value().to_string())
    });
    let said = row(view, id, cx, |row| {
        let control = match &row.control {
            Control::Switch { on, .. } => if *on { "on" } else { "off" }.into(),
            Control::Password => "masked".into(),
            Control::Field(_) => text.clone().unwrap(),
            Control::Choice { value, .. } => value.to_string(),
            Control::Button(text, _) | Control::Link(text, _) | Control::Text(text) => {
                text.to_string()
            }
            Control::State(state, ..) => state.to_string(),
            Control::Keys(keys) => keys.join(" "),
            Control::None => String::new(),
        };
        format!("{control}{}", if row.changed { "*" } else { "" })
    });
    said.unwrap_or_else(|| "no row".into())
}

fn toast(view: &Entity<SettingsView>, cx: &TestAppContext) -> Option<(String, bool)> {
    view.read_with(cx, |v, _| {
        v.toast.as_ref().map(|t| (t.text.clone(), t.refused))
    })
}

fn written(d: &Dir, view: &Entity<SettingsView>, cx: &mut TestAppContext) {
    wait(d, cx, "the write", |cx| {
        view.read_with(cx, |v, _| v.edits.is_empty() && v.settled && !v.reading)
    });
}

#[gpui_kit::test]
fn the_keys_open_and_close_the_settings_with_no_vault(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    cx.update(crate::actions::bind_keys);
    let own = crate::test_dir();
    cx.update(|cx| cx.set_global(OwnDir(own.clone())));
    let w = cx.add_window(|window, cx| Shell::new(None, None, window, cx));
    let view = open_pane(w, cx);
    assert!(shows(w, "settings", cx));
    assert!(!shows(w, "settings-This vault", cx));
    assert!(shows(w, "settings-All vaults", cx));

    input(w, &view, DAILY_DIR, "Journal", cx);
    keys(w, "enter", cx);
    cx.run_until_parked();
    let text = std::fs::read_to_string(own.join("config.ts")).unwrap();
    assert!(text.contains(r#"daily({ dir: "Journal" })"#), "{text}");
    assert_eq!(says(&view, DAILY_DIR, cx), "Journal*");
    let (said, refused) = toast(&view, cx).unwrap();
    assert!(
        said.starts_with("Saved in ") && said.ends_with("config.ts, line 4"),
        "{said}"
    );
    assert!(!refused);

    keys(w, "secondary-,", cx);
    assert!(pane(w, cx).is_none() && !shows(w, "settings", cx));
    open_pane(w, cx);
    keys(w, "escape", cx);
    assert!(pane(w, cx).is_none());
}

#[gpui_kit::test]
fn closing_the_settings_gives_back_the_note_and_the_caret(cx: &mut TestAppContext) {
    let (d, _) = open("", "", cx);
    keys(d.w, "escape", cx);
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| w.focus_active_editor(window, cx))
    })
    .unwrap();
    keys(d.w, "right right", cx);
    let focus =
        |cx: &mut TestAppContext| d.w.update(cx, |_, window, cx| window.focused(cx)).unwrap();
    let before = focus(cx);
    for close in ["escape", "secondary-,", "cross", "outside"] {
        open_pane(d.w, cx);
        assert_ne!(focus(cx), before);
        match close {
            "cross" => click(d.w, "settings-close", cx),
            "outside" => click_outside(d.w, cx),
            key => keys(d.w, key, cx),
        }
        assert!(pane(d.w, cx).is_none(), "{close}");
        assert_eq!(focus(cx), before, "{close}");
    }
    type_in(&d.ws, "X", cx);
    let text = d.ws.read_with(cx, |w, cx| w.active_note_text(cx));
    assert_eq!(text.as_deref(), Some("alXpha"));
}

#[gpui_kit::test]
fn a_click_outside_closes_an_open_list_first(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    view.update(cx, |v, cx| {
        v.menu = Some(Menu { item: 0, at: 0 });
        cx.notify();
    });
    click_outside(d.w, cx);
    assert!(view.read_with(cx, |v, _| v.menu.is_none()));
    assert!(pane(d.w, cx).is_some());
    click_outside(d.w, cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn the_settings_are_a_panel_and_fill_a_small_window(cx: &mut TestAppContext) {
    let (d, _) = open("", "", cx);
    for (width, height, fills) in [
        (1280., 820., false),
        (700., 820., true),
        (1280., 480., true),
    ] {
        let room = gpui_kit::size(px(width), px(height));
        cx.simulate_window_resize(d.w.into(), room);
        draw(d.w, cx);
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        let area = vcx.debug_bounds("settings").unwrap();
        assert_eq!(area.size == room, fills, "{width} {height}");
        assert_eq!(shows(d.w, "settings-close", cx), !fills);
        assert_eq!(shows(d.w, "nav-Back to notes", cx), fills);
        assert_eq!(
            shows(d.w, "tab-0-A.md", cx),
            !fills,
            "the note is behind it"
        );
    }
    click(d.w, "nav-Back to notes", cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn unsaved_edits_are_said_over_the_settings(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    type_in(&d.ws, "X", cx);
    input(d.w, &view, DAILY_DIR, "Journal", cx);
    d.w.update(cx, |s, window, cx| {
        view.update(cx, |v, cx| v.commit_all(window, cx));
        s.warn_unsaved("Then.", cx);
    })
    .unwrap();
    let (said, refused) = toast(&view, cx).unwrap();
    let all = ", the settings are not saved. Then.";
    assert!(
        refused && said.contains("A.md") && said.ends_with(all),
        "{said}"
    );
}

#[gpui_kit::test]
fn a_text_field_writes_once(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    let before = config(&d);
    input(d.w, &view, DAILY_DIR, "Journal/", cx);
    assert_eq!(config(&d), before, "not while someone types");
    keys(d.w, "enter", cx);
    written(&d, &view, cx);
    let after = config(&d);
    assert!(after.contains(r#"daily({ dir: "Journal" })"#), "{after}");
    let said = "Saved in .rnote/config.ts, line 4".to_string();
    assert_eq!(toast(&view, cx), Some((said, false)));
    let writes = view.read_with(cx, |v, _| v.writes);

    input(d.w, &view, TEMPLATES, "Forms", cx);
    written(&d, &view, cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.writes),
        writes,
        "the first field is done"
    );
    keys(d.w, "tab", cx);
    written(&d, &view, cx);
    assert!(
        config(&d).contains(r#"templates("Forms")"#),
        "a lost focus writes"
    );
    assert_eq!(view.read_with(cx, |v, _| v.writes), writes + 2);

    input(d.w, &view, DAILY_DIR, "daily", cx);
    keys(d.w, "escape", cx);
    wait(&d, cx, "the write after the close", |_| {
        !config(&d).contains("Journal")
    });
}

#[gpui_kit::test]
fn a_quit_writes_the_text_of_a_field(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    input(d.w, &view, DAILY_DIR, "Journal", cx);
    cx.update(crate::shell::quit);
    wait(&d, cx, "the write", |_| config(&d).contains("\"Journal\""));
}

#[gpui_kit::test]
fn a_closing_window_waits_for_the_text_of_a_field(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    input(d.w, &view, DAILY_DIR, "Journal", cx);
    assert!(!VisualTestContext::from_window(d.w.into(), cx).simulate_close());
    for _ in 0..1000 {
        cx.run_until_parked();
        if d.w.read_with(cx, |_, _| ()).is_err() {
            break;
        }
        // As fast as the real time, because the save has a limit.
        cx.executor().advance_clock(Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        d.w.read_with(cx, |_, _| ()).is_err(),
        "it closes at the end"
    );
    assert!(config(&d).contains("\"Journal\""));
}

#[gpui_kit::test]
fn a_refused_text_keeps_the_window_the_settings_and_the_app_open_once(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    let before = config(&d);
    let refused = |cx: &TestAppContext| toast(&view, cx).is_some_and(|(_, refused)| refused);

    input(d.w, &view, DAILY_DIR, "../out", cx);
    keys(d.w, "escape", cx);
    assert!(refused(cx) && pane(d.w, cx).is_some());

    view.update(cx, |v, _| v.toast = None);
    input(d.w, &view, DAILY_DIR, "../out", cx);
    cx.update(crate::shell::quit);
    cx.run_until_parked();
    assert!(refused(cx) && pane(d.w, cx).is_some());

    view.update(cx, |v, _| v.toast = None);
    input(d.w, &view, DAILY_DIR, "../out", cx);
    assert!(!VisualTestContext::from_window(d.w.into(), cx).simulate_close());
    assert!(refused(cx));
    assert_eq!(config(&d), before);
    assert!(VisualTestContext::from_window(d.w.into(), cx).simulate_close());
}

#[gpui_kit::test]
fn a_click_that_refuses_a_text_does_not_hide_why(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    let why = "must be a folder in the vault";
    for to in ["nav-Agents", "settings-All vaults"] {
        click(d.w, "nav-Notes", cx);
        view.update(cx, |v, _| v.toast = None);
        input(d.w, &view, DAILY_DIR, "../out", cx);
        click(d.w, to, cx);
        let (said, refused) = toast(&view, cx).expect(to);
        assert!(refused && said.contains(why), "{to}: {said}");
    }
    input(d.w, &view, TEMPLATES, "../out", cx);
    view.update(cx, |v, _| v.toast = None);
    click_outside(d.w, cx);
    let (said, refused) = toast(&view, cx).expect("why it stays");
    assert!(refused && said.contains(why), "{said}");
    assert!(pane(d.w, cx).is_some(), "the text is still there");
    click_outside(d.w, cx);
    assert!(pane(d.w, cx).is_none());

    let view = open_pane(d.w, cx);
    click(d.w, "nav-Notes", cx);
    input(d.w, &view, DAILY_DIR, "../out", cx);
    d.w.update(cx, |s, window, cx| s.show_notes(window, cx))
        .unwrap();
    draw(d.w, cx);
    assert!(pane(d.w, cx).is_none());
    let (said, _) = d.ws.read_with(cx, |w, cx| w.notice(cx)).unwrap();
    assert!(said.contains(why), "{said}");
}

#[gpui_kit::test]
fn a_note_that_opens_behind_the_settings_waits_for_the_keyboard(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    let has_keyboard = |cx: &mut TestAppContext| {
        let has = d.w.update(cx, |_, window, cx| {
            view.focus_handle(cx).contains_focused(window, cx)
        });
        has.unwrap()
    };
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    assert!(has_keyboard(cx));
    keys(d.w, "escape", cx);
    assert!(pane(d.w, cx).is_none(), "the settings still take the keys");
    draw(d.w, cx);
    let in_note = d.w.update(cx, |_, window, cx| {
        let ed = d.ws.read(cx).focused_editor();
        ed.is_some_and(|ed| ed.focus_handle(cx).is_focused(window))
    });
    assert!(in_note.unwrap(), "then the note takes it");
}

#[gpui_kit::test]
fn a_click_on_the_top_row_closes_and_a_second_press_does_not(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    let press = |count: usize, cx: &mut TestAppContext| {
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        vcx.simulate_event(gpui_kit::MouseDownEvent {
            position: gpui_kit::point(px(10.), px(300.)),
            button: gpui_kit::MouseButton::Left,
            click_count: count,
            ..Default::default()
        });
        draw(d.w, cx);
    };
    input(d.w, &view, DAILY_DIR, "../out", cx);
    press(1, cx);
    press(2, cx);
    let top = gpui_kit::point(px(600.), px(10.));
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_event(gpui_kit::MouseDownEvent {
        position: top,
        button: gpui_kit::MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    vcx.simulate_event(gpui_kit::MouseUpEvent {
        position: top,
        button: gpui_kit::MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    draw(d.w, cx);
    assert!(
        pane(d.w, cx).is_some(),
        "why the text was refused still shows"
    );
    input(d.w, &view, DAILY_DIR, "daily", cx);
    let tiling = gpui_kit::Tiling::tiled();
    cx.simulate_window_decorations_change(d.w.into(), gpui_kit::Decorations::Client { tiling });
    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let left = gpui_kit::MouseButton::Left;
    vcx.simulate_mouse_down(top, left, Modifiers::none());
    let to = top + gpui_kit::point(px(30.), px(0.));
    vcx.simulate_mouse_move(to, left, Modifiers::none());
    vcx.simulate_mouse_up(top, left, Modifiers::none());
    draw(d.w, cx);
    assert!(pane(d.w, cx).is_some(), "a drag moves the window");
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_click(top, Modifiers::none());
    draw(d.w, cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn a_smaller_window_keeps_what_is_typed_in_the_settings(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    input(d.w, &view, DAILY_DIR, "Typed", cx);
    for width in [700., 1200.] {
        cx.simulate_window_resize(d.w.into(), size(px(width), px(700.)));
        draw(d.w, cx);
        assert_eq!(says(&view, DAILY_DIR, cx), "Typed", "{width}");
    }
}

#[gpui_kit::test]
fn a_click_beside_the_finder_keeps_the_settings(cx: &mut TestAppContext) {
    let (d, _) = open("", "", cx);
    keys(d.w, "secondary-k", cx);
    assert!(shows(d.w, "under-finder", cx));
    click_outside(d.w, cx);
    assert!(!shows(d.w, "under-finder", cx) && pane(d.w, cx).is_some());
    click_outside(d.w, cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn a_refusal_after_the_close_shows_with_no_vault(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    cx.update(crate::actions::bind_keys);
    let own = crate::test_dir();
    cx.update(|cx| cx.set_global(OwnDir(own.clone())));
    let w = cx.add_window(|window, cx| Shell::new(None, None, window, cx));
    let view = open_pane(w, cx);
    cx.run_until_parked();
    input(w, &view, DAILY_DIR, "Journal", cx);
    write_config(&own, "");
    keys(w, "escape", cx);
    cx.run_until_parked();
    let again = pane(w, cx).expect("the settings again");
    assert!(again != view && toast(&again, cx).unwrap().1);
    keys(w, "escape", cx);
    assert!(pane(w, cx).is_none(), "it was said once");

    for refuse in ["escape", "enter"] {
        let view = open_pane(w, cx);
        cx.run_until_parked();
        input(w, &view, DAILY_DIR, "../out", cx);
        keys(w, refuse, cx);
        assert!(pane(w, cx).is_some() && toast(&view, cx).unwrap().1);
        keys(w, "escape", cx);
        assert!(pane(w, cx).is_none(), "{refuse}");
    }
}

#[gpui_kit::test]
async fn a_quit_takes_the_text_of_a_field_in_a_window_of_the_app(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let own = crate::test_dir();
    cx.update(|cx| {
        crate::actions::bind_keys(cx);
        cx.set_global(OwnDir(own.clone()));
        cx.set_global(LastPage(Page::Notes));
    });
    // The other tests have no `Root` around the view, and the app has.
    let opening = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, |window, cx| {
            gpui_kit::AppContext::new(cx, |cx| Shell::new(None, None, window, cx))
        })
    });
    let (w, shell) = opening.await.unwrap();
    let mut vcx = VisualTestContext::from_window(w, cx);
    vcx.simulate_keystrokes("secondary-,");
    vcx.run_until_parked();
    let view = shell.read_with(cx, |s, _| s.settings().cloned()).unwrap();
    w.update(cx, |_, window, cx| {
        fill_in(&view, DAILY_DIR, "../out", window, cx)
    })
    .unwrap();
    cx.update(crate::shell::quit);
    cx.run_until_parked();
    assert!(toast(&view, cx).unwrap().1, "a wrong text stops the quit");
}

#[gpui_kit::test]
fn letters_after_return_stay(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    input(d.w, &view, DAILY_DIR, "Journal/", cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.commit_all(window, cx);
            let field = v.fields.iter().find(|f| f.setting.path == DAILY_DIR);
            let field = field.unwrap().input.clone();
            assert_eq!(field.read(cx).value().as_str(), "Journal");
            field.update(cx, |i, cx| i.replace_all("Journals".to_owned(), window, cx));
        });
    })
    .unwrap();
    written(&d, &view, cx);
    assert_eq!(says(&view, DAILY_DIR, cx), "Journals*");
    assert!(config(&d).contains("\"Journal\""));
}

#[gpui_kit::test]
fn a_change_is_written_after_the_window_left_the_vault(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    let other = crate::test_dir();
    input(d.w, &view, DAILY_DIR, "Journal", cx);
    d.w.update(cx, |s, window, cx| {
        view.update(cx, |v, cx| v.read(false, window, cx));
        s.open_vault(other.to_string_lossy().into(), None, window, cx);
    })
    .unwrap();
    for _ in 0..1000 {
        cx.run_until_parked();
        if config(&d).contains("\"Journal\"") {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the change is lost");
}

#[gpui_kit::test]
fn settings_that_closed_finish_every_write(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    input(d.w, &view, DAILY_DIR, "Journal", cx);
    let theirs = format!("{}\n", config(&d));
    std::fs::write(d.root.join(".rnote/config.ts"), theirs).unwrap();
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.commit_all(window, cx);
            let field = v.fields.iter().find(|f| f.setting.path == TEMPLATES);
            let field = field.unwrap().input.clone();
            field.update(cx, |i, cx| i.replace_all("Forms".to_owned(), window, cx));
        });
        window.dispatch_action(Box::new(crate::actions::ToggleSettings), cx);
    })
    .unwrap();
    drop(view);
    wait(&d, cx, "the second write", |_| config(&d).contains("Forms"));
    let left = d.ws.read_with(cx, |w, cx| w.notice(cx));
    assert!(left.is_some(), "the refusal of the first one is said");
}

#[gpui_kit::test]
fn a_refusal_puts_the_value_back(cx: &mut TestAppContext) {
    let (d, view) = open("  yield* daily({ dir: \"Journal\" });\n", "", cx);
    let before = config(&d);
    input(d.w, &view, DAILY_DIR, "../out", cx);
    keys(d.w, "enter", cx);
    let (why, refused) = toast(&view, cx).unwrap();
    assert!(
        refused && why.contains("must be a folder in the vault"),
        "{why}"
    );
    assert_eq!(says(&view, DAILY_DIR, cx), "Journal*");
    assert_eq!(config(&d), before);

    let theirs = before.replace("Journal", "Diary");
    std::fs::write(d.root.join(".rnote/config.ts"), &theirs).unwrap();
    input(d.w, &view, DAILY_DIR, "Mine", cx);
    keys(d.w, "enter", cx);
    wait(&d, cx, "the refusal", |cx| {
        view.read_with(cx, |v, _| {
            v.toast.as_ref().is_some_and(|t| t.refused) && !v.reading
        })
    });
    assert_eq!(config(&d), theirs, "the change of the other app stays");
    assert_eq!(says(&view, DAILY_DIR, cx), "Diary*");
}

#[gpui_kit::test]
fn the_search_shows_rows_of_all_pages(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    keys(d.w, "/", cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("folder");
    let titles = |cx: &TestAppContext| {
        view.read_with(cx, |v, _| {
            let titles = v.items.iter().filter_map(|item| match item {
                Item::Title(text) => Some(text.to_string()),
                _ => None,
            });
            titles.collect::<Vec<_>>()
        })
    };
    assert_eq!(
        titles(cx),
        [
            "Notes / Daily note",
            "Notes / Files",
            "Agents / What agents may do"
        ]
    );
    assert_eq!(says(&view, DAILY_DIR, cx), "daily");
    keys(d.w, "down", cx);
    let at =
        d.w.update(cx, |_, window, cx| view.read(cx).focused_item(window, cx));
    assert_eq!(at.unwrap(), Some(1), "the first row is after its title");
    keys(d.w, "up", cx);
    vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("zzz");
    assert!(shows(d.w, "settings-nothing", cx));

    keys(d.w, "escape", cx);
    assert!(
        pane(d.w, cx).is_some(),
        "the first Escape only clears the text"
    );
    assert_eq!(titles(cx), ["Daily note", "Files"]);
    keys(d.w, "down secondary-f", cx);
    let search = view.read_with(cx, |v, cx| v.search.focus_handle(cx));
    let focused = d.w.update(cx, |_, window, _| search.is_focused(window));
    assert!(focused.unwrap());
    keys(d.w, "escape", cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn a_value_of_all_vaults_is_the_start_value_of_a_vault(cx: &mut TestAppContext) {
    let global = "  yield* daily({ dir: \"Journal\" });\n";
    let (d, view) = open("", global, cx);
    assert_eq!(says(&view, DAILY_DIR, cx), "Journal");
    input(d.w, &view, DAILY_DIR, "Mine", cx);
    click(d.w, "settings-All vaults", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("Mine"), "{}", config(&d));
    assert_eq!(says(&view, DAILY_DIR, cx), "Journal*");
    input(d.w, &view, TEMPLATES, "Forms", cx);
    keys(d.w, "enter", cx);
    written(&d, &view, cx);
    let own = cx.update(|cx| cx.global::<OwnDir>().0.join("config.ts"));
    let text = std::fs::read_to_string(own).unwrap();
    assert!(text.contains(r#"templates("Forms")"#), "{text}");
    wait(&d, cx, "the scripts to load again", |cx| {
        d.ws.read_with(cx, |w, cx| {
            w.script_facts(cx).config.templates_dir == "Forms"
        })
    });

    click(d.w, "settings-This vault", cx);
    assert_eq!(says(&view, TEMPLATES, cx), "Forms");
    assert_eq!(says(&view, DAILY_DIR, cx), "Mine*");
    click(d.w, "reset-daily.dir", cx);
    assert_eq!(says(&view, DAILY_DIR, cx), "Journal", "at once");
    written(&d, &view, cx);
    assert!(!config(&d).contains("Mine"));
}

#[gpui_kit::test]
fn a_value_from_code_has_a_link_to_its_line(cx: &mut TestAppContext) {
    let calls = "  yield* attachments((note) => \"Files\");\n  yield* hide(\"Private\");\n  yield* hide(\"Work\");\n";
    let (d, view) = open(
        calls,
        "  const dir = \"J\";\n  yield* daily({ dir });\n",
        cx,
    );
    assert_eq!(says(&view, ATTACHMENTS, cx), "Set by code, line 4");
    assert_eq!(
        says(&view, DAILY_DIR, cx),
        "Set by code in All vaults, line 5"
    );
    let at = |cx: &TestAppContext| {
        view.read_with(cx, |v, cx| {
            let editor = v.code_editor().expect("the text");
            (v.page, v.scope, editor.read(cx).cursor_position().line)
        })
    };
    click(d.w, "control-attachments", cx);
    assert_eq!(at(cx), (Page::Code, ConfigScope::Vault, 3));
    click(d.w, "nav-Notes", cx);
    click(d.w, "control-daily.dir", cx);
    assert_eq!(at(cx), (Page::Code, ConfigScope::Global, 4));

    click(d.w, "settings-This vault", cx);
    click(d.w, "nav-Agents", cx);
    assert_eq!(says(&view, HIDE, cx), "Set by code, line 6");
    let help = row(&view, HIDE, cx, |row| row.help.to_string());
    assert_eq!(help.as_deref(), Some("Agents cannot see Private, Work."));
    assert_eq!(says(&view, "rules", cx), "No rules yet. Write one");
}

#[gpui_kit::test]
fn a_value_of_an_extension_is_set_by_code(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    assert_eq!(says(&view, TEMPLATES, cx), "templates");
    let folder = d.root.join(".rnote/extensions");
    std::fs::create_dir_all(&folder).unwrap();
    let text = "import { config, templates } from \"rnote\";\n\nexport default config(function* () {\n  yield* templates(\"Ext\");\n});\n";
    std::fs::write(folder.join("x.ts"), text).unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the extension", |cx| {
        says(&view, TEMPLATES, cx) == "Set by code"
    });
}

#[gpui_kit::test]
fn scripts_that_do_not_load_say_nothing_about_a_value(cx: &mut TestAppContext) {
    let (d, view) = open("  yield* hide(\"Private\");\n", "", cx);
    let broken = config(&d).replace("});", "  yield* templates(\"Forms\");\n  nothing();\n});");
    std::fs::write(d.root.join(".rnote/config.ts"), broken).unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the failed load", |cx| {
        d.ws.read_with(cx, |w, cx| {
            !w.script_facts(cx).loaded && w.notice(cx).is_some()
        })
    });
    cx.executor().advance_clock(READ_EVERY);
    cx.run_until_parked();
    assert_eq!(says(&view, TEMPLATES, cx), "Forms*");
    assert!(shows(d.w, "settings-problem", cx));
    click(d.w, "nav-Agents", cx);
    assert_eq!(says(&view, HIDE, cx), "Private");
}

#[gpui_kit::test]
fn a_problem_of_the_file_for_all_vaults_shows_in_a_vault(cx: &mut TestAppContext) {
    let global = "  if (Date.now() < 0) {\n    yield* encryption();\n  }\n";
    let (d, view) = open("", global, cx);
    click(d.w, "nav-Secret notes", cx);
    let link = "Set by code in All vaults, line 5";
    assert_eq!(says(&view, ENCRYPTION, cx), link, "it may be off");
    assert_eq!(says(&view, LOCK_AFTER, cx), "no row");

    let own = view.read_with(cx, |v, _| v.own_dir.clone()).unwrap();
    std::fs::write(own.join("config.ts"), "export default 1;\n").unwrap();
    cx.executor().advance_clock(READ_EVERY);
    cx.run_until_parked();
    assert!(shows(d.w, "settings-problem", cx));
    assert_eq!(says(&view, ENCRYPTION, cx), "Set by code in All vaults");
}

#[gpui_kit::test]
fn the_switch_and_the_list_change_the_config(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    click(d.w, "nav-Secret notes", cx);
    assert_eq!(says(&view, ENCRYPTION, cx), "off");
    assert_eq!(says(&view, LOCK_AFTER, cx), "no row");
    keys(d.w, "down space", cx);
    assert_eq!(says(&view, ENCRYPTION, cx), "on", "at once");
    written(&d, &view, cx);
    assert!(config(&d).contains("yield* encryption("), "{}", config(&d));
    assert_eq!(says(&view, LOCK_AFTER, cx), "5 minutes");
    assert_eq!(says(&view, "password", cx), "Change...");

    keys(d.w, "down space", cx);
    assert!(shows(d.w, "value-10 minutes", cx));
    keys(d.w, "down enter", cx);
    assert!(!shows(d.w, "value-10 minutes", cx));
    written(&d, &view, cx);
    assert_eq!(says(&view, LOCK_AFTER, cx), "10 minutes*");
    click(d.w, "control-encryption.lockAfter", cx);
    // News that comes in keeps the open list.
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.show(window, cx))
    })
    .unwrap();
    click(d.w, "value-5 minutes", cx);
    written(&d, &view, cx);
    assert!(
        !config(&d).contains("lockAfter"),
        "the start value needs no text"
    );
    click(d.w, "control-encryption.lockAfter", cx);
    assert!(shows(d.w, "value-10 minutes", cx));
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            let ten = Some("10 minutes".into());
            v.change(setting(LOCK_AFTER).unwrap(), ten, window, cx)
        })
    })
    .unwrap();
    assert!(!shows(d.w, "value-10 minutes", cx), "the value is another");
    written(&d, &view, cx);
    click(d.w, "control-encryption.lockAfter", cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.set_scope(ConfigScope::Global, window, cx))
    })
    .unwrap();
    assert!(!shows(d.w, "value-10 minutes", cx), "the file is another");
    click(d.w, "settings-This vault", cx);

    click(d.w, "control-password", cx);
    assert!(pane(d.w, cx).is_none());
    let page = d.ws.read_with(cx, |w, _| w.current().map(str::to_string));
    assert_eq!(page.as_deref(), Some("@secret/Change main password"));
}

#[gpui_kit::test]
fn a_typed_setting_is_saved_before_its_vault_closes(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    input(d.w, &view, DAILY_DIR, "Journal", cx);
    let path = d.root.to_string_lossy().into_owned();
    d.w.update(cx, |shell, window, cx| shell.close_vault(path, window, cx))
        .unwrap();
    wait(&d, cx, "the vault to close", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        d.w.read_with(cx, |shell, _| shell.workspace().is_none())
            .unwrap()
    });
    assert!(config(&d).contains(r#"dir: "Journal""#), "{}", config(&d));
}

#[gpui_kit::test]
fn scripts_that_wait_are_said_once_and_run_only_after_an_answer(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "alpha")], cx);
    cx.update(crate::actions::bind_keys);
    write_config(
        &d.root.join(".rnote"),
        "  yield* daily({ dir: \"Journal\" });\n",
    );
    let own = crate::test_dir();
    let trust = CodeTrust::new(None);
    answer_with(&d, trust.clone(), &own, cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    let waits = |cx: &TestAppContext| d.ws.read_with(cx, |w, cx| w.script_facts(cx).waits);
    wait(&d, cx, "the question", |cx| waits(cx));
    let view = open_pane(d.w, cx);
    assert!(shows(d.w, "settings-waits", cx));
    assert_eq!(says(&view, DAILY_DIR, cx), "Journal*", "the file says it");
    click(d.w, "nav-Scripts", cx);
    assert!(!shows(d.w, "settings-waits", cx), "the row says it there");
    assert_eq!(says(&view, "scripts", cx), "Not allowed");
    click(d.w, "nav-Notes", cx);
    click(d.w, "review", cx);
    assert!(pane(d.w, cx).is_none(), "the question is over the note");
    assert!(waits(cx) && !trust.always_allows(&d.root));

    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    d.ws.update(cx, |w, cx| w.allow_vault_code(true, cx));
    wait(&d, cx, "the scripts", |cx| !waits(cx));
    let view = open_pane(d.w, cx);
    click(d.w, "nav-Scripts", cx);
    assert_eq!(says(&view, "scripts", cx), "Always allowed");
    click(d.w, "control-scripts", cx);
    wait(&d, cx, "the stop", |cx| {
        says(&view, "scripts", cx) == "Not allowed"
    });
}

#[gpui_kit::test]
fn the_internet_switch_keeps_its_answer_on_this_mac(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    let file = crate::test_dir().join("network.json");
    let store = rnote_client::trust::TrustStore::new(file);
    cx.update(|cx| in_process::change(&d.ws, |p| p.network = Some(store.clone()), cx));
    click(d.w, "nav-Scripts", cx);
    assert_eq!(says(&view, "internet", cx), "off");
    click(d.w, "control-internet", cx);
    wait(&d, cx, "the switch", |cx| {
        says(&view, "internet", cx) == "on"
    });
    assert!(store.is_trusted(&d.root));
    click(d.w, "control-internet", cx);
    wait(&d, cx, "the switch", |cx| {
        says(&view, "internet", cx) == "off"
    });
    assert!(!store.is_trusted(&d.root));
}

#[gpui_kit::test]
fn a_change_from_outside_shows_while_the_settings_are_open(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    write_config(
        &d.root.join(".rnote"),
        "  yield* daily({ dir: \"Theirs\" });\n",
    );
    cx.executor().advance_clock(READ_EVERY);
    cx.run_until_parked();
    assert_eq!(says(&view, DAILY_DIR, cx), "Theirs*");
    input(d.w, &view, TEMPLATES, "Forms", cx);
    keys(d.w, "enter", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("Theirs") && config(&d).contains("Forms"));

    input(d.w, &view, DAILY_DIR, "Mine", cx);
    let theirs = config(&d).replace("Theirs", "Other");
    std::fs::write(d.root.join(".rnote/config.ts"), theirs).unwrap();
    cx.executor().advance_clock(READ_EVERY);
    cx.run_until_parked();
    assert_eq!(says(&view, DAILY_DIR, cx), "Mine*", "typed text stays");

    std::fs::write(d.root.join(".rnote/config.ts"), "export default 1;\n").unwrap();
    cx.executor().advance_clock(READ_EVERY);
    cx.run_until_parked();
    assert!(shows(d.w, "settings-problem", cx));
}

#[gpui_kit::test]
fn the_keyboard_page_shows_the_keys_of_now(cx: &mut TestAppContext) {
    let (d, view) = open("  yield* key(\"cmd-shift-9\", \"new-note\");\n", "", cx);
    d.w.update(cx, |_, window, _| window.activate_window())
        .unwrap();
    wait(&d, cx, "the keys", |cx| {
        view.read_with(cx, |v, _| !v.facts.keys.is_empty())
    });
    click(d.w, "nav-Keyboard", cx);
    let line = |name: &str, cx: &TestAppContext| {
        view.read_with(cx, |v, _| {
            v.items.iter().find_map(|item| match item {
                Item::Row(row) if row.name == name => match &row.control {
                    Control::Keys(keys) => Some((keys.len(), row.changed)),
                    _ => Some((0, row.changed)),
                },
                _ => None,
            })
        })
    };
    let first = view.read_with(cx, |v, _| {
        let rows = v.items.iter().filter_map(|item| match item {
            Item::Row(row) => Some(row.name.clone()),
            _ => None,
        });
        rows.take(2).collect::<Vec<_>>()
    });
    assert_eq!(
        first,
        ["Open anything", "New note"],
        "the common ones first"
    );
    assert_eq!(line("Settings", cx), Some((1, false)));
    assert_eq!(line("New Board", cx), Some((0, false)));
    assert!(line("New note", cx).unwrap().1, "the config set a key");
    assert!(
        !shows(d.w, "settings-This vault", cx),
        "nothing to pick here"
    );
}

#[gpui_kit::test]
fn a_small_window_shows_icons_and_the_search_on_demand(cx: &mut TestAppContext) {
    let (d, view) = open("", "", cx);
    cx.simulate_window_resize(d.w.into(), size(px(640.), px(600.)));
    assert!(!shows(d.w, "settings-search", cx));
    keys(d.w, "secondary-f", cx);
    assert!(shows(d.w, "settings-search", cx));
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("lock");
    assert_eq!(says(&view, ENCRYPTION, cx), "off");
    click(d.w, "nav-About", cx);
    assert!(view.read_with(cx, |v, _| v.page == Page::About && v.query.is_empty()));
    assert!(view.read_with(cx, |v, _| v.scope == ConfigScope::Vault));
}

mod appearance;
mod code;
#[cfg(target_os = "macos")]
mod pictures;
