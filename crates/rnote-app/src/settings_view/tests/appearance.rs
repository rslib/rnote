//! The Appearance page.

use gpui_kit::component::input::{Search, Undo};
use gpui_kit::{ClipboardItem, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};
use rnote_client::script::theme::{ColorName, FontName, Mode, Part, ThemeValues};
use serde_json::{Value, json};

use super::super::appearance::rows::PartValue;
use super::*;
use crate::fonts;
use crate::theme::{Color, Look};

mod controls;
mod offers;
mod skins;

fn open_look(calls: &str, global: &str, cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>) {
    cx.update(|cx| {
        cx.set_global(LastPage(Page::Appearance));
        let all = ["Georgia", "Menlo", "Avenir", "Monaco", "Zapfino"];
        fonts::tests::install(&all, &["Monaco", "Menlo"], cx);
    });
    let (d, view) = open(calls, global, cx);
    wait(&d, cx, "the theme", |cx| {
        d.ws.read_with(cx, |w, cx| w.script_facts(cx).theme.is_some())
    });
    cx.simulate_window_resize(d.w.into(), size(px(1100.), px(860.)));
    draw(d.w, cx);
    (d, view)
}

fn own_config(cx: &TestAppContext) -> String {
    let path = cx.read(|cx| cx.global::<OwnDir>().0.join("config.ts"));
    std::fs::read_to_string(path).unwrap_or_default()
}

fn value(view: &Entity<SettingsView>, path: &str, cx: &TestAppContext) -> Option<Value> {
    let part = Part::all().find(|part| part.field() == path).expect(path);
    view.read_with(cx, |v, _| v.look.values().get(part))
}

/// What the row of a part says: its name, a `*` for an own value, its problem and its link.
fn part(view: &Entity<SettingsView>, name: &str, cx: &TestAppContext) -> String {
    view.read_with(cx, |v, _| {
        let row = v.items.iter().find_map(|item| match item {
            Item::Part(row) if row.part.setting().name == name => Some(row),
            _ => None,
        });
        let Some(row) = row else {
            return "no row".into();
        };
        let value = match &row.value {
            PartValue::Color { color, .. } => color.hex(),
            PartValue::Font(font) => font.to_string(),
            PartValue::ListLines(lines) => format!("{lines:?}"),
            PartValue::Size => v
                .look
                .values()
                .get(row.part)
                .unwrap_or_default()
                .to_string(),
        };
        let link = row.link.as_ref().map(|(text, ..)| text.to_string());
        let more = link.or(row.problem.map(str::to_string));
        let own = if row.is_own { "*" } else { "" };
        match more {
            Some(more) => format!("{value}{own} {more}"),
            None => format!("{value}{own}"),
        }
    })
}

fn writes(view: &Entity<SettingsView>, cx: &TestAppContext) -> u64 {
    view.read_with(cx, |v, _| v.writes / 2)
}

fn sample(view: &Entity<SettingsView>, cx: &TestAppContext) -> Look {
    view.read_with(cx, |v, cx| v.look.sample_look(cx))
}

fn draws(view: &Entity<SettingsView>, cx: &TestAppContext) -> (usize, usize) {
    view.read_with(cx, |v, cx| (v.draws, v.look.sample_draws(cx)))
}

fn bounds(
    w: WindowHandle<Shell>,
    what: &'static str,
    cx: &mut TestAppContext,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    draw(w, cx);
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.debug_bounds(what).expect(what)
}

/// Scrolls until `what` is under the sample and over the end of the window.
fn reveal(d: &Dir, view: &Entity<SettingsView>, what: &'static str, cx: &mut TestAppContext) {
    let at = bounds(d.w, what, cx).center().y;
    let scroll = view.read_with(cx, |v, _| v.scroll.clone());
    let mut offset = scroll.offset();
    offset.y = (offset.y - at + px(560.)).min(px(0.));
    scroll.set_offset(offset);
    view.update(cx, |_, cx| cx.notify());
    draw(d.w, cx);
}

