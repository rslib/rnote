use serde_json::json;

use super::*;

const ONE_LINE: &str = "import { config, theme } from \"rnote\"; export default config(function* () { yield* theme({ base: \"Forest\" }); });\n";

/// A config with `body`, which imports the names of all settings.
fn with(body: &str) -> String {
    format!(
        "import {{ attachments, config, daily, encryption, templates, theme }} from \"rnote\";\n\nexport default config(function* () {{\n{body}}});\n"
    )
}

fn why(result: Result<String, Refused>) -> String {
    match result {
        Ok(text) => panic!("not refused:\n{text}"),
        Err(why) => why.0,
    }
}

fn plain(src: &str, path: &str) -> Option<Value> {
    match read(src).get(path) {
        Current::Plain { value, .. } => Some(value),
        Current::Unset => None,
        Current::Code { line } => panic!("line {line} has code for {path}"),
    }
}

#[test]
fn an_edit_changes_only_its_bytes() {
    let cases: &[(&str, &str, Option<Value>, &str)] = &[
        // One line.
        (
            ONE_LINE,
            "theme.base",
            Some(json!("Ink")),
            "import { config, theme } from \"rnote\"; export default config(function* () { yield* theme({ base: \"Ink\" }); });\n",
        ),
        (
            ONE_LINE,
            "theme.textSize",
            Some(json!(18.0)),
            "import { config, theme } from \"rnote\"; export default config(function* () { yield* theme({ base: \"Forest\", textSize: 18 }); });\n",
        ),
        (
            ONE_LINE,
            "templates",
            Some(json!("t")),
            "import { config, templates, theme } from \"rnote\"; export default config(function* () { yield* theme({ base: \"Forest\" }); yield* templates(\"t\"); });\n",
        ),
        (
            ONE_LINE,
            "theme.base",
            None,
            "import { config, theme } from \"rnote\"; export default config(function* () { });\n",
        ),
        // The first setting of a new file.
        (
            STARTER,
            "theme.light.page",
            Some(json!("#fbf7ee")),
            "import { config, theme } from \"rnote\";\n\nexport default config(function* () {\n  yield* theme({ light: { page: \"#fbf7ee\" } });\n});\n",
        ),
        (
            STARTER,
            "attachments",
            Some(json!("files")),
            "import { attachments, config } from \"rnote\";\n\nexport default config(function* () {\n  yield* attachments(\"files\");\n});\n",
        ),
        (
            "import { config } from 'rnote'\nexport default config(function* () {})\n",
            "encryption",
            Some(json!({})),
            "import { config, encryption } from 'rnote'\nexport default config(function* () {\n  yield* encryption();\n})\n",
        ),
        // A plain function, tabs, no semicolon, and no import before.
        (
            "export default function* () {\n\tconst a = 1\n}\n",
            "daily.dir",
            Some(json!("journal")),
            "import { daily } from \"rnote\";\nexport default function* () {\n\tconst a = 1\n\tyield* daily({ dir: \"journal\" })\n}\n",
        ),
        // Line ends, a BOM and a type-only import stay.
        (
            "\u{feff}import type { ThemePatch } from \"rnote\";\r\nimport { config } from \"rnote\"; // mine\r\nexport default config(function* () {\r\n\r\n});\r\n",
            "templates",
            Some(json!("a\"b\\\u{2028}")),
            "\u{feff}import type { ThemePatch } from \"rnote\";\r\nimport { config, templates } from \"rnote\"; // mine\r\nexport default config(function* () {\r\n\r\n  yield* templates(\"a\\\"b\\\\\\u2028\");\r\n});\r\n",
        ),
        (
            "import type { ThemePatch } from \"rnote\"; // types\nexport default function* () {\n}\n",
            "templates",
            Some(json!("t")),
            "import type { ThemePatch } from \"rnote\"; // types\nimport { templates } from \"rnote\";\nexport default function* () {\n  yield* templates(\"t\");\n}\n",
        ),
        // The import list keeps its order and its shape.
        (
            "import {\n  Effect, // all of it\n  config // last\n} from \"rnote\";\nexport default config(function* () {\n});\n",
            "daily.format",
            Some(json!("YYYY")),
            "import {\n  Effect, // all of it\n  config, // last\n  daily\n} from \"rnote\";\nexport default config(function* () {\n  yield* daily({ format: \"YYYY\" });\n});\n",
        ),
        (
            "import {\n  config,\n  type ThemePatch,\n} from \"rnote\";\nexport default config(function* () {\n});\n",
            "templates",
            Some(json!("t")),
            "import {\n  config,\n  templates,\n  type ThemePatch,\n} from \"rnote\";\nexport default config(function* () {\n  yield* templates(\"t\");\n});\n",
        ),
        (
            "import { theme, config } from \"rnote\";\nexport default config(function* () {\n});\n",
            "templates",
            Some(json!("t")),
            "import { theme, config, templates } from \"rnote\";\nexport default config(function* () {\n  yield* templates(\"t\");\n});\n",
        ),
        (
            "import * as r from \"rnote\";\nexport default function* () {\n  yield* r.hide(\"x\");\n}\n",
            "templates",
            Some(json!("t")),
            "import * as r from \"rnote\";\nimport { templates } from \"rnote\";\nexport default function* () {\n  yield* r.hide(\"x\");\n  yield* templates(\"t\");\n}\n",
        ),
    ];
    for (src, path, value, want) in cases {
        let got = match value {
            Some(value) => set(src, path, value),
            None => unset(src, path),
        };
        assert_eq!(got.as_deref(), Ok(*want), "{path} in\n{src}");
    }
}

