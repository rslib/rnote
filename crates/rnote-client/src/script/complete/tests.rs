use super::types::{API, Type};
use super::*;
use crate::script::lex::lex;

/// Completes at the `|` in `src`.
fn at(src: &str) -> Option<Found> {
    let at = src.find('|').expect("a caret");
    let src = src.replacen('|', "", 1);
    complete(&src, &lex(&src), at, &["Georgia", "Menlo"])
}

fn labels(src: &str) -> Vec<String> {
    let found = at(src).map(|f| f.items).unwrap_or_default();
    found.into_iter().map(|item| item.label).collect()
}

/// `src` after the item `label` is taken, with a `|` at the caret.
fn taken(src: &str, label: &str) -> String {
    let found = at(src).expect("a list");
    let item = found.items.iter().find(|i| i.label == label).expect(label);
    let src = src.replacen('|', "", 1);
    let edit = take(&src, &found.range, item);
    let mut out = src;
    out.replace_range(edit.range, &edit.text);
    out.insert(edit.caret, '|');
    out
}

fn body(line: &str) -> String {
    format!(
        "import {{ config }} from \"rnote\";\n\nexport default config(function* () {{\n  {line}\n}});\n"
    )
}

#[test]
fn the_types_of_the_file_are_read() {
    let theme = API.name("theme").expect("theme");
    assert!(theme.help.starts_with("The colors, fonts and sizes"));
    let fields = API.fields(&theme.params.as_ref().unwrap()[0].kind);
    let mode = fields.iter().find(|f| f.name == "mode").unwrap();
    assert_eq!(mode.shape, r#""system" | "light" | "dark""#);
    assert_eq!(mode.help, "Light, dark or the same as the system.");
    let light = fields.iter().find(|f| f.name == "light").unwrap();
    assert!(API.fields(&light.kind).iter().any(|f| f.name == "accent"));
    let names: Vec<_> = API.names.iter().map(|n| n.name).collect();
    for name in ["config", "Ui", "command", "stamp", "status", "sunburst"] {
        assert!(names.contains(&name), "{name}");
    }
    let hide = &API.name("hide").unwrap().params.as_ref().unwrap()[0];
    assert!(hide.rest && matches!(hide.kind, Type::Named("string")));
}

#[test]
fn an_import_lists_the_names_that_it_does_not_have() {
    let src = "import { config, d| } from \"rnote\";\n";
    assert_eq!(labels(src)[..3], ["daily", "deny", "dot"]);
    assert_eq!(
        taken(src, "daily"),
        "import { config, daily| } from \"rnote\";\n"
    );
    assert!(!labels("import { config, | } from \"rnote\";\n").contains(&"config".into()));
    assert_eq!(labels("import { d| } from \"./own\";\n"), [""; 0]);
}

#[test]
fn a_yield_lists_the_calls() {
    let all = labels(&body("yield* |"));
    for name in ["theme", "daily", "encryption", "hide", "keys", "command"] {
        assert!(all.contains(&name.into()), "{name}");
    }
    assert!(!all.contains(&"config".into()) && !all.contains(&"Ui".into()));
    assert_eq!(labels(&body("yield* the|")), ["theme"]);
    let found = at(&body("yield* the|")).unwrap();
    assert!(found.items[0].kind.starts_with("(values: ThemePatch | "));
    assert!(found.items[0].help.starts_with("The colors, fonts"));

    let handler = "yield* command(\"x\", function* () {\n    yield* |\n  });";
    let all = labels(&body(handler));
    assert!(all.contains(&"Ui".into()) && !all.contains(&"theme".into()));
    assert_eq!(labels(&body("const x = the|")), [""; 0]);
}

#[test]
fn a_taken_call_has_its_arguments_and_its_import() {
    let out = taken(&body("yield* the|"), "theme");
    assert!(
        out.starts_with("import { config, theme } from \"rnote\";\n"),
        "{out}"
    );
    assert!(out.contains("\n  yield* theme({ | });\n"), "{out}");
    let out = taken(&body("yield* enc|"), "encryption");
    assert!(out.contains("yield* encryption();|\n"), "{out}");
    let out = taken(&body("yield* key|"), "keys");
    assert!(out.contains("yield* keys({ | });\n"), "{out}");
    let out = taken(&body("yield* hid|"), "hide");
    assert!(out.contains("yield* hide(\"|\");\n"), "{out}");
    let out = taken(&body("yield* comm|"), "command");
    assert!(
        out.contains("yield* command(\"|\", function* () {});\n"),
        "{out}"
    );
    let out = taken(&body("yield* dai|({ dir: \"J\" });"), "daily");
    assert!(out.contains("yield* daily|({ dir: \"J\" });"), "{out}");
}

#[test]
fn an_import_that_is_there_stays_and_a_broken_text_gets_one() {
    let src = "import { config, theme } from \"rnote\";\nexport default config(function* () {\n  yield* the|\n});\n";
    let out = taken(src, "theme");
    assert_eq!(out.matches("theme").count(), 2, "{out}");
    let broken = body("yield* dai|\n  yield* theme({");
    assert!(taken(&broken, "daily").starts_with("import { config, daily } from"));
    let none = "export default config(function* () {\n  yield* dai|\n});\n";
    let out = taken(none, "daily");
    assert!(
        out.starts_with("import { daily } from \"rnote\";\nexport default"),
        "{out}"
    );
    let long = body("yield* dai|").replace("{ config }", "{\n  config,\n  theme,\n}");
    let out = taken(&long, "daily");
    let head = &out[..out.find("} from").unwrap()];
    assert!(
        head.contains("daily") && head.contains("\n  config,"),
        "{out}"
    );
}

#[test]
fn each_call_of_a_config_has_a_help_and_a_type() {
    for item in at(&body("yield* |")).unwrap().items {
        assert!(!item.help.is_empty(), "{} has no help", item.label);
        assert!(item.kind.starts_with('('), "{}: {}", item.label, item.kind);
    }
}

#[test]
fn the_fields_of_a_call_show_once() {
    let all = labels(&body(
        "yield* theme({ mode: \"dark\", |, base: \"Ocean\" });",
    ));
    assert!(all.contains(&"textSize".into()) && all.contains(&"light".into()));
    assert!(!all.contains(&"mode".into()) && !all.contains(&"base".into()));
    assert!(!all.contains(&"accent".into()), "a color goes in `light`");
    let colors = labels(&body("yield* theme({ light: { acc| } });"));
    assert_eq!(colors, ["accent"]);
    assert_eq!(
        labels(&body("yield* daily({ | });")),
        ["dir", "format", "template"]
    );
    let dir = at(&body("yield* daily({ di| });")).unwrap();
    assert_eq!(dir.items[0].help, "Where a new daily note goes.");
    assert_eq!(labels(&body("yield* encryption({ l| });")), ["lockAfter"]);
    assert_eq!(labels(&body("yield* encryption({ p| });")), ["password"]);
    let names = labels(&body("yield* keys({ bold: \"f5\", | });"));
    assert!(names.contains(&"new-note".into()) && !names.contains(&"bold".into()));
    let out = taken(&body("yield* keys({ new| });"), "new-note");
    assert!(out.contains("keys({ \"new-note\": \"|\" })"), "{out}");

    let out = taken(&body("yield* theme({ mo| });"), "mode");
    assert!(out.contains("theme({ mode: \"|\" })"), "{out}");
    let out = taken(&body("yield* theme({ lig| });"), "light");
    assert!(out.contains("theme({ light: { | } })"), "{out}");
    let out = taken(&body("yield* theme({ textSi| });"), "textSize");
    assert!(out.contains("theme({ textSize: | })"), "{out}");
    let out = taken(&body("yield* theme({ mo|: \"dark\" });"), "mode");
    assert!(out.contains("theme({ mode|: \"dark\" })"), "{out}");
}

#[test]
fn the_values_of_a_field_show() {
    let src = "theme({ textFont: 'Ro' })";
    let at_font = src.find("Ro").unwrap() + 2;
    let fonts = ["Rock 'n' Roll One"];
    let found = complete(src, &lex(src), at_font, &fonts).unwrap();
    let edit = take(src, &found.range, &found.items[0]);
    assert_eq!(edit.text, "\"Rock 'n' Roll One\"");
    let mode = body("yield* theme({ mode: \"|\" });");
    assert_eq!(labels(&mode), ["system", "light", "dark"]);
    assert!(taken(&mode, "dark").contains("theme({ mode: \"dark\"| })"));
    assert_eq!(
        labels(&body("yield* theme({ base: \"Hi|\" });")),
        ["High contrast"]
    );
    let bare = body("yield* theme({ mode: | });");
    assert!(taken(&bare, "dark").contains("theme({ mode: \"dark\"| })"));
    assert_eq!(
        labels(&body("yield* theme({ textFont: \"|\" });")),
        ["System", "Georgia", "Menlo"]
    );
    assert_eq!(
        labels(&body("yield* theme({ headingFont: \"men|\" });")),
        ["Menlo"]
    );
    let times = labels(&body("yield* encryption({ lockAfter: \"|\" });"));
    assert_eq!(times[1], "5 minutes");
    assert_eq!(
        labels(&body("yield* on(\"|\", () => {});")),
        ["note.saved", "pdf.highlighted"]
    );
    assert_eq!(
        labels(&body("yield* allow(\"x\", \"rename\", \"de|\");")),
        ["delete"]
    );
    let flag = "import { bar } from \"rnote\";\nbar([], { x: 1, y: 1 });\nsunburst([], { path: \"p\", value: \"v\", polar: | });";
    assert_eq!(labels(flag), ["true", "false"]);
    assert!(taken(flag, "true").contains("polar: true| }"));
    let flame = "import { flamegraph } from \"rnote\";\nflamegraph([], { | });";
    let fields = [
        "path", "value", "fill", "tip", "before", "color", "width", "height",
    ];
    assert_eq!(labels(flame), fields);
    assert_eq!(labels(&body("yield* daily({ dir: \"|\" });")), [""; 0]);
}

#[test]
fn a_color_has_its_swatch() {
    let found = at(&body("yield* theme({ dark: { accent: \"|\" } });")).unwrap();
    let forest = found.items.iter().find(|i| i.help == "Forest").unwrap();
    assert_eq!(forest.label, "#74c493");
    assert_eq!(forest.color.map(|c| c.hex()), Some("#74c493".into()));
    let note = at(&body("yield* theme({ light: { note: \"|\" } });")).unwrap();
    assert_eq!(note.items.len(), 1, "all themes have the same one");
    assert_eq!(
        labels(&body("yield* theme({ light: { accent: \"#2f|\" } });")),
        ["#2f7d4f"]
    );
}

#[test]
fn a_string_and_a_comment_have_no_list() {
    for line in [
        "yield* hide(\"yield* |\");",
        "// yield* the|",
        "/* yield* the| */",
        "yield* command(\"x\", () => `yield* the|`);",
        "const re = /yield* the|/;",
        "const s = \"{ mo|\";",
        "yield* theme({ mode: \"dark\"| });",
        "yield* x.theme({ | });",
        "yield* theme({ mode: 1 + | });",
    ] {
        assert_eq!(at(&body(line)), None, "{line}");
    }
}

#[test]
fn a_string_with_no_end_still_has_its_values() {
    let src = body("yield* theme({ mode: \"da|");
    assert_eq!(labels(&src), ["dark"]);
    assert!(taken(&src, "dark").contains("mode: \"dark\"|\n"));
}

#[test]
fn a_whole_word_alone_needs_no_list() {
    assert_eq!(at(&body("yield* theme({ mode: \"dark|\" });")), None);
    assert_eq!(at(&body("yield* theme|({});")), None);
}

#[test]
fn any_place_in_any_text_is_safe() {
    let src = body(
        "yield* theme({ mode: \"dark\", light: { page: '#fff' } }); // \u{e9}\u{1f600}\n  const t = `a${b}c`;",
    );
    let open = body("yield* daily({ dir: \"\u{e9}\u{1f600}");
    let open = open.split("\n});").next().unwrap();
    let all = [src.as_str(), open, "`\u{e9}", "'\u{e9}", "\"\\\u{e9}"];
    let places = all
        .iter()
        .flat_map(|src| (0..=src.len()).map(move |end| (*src, end)));
    for (src, end) in places.filter(|(src, i)| src.is_char_boundary(*i)) {
        for text in [&src[..end], src] {
            if let Some(found) = complete(text, &lex(text), end, &[""; 0]) {
                for item in &found.items {
                    let edit = take(text, &found.range, item);
                    let mut out = text.to_string();
                    out.replace_range(edit.range, &edit.text);
                    assert!(out.is_char_boundary(edit.caret));
                }
            }
        }
    }
}

#[test]
fn a_place_that_is_not_in_the_text_has_no_list() {
    let src = "\"\u{1f600}\"";
    for at in [2, 99] {
        assert!(complete(src, &lex(src), at, &[""; 0]).is_none());
    }
}

#[test]
fn the_name_that_was_typed_comes_first() {
    assert_eq!(labels(&body("yield* pane|"))[0], "pane");
    assert_eq!(labels(&body("yield* PAN|"))[..2], ["panel", "pane"]);
}