enum Hand {
    Down,
    Move,
    Up,
}

fn mouse(d: &Dir, hand: Hand, at: gpui_kit::Point<gpui_kit::Pixels>, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let button = MouseButton::Left;
    match hand {
        Hand::Down => vcx.simulate_event(MouseDownEvent {
            position: at,
            button,
            click_count: 1,
            ..Default::default()
        }),
        Hand::Move => vcx.simulate_event(MouseMoveEvent {
            position: at,
            pressed_button: Some(button),
            ..Default::default()
        }),
        Hand::Up => vcx.simulate_event(MouseUpEvent {
            position: at,
            button,
            click_count: 1,
            ..Default::default()
        }),
    }
    draw(d.w, cx);
}

/// Lets a key go that is no Return and no Space.
fn key_up(d: &Dir, key: &'static str, cx: &mut TestAppContext) {
    let keystroke = Keystroke::parse(key).unwrap();
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_event(KeyUpEvent { keystroke });
    draw(d.w, cx);
}

fn focus_pane(d: &Dir, view: &Entity<SettingsView>, cx: &mut TestAppContext) {
    let focus = view.read_with(cx, |v, _| v.focus.clone());
    d.w.update(cx, |_, window, cx| window.focus(&focus, cx))
        .unwrap();
}

/// Types a code and takes it with Return.
fn type_hex(
    d: &Dir,
    view: &Entity<SettingsView>,
    name: ColorName,
    text: &str,
    cx: &mut TestAppContext,
) {
    set_hex(d, view, name, text, cx);
    keys(d.w, "enter", cx);
}

fn set_hex(
    d: &Dir,
    view: &Entity<SettingsView>,
    name: ColorName,
    text: &str,
    cx: &mut TestAppContext,
) {
    d.w.update(cx, |_, window, cx| {
        let input = view.read(cx).look.hex_input(name);
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |i, cx| i.replace_all(text.to_owned(), window, cx));
    })
    .unwrap();
    draw(d.w, cx);
}

#[gpui_kit::test]
fn the_page_is_first_and_the_last_page_comes_back(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    assert!(view.read_with(cx, |v, _| v.page == Page::Appearance));
    assert_eq!(Page::ALL[0], Page::Appearance);
    assert!(shows(d.w, "sample", cx) && shows(d.w, "base-Forest", cx));
    click(d.w, "nav-Agents", cx);
    assert!(!shows(d.w, "sample", cx));
    keys(d.w, "escape", cx);
    let view = open_pane(d.w, cx);
    assert!(view.read_with(cx, |v, _| v.page == Page::Agents));
}

#[gpui_kit::test]
fn a_theme_drops_the_own_colors_and_one_undo_brings_them_back(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ base: \"Paper\", light: { accent: \"#111111\" }, dark: { page: \"#222222\" }, textSize: 20 });\n";
    let (d, view) = open_look(calls, "", cx);
    let before = config(&d);
    click(d.w, "base-Forest", cx);
    assert_eq!(value(&view, "base", cx), Some(json!("Forest")), "at once");
    written(&d, &view, cx);
    let line = "  yield* theme({ base: \"Forest\", textSize: 20 });\n";
    assert!(config(&d).contains(line), "{}", config(&d));
    assert_eq!(writes(&view, cx), 1);
    assert_eq!(toast(&view, cx), Some(("Saved".into(), false)));

    click(d.w, "undo", cx);
    written(&d, &view, cx);
    assert_eq!(writes(&view, cx), 2, "one write back");
    for (path, was) in [
        ("base", "Paper"),
        ("light.accent", "#111111"),
        ("dark.page", "#222222"),
    ] {
        assert_eq!(value(&view, path, cx), Some(json!(was)));
    }
    assert_eq!(config(&d).lines().count(), before.lines().count());
    assert_eq!(toast(&view, cx), Some(("Undone".into(), false)));

    click(d.w, "base-rnote", cx);
    written(&d, &view, cx);
    assert!(
        config(&d).contains("theme({ textSize: 20 })"),
        "the default needs no text"
    );
}

