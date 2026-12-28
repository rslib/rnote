use serde_json::json;

use super::*;

fn skin(name: &str, from: &str, options: Value) -> Value {
    json!({ "name": name, "from": from, "options": options })
}

fn with(imports: &str, body: &str) -> String {
    format!(
        "import {{ config, theme }} from \"rnote\";\n{imports}\nexport default config(function* () {{\n{body}}});\n"
    )
}

fn put(src: &str, value: Option<Value>) -> Result<String, Refused> {
    change(src, &[(SKIN.into(), value)])
}

fn now(src: &str) -> Option<Value> {
    match read(src).get(SKIN) {
        Current::Plain { value, .. } => Some(value),
        Current::Unset => None,
        Current::Code { line } => panic!("line {line} has code"),
    }
}

#[test]
fn a_skin_goes_in_changes_and_goes_out() {
    let piggy = |options| skin("piggy", BUILT_IN, options);
    let import = "import { piggy } from \"rnote/skins\";\n";
    let theme = "  yield* theme({ base: \"Ink\" });\n";
    let quiet = skin("quiet", "./skins/quiet", json!({}));
    let cases = [
        // After the other calls, so its values win.
        (
            with("", theme),
            Some(piggy(json!({ "look": "moon" }))),
            with(
                import,
                &format!("{theme}  yield* piggy({{ look: \"moon\" }});\n"),
            ),
        ),
        (
            with(import, "  yield* piggy({ look: \"moon\" });\n"),
            Some(piggy(json!({}))),
            with(import, "  yield* piggy();\n"),
        ),
        // The new one takes the lines of the old one.
        (
            with(import, &format!("  yield* piggy();\n{theme}")),
            Some(quiet.clone()),
            with(
                "import { quiet } from \"./skins/quiet\";\n",
                &format!("  yield* quiet();\n{theme}"),
            ),
        ),
        (
            with(import, &format!("  yield* piggy();\n{theme}")),
            None,
            with("", theme),
        ),
        // A list keeps the names that something else uses.
        (
            with(
                "import { a, quiet } from \"./skins/quiet.ts\";\n",
                "  yield* quiet();\n",
            ),
            Some(piggy(json!({}))),
            with(
                "import { a } from \"./skins/quiet.ts\";\nimport { piggy } from \"rnote/skins\";\n",
                "  yield* piggy();\n",
            ),
        ),
        // Two skins with one name.
        (
            with(
                "import { piggy } from \"./skins/piggy/piggy\";\n",
                "  yield* piggy();\n",
            ),
            Some(piggy(json!({}))),
            with(import, "  yield* piggy();\n"),
        ),
        (
            with("const piggy = 1;\n", ""),
            Some(piggy(json!({}))),
            with(
                "import { piggy as piggy2 } from \"rnote/skins\";\nconst piggy = 1;\n",
                "  yield* piggy2();\n",
            ),
        ),
    ];
    for (src, value, want) in cases {
        let out = put(&src, value.clone()).unwrap_or_else(|why| panic!("{why}\n{src}"));
        assert_eq!(out, want);
        assert_eq!(now(&out), value);
    }
    let first = put(STARTER, Some(quiet.clone())).unwrap();
    assert_eq!(now(&first), Some(quiet));
    assert_eq!(put(&first, None).unwrap(), STARTER);
}

#[test]
fn a_skin_comes_back_in_its_place() {
    let theme = "  yield* theme({ base: \"Ink\" });\n";
    let import = "import { quiet } from \"./skins/quiet\";\n";
    for body in [
        format!("  yield* quiet();\n{theme}"),
        format!("{theme}  yield* quiet();\n"),
    ] {
        let src = with(import, &body);
        let old = read(&src);
        let Current::Plain { mut value, .. } = old.get(SKIN) else {
            panic!("a plain skin");
        };
        value[PLACE] = old.skin_place.into();
        let without = put(&src, None).unwrap();
        assert_eq!(put(&without, Some(value)).unwrap(), src);
    }
}

#[test]
fn a_skin_that_code_decides_about_stays() {
    let import = "import { piggy, xp } from \"rnote/skins\";\n";
    let cases = [
        (import, "  yield* piggy();\n  yield* xp();\n"),
        (import, "  if (1) { yield* piggy(); }\n"),
        (import, "  yield* piggy({ look: look() });\n"),
        (import, "  yield* piggy(...all);\n"),
        (import, "  use(piggy);\n"),
        (
            "import * as all from \"rnote/skins\";\n",
            "  yield* all.piggy();\n",
        ),
        (
            "import quiet from \"./skins/quiet\";\n",
            "  yield* quiet();\n",
        ),
    ];
    for (import, body) in cases {
        let src = with(import, body);
        assert!(
            matches!(read(&src).get(SKIN), Current::Code { .. }),
            "{src}"
        );
        for value in [None, Some(skin("xp", BUILT_IN, json!({})))] {
            let why = put(&src, value).unwrap_err().0;
            assert!(why.contains("sets the skin with code"), "{why}");
        }
    }
    let src = with(import, "  yield* piggy({ /* mine */ });\n");
    let why = put(&src, None).unwrap_err().0;
    assert!(why.contains("has a comment"), "{why}");
}

#[test]
fn a_change_of_the_theme_leaves_the_skin() {
    let src = with(
        "import { piggy } from \"rnote/skins\";\n",
        "  yield* piggy({ look: \"moon\" });\n",
    );
    let out = set(&src, "theme.textSize", &json!(18)).unwrap();
    assert_eq!(now(&out), now(&src));
    assert!(out.contains("textSize: 18"));
}

#[test]
fn only_a_good_value_is_a_skin() {
    for value in [
        skin("a b", BUILT_IN, json!({})),
        skin("", BUILT_IN, json!({})),
        skin("a", "./other/a", json!({})),
        skin("a", "./skins/a.ts", json!({})),
        skin("a", BUILT_IN, json!({ "b": 1 })),
        skin("a", BUILT_IN, json!([])),
        json!("piggy"),
    ] {
        assert!(put(STARTER, Some(value.clone())).is_err(), "{value}");
    }
    let odd = skin("a", "./skins/\"\n", json!({}));
    let out = put(STARTER, Some(odd.clone())).unwrap();
    assert_eq!(now(&out), Some(odd));
}

#[test]
fn a_file_lists_the_skins_that_it_makes() {
    let src = r##"import { box, skin } from "rnote/skin";
const helper = skin("Not exported", { *setup() {} });
export const quiet = skin("Quiet", {
  options: { ink: ["Black", "Sepia"], airy: true, } as const,
  *setup(ui, options) { yield* ui.theme({ base: "Paper" }); },
});
export const bare = skin("Bare", { *setup(ui) {}, options: { x: false } });
export const none = skin("None", { *setup(ui) { const a = { options: 1 }; } });
export const code = skin("Code", { options: all(), *setup(ui) {} });
"##;
    let texts = |all: &[&str]| Choice::Texts(all.iter().map(|t| t.to_string()).collect());
    let made = |name: &str, title: &str, options: Vec<(String, Choice)>| Made {
        name: name.into(),
        title: title.into(),
        options,
    };
    let want = vec![
        made(
            "quiet",
            "Quiet",
            vec![
                ("ink".into(), texts(&["Black", "Sepia"])),
                ("airy".into(), Choice::Switch(true)),
            ],
        ),
        made("bare", "Bare", vec![("x".into(), Choice::Switch(false))]),
        made("none", "None", Vec::new()),
        made("code", "Code", Vec::new()),
    ];
    assert_eq!(skins_in(src), want);
    assert!(skins_in("export const a = skin(\"A\", {});").is_empty());
}
