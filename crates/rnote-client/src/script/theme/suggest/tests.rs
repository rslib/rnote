use serde_json::json;

use super::*;
use crate::script::config_edit::{STARTER, read};

fn config(body: &str) -> String {
    format!(
        "import {{ config, theme }} from \"rnote\";\nexport default config(function* () {{\n{body}\n}});\n"
    )
}

fn offer(vault: &str, global: &str, asked: Value) -> Result<Suggested, Vec<String>> {
    let (vault_file, global_file) = (read(vault), read(global));
    let given = ThemeValues::default();
    let said = |scope, path: &str| {
        Some(match scope {
            ConfigScope::Global => global_file.get(path),
            ConfigScope::Vault => vault_file.get(path),
        })
    };
    let now = InUse::read(ConfigScope::Vault, None, Some(&given), said);
    let asked = asked.as_object().unwrap();
    suggest(asked, vault, &now, Some(&given), said)
}

fn ok(asked: Value) -> Suggested {
    offer(STARTER, STARTER, asked).unwrap()
}

fn err(asked: Value) -> String {
    offer(STARTER, STARTER, asked).unwrap_err().join("\n")
}

fn told(steps: &[Step]) -> Vec<String> {
    let line = |s: &Step| format!("{} {} {}", s.part.path(), s.from, s.to);
    steps.iter().map(line).collect()
}

#[test]
fn a_good_suggestion_tells_each_change_from_old_to_new() {
    let got = ok(json!({
        "theme.light.page": "FBF3E4",
        "theme.textFont": " Charter ",
        "theme.radius": 0,
        "theme.textSize": 17,
        "theme.mode": "system",
        "theme.headingFont": null,
    }));
    assert_eq!(
        told(&got.steps),
        [
            r##"theme.light.page "#ffffff" "#fbf3e4""##,
            r#"theme.textFont "System" "Charter""#,
            "theme.radius 6 0",
        ],
        "a value that is there now is no change"
    );
    let mut changes = got.changes;
    changes.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        changes,
        [
            ("theme.light.page".to_string(), Some(json!("#fbf3e4"))),
            ("theme.radius".into(), Some(json!(0))),
            ("theme.textFont".into(), Some(json!("Charter"))),
        ]
    );
}