#[gpui_kit::test]
fn the_edit_menu_undoes_a_color_and_finds_a_setting(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let menu = |action: &dyn gpui_kit::Action, cx: &mut TestAppContext| {
        let action = action.boxed_clone();
        d.w.update(cx, |_, window, cx| {
            let can = window.is_action_available(&*action, cx);
            window.dispatch_action(action, cx);
            can
        })
        .unwrap()
    };
    focus_pane(&d, &view, cx);
    assert!(!menu(&Undo, cx), "nothing to undo");
    type_hex(&d, &view, ColorName::Accent, "#1b6ca8", cx);
    written(&d, &view, cx);
    keys(d.w, "down", cx);
    focus_pane(&d, &view, cx);
    assert!(menu(&Undo, cx));
    written(&d, &view, cx);
    assert_eq!(part(&view, "accent", cx), "#d64545");
    assert!(menu(&Search, cx));
    cx.run_until_parked();
    let typing =
        d.w.update(cx, |_, window, cx| view.read(cx).typing(window, cx));
    assert!(typing.unwrap(), "the search has the keyboard");
}

#[gpui_kit::test]
fn undo_goes_back_step_by_step(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let before = config(&d);
    type_hex(&d, &view, ColorName::Accent, "#1b6ca8", cx);
    written(&d, &view, cx);
    type_hex(&d, &view, ColorName::Accent, "#16A", cx);
    written(&d, &view, cx);
    assert!(
        config(&d).contains("light: { accent: \"#1166aa\" }"),
        "{}",
        config(&d)
    );
    keys(d.w, "down", cx);
    focus_pane(&d, &view, cx);
    keys(d.w, "secondary-z", cx);
    written(&d, &view, cx);
    assert_eq!(part(&view, "accent", cx), "#1b6ca8*");
    click(d.w, "undo", cx);
    written(&d, &view, cx);
    assert_eq!(part(&view, "accent", cx), "#d64545");
    assert_eq!(
        config(&d).replace(", theme", ""),
        before.replace(", theme", "")
    );
    let writes_now = writes(&view, cx);
    keys(d.w, "secondary-z", cx);
    written(&d, &view, cx);
    assert_eq!(writes(&view, cx), writes_now, "nothing is left to undo");
}

#[gpui_kit::test]
fn a_read_that_sees_our_own_write_keeps_the_steps_of_undo(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    type_hex(&d, &view, ColorName::Accent, "#1b6ca8", cx);
    written(&d, &view, cx);
    assert!(view.read_with(cx, |v, _| v.can_undo()));
    for (is_own, stays) in [(true, true), (false, false)] {
        let new = format!("{}\n", config(&d));
        d.w.update(cx, |_, window, cx| {
            view.update(cx, |v, cx| {
                // The write is on the disk and its answer is not here.
                v.writing = is_own.then(|| (ConfigScope::Vault, new.clone()));
                std::fs::write(d.root.join(".rnote/config.ts"), &new).unwrap();
                v.read(true, window, cx);
            })
        })
        .unwrap();
        written(&d, &view, cx);
        assert_eq!(view.read_with(cx, |v, _| v.can_undo()), stays);
    }
}