#[test]
fn an_edit_in_a_body_keeps_the_comments_and_the_other_values() {
    let cases: &[(&str, &str, Option<Value>, &str)] = &[
        (
            "  yield* theme({\n    // Keep this for the projector\n    textSize: 20, // try 18 next\n  });\n",
            "theme.textSize",
            None,
            "  // Keep this for the projector\n  // try 18 next\n",
        ),
        (
            "  yield* theme({\n    // big\n    textSize: 20, // for my eyes\n    light: { page: '#fff' as const, },\n  } as const);\n",
            "theme.light.page",
            Some(json!("#eee")),
            "  yield* theme({\n    // big\n    textSize: 20, // for my eyes\n    light: { page: \"#eee\" as const, },\n  } as const);\n",
        ),
        (
            "  yield* theme({\n    textSize: 20, // for my eyes\n  });\n",
            "theme.base",
            Some(json!("Ink")),
            "  yield* theme({\n    textSize: 20, // for my eyes\n    base: \"Ink\",\n  });\n",
        ),
        (
            "  yield* theme({\n    textSize: 20 // for my eyes\n  });\n",
            "theme.dark.accent",
            Some(json!("#e08a5c")),
            "  yield* theme({\n    textSize: 20, // for my eyes\n    dark: { accent: \"#e08a5c\" }\n  });\n",
        ),
        (
            "  yield* theme({\n    textSize: 20, // for my eyes\n    base: \"Ink\"\n  });\n",
            "theme.base",
            None,
            "  yield* theme({\n    textSize: 20, // for my eyes\n  });\n",
        ),
        (
            "  yield* theme({ /* a */ textSize: 20 /* b */, /* c */ base: \"Ink\" });\n",
            "theme.base",
            None,
            "  yield* theme({ /* a */ textSize: 20 /* b */ /* c */ });\n",
        ),
        (
            "  yield* theme({ textSize: 20, base: \"Ink\", });\n",
            "theme.textSize",
            None,
            "  yield* theme({ base: \"Ink\", });\n",
        ),
        (
            "  yield* encryption({\n    // keep\n    lockAfter: '5m',\n  }\n);\n",
            "encryption.lockAfter",
            None,
            "  yield* encryption(// keep\n);\n",
        ),
        // The last call with the field changes, and a reset takes it from all of them.
        (
            "  yield* theme({ base: \"A\", textSize: 1 });\n  yield* theme({ base: \"B\" });\n  yield* theme({ textSize: 2 });\n",
            "theme.base",
            Some(json!("C")),
            "  yield* theme({ base: \"A\", textSize: 1 });\n  yield* theme({ base: \"C\" });\n  yield* theme({ textSize: 2 });\n",
        ),
        (
            "  yield* theme({ base: \"A\", textSize: 1 });\n  yield* theme({ base: \"B\" }); // B\n  yield* theme({ light: { page: \"#fff\" } });\n",
            "theme.base",
            None,
            "  yield* theme({ textSize: 1 });\n  // B\n  yield* theme({ light: { page: \"#fff\" } });\n",
        ),
        (
            "  yield* theme({ light: { page: \"#fff\" } });\n  yield* daily({ dir: \"a\" });\n",
            "theme.light.page",
            None,
            "  yield* daily({ dir: \"a\" });\n",
        ),
        (
            "  yield* encryption({ lockAfter: \"1 hour\" });\n",
            "encryption.lockAfter",
            None,
            "  yield* encryption();\n",
        ),
        (
            "  yield* encryption();\n",
            "encryption.lockAfter",
            Some(json!("2 hours")),
            "  yield* encryption({ lockAfter: \"2 hours\" });\n",
        ),
        (
            "  yield* encryption();\n",
            "encryption",
            Some(json!({})),
            "  yield* encryption();\n",
        ),
        (
            "  yield* encryption();\n  yield* encryption({ lockAfter: 60000 });\n",
            "encryption",
            None,
            "",
        ),
        (
            "  yield* templates(\"a\");\n  yield* templates(`b\\n`);\n",
            "templates",
            Some(json!("c")),
            "  yield* templates(\"a\");\n  yield* templates(\"c\");\n",
        ),
        // The function of the theme comes first, so a later value wins.
        (
            "  yield* theme((input) => ({ base: input.mode }));\n",
            "theme.textSize",
            Some(json!(18)),
            "  yield* theme((input) => ({ base: input.mode }));\n  yield* theme({ textSize: 18 });\n",
        ),
        // No line goes on with the one before.
        (
            "  const a = b\n  yield* templates(\"x\");\n  (a)()\n",
            "templates",
            None,
            "  const a = b\n  ;\n  (a)()\n",
        ),
        (
            "  const re = /[\"'`}]/;\n  // yield* theme({ base: \"no\" });\n  const s = 'yield* theme({ base: \"no\" })' + `yield* theme(${`{`})`;\n",
            "theme.base",
            Some(json!("Ink")),
            "  const re = /[\"'`}]/;\n  // yield* theme({ base: \"no\" });\n  const s = 'yield* theme({ base: \"no\" })' + `yield* theme(${`{`})`;\n  yield* theme({ base: \"Ink\" });\n",
        ),
        (
            "  if (x) {\n    foo(function () { return 1; }, () => { throw y; });\n  }\n",
            "daily.dir",
            Some(json!("d")),
            "  if (x) {\n    foo(function () { return 1; }, () => { throw y; });\n  }\n  yield* daily({ dir: \"d\" });\n",
        ),
        (
            "  const f = (a: string): { b: string } => {\n    return a;\n  };\n  function g(): string { return \"\" }\n",
            "daily.dir",
            Some(json!("d")),
            "  const f = (a: string): { b: string } => {\n    return a;\n  };\n  function g(): string { return \"\" }\n  yield* daily({ dir: \"d\" });\n",
        ),
        (
            "  yield* daily({});\n",
            "theme.base",
            None,
            "  yield* daily({});\n",
        ),
    ];
    for (body, path, value, want) in cases {
        let src = with(body);
        let got = match value {
            Some(value) => set(&src, path, value),
            None => unset(&src, path),
        };
        assert_eq!(got.as_ref(), Ok(&with(want)), "{path} in\n{body}");
        let crlf = |text: &str| format!("{BOM}{}", text.replace('\n', "\r\n"));
        let got = match value {
            Some(value) => set(&crlf(&src), path, value),
            None => unset(&crlf(&src), path),
        };
        assert_eq!(got.as_ref(), Ok(&crlf(&with(want))), "{path} in\n{body}");
        if let Some(value) = value {
            assert_eq!(plain(&with(want), path).as_ref(), Some(value));
        }
    }
}

