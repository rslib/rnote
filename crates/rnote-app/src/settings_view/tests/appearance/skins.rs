//! The skins of the page.

use super::*;

const PAPER: &str = r##"import { skin } from "rnote/skin";

export const paper = skin("My paper", {
  options: { nightSky: false, airy: false },
  *setup(ui) {
    yield* ui.theme({ light: { accent: "#123456" } });
  },
});
"##;

/// In a window with room for all skins and options, also under the header of a skin.
fn open_high(calls: &str, global: &str, cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>) {
    let (d, view) = open_look(calls, global, cx);
    cx.simulate_window_resize(d.w.into(), size(px(1100.), px(1100.)));
    draw(d.w, cx);
    (d, view)
}

/// Unlike in the shared `click`, no answer of a script moves the page between press and release.
fn click(w: WindowHandle<Shell>, what: &'static str, cx: &mut TestAppContext) {
    if let Some(view) = pane(w, cx) {
        view.update(cx, |v, cx| {
            v.scroll.set_offset(Default::default());
            cx.notify();
        });
    }
    draw(w, cx);
    // The rows at the end of the panel say what was saved and what is wrong.
    super::super::scroll_above(w, what, 200., cx);
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    let at = vcx.debug_bounds(what).expect(what).center();
    vcx.update(|window, cx| {
        let (left, none) = (gpui_kit::MouseButton::Left, Modifiers::none());
        crate::workspace::click(window, at, left, none, cx);
    });
    draw(w, cx);
}

fn names(view: &Entity<SettingsView>, cx: &TestAppContext) -> String {
    view.read_with(cx, |v, _| v.look.skins.names().join(" "))
}

fn on(view: &Entity<SettingsView>, cx: &TestAppContext) -> String {
    let names = view.read_with(cx, |v, _| v.look.skins.names());
    let on = names.into_iter().find(|name| name.ends_with('*'));
    on.unwrap_or_default()
}

fn link(view: &Entity<SettingsView>, cx: &TestAppContext) -> Option<String> {
    view.read_with(cx, |v, _| v.look.skins.link().map(String::from))
}

/// Clicks and waits until the text of the vault has, or has not, `text`.
fn click_until(
    (d, view): &(Dir, Entity<SettingsView>),
    what: &'static str,
    text: &str,
    has: bool,
    cx: &mut TestAppContext,
) {
    // A skin that draws the settings moves what is in them.
    wait(d, cx, "the scripts and the skin", |cx| {
        let is_asking = d.ws.read_with(cx, |w, cx| w.drawn.read(cx).is_asking());
        view.read_with(cx, |v, _| v.knows_vault_facts()) && !is_asking
    });
    click(d.w, what, cx);
    wait(d, cx, text, |cx| {
        let refused = toast(view, cx).filter(|(_, refused)| *refused);
        assert_eq!(refused, None, "{what} did not write {text}");
        view.read_with(cx, |v, _| v.edits.is_empty() && v.writes % 2 == 0)
            && config(d).contains(text) == has
    });
    draw(d.w, cx);
}

/// Reads the files again, as they changed on the disk.
fn read((d, view): &(Dir, Entity<SettingsView>), cx: &mut TestAppContext) {
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.read(false, window, cx));
    })
    .unwrap();
}

fn with_piggy(calls: &str) -> String {
    format!(
        "import {{ config, theme }} from \"rnote\";\nimport {{ piggy }} from \"rnote/skins\";\n\nexport default config(function* () {{\n{calls}}});\n"
    )
}

fn put(dir: &Path, name: &str, text: &str) {
    let dir = dir.join("skins");
    std::fs::create_dir_all(&dir).unwrap();
    let part = dir.join(format!("{name}.part"));
    std::fs::write(&part, text).unwrap();
    std::fs::rename(part, dir.join(name)).unwrap();
}