#[gpui_kit::test]
fn the_keys_work_after_a_button_that_goes_away(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ light: { accent: \"#111111\" } });\n";
    let (d, view) = open_look(calls, "", cx);
    click(d.w, "reset-accent", cx);
    written(&d, &view, cx);
    assert_eq!(part(&view, "accent", cx), "#d64545");
    let on_row = d.w.update(cx, |_, window, cx| {
        let v = view.read(cx);
        let item = &v.items[v.focused_item(window, cx).unwrap()];
        matches!(item, Item::Part(row) if row.name == "Accent")
    });
    assert!(on_row.unwrap());
    keys(d.w, "secondary-z", cx);
    written(&d, &view, cx);
    assert_eq!(part(&view, "accent", cx), "#111111*");
    click(d.w, "reset-accent", cx);
    written(&d, &view, cx);
    click(d.w, "nav-Notes", cx);
    keys(d.w, "secondary-z", cx);
    written(&d, &view, cx);
    click(d.w, "nav-Appearance", cx);
    assert_eq!(
        part(&view, "accent", cx),
        "#d64545",
        "not from another page"
    );
    keys(d.w, "escape", cx);
    assert!(pane(d.w, cx).is_none());
}

#[gpui_kit::test]
fn an_undo_behind_a_refused_change_takes_nothing_back(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    set_hex(&d, &view, ColorName::Accent, "#111111", cx);
    // A read on its way would see their text before the change starts.
    written(&d, &view, cx);
    let theirs = format!("{}\n", config(&d));
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            std::fs::write(d.root.join(".rnote/config.ts"), &theirs).unwrap();
            v.set_part(Part::Mode, "dark".into(), window, cx);
            v.undo(window, cx);
        })
    })
    .unwrap();
    written(&d, &view, cx);
    assert!(toast(&view, cx).unwrap().1);
    assert_eq!(config(&d), theirs);
    assert!(!sample(&view, cx).is_dark());
}

#[gpui_kit::test]
fn a_change_of_someone_else_is_no_step_of_undo(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    type_hex(&d, &view, ColorName::Accent, "#1b6ca8", cx);
    written(&d, &view, cx);
    let theirs = config(&d).replace("#1b6ca8", "#123456");
    std::fs::write(d.root.join(".rnote/config.ts"), theirs).unwrap();
    cx.executor().advance_clock(READ_EVERY);
    cx.run_until_parked();
    assert_eq!(part(&view, "accent", cx), "#123456*");
    assert!(!view.read_with(cx, |v, _| v.can_undo()));
}

#[gpui_kit::test]
fn the_colors_follow_the_system_and_not_the_vault_in_front(cx: &mut TestAppContext) {
    use gpui_kit::WindowAppearance;
    let (d, view) = open_look("", "", cx);
    let shows = |cx: &TestAppContext| view.read_with(cx, |v, _| v.look.dark);
    let turn = |to, cx: &mut TestAppContext| {
        cx.update(|cx| crate::theme::window_appearance_changed(to, cx));
        cx.run_until_parked();
    };
    turn(WindowAppearance::Light, cx);
    assert!(!shows(cx));
    turn(WindowAppearance::Dark, cx);
    assert!(shows(cx));
    click(d.w, "colors-light", cx);
    turn(WindowAppearance::VibrantDark, cx);
    assert!(!shows(cx), "the system did not change its mode");
    for mode in [Mode::Light, Mode::System] {
        cx.update(|cx| {
            let mut values = ThemeValues::default();
            values.mode = mode;
            cx.set_global(Look::new(&values, true));
        });
        cx.run_until_parked();
        assert!(!shows(cx), "only the vault in front changed");
    }
    turn(WindowAppearance::Light, cx);
    turn(WindowAppearance::Dark, cx);
    assert!(shows(cx));
}

#[gpui_kit::test]
fn a_fixed_mode_stays_when_the_system_changes_behind_another_page(cx: &mut TestAppContext) {
    let (d, view) = open_look("  yield* theme({ mode: \"dark\" });\n", "", cx);
    wait(&d, cx, "the dark window", |cx| {
        cx.read(|cx| cx.global::<Look>().is_dark())
    });
    keys(d.w, "secondary-,", cx);
    cx.update(|cx| cx.set_global(LastPage(Page::Notes)));
    drop(view);
    let view = open_pane(d.w, cx);
    for to in [
        gpui_kit::WindowAppearance::Dark,
        gpui_kit::WindowAppearance::Light,
    ] {
        cx.update(|cx| crate::theme::window_appearance_changed(to, cx));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.look.dark));
    }
}