#[test]
fn a_clear_division_is_no_reason_to_refuse() {
    for body in ["  const a = b! / 2 / c;\n", "  const a = b.of / 2 / c;\n"] {
        let after = set(&with(body), "theme.base", &json!("x"));
        let after = after.unwrap_or_else(|why| panic!("{}", why.0));
        assert!(after.contains(body), "{after}");
        assert_eq!(plain(&after, "theme.base"), Some(json!("x")));
    }
}

#[test]
fn a_refusal_names_the_line() {
    let theme = "theme.base";
    let cases: &[(&str, &str, &str)] = &[
        ("  yield* theme({ base: pick() });\n", theme, "Line 4 sets"),
        ("  yield* theme({ base });\n", theme, "Line 4 sets"),
        ("  yield* theme({ base: `a${b}` });\n", theme, "Line 4 sets"),
        ("  yield* theme({ ...mine });\n", theme, "Line 4 sets"),
        (
            "  yield* theme({ [\"base\"]: \"a\" });\n",
            theme,
            "Line 4 sets",
        ),
        (
            "  yield* theme({ base: \"a\", \"base\": \"b\" });\n",
            theme,
            "Line 4 sets",
        ),
        (
            "  yield* theme({ __proto__: { base: \"a\" } });\n",
            theme,
            "Line 4 sets",
        ),
        (
            "  yield* theme({ base: \"a\" });\n  yield* theme(mine);\n",
            theme,
            "Line 5 sets",
        ),
        (
            "  yield* theme({ light: mine });\n",
            "theme.light.page",
            "Line 4 sets",
        ),
        (
            "  yield* theme({ base: \"a\" });\n  yield* theme(function* () {});\n",
            theme,
            "The function in line 5",
        ),
        (
            "  yield* daily(() => ({ path: \"a\" }));\n",
            "daily.dir",
            "The function in line 4",
        ),
        (
            "  yield* attachments((note) => note);\n",
            "attachments",
            "The function in line 4",
        ),
        (
            "  if (x) yield* theme({ base: \"a\" });\n",
            theme,
            "Line 4 sets `theme` inside other code",
        ),
        (
            "  if (x)\n    yield* theme({ base: \"a\" });\n",
            theme,
            "Line 5 sets",
        ),
        (
            "  if (x) {} else\n    yield* theme({ base: \"a\" });\n",
            theme,
            "Line 5 sets",
        ),
        (
            "  const part = theme({ base: \"a\" });\n  yield* part;\n",
            theme,
            "Line 4 sets",
        ),
        (
            "  yield* theme({ base: \"a\" })\n  .pipe(x);\n",
            theme,
            "Line 4 sets",
        ),
        (
            "  yield* theme({ base: \"a\" })\n  (x);\n",
            theme,
            "Line 4 sets",
        ),
        (
            "  yield* (night ? theme({ base: \"a\" }) : theme({ base: \"b\" }));\n",
            theme,
            "Line 4 sets",
        ),
        (
            "  const theme = 1;\n",
            theme,
            "Line 4 uses the name `theme`",
        ),
        (
            "  const { theme } = x;\n",
            theme,
            "Line 4 uses the name `theme`",
        ),
        (
            "  const t = theme;\n  yield* t({});\n",
            theme,
            "Line 4 uses the name `theme`",
        ),
        (
            "  if (x) return;\n",
            theme,
            "Line 4 can end the config early with `return`",
        ),
        (
            "  a()\n  { return; }\n",
            theme,
            "Line 5 can end the config early with `return`",
        ),
        (
            "  a++\n  /\"/.test(b); /\"/.test(c);\n",
            theme,
            "rnote does not understand line 5",
        ),
        (
            "  if (x) { throw y; }\n",
            theme,
            "Line 4 can end the config early with `throw`",
        ),
        (
            "  const a = {\n    b: [1, 2),\n  };\n",
            theme,
            "The bracket in line 5",
        ),
        ("  const a = (1;\n", theme, "The bracket in line"),
        (
            "  const a = \"b;\n",
            theme,
            "The text that starts in line 4",
        ),
        ("  const a = `b;\n", theme, "The text that starts in line 4"),
        (
            "  const a = 1; /* b\n",
            theme,
            "The text that starts in line 4",
        ),
        (
            "  if (x) /a/.test(y);\n",
            theme,
            "rnote does not understand line 4",
        ),
        (
            "  const a = f(b)! / 2 / c;\n",
            theme,
            "rnote does not understand line 4",
        ),
        (
            "  if (x)! /a/.test(y);\n",
            theme,
            "rnote does not understand line 4",
        ),
        (
            "  // a\u{2028}  yield* theme(x);\n",
            theme,
            "rnote does not understand line 4",
        ),
        (
            "  yield* th\\u0065me(x);\n",
            theme,
            "rnote does not understand line 4",
        ),
        (
            "  const r = yield* import(\"rnote\");\n",
            theme,
            "Line 4 imports code",
        ),
    ];
    for (body, path, want) in cases {
        let why = why(set(&with(body), path, &json!("x")));
        assert!(why.starts_with(want), "{why}\nfor {path} in\n{body}");
    }
    let files: &[(&str, &str)] = &[
        ("", "This file has no `export default"),
        ("const a = 1;\n", "This file has no `export default"),
        (
            "import { config } from \"rnote\";\nconst c = config(function* () {});\nexport default c;\n",
            "Line 3 does not export",
        ),
        (
            "import { config } from \"./mine\";\nexport default config(function* () {});\n",
            "Line 2 does not export",
        ),
        (
            "import { config } from \"rnote\";\nexport default config(function* () {}).x;\n",
            "Line 2 does not export",
        ),
        (
            "import { config } from \"rnote\";\nexport default config(function* () {\n  const { config } = x;\n});\n",
            "Line 3 uses the name `config`",
        ),
        (
            "import { config } from \"rnote\";\nexport default config(function* () {\n  config(x);\n});\n",
            "Line 3 uses the name `config`",
        ),
        (
            "import { config, theme as t } from \"rnote\";\nexport default config(function* () {});\n",
            "Line 1 imports `theme` as `t`",
        ),
        (
            "import { theme } from \"./mine\";\nexport default function* () {}\n",
            "Line 1 uses the name `theme`",
        ),
        (
            "import { type theme } from \"rnote\";\nexport default function* () {}\n",
            "Line 1 uses the name `theme`",
        ),
        (
            "import * as r from \"rnote\";\nexport default function* () {\n  yield* r.theme({});\n}\n",
            "Line 3 can set `theme` through `r`",
        ),
        (
            "import * as r from \"rnote\";\nexport default function* () {\n  yield* r[\"theme\"]({});\n}\n",
            "Line 3 can set `theme` through `r`",
        ),
    ];
    for (src, want) in files {
        let why = why(set(src, theme, &json!("x")));
        assert!(why.starts_with(want), "{why}\nfor\n{src}");
    }
    for path in [
        "theme",
        "theme.light",
        "theme.a.b",
        "daily",
        "hide",
        "templates.x",
        "",
        "daily.",
        "theme.light.__proto__",
    ] {
        let why = why(set(STARTER, path, &json!("x")));
        assert_eq!(why, format!("rnote cannot change `{path}` in config.ts."));
    }
    let proto = serde_json::from_str("{\"__proto__\": 1}").unwrap();
    assert!(why(set(STARTER, "theme.base", &proto)).contains("__proto__"));
}