#[gpui_kit::test]
fn a_click_puts_a_skin_with_its_options_in_the_config(cx: &mut TestAppContext) {
    let all = open_high("  yield* theme({ base: \"Forest\" });\n", "", cx);
    let (d, view) = &all;
    assert_eq!(names(view, cx), "No skin* Scroll Windows XP Game Piggy");
    assert!(!shows(d.w, "skin-option-look", cx));

    click_until(&all, "skin-Piggy", "yield* piggy();", true, cx);
    let text = config(d);
    assert!(
        text.contains("import { piggy } from \"rnote/skins\";"),
        "{text}"
    );
    assert_eq!(on(view, cx), "Piggy*");
    wait(d, cx, "the skin on screen", |cx| {
        view.read_with(cx, |v, _| {
            v.knows_vault_facts() && v.facts.theme.as_ref().is_some_and(|t| t.has_skin())
        })
    });
    assert_eq!(link(view, cx), None);
    assert!(
        part(view, "accent", cx).ends_with("Set by the skin"),
        "{}",
        part(view, "accent", cx)
    );

    let moon = "yield* piggy({ look: \"moon\" });";
    click_until(&all, "skin-look-moon", moon, true, cx);
    click_until(&all, "skin-look-pals", "yield* piggy();", true, cx);
    click_until(&all, "undo", moon, true, cx);

    click_until(&all, "skin-Scroll", "yield* scroll();", true, cx);
    assert!(!config(d).contains("piggy"), "{}", config(d));
    click_until(
        &all,
        "skin-coast",
        "yield* scroll({ coast: false });",
        true,
        cx,
    );
    click_until(&all, "skin-No skin", "scroll", false, cx);
    assert_eq!(on(view, cx), "No skin*");
    click_until(&all, "undo", "yield* scroll({ coast: false });", true, cx);
    assert_eq!(on(view, cx), "Scroll*");
}

#[gpui_kit::test]
fn a_vault_can_leave_the_skin_of_all_vaults(cx: &mut TestAppContext) {
    let own = "  yield* piggy({ look: \"moon\" });\n";
    let all = open_high("", "", cx);
    let (d, view) = &all;
    let dir = cx.read(|cx| cx.global::<OwnDir>().0.clone());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.ts"), with_piggy(own)).unwrap();
    read(&all, cx);
    wait(d, cx, "the skin of all vaults", |cx| {
        on(view, cx) == "Piggy*"
    });

    click_until(&all, "skin-No skin", "yield* plain();", true, cx);
    assert_eq!(on(view, cx), "No skin*");
    click_until(&all, "skin-Piggy", "plain", false, cx);
    assert!(!config(d).contains("piggy"), "{}", config(d));
    assert_eq!(on(view, cx), "Piggy*");

    // The one of all vaults has the moon, so the vault has to say that it has the pals.
    click_until(&all, "skin-look-pals", "yield* piggy();", true, cx);
    click_until(&all, "skin-look-moon", "piggy", false, cx);
    assert_eq!(on(view, cx), "Piggy*");
}

#[gpui_kit::test]
fn the_page_has_the_own_skins_of_the_folder(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    click(d.w, "open-skins", cx);
    let folder = d.root.join(".rnote/skins");
    wait(d, cx, "the folder", |cx| {
        cx.read(|cx| cx.try_global::<OpenedFile>().is_some_and(|f| f.0 == folder))
    });
    put(&d.root.join(".rnote"), "paper.ts", PAPER);
    read(&all, cx);
    wait(d, cx, "the own skin", |cx| {
        names(view, cx).ends_with("My paper")
    });
    let line = "import { paper } from \"./skins/paper\";";
    click_until(&all, "skin-My paper", line, true, cx);
    let night = "yield* paper({ nightSky: true });";
    click_until(&all, "skin-nightSky", night, true, cx);

    click(d.w, "settings-All vaults", cx);
    assert_eq!(names(view, cx), "No skin* Scroll Windows XP Game Piggy");
}