#[gpui_kit::test]
fn a_color_field_takes_a_code_and_says_when_it_is_none(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let before = config(&d);
    set_hex(&d, &view, ColorName::Page, "reddish", cx);
    keys(d.w, "escape", cx);
    assert!(
        pane(d.w, cx).is_some(),
        "the wrong text holds the page once"
    );
    assert_eq!(
        part(&view, "page", cx),
        "#ffffff Use a code such as #1b6ca8"
    );
    assert_eq!((config(&d), writes(&view, cx)), (before, 0));

    type_hex(&d, &view, ColorName::Page, "FBF7EE", cx);
    written(&d, &view, cx);
    assert_eq!(part(&view, "page", cx), "#fbf7ee*");
    assert_eq!(writes(&view, cx), 1);
    assert_eq!(sample(&view, cx).palette.page, Color(0xFB_F7EE));

    click(d.w, "colors-dark", cx);
    assert!(sample(&view, cx).is_dark());
    type_hex(&d, &view, ColorName::Page, "#101010", cx);
    written(&d, &view, cx);
    let text = config(&d);
    assert!(
        text.contains("light: { page: \"#fbf7ee\" }, dark: { page: \"#101010\" }"),
        "{text}"
    );
    click(d.w, "reset-page", cx);
    written(&d, &view, cx);
    assert!(!config(&d).contains("dark"), "{}", config(&d));
}

#[gpui_kit::test]
fn a_color_that_is_hard_to_read_has_a_fix(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ light: { text: \"#cccccc\" } });\n";
    let (d, view) = open_look(calls, "", cx);
    assert_eq!(part(&view, "text", cx), "#cccccc* Hard to read");
    assert!(!shows(d.w, "reset-text", cx), "Fix is in its place");
    click(d.w, "fix-text", cx);
    written(&d, &view, cx);
    let fixed = part(&view, "text", cx);
    assert!(fixed.ends_with('*') && fixed != "#cccccc*", "{fixed}");
    assert!(shows(d.w, "reset-text", cx) && !shows(d.w, "fix-text", cx));
    assert_eq!(writes(&view, cx), 1);
}

#[gpui_kit::test]
fn a_click_on_the_sample_goes_to_the_row(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    assert!(!shows(d.w, "part-string", cx));
    click(d.w, "sample-string", cx);
    let row = bounds(d.w, "part-string", cx);
    let sample = bounds(d.w, "sample", cx);
    assert!(
        row.top() >= sample.bottom() && row.bottom() <= px(860.),
        "{row:?}"
    );
    assert!(
        shows(d.w, "part-caution", cx),
        "all the others are there too"
    );
    click(d.w, "sample-accent", cx);
    assert!(bounds(d.w, "part-accent", cx).top() >= sample.bottom());
    assert!(view.read_with(cx, |v, _| v.edits.is_empty()));
    reveal(&d, &view, "all-colors", cx);
    click(d.w, "more", cx);
    assert!(!shows(d.w, "part-string", cx));
}

#[gpui_kit::test]
fn what_an_old_text_gave_does_not_count(cx: &mut TestAppContext) {
    let global = "  yield* theme({ light: { accent: \"#111111\" } });\n";
    let (d, view) = open_look("", global, cx);
    let old = view.read_with(cx, |v, _| v.facts.clone());
    click(d.w, "base-rnote", cx);
    written(&d, &view, cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.facts = old;
            v.show(window, cx);
        });
    })
    .unwrap();
    assert_eq!(part(&view, "accent", cx), "#d64545");
}

#[gpui_kit::test]
fn a_skin_that_turns_off_gives_the_values_back(cx: &mut TestAppContext) {
    let (d, view) = open_look("  yield* theme({ textSize: 18 });\n", "", cx);
    assert_eq!(part(&view, "textSize", cx), "18*");
    let skin = r#"import { skin } from "rnote/skin";
export const own = skin("Own", { *setup(ui) { yield* ui.theme({ textSize: 20 }); } });"#;
    std::fs::write(d.root.join(".rnote/own.ts"), skin).unwrap();
    let text = config(&d);
    let text = text.replace("textSize: 18 });\n", "textSize: 18 });\n  yield* own();\n");
    let text = format!("import {{ own }} from \"./own\";\n{text}");
    std::fs::write(d.root.join(".rnote/config.ts"), text).unwrap();
    let by_skin = "20 Set by the skin";
    wait(&d, cx, "the skin", |cx| {
        part(&view, "textSize", cx) == by_skin
    });
    for (off, size) in [(true, "18*"), (false, by_skin)] {
        cx.update(|cx| crate::theme::turn_skin(off, cx));
        cx.run_until_parked();
        assert_eq!(part(&view, "textSize", cx), size);
    }
}

