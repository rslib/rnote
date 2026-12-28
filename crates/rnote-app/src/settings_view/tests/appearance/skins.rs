//! The skins of the page.

use super::*;

const PAPER: &str = r##"import { skin } from "rnote/skin";

export const paper = skin("My paper", {
  options: { nightSky: false },
  *setup(ui) {
    yield* ui.theme({ accent: "#123456" });
  },
});
"##;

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
    click(d.w, what, cx);
    wait(d, cx, text, |cx| {
        view.read_with(cx, |v, _| v.edits.is_empty() && v.writes % 2 == 0)
            && config(d).contains(text) == has
    });
    draw(d.w, cx);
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
    let all = open_look("  yield* theme({ base: \"Forest\" });\n", "", cx);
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
    let all = open_look("", "", cx);
    let (d, view) = &all;
    let dir = cx.read(|cx| cx.global::<OwnDir>().0.clone());
    let text = format!(
        "import {{ config }} from \"rnote\";\nimport {{ piggy }} from \"rnote/skins\";\n\nexport default config(function* () {{\n{own}}});\n"
    );
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.ts"), text).unwrap();
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.read(false, window, cx));
    })
    .unwrap();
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
    let all = open_look("", "", cx);
    let (d, view) = &all;
    click(d.w, "open-skins", cx);
    let folder = d.root.join(".rnote/skins");
    wait(d, cx, "the folder", |cx| {
        cx.read(|cx| cx.try_global::<OpenedFile>().is_some_and(|f| f.0 == folder))
    });
    put(&d.root.join(".rnote"), "paper.ts", PAPER);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.read(false, window, cx));
    })
    .unwrap();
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
    let (d, view) = open_look("", "", cx);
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
    let all = open_look("", "", cx);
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