#[test]
fn a_reset_never_hides_a_value_that_code_can_still_give() {
    for (body, path) in [
        (
            "  yield* theme({ base: \"a\" });\n  yield* theme({ ...mine });\n",
            "theme.base",
        ),
        ("  yield* theme({ base: pick() });\n", "theme.base"),
        (
            "  yield* daily(fn1 => 1);\n  yield* daily({ dir: \"a\" });\n",
            "daily.dir",
        ),
        (
            "  yield* attachments((n) => n);\n  yield* attachments(\"a\");\n",
            "attachments",
        ),
        ("  if (x) yield* templates(\"a\");\n", "templates"),
    ] {
        why(unset(&with(body), path));
    }
}

#[test]
fn read_gives_each_call_with_its_line_and_its_values() {
    let src = with(
        "  yield* theme({\n    \"base\": 'F\\u006frest\\x21',\n    light: { page: `#fff`, text: ink },\n    textSize: -1_0.5, radius: 0x10,\n  })\n  yield* daily({ dir: \"a\" })\n  if (x) yield* templates(\"a\")\n  yield* templates(\"b\", 2)\n  yield* attachments(() => \"c\")\n  yield* encryption();\n",
    );
    let field = |path: &str, line, value| Field {
        path: path.into(),
        line,
        value,
    };
    let call = |name: &str, line, found| Call {
        name: name.into(),
        line,
        found,
    };
    let want = vec![
        call(
            "theme",
            4,
            Found::Fields(vec![
                field("base", 5, Some(json!("Forest!"))),
                field("light.page", 6, Some(json!("#fff"))),
                field("light.text", 6, None),
                field("textSize", 7, Some(json!(-10.5))),
                field("radius", 7, Some(json!(16))),
            ]),
        ),
        call(
            "daily",
            9,
            Found::Fields(vec![field("dir", 9, Some(json!("a")))]),
        ),
        call("templates", 10, Found::Nested),
        call("templates", 11, Found::Values(vec![json!("b"), json!(2)])),
        call("attachments", 12, Found::Function),
        call("encryption", 13, Found::Fields(Vec::new())),
    ];
    let config = read(&src);
    assert_eq!(
        config,
        Config {
            calls: want,
            refused: None,
            ..Config::default()
        }
    );
    assert_eq!(config.get("theme.light.text"), Current::Code { line: 6 });
    assert_eq!(config.get("theme.dark.text"), Current::Unset);
    assert_eq!(config.get("templates"), Current::Code { line: 10 });

    let src = "import { hide, keys } from \"rnote\";\nexport default function* () {\n  yield* hide(\"a/**\", [\"b\", { c: null, },]);\n  yield* keys(name);\n  yield* other(\"x\");\n}\n";
    let calls = read(src).calls;
    let want = [
        call(
            "hide",
            3,
            Found::Values(vec![json!("a/**"), json!(["b", { "c": null }])]),
        ),
        call("keys", 4, Found::Code),
    ];
    assert_eq!(calls, want);
    assert!(read("export default (").refused.is_some());
}