#[gpui_kit::test]
fn a_font_that_is_not_here_stays_in_the_config(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ textFont: \"Nope\" });\n";
    let (d, view) = open_look(calls, "", cx);
    let says = "Nope* Not on this device, the system font is used";
    assert_eq!(part(&view, "textFont", cx), says);
    assert_eq!(sample(&view, cx).fonts.text, fonts::UI);
    assert_eq!(value(&view, "textFont", cx), Some(json!("Nope")));
    assert!(config(&d).contains("Nope"));
    assert_eq!(part(&view, "headingFont", cx), "Same as text");
}

#[gpui_kit::test]
fn a_heading_font_of_all_vaults_can_go_back_to_the_text_font(cx: &mut TestAppContext) {
    let global = "  yield* theme({ headingFont: \"Georgia\", textFont: \"Avenir\" });\n";
    let (d, view) = open_look("", global, cx);
    assert_eq!(part(&view, "headingFont", cx), "Georgia");
    let font = view.read_with(cx, |v, _| v.font_value(FontName::Heading, "Same as text"));
    assert_eq!(font, json!("Avenir"));
    click(d.w, "settings-All vaults", cx);
    let font = view.read_with(cx, |v, _| v.font_value(FontName::Heading, "Same as text"));
    assert_eq!(font, json!("Same as text"), "which takes the line out");
}

#[gpui_kit::test]
fn a_vault_wins_over_all_vaults_and_its_base_drops_their_colors(cx: &mut TestAppContext) {
    let global = "  yield* theme({ light: { accent: \"#111111\" }, textSize: 20 });\n";
    let (d, view) = open_look("", global, cx);
    assert_eq!(part(&view, "accent", cx), "#111111", "from all vaults");
    assert_eq!(part(&view, "textSize", cx), "20");
    click(d.w, "base-rnote", cx);
    written(&d, &view, cx);
    assert!(
        config(&d).contains("theme({ base: \"rnote\" })"),
        "{}",
        config(&d)
    );
    assert_eq!(part(&view, "accent", cx), "#d64545");
    assert_eq!(part(&view, "textSize", cx), "20", "a size stays");

    click(d.w, "settings-All vaults", cx);
    assert_eq!(part(&view, "accent", cx), "#111111*");
    click(d.w, "reset-accent", cx);
    written(&d, &view, cx);
    assert!(!own_config(cx).contains("accent") && own_config(cx).contains("textSize"));
    click(d.w, "settings-This vault", cx);
    focus_pane(&d, &view, cx);
    keys(d.w, "secondary-z", cx);
    written(&d, &view, cx);
    assert!(own_config(cx).contains("accent"), "{}", own_config(cx));
    assert!(
        view.read_with(cx, |v, _| v.scope == ConfigScope::Global),
        "the page goes where the undo was"
    );
}

#[gpui_kit::test]
fn a_mode_is_written_and_shows_its_colors(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    click(d.w, "mode-dark", cx);
    assert!(sample(&view, cx).is_dark());
    written(&d, &view, cx);
    assert!(
        config(&d).contains("theme({ mode: \"dark\" })"),
        "{}",
        config(&d)
    );
    wait(&d, cx, "the windows", |cx| {
        cx.read(|cx| cx.global::<Look>().is_dark())
    });
    click(d.w, "undo", cx);
    written(&d, &view, cx);
    assert!(!config(&d).contains("mode") && !sample(&view, cx).is_dark());
    click(d.w, "mode-dark", cx);
    written(&d, &view, cx);
    assert!(sample(&view, cx).is_dark());
    reveal(&d, &view, "reset-theme", cx);
    click(d.w, "reset-theme", cx);
    written(&d, &view, cx);
    assert!(
        !sample(&view, cx).is_dark(),
        "Reset goes back to the system"
    );
    reveal(&d, &view, "mode-dark", cx);
    click(d.w, "mode-dark", cx);
    written(&d, &view, cx);
    click(d.w, "mode-system", cx);
    written(&d, &view, cx);
    assert!(!config(&d).contains("mode"), "{}", config(&d));
}