#[test]
fn a_base_tells_the_colors_that_it_drops() {
    let global = config(r##"yield* theme({ light: { muted: "#444444" } });"##);
    let got = offer(STARTER, &global, json!({ "theme.base": "Paper" })).unwrap();
    let told = told(&got.steps);
    assert_eq!(told[0], r#"theme.base "rnote" "Paper""#);
    assert!(told.contains(&r##"theme.light.page "#ffffff" "#fbf7ee""##.to_string()));
    assert!(
        told.iter()
            .any(|t| t.starts_with(r##"theme.light.muted "#444444""##)),
        "{told:?}"
    );
    assert!(
        !told.iter().any(|t| t.contains("dark.muted")),
        "it only follows"
    );
}

#[test]
fn a_reset_takes_out_the_line_of_the_vault() {
    let vault = config("yield* theme({ textSize: 20 });");
    let got = offer(&vault, STARTER, json!({ "theme.textSize": null })).unwrap();
    assert_eq!(told(&got.steps), ["theme.textSize 20 17"]);
    let same = offer(&vault, STARTER, json!({ "theme.textSize": 17 })).unwrap();
    assert_eq!(same.changes, [("theme.textSize".to_string(), None)]);
    assert_eq!(
        err(json!({ "theme.textSize": null })),
        "The theme has all of these values now."
    );
}

#[test]
fn a_wrong_name_or_value_gives_the_reason_and_the_nearest_name() {
    for (asked, want) in [
        (
            json!({ "theme.light.pge": "#ffffff" }),
            "Did you mean \"theme.light.page\"?",
        ),
        (
            json!({ "light.page": "#ffffff" }),
            "Did you mean \"theme.light.page\"?",
        ),
        (
            json!({ "theme.light.page": "red" }),
            "needs a color such as",
        ),
        (json!({ "theme.base": "Papr" }), "Did you mean \"Paper\"?"),
        (
            json!({ "theme.textSize": 99 }),
            "needs a number from 14 to 22",
        ),
        (
            json!({ "theme.windowFont": "Charter" }),
            "Only the owner can change it",
        ),
        (json!({ "daily.dir": "x" }), "Not a name"),
        (
            json!({ "encryption.password": "private-value" }),
            "Not a name",
        ),
        (json!({ "encryption.lockAfter": "1 hour" }), "Not a name"),
        (json!({ "hide": ["x"] }), "Not a name"),
        (json!({}), "all of these values now"),
    ] {
        let got = err(asked.clone());
        assert!(got.contains(want), "{asked}: {got}");
    }
}

#[test]
fn a_font_name_is_no_path_and_has_no_hidden_letters() {
    for bad in [
        "/etc/x.ttf",
        "a\\b",
        ".SF NS",
        " .x",
        "Char\u{202e}ter",
        "a\nb",
        "a\u{200b}",
    ] {
        let got = err(json!({ "theme.textFont": bad }));
        assert!(got.contains("Needs the name of a font"), "{bad:?}: {got}");
    }
}

#[test]
fn a_large_suggestion_and_many_errors_stay_small() {
    let many = |n: usize| -> Value {
        let all = (0..n).map(|i| (format!("x{i}"), json!(1)));
        Value::Object(all.collect())
    };
    assert!(err(many(65)).contains("at most 64 changes"));
    assert!(err(json!({ "theme.textFont": "x".repeat(9000) })).contains("8192 bytes"));
    let got = offer(STARTER, STARTER, many(30)).unwrap_err();
    assert_eq!((got.len(), got[10].as_str()), (11, "And 20 more."));
    let long = err(json!({ "x".repeat(3000): 1 }));
    assert!(long.len() < 200, "{long}");
}

#[test]
fn code_of_the_owner_is_not_changed() {
    let by_code = config("const p = 1;\nyield* theme({ light: { page: p } });");
    let got = offer(&by_code, STARTER, json!({ "theme.light.page": "#fffff0" })).unwrap_err();
    assert!(got[0].contains("Code of the owner sets it"), "{got:?}");
    let broken = "export const x = 1;";
    let got = offer(broken, STARTER, json!({ "theme.light.page": "#fffff0" })).unwrap_err();
    assert!(got[0].contains("cannot change the config.ts"), "{got:?}");
}

#[test]
fn text_of_rnote_stays_readable_on_each_ground() {
    for (asked, want) in [
        (
            json!({ "theme.light.text": "#eeeeee" }),
            "theme.light.text: The contrast on theme.light.page",
        ),
        (json!({ "theme.dark.muted": "#1e1e20" }), "theme.dark.muted"),
        (
            json!({ "theme.light.page": "#fbf3e4", "theme.light.muted": "#888888" }),
            "would be 2.9",
        ),
        (
            json!({ "theme.light.error": "#ffffff" }),
            "theme.light.error",
        ),
        (
            json!({ "theme.light.agent": "#ffffff" }),
            "theme.light.agent",
        ),
        (
            json!({ "theme.light.sidebar": "#2f3031" }),
            "on theme.light.sidebar",
        ),
        (
            json!({ "theme.dark.popup": "#dddddd" }),
            "on theme.dark.popup",
        ),
    ] {
        let got = err(asked.clone());
        assert!(
            got.contains(want) && got.contains("is the least"),
            "{asked}: {got}"
        );
    }
    for base in &BASES[1..] {
        ok(json!({ "theme.base": base.name }));
    }
}

#[test]
fn a_color_that_was_hard_to_read_before_does_not_stop_another_change() {
    let faint = config(r##"yield* theme({ light: { muted: "#cccccc" } });"##);
    offer(&faint, STARTER, json!({ "theme.textSize": 20 })).unwrap();
    offer(&faint, STARTER, json!({ "theme.light.muted": "#bbbbbb" })).unwrap();
    let worse = offer(&faint, STARTER, json!({ "theme.light.muted": "#eeeeee" }));
    assert!(worse.is_err());
}

#[test]
fn other_low_contrast_is_a_warning_with_a_color_that_fixes_it() {
    let got = ok(json!({ "theme.light.muted": "#888888", "theme.light.accent": "#ffeeee" }));
    let low: Vec<_> = got.low_contrast.iter().map(|l| l.part.path()).collect();
    assert_eq!(low, ["theme.light.accent", "theme.light.muted"]);
    let muted = &got.low_contrast[1];
    assert!((muted.contrast - 3.54).abs() < 0.01, "{}", muted.contrast);
    assert!(muted.fix.contrast(Color(0xFF_FFFF)) >= 4.5);
    assert!(ok(json!({ "theme.radius": 1 })).low_contrast.is_empty());
}

#[test]
fn a_color_that_is_kept_as_it_is_shows_too() {
    let asked = json!({ "theme.light.page": "#fbf3e4", "theme.light.muted": "#6a6a6b" });
    let got = ok(asked);
    let written: Vec<_> = got.changes.iter().map(|(path, _)| path.clone()).collect();
    let mut shown: Vec<_> = got.steps.iter().map(|s| s.part.path()).collect();
    assert!(
        shown.contains(&"theme.light.muted".to_string()),
        "{shown:?}"
    );
    shown.retain(|path| !written.contains(path));
    assert!(shown.is_empty() && written.len() == 2, "{shown:?}");
}

#[test]
fn the_heading_font_has_null_for_the_font_of_the_text() {
    assert!(err(json!({ "theme.headingFont": SAME })).contains("null"));
}

#[test]
fn a_huge_suggestion_is_refused() {
    let long = json!({ "theme.textFont": "x".repeat(MOST_BYTES) });
    assert!(err(long).contains("at most"));
    let mut fits = serde_json::Map::new();
    fits.insert("a".into(), "x".repeat(MOST_BYTES - 8).into());
    assert_eq!(serde_json::to_string(&fits).unwrap().len(), MOST_BYTES);
    assert!(check_size(&fits).is_ok());
}