/// A default in the settings would be wrong when the file sets the value in another way.
#[test]
fn read_never_hides_a_value_that_it_cannot_follow() {
    for more in [
        "  yield* (night ? theme({ base: \"a\" }) : theme({ base: \"b\" }));\n",
        "  yield* on(\"open\", ({ theme }) => theme.base);\n",
        "  const theme = 1;\n",
    ] {
        let config = read(&with(&format!(
            "  yield* theme({{ textSize: 18 }});\n{more}"
        )));
        assert_eq!(config.get("theme.textSize"), Current::Code { line: 5 });
        assert_eq!(config.get("daily.dir"), Current::Unset);
    }
    let body = |import: &str, call: &str| {
        format!(
            "import {import} from \"rnote\";\nexport default function* () {{\n  yield* {call};\n}}\n"
        )
    };
    let src = body("{ theme as t }", "t({ textSize: 18 })");
    assert_eq!(read(&src).get("theme.textSize"), Current::Code { line: 1 });
    let src = body("* as r", "r.theme({ textSize: 18 })");
    assert_eq!(read(&src).get("theme.textSize"), Current::Code { line: 3 });
    assert_eq!(read(&src).get("daily.dir"), Current::Unset);
    let src = body("{ config }", "theme({ textSize: 18 })");
    assert_eq!(read(&src).get("theme.textSize"), Current::Unset);
    let src = body("{ config }", "(yield* import(\"rnote\")).theme({})");
    assert!(read(&src).refused.is_some());
}