#[gpui_kit::test]
fn a_value_of_code_has_no_control(cx: &mut TestAppContext) {
    let calls = "  const size = 20;\n  yield* theme({ textSize: size, base: [\"Forest\"][0], light: { page: \"#fafafa\" } });\n";
    let (d, view) = open_look(calls, "", cx);
    wait(&d, cx, "the theme", |cx| {
        part(&view, "textSize", cx) == "20 Set by code, line 5"
    });
    assert_eq!(part(&view, "page", cx), "#fafafa*");
    assert_eq!(value(&view, "base", cx), Some(json!("Forest")));
    assert!(!shows(d.w, "slider-textSize", cx) && shows(d.w, "code-base", cx));
    let before = config(&d);
    click(d.w, "base-Ocean", cx);
    cx.run_until_parked();
    assert_eq!(config(&d), before);
    reveal(&d, &view, "code-textSize", cx);
    click(d.w, "code-textSize", cx);
    cx.run_until_parked();
    let at = view.read_with(cx, |v, _| (v.page(), v.code_marks()));
    assert_eq!(at, (Page::Code, (Some(4), None)));
    click(d.w, "nav-Appearance", cx);

    let theirs = before
        .replace("yield* theme({", "yield* theme(() => ({")
        .replace(" });\n", " }));\n");
    std::fs::write(d.root.join(".rnote/config.ts"), theirs).unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the function", |cx| {
        part(&view, "page", cx) == "#fafafa Set by code, line 5"
    });
}

#[gpui_kit::test]
fn a_theme_goes_out_and_comes_in_as_text(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ mode: \"light\", base: \"Paper\", light: { accent: \"#111111\" }, textSize: 20 });\n";
    let (d, view) = open_look(calls, "", cx);
    reveal(&d, &view, "copy-theme", cx);
    click(d.w, "copy-theme", cx);
    let copied = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap();
    let want = "yield* theme({\n  base: \"Paper\",\n  light: { accent: \"#111111\" },\n  textSize: 20,\n});";
    assert_eq!(copied, want);
    let said = "Copied. Paste it in rnote or send it to a friend.";
    assert_eq!(toast(&view, cx), Some((said.into(), false)));
    click(d.w, "show-code", cx);
    reveal(&d, &view, "copy-theme", cx);
    assert!(shows(d.w, "theme-code", cx));

    let theirs = "yield* theme({ base: \"Forest\", light: { papr: \"#111111\", text: pick() }, radius: 0 });\nyield* encryption();";
    cx.write_to_clipboard(ClipboardItem::new_string(theirs.into()));
    click(d.w, "paste-theme", cx);
    written(&d, &view, cx);
    let said = "Saved. Left out: encryption, light.papr, light.text";
    assert_eq!(toast(&view, cx), Some((said.into(), false)));
    let text = config(&d);
    assert!(
        text.contains("theme({ mode: \"light\", base: \"Forest\", radius: 0 })"),
        "{text}"
    );
    assert!(!text.contains("encryption("), "{text}");
    assert_eq!(writes(&view, cx), 1);
    click(d.w, "undo", cx);
    written(&d, &view, cx);
    assert_eq!(value(&view, "textSize", cx), Some(json!(20)));
    assert_eq!(value(&view, "light.accent", cx), Some(json!("#111111")));

    let before = config(&d);
    for bad in ["", "hello", "yield* theme(() => ({ base: \"Forest\" }));"] {
        cx.write_to_clipboard(ClipboardItem::new_string(bad.into()));
        click(d.w, "paste-theme", cx);
        assert!(toast(&view, cx).unwrap().1, "{bad:?} is refused");
    }
    assert_eq!(config(&d), before);

    click(d.w, "reset-theme", cx);
    written(&d, &view, cx);
    assert!(!config(&d).contains("yield* theme"), "{}", config(&d));
}