#[gpui_kit::test]
fn a_skin_by_code_is_a_link_to_its_line(cx: &mut TestAppContext) {
    let (d, view) = open_high("", "", cx);
    let text = "import { config } from \"rnote\";\nimport { scroll } from \"rnote/skins\";\n\nexport default config(function* () {\n  if (true) yield* scroll();\n});\n";
    let file = d.root.join(".rnote/config.ts");
    std::fs::write(&file, text).unwrap();
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.read(false, window, cx));
    })
    .unwrap();
    wait(&d, cx, "the link", |cx| link(&view, cx).is_some());
    assert_eq!(link(&view, cx).as_deref(), Some("Set by code, line 5"));
    let writes = writes(&view, cx);
    click(d.w, "skin-Piggy", cx);
    assert_eq!(config(&d), text);
    assert_eq!(self::writes(&view, cx), writes);
    click(d.w, "code-skin", cx);
    assert!(view.read_with(cx, |v, _| v.page == Page::Code));
}

#[gpui_kit::test]
fn the_keys_reach_each_card_and_a_search_finds_them(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    wait(d, cx, "the pictures", |cx| {
        view.read_with(cx, |v, _| v.look.skins.has_pictures())
    });
    keys(d.w, "down right right", cx);
    keys(d.w, "enter", cx);
    wait(d, cx, "the skin", |_| config(d).contains("yield* xp();"));
    keys(d.w, "down", cx);
    let focused = |cx: &mut TestAppContext| {
        d.w.update(cx, |_, window, cx| view.read(cx).focused_item(window, cx))
            .unwrap()
    };
    let item = focused(cx).expect("the option has the keyboard");
    view.read_with(cx, |v, _| {
        assert!(matches!(v.items[item], Item::SkinOption(_)));
    });

    keys(d.w, "secondary-f", cx);
    let input = view.read_with(cx, |v, _| v.search.clone());
    d.w.update(cx, |_, window, cx| {
        input.update(cx, |i, cx| {
            i.replace_all("windows xp".to_owned(), window, cx);
        });
    })
    .unwrap();
    assert!(shows(d.w, "skin-Windows XP", cx));
    assert!(!shows(d.w, "base-Ocean", cx));
}

#[gpui_kit::test]
fn an_undo_puts_the_whole_text_back(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    let text = with_piggy(
        "  yield* piggy({ look: \"moon\" });\n\n  // My colors.\n  yield* theme({ base: \"Ink\" });\n",
    );
    std::fs::write(d.root.join(".rnote/config.ts"), &text).unwrap();
    read(&all, cx);
    wait(d, cx, "the skin", |cx| on(view, cx) == "Piggy*");
    click_until(&all, "skin-No skin", "piggy", false, cx);
    click_until(&all, "undo", "piggy", true, cx);
    assert_eq!(config(d), text);
}

#[gpui_kit::test]
fn an_own_skin_of_a_vault_is_not_the_one_of_all_vaults(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    let dir = cx.read(|cx| cx.global::<OwnDir>().0.clone());
    put(&dir, "paper.ts", PAPER);
    let vault = PAPER.replace("My paper", "Vault paper");
    put(&d.root.join(".rnote"), "paper.ts", &vault);
    let text = with_piggy("  yield* paper({ nightSky: true });\n").replace(
        "{ piggy } from \"rnote/skins\"",
        "{ paper } from \"./skins/paper\"",
    );
    std::fs::write(dir.join("config.ts"), text).unwrap();
    std::fs::write(
        d.root.join(".rnote/config.ts"),
        with_piggy("  yield* piggy();\n"),
    )
    .unwrap();
    read(&all, cx);
    wait(d, cx, "the skin", |cx| on(view, cx) == "Piggy*");
    click_until(&all, "skin-Vault paper", "yield* paper();", true, cx);
    let night = "yield* paper({ nightSky: true });";
    click_until(&all, "skin-nightSky", night, true, cx);
}

#[gpui_kit::test]
fn two_fast_options_both_stay(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    put(&d.root.join(".rnote"), "paper.ts", PAPER);
    read(&all, cx);
    wait(d, cx, "the own skin", |cx| {
        names(view, cx).ends_with("My paper")
    });
    click_until(&all, "skin-My paper", "yield* paper();", true, cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            for name in ["nightSky", "airy"] {
                v.set_skin_option(name, true.into(), window, cx);
            }
            // The card that is on takes no option away.
            let on = v
                .look
                .skins
                .names()
                .iter()
                .position(|name| name.ends_with('*'));
            v.pick_skin(on.expect("the card"), window, cx);
        });
    })
    .unwrap();
    wait(d, cx, "both options", |_| {
        let text = config(d);
        text.contains("nightSky: true") && text.contains("airy: true")
    });
}