#[test]
fn types_around_a_setting_do_not_hide_it() {
    let lines = [
        "  const a: Array<string> = []\n",
        "  let a: Array<string>\n",
        "  let a: Map<string, Array<string>>\n",
        "  const a = b!\n",
        "  const a = { b: 1 } as const\n",
        "  const a = b.type\n",
        "  type A = { theme?: string; readonly daily: string }\n",
        "  function a()\n  { return 1; }\n",
    ];
    for line in lines {
        let src = with(&format!("{line}  yield* theme({{ base: \"a\" }})\n"));
        let out = set(&src, "theme.base", &json!("b")).unwrap();
        assert_eq!(out, src.replace("\"a\"", "\"b\""));
    }
    let src = with("  yield* theme({ base: \"a\" });\n");
    let src = src.replace("\n\nexport", "\nconst a = b.import(c.import);\nexport");
    assert_eq!(plain(&src, "theme.base"), Some(json!("a")));
    for gives in [
        ": Generator<any, void, any>",
        ": Generator<{ a: 1 }, void | { b: 2 }>",
    ] {
        let src = with("  yield* theme({ base: \"a\" });\n");
        let src = src.replace("function* ()", &format!("function* (){gives}"));
        assert_eq!(plain(&src, "theme.base"), Some(json!("a")));
        let out = set(&src, "daily.dir", &json!("b")).unwrap();
        assert_eq!(plain(&out, "daily.dir"), Some(json!("b")));
    }
}

#[test]
fn deep_nesting_is_code_and_ends() {
    let deep = |n: usize| {
        with(&format!(
            "  yield* theme({{ base: {}{} }});\n",
            "[".repeat(n),
            "]".repeat(n)
        ))
    };
    assert!(plain(&deep(20), "theme.base").is_some());
    assert_eq!(
        read(&deep(20_000)).get("theme.base"),
        Current::Code { line: 4 }
    );
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }

    fn pick<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.below(all.len())]
    }
}

const PATHS: [&str; 10] = [
    "theme.base",
    "theme.textSize",
    "theme.light.page",
    "theme.light.accent",
    "theme.dark.page",
    "daily.dir",
    "daily.format",
    "encryption.lockAfter",
    "templates",
    "attachments",
];

/// Each has a mark that no edit may take away.
const NOISE: [&str; 9] = [
    "// yield* theme({ base: \"mark\" });",
    "/* mark ` ' \" ( */",
    "const mark = `a ${`b ${1}`} yield* daily({`;",
    "const mark = /[/\"]mark(/g;",
    "yield* block(\"mark\", function* (a) { return a / 2; });",
    "if (mark) { const f = () => { return { dir: 1 }; }; }",
    "const mark = { theme: 1, daily: x.theme };",
    "for (const mark of all) { yield* key(mark, \"x\"); }",
    "yield* hide(\"mark/**\");",
];

fn value(rng: &mut Rng) -> Value {
    match rng.below(7) {
        0 => json!(rng.below(100)),
        1 => number(-(rng.below(100) as f64) / 8.0).unwrap(),
        2 => json!(rng.below(2) == 0),
        3 => json!("it's \"quoted\" \\ `${a}` \u{2028}\u{1f600}\r\n// }"),
        4 => json!(["a", null, { "b-c": 1, "d": [] }]),
        5 => json!("#fbf7ee"),
        _ => json!(format!("v{}", rng.below(1000))),
    }
}

/// Builds the text of a config and what it says.
fn build(rng: &mut Rng) -> (String, Vec<(String, Value)>) {
    let eol = *rng.pick(&["\n", "\r\n"]);
    let unit = *rng.pick(&["  ", "\t", "    "]);
    let mark = *rng.pick(&[";", ""]);
    let mut model: Vec<(String, Value)> = Vec::new();
    let mut body = String::new();
    for _ in 0..rng.below(7) {
        if rng.below(2) == 0 {
            body += &format!("{unit}{}{eol}", rng.pick(&NOISE));
            continue;
        }
        let setting = *rng.pick(&["theme", "daily", "encryption", "templates", "attachments"]);
        let args;
        if matches!(setting, "templates" | "attachments") {
            let value = value(rng);
            args = literal(&value);
            model.push((setting.into(), value));
        } else {
            let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
            for path in PATHS.iter().filter(|p| p.starts_with(setting)) {
                if rng.below(2) == 0 {
                    continue;
                }
                let value = value(rng);
                let fields: Vec<&str> = path.split('.').skip(1).collect();
                let quoted = rng.below(3) == 0;
                let key = |k: &str| {
                    if quoted {
                        format!("'{k}'")
                    } else {
                        k.to_string()
                    }
                };
                let last = fields[fields.len() - 1];
                let text = format!("{}: {}", key(last), literal(&value));
                match (fields.len(), groups.last_mut()) {
                    (2, Some((group, items))) if *group == fields[0] => items.push(text),
                    (2, _) => groups.push((fields[0], vec![text])),
                    _ => groups.push(("", vec![text])),
                }
                model.push((path.to_string(), value));
            }
            let items: Vec<String> = groups
                .into_iter()
                .map(|(group, items)| match group {
                    "" => items.join(", "),
                    group => format!("{group}: {{ {} }}", items.join(" /* mark */, ")),
                })
                .collect();
            let end = *rng.pick(&["", ","]);
            args = match rng.below(3) {
                _ if items.is_empty() && setting == "encryption" => String::new(),
                _ if items.is_empty() => "{}".into(),
                0 => format!("{{{}{end}}}", items.join(",")),
                1 => format!("{{ {}{end} }}", items.join(", ")),
                _ => {
                    let sep = format!(", // mark{eol}{unit}{unit}");
                    let items = items.join(&sep);
                    format!("{{{eol}{unit}{unit}{items}{end} // mark{eol}{unit}}} as const")
                }
            };
            if setting == "encryption" {
                model.push((setting.into(), Value::Null));
            }
        }
        body += &format!("{unit}yield* {setting}({args}){mark}{eol}");
    }
    let names = "attachments, block, config, daily, encryption, hide, keys, templates, theme";
    let start = *rng.pick(&["", "\u{feff}"]);
    let text = format!(
        "{start}import {{ {names} }} from 'rnote'{mark}{eol}// mark{eol}export default config(function* () {{{eol}{body}}}){mark}{eol}"
    );
    (text, model)
}