#[gpui_kit::test]
fn the_search_finds_colors_fonts_and_sizes(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let find = |text: &'static str, cx: &mut TestAppContext| {
        keys(d.w, "secondary-f", cx);
        let input = view.read_with(cx, |v, _| v.search.clone());
        d.w.update(cx, |_, window, cx| {
            input.update(cx, |i, cx| i.replace_all(text.to_owned(), window, cx));
        })
        .unwrap();
        draw(d.w, cx);
        view.read_with(cx, |v, _| {
            let rows = v.items.iter().filter_map(|item| match item {
                Item::Part(row) => Some(row.part.setting().name),
                Item::Row(row) => Some(row.id),
                Item::Themes(_) => Some("themes"),
                _ => None,
            });
            rows.collect::<Vec<_>>()
        })
    };
    assert_eq!(find("quiet", cx), ["muted"]);
    assert_eq!(find("pdf selection", cx), ["highlight"]);
    assert_eq!(find("corners", cx), ["radius"]);
    assert_eq!(
        find("typeface", cx),
        ["textFont", "headingFont", "codeFont", "windowFont"]
    );
    assert_eq!(find("forest", cx), ["themes"]);
    assert!(shows(d.w, "sample", cx));
    assert_eq!(find("lock after", cx), [""; 0]);
    assert!(!shows(d.w, "sample", cx));
    find("quiet", cx);
    type_hex(&d, &view, ColorName::Muted, "#555555", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("muted: \"#555555\""), "{}", config(&d));
}

#[gpui_kit::test]
fn the_page_works_with_no_vault(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    cx.update(crate::actions::bind_keys);
    let own = crate::test_dir();
    cx.update(|cx| {
        cx.set_global(OwnDir(own.clone()));
        cx.set_global(LastPage(Page::Appearance));
    });
    let w = cx.add_window(|window, cx| Shell::new(None, None, window, cx));
    let view = open_pane(w, cx);
    cx.run_until_parked();
    click(w, "base-Ocean", cx);
    cx.run_until_parked();
    assert!(
        own_config(cx).contains("theme({ base: \"Ocean\" })"),
        "{}",
        own_config(cx)
    );
    assert_eq!(sample(&view, cx).palette.accent, Color(0x1B_6CA8));
    click(w, "undo", cx);
    cx.run_until_parked();
    assert!(!own_config(cx).contains("Ocean"));
    let dark = gpui_kit::WindowAppearance::Dark;
    cx.update(|cx| crate::theme::window_appearance_changed(dark, cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.look.dark));
}

#[gpui_kit::test]
fn a_frame_with_no_change_lists_no_fonts_and_builds_no_rows(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    cx.run_until_parked();
    draw(d.w, cx);
    let listed = |cx: &TestAppContext| {
        cx.read(|cx| cx.try_global::<fonts::tests::Listed>().map_or(0, |l| l.0))
    };
    let before = (
        draws(&view, cx),
        view.read_with(cx, |v, _| v.built),
        listed(cx),
    );
    for _ in 0..5 {
        draw(d.w, cx);
    }
    d.w.update(cx, |_, window, _| window.refresh()).unwrap();
    draw(d.w, cx);
    let after = (
        draws(&view, cx),
        view.read_with(cx, |v, _| v.built),
        listed(cx),
    );
    assert!(after.0.0 > before.0.0, "a refresh draws the page again");
    assert_eq!((after.1, after.2), (before.1, before.2));

    keys(d.w, "escape", cx);
    open_pane(d.w, cx);
    assert_eq!(
        listed(cx),
        before.2,
        "the names are there for the next time"
    );
}