#[gpui_kit::test]
fn a_skin_that_no_config_says_is_a_link_in_its_scope(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    let dir = cx.read(|cx| cx.global::<OwnDir>().0.clone());
    std::fs::create_dir_all(&dir).unwrap();
    let look = "import { piggy } from \"rnote/skins\";\n\nexport function* look() {\n  yield* piggy();\n}\n";
    std::fs::write(dir.join("look.ts"), look).unwrap();
    let text = "import { config } from \"rnote\";\nimport { look } from \"./look\";\n\nexport default config(function* () {\n  yield* look();\n});\n";
    std::fs::write(dir.join("config.ts"), text).unwrap();
    read(&all, cx);
    cx.update(crate::shell::reload_scripts);
    wait(d, cx, "the skin", |cx| link(view, cx).is_some());
    draw(d.w, cx);
    assert_eq!(link(view, cx).as_deref(), Some("Set by code in All vaults"));
    click(d.w, "settings-All vaults", cx);
    assert_eq!(link(view, cx).as_deref(), Some("Set by code"));
    assert_eq!(on(view, cx), "");
    click(d.w, "settings-This vault", cx);

    // The rows of the vault lead to the line of all vaults too.
    let text = with_piggy("  if (true) yield* piggy();\n");
    std::fs::write(dir.join("config.ts"), text).unwrap();
    read(&all, cx);
    let line = || Some("Set by code in All vaults, line 5".to_string());
    wait(d, cx, "the line", |cx| link(view, cx) == line());
    let row = view.read_with(cx, |v, _| v.look.skins.source());
    assert_eq!(
        row,
        Some(("Set by the skin".into(), ConfigScope::Global, Some(5)))
    );
}

#[gpui_kit::test]
fn a_changed_picture_takes_the_place_of_the_old_one(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    let folder = d.root.join(".rnote");
    let png = |side: u32| {
        let path = folder.join("skins/paper.png");
        image::RgbaImage::new(side, side).save(path).unwrap();
    };
    put(&folder, "paper.ts", PAPER);
    let width = |cx: &TestAppContext| view.read_with(cx, |v, _| v.look.skins.width_of("paper.png"));
    for side in [4, 9] {
        png(side);
        read(&all, cx);
        // A loaded picture has a frame of 1 px.
        wait(d, cx, "the picture", |cx| width(cx) == [side + 2]);
    }
}

#[gpui_kit::test]
fn a_skin_in_the_code_of_a_vault_wins_over_the_one_of_all_vaults(cx: &mut TestAppContext) {
    let all = open_high("", "", cx);
    let (d, view) = &all;
    let dir = cx.read(|cx| cx.global::<OwnDir>().0.clone());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.ts"), with_piggy("  yield* piggy();\n")).unwrap();
    let vault = d.root.join(".rnote");
    let look =
        "import { xp } from \"rnote/skins\";\n\nexport function* look() {\n  yield* xp();\n}\n";
    std::fs::write(vault.join("look.ts"), look).unwrap();
    let text = "import { config } from \"rnote\";\nimport { look } from \"./look\";\n\nexport default config(function* () {\n  yield* look();\n});\n";
    std::fs::write(vault.join("config.ts"), text).unwrap();
    read(&all, cx);
    cx.update(crate::shell::reload_scripts);
    wait(d, cx, "the link", |cx| link(view, cx).is_some());
    assert_eq!(link(view, cx).as_deref(), Some("Set by code"));
    assert_eq!(on(view, cx), "");
    click(d.w, "settings-All vaults", cx);
    assert_eq!((link(view, cx), on(view, cx)), (None, "Piggy*".into()));
}