/// What the model says at `path`: of `encryption` and the plain settings only the last call.
fn wanted(model: &[(String, Value)], path: &str) -> Option<Value> {
    let calls = model.iter().rev();
    if path == "encryption.lockAfter" {
        // The presence of the call comes after its fields.
        let mut calls = calls.skip_while(|(p, _)| p != "encryption");
        calls.next()?;
        return calls
            .next()
            .filter(|(p, _)| p == path)
            .map(|(_, v)| v.clone());
    }
    calls
        .into_iter()
        .find(|(p, _)| p == path)
        .map(|(_, v)| v.clone())
}

#[test]
fn random_edits_change_one_value_and_no_other_text() {
    let mut rng = Rng(7);
    for round in 0..500 {
        let (mut text, model) = build(&mut rng);
        let mut now: Vec<Option<Value>> = PATHS.iter().map(|p| wanted(&model, p)).collect();
        for step in 0..5 {
            for (path, want) in PATHS.iter().zip(&now) {
                assert_eq!(
                    &plain(&text, path),
                    want,
                    "{round}.{step} {path} in\n{text}"
                );
            }
            let at = rng.below(PATHS.len());
            let new = (rng.below(3) > 0).then(|| value(&mut rng));
            let edited = match &new {
                Some(value) => set(&text, PATHS[at], value),
                None => unset(&text, PATHS[at]),
            };
            let next = edited.unwrap_or_else(|e| panic!("{e} for {} in\n{text}", PATHS[at]));
            let marks = |text: &str| -> Vec<String> {
                let lines = text
                    .lines()
                    .filter(|l| NOISE.iter().any(|n| l.trim() == *n));
                lines.map(str::to_string).collect()
            };
            assert_eq!(marks(&next), marks(&text));
            assert_eq!(next.contains("\r\n"), text.contains("\r\n"));
            assert_eq!(
                next.replace("\r\n", "").contains('\n'),
                !text.contains("\r\n")
            );
            if new.is_some() {
                let same =
                    |a: &str, b: &str| a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
                let back = |s: &str| s.chars().rev().collect::<String>();
                let (head, tail) = (same(&text, &next), same(&back(&text), &back(&next)));
                // Without the bytes that are the same, only one value of the old text is gone.
                let gone = text.len().saturating_sub(head + tail);
                assert!(gone <= 120, "{gone} bytes went\n{text}\n->\n{next}");
            }
            if new.is_none() && now[at].is_none() {
                assert_eq!(next, text);
            }
            now[at] = new;
            text = next;
        }
    }
}

#[test]
fn many_changes_are_one_text_or_none() {
    let src = with(
        "  yield* theme({ base: \"Paper\", light: { page: \"#111111\", text: \"#222222\" } });\n",
    );
    let to = |path: &str, value: Option<Value>| (path.to_string(), value);
    let forest = [
        to("theme.base", Some(json!("Forest"))),
        to("theme.light.page", None),
        to("theme.light.text", None),
    ];
    let new = change(&src, &forest).unwrap();
    assert_eq!(new, with("  yield* theme({ base: \"Forest\" });\n"));
    let back = [
        to("theme.base", Some(json!("Paper"))),
        to("theme.light.page", Some(json!("#111111"))),
        to("theme.light.text", Some(json!("#222222"))),
    ];
    assert_eq!(change(&new, &back), Ok(src.clone()));
    assert_eq!(change(&src, &[]), Ok(src.clone()));

    let code = with("  yield* theme({ base: \"Paper\", textSize: big });\n");
    let two = [
        to("theme.base", Some(json!("Forest"))),
        to("theme.textSize", None),
    ];
    assert!(why(change(&code, &two)).starts_with("Line 4 sets `theme.textSize` with code"));
}

#[test]
fn a_pasted_call_is_read_from_lines_and_from_a_whole_config() {
    let call = "yield* theme({ base: \"Forest\", light: { page: \"#111111\" } });";
    let fields = |pasted: &Pasted| match &pasted.found {
        Found::Fields(fields) => fields.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    for (text, left_out) in [
        (call.to_string(), &[][..]),
        (call.trim_end_matches(';').to_string(), &[]),
        (format!("// Mine\n{call}\n"), &[]),
        (with(call), &[]),
        (
            format!("{call}\nyield* daily({{ dir: \"x\" }});\nyield* encryption();\n"),
            &["daily", "encryption"],
        ),
        (with(&format!("yield* daily({{}});\n{call}")), &["daily"]),
        (format!("evil();\n{call}"), &["other code"]),
        (
            format!("{call}\n}});\nevil(function* () {{"),
            &["other code"],
        ),
        (
            format!("{call}\nyield* theme({{ textSize: 20 }});"),
            &["theme"],
        ),
    ] {
        let pasted = read_pasted(&text, "theme").expect(&text);
        assert_eq!(fields(&pasted), ["base", "light.page"], "{text}");
        assert_eq!(pasted.left_out, left_out, "{text}");
    }
    let function = read_pasted("yield* theme(() => ({ base: \"Forest\" }));", "theme");
    assert_eq!(function.unwrap().found, Found::Function);
    for none in ["", "hello", "theme({})", "yield* daily({});", "}}} yield*"] {
        assert_eq!(read_pasted(none, "theme"), None, "{none}");
    }
}

#[test]
fn password_sources_are_never_plain_or_written_by_settings() {
    let src = with("  yield* encryption({ password: 'private-value' });\n");
    assert!(matches!(
        read(&src).get("encryption.password"),
        Current::Code { .. }
    ));
    assert!(!format!("{:?}", read(&src)).contains("private-value"));
    for (path, value) in [
        ("encryption.password", json!("private-value")),
        ("encryption", json!({"password":"private-value"})),
    ] {
        let why = set(STARTER, path, &value).unwrap_err().0;
        assert_eq!(why, "Only you can set the main password in config.ts.");
    }
}

#[test]
fn five_thousand_calls_keep_their_lines_and_finish_in_seconds() {
    let src = with(&"yield* theme({ base: 'Forest' });\r\n".repeat(5000));
    let start = std::time::Instant::now();
    let config = read(&src);
    assert_eq!(config.calls.len(), 5000);
    assert_eq!(config.calls[4999].line, 5003);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn many_namespace_imports_find_the_last_use_in_seconds() {
    let mut src: String = (0..10000)
        .map(|i| format!("import * as r{i} from 'rnote';\n"))
        .collect();
    src.push_str(&with("r9999.theme({});"));
    let start = std::time::Instant::now();
    assert!(!read(&src).calls.is_empty());
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn many_distinct_properties_finish_in_seconds() {
    let props: String = (0..50000).map(|i| format!("key{i}:1,")).collect();
    let src = with(&format!("yield* theme({{{props}}});"));
    let start = std::time::Instant::now();
    assert_eq!(read(&src).calls.len(), 1);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn many_exits_in_one_inner_function_finish_in_seconds() {
    let src = with(&format!(
        "function nested() {{ {}{}{} }}",
        "{".repeat(15000),
        "return;".repeat(15000),
        "}".repeat(15000)
    ));
    let start = std::time::Instant::now();
    assert!(read(&src).refused.is_none());
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn the_keys_of_one_command_change_alone() {
    let start = "import { config } from \"rnote\";\n\nexport default config(function* () {\n});\n";
    let one = set(start, "keys.new-note", &json!("cmd-j")).unwrap();
    assert!(one.contains("import { config, keys }"), "{one}");
    assert!(
        one.contains("yield* keys({ \"new-note\": \"cmd-j\" });"),
        "{one}"
    );
    let two = set(&one, "keys.ext:a b", &json!(["cmd-b", "f5"])).unwrap();
    assert!(
        two.contains("{ \"new-note\": \"cmd-j\", \"ext:a b\": [\"cmd-b\", \"f5\"] }"),
        "{two}"
    );
    let value = |src: &str, path: &str| match read(src).get(path) {
        Current::Plain { value, .. } => Some(value),
        _ => None,
    };
    assert_eq!(value(&two, "keys.ext:a b"), Some(json!(["cmd-b", "f5"])));
    let none = set(&two, "keys.new-note", &json!([])).unwrap();
    assert_eq!(value(&none, "keys.new-note"), Some(json!([])));
    let back = unset(&none, "keys.new-note").unwrap();
    assert!(back.contains("keys({ \"ext:a b\""), "{back}");
    let back = unset(&back, "keys.ext:a b").unwrap();
    assert!(!back.contains("yield*"), "{back}");
    assert!(set(start, "keys", &json!({})).is_err());
}
