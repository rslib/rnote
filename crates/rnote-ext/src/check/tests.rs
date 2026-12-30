use super::*;

async fn check_draft(draft: Draft, dir: &Path) -> Checked {
    match place(&draft, dir) {
        Ok(found) => try_draft(draft, found, dir).await,
        Err(why) => Checked::refused(&why, dir),
    }
}

async fn check(files: &[(&str, &str)], canvas: &[&str]) -> Checked {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let files = files
        .iter()
        .map(|(name, text)| (name.to_string(), text.to_string()));
    let draft = Draft {
        files: files.collect(),
        canvas: canvas.iter().map(ToString::to_string).collect(),
        ..Draft::default()
    };
    check_draft(draft, &folder).await
}

#[tokio::test]
async fn a_good_draft_says_what_it_adds() {
    let config = r#"import { command, config, guard, deny, keys, Ui } from "rnote";
import { hello } from "lib/words";
export default config(function* () {
  console.log("loading");
  yield* command("hello", function* () { const ui = yield* Ui; yield* ui.notice(hello); });
  yield* keys({ "ext:hello": "cmd-alt-y" });
  yield* guard("path:Journal/", function* () { yield* deny("no"); });
});"#;
    // An agent can also name the files from the root of the vault.
    let files = [
        (".rnote/config.ts", config),
        ("lib/words.ts", "export const hello = 'hi';"),
    ];
    let checked = check(&files, &[]).await;
    assert!(checked.ok, "{:?}", checked.problems);
    assert_eq!(checked.loaded["commands"], json!(["hello"]));
    assert_eq!(
        checked.loaded["keys"],
        json!([{ "command": "ext:hello", "keys": ["cmd-alt-y"] }])
    );
    assert_eq!(checked.loaded["rules"]["guards"], json!(["path:Journal/"]));
    assert!(checked.loaded.get("blocks").is_none() && checked.drawn.is_empty());
    assert_eq!(checked.log, ["loading"]);
}

#[tokio::test]
async fn a_bad_draft_names_the_file_and_the_line() {
    let start = "import { command, config, highlight, keys, theme } from \"rnote\";\nexport default config(function* () {\n";
    let long = format!("{start}while (true) {{}}\n}});");
    for (config, why) in [
        (
            "yield* comand('a', function* () {});",
            "config.ts:3: comand is not defined",
        ),
        (
            "command('a', function* () {});",
            "not added: command (config.ts:3). Write yield* before each",
        ),
        (
            "yield* theme({ textSize: 900 });",
            "config.ts:3: textSize needs a number from 14 to 22, not 900",
        ),
        (
            "const a = ;",
            "config.ts:3: unexpected token in expression: ';'",
        ),
        (
            "yield* highlight(/a(?=b)/, { bold: true });",
            "config.ts:3: highlight: /a(?=b)/ does not work here: it has (?=",
        ),
        (
            "yield* highlight('a', { size: 3 });",
            "config.ts:3: highlight has no \"size\".",
        ),
        (
            "yield* highlight(/a{/, { bold: true });",
            "config.ts:3: highlight: /a{/ does not work with the flag u: invalid repetition count",
        ),
        (
            "yield* keys({ 'new-note': 'cmd+y' });",
            "keys: \"cmd+y\" does not work; use a key with cmd, ctrl or alt, such as cmd-shift-y, or one such as f5",
        ),
    ] {
        let config = format!("{start}{config}\n}});");
        let checked = check(&[("config.ts", &config)], &[]).await;
        assert_eq!(checked.problems, [why]);
    }
    assert!(!check(&[("config.ts", &long)], &[]).await.ok);
    let shared = "yield* keys({ bold: 'f5', italic: 'f5' });";
    let checked = check(&[("config.ts", &format!("{start}{shared}\n}});"))], &[]).await;
    assert!(checked.ok && checked.log[0].starts_with("warning: keys: bold and italic"));
}

#[tokio::test]
async fn a_draft_stays_in_its_folder() {
    for name in ["../out.ts", "/tmp/out.ts", "lib/../../out.ts", ".rnote", ""] {
        let checked = check(&[(name, "1")], &[]).await;
        assert!(
            checked.problems[0].contains("not a path"),
            "{name} {:?}",
            checked.problems
        );
    }
    let only_lib = check(&[("lib/a.ts", "export const a = 1;")], &[]).await;
    assert!(only_lib.problems[0].contains("config.ts"));
    assert!(!check(&[], &[]).await.ok);
}

const SKIN: &str = r##"import { image, col, row, skin } from "rnote/skin";
export const own = skin("Own", {
  *setup(ui) {
    yield* ui.window((w) => col({ fill: image("paper.jpg") }, w.tabs, w.note({ grow: true })));
    yield* ui.file((file) => row(file.isSecret ? DRAW : file.title));
  },
});"##;
const WITH_SKIN: &str = r#"import { config } from "rnote";
import { own } from "./skins/own";
export default config(function* () { yield* own(); });"#;

#[tokio::test]
async fn a_skin_draws_each_part_with_sample_facts() {
    let good = SKIN.replace("DRAW", "'secret'");
    let paper = ("skins/paper.jpg", "");
    let files = [
        ("config.ts", WITH_SKIN),
        ("skins/own.ts", good.as_str()),
        paper,
    ];
    let checked = check(&files, &[]).await;
    assert!(checked.ok, "{:?}", checked.problems);
    assert_eq!(checked.drawn, ["window", "file"]);

    let checked = check(&files[..2], &[]).await;
    assert_eq!(checked.problems.len(), 1);
    assert!(checked.problems[0].contains("no picture \"skins/paper.jpg\""));
    assert_eq!(checked.drawn, ["file"]);

    // Only the row of a secret note gets there.
    let bad = SKIN.replace("DRAW", "file.nope.length");
    let checked = check(&[files[0], ("skins/own.ts", &bad), paper], &[]).await;
    assert!(
        checked.problems[0].starts_with("skins/own.ts:5"),
        "{:?}",
        checked.problems
    );
    let no_note = SKIN
        .replace(", w.note({ grow: true })", "")
        .replace("DRAW", "1");
    let checked = check(&[files[0], ("skins/own.ts", &no_note), paper], &[]).await;
    assert_eq!(checked.problems, ["ui.window must hold w.note"]);
}

#[tokio::test]
async fn canvas_blocks_draw_with_the_files_of_the_draft() {
    let lib = ("lib/rows.ts", "export const rows = [{ a: 1, b: 2 }];");
    let good = "import { rows } from \"lib/rows\";\ncanvas.plot(dot(rows, { x: 'a', y: 'b' }));";
    let shapes = "canvas.plot(bar([{ a: 'x', b: 2 }], { x: 'a', y: 'b', *draw(box) {\nyield shape(box, { fill: 'nocolor' }); } }));";
    let checked = check(
        &[lib],
        &[good, "canvas.plot(dot([], { z: 1 }));", "1;", shapes],
    )
    .await;
    let plot = json!({ "block": 1, "marks": 1, "rows": 1, "flamegraph": false });
    assert_eq!(checked.canvas, [plot]);
    let starts = [
        "canvas 2: line 1: ",
        "canvas 3: it drew nothing",
        "canvas 4: line 2: ",
    ];
    for (why, start) in checked.problems.iter().zip(starts) {
        assert!(why.starts_with(start), "{why}");
    }
    assert_eq!(checked.problems.len(), 3);
}

/// The samples have each fact that `rnote/skin` promises, and no other.
#[test]
fn the_samples_are_the_facts_of_the_types() {
    for (part, name) in DrawnPart::ALL.into_iter().zip([
        "AppWindow",
        "NotePage",
        "MarginNote",
        "MarginNote",
        "FileRow",
        "Tab",
        "AppSettings",
        "SettingsPage",
        "Popup",
    ]) {
        let (_, text) = crate::RNOTE_DTS
            .split_once(&format!("export interface {name} "))
            .unwrap();
        let (text, _) = text.split_once("\n  }").unwrap();
        let fields = text.lines().filter_map(|line| line.trim().split_once(": "));
        // A function places a part of rnote.
        let is_fact = |kind: &str| !kind.ends_with("Piece;") && !kind.contains("=>");
        let facts = fields.filter(|(name, kind)| !name.contains('*') && is_fact(kind));
        let mut facts: Vec<&str> = facts.map(|(name, _)| name).collect();
        facts.sort_unstable();
        for sample in samples(part) {
            let mut has: Vec<_> = sample.as_object().unwrap().keys().cloned().collect();
            has.sort_unstable();
            assert_eq!(has, facts, "{name}");
        }
    }
}

#[test]
fn the_folder_of_a_draft_is_private_and_goes_away() {
    use std::os::unix::fs::PermissionsExt;
    let dir = DraftDir::new().unwrap();
    let path = dir.path().to_path_buf();
    fs::write(path.join("a.ts"), "1").unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o700
    );
    drop(dir);
    assert!(!path.exists());
}

const START: &str =
    "import { cmd, config, keys } from 'rnote';\nexport default config(function* () { ";

#[tokio::test]
async fn what_a_draft_does_not_get_is_no_problem() {
    let config = format!("{START} yield* cmd('ls'); }});");
    let canvas = [
        "const vault = yield* Vault; yield* vault.read('Data/runs.csv');",
        "const vault = yield* Vault; yield* vault.create('a.md', 'a');",
        "import { Http } from 'rnote';\nconst http = yield* Http; yield* http.json('https://example.com');",
    ];
    let checked = check(&[("config.ts", &config)], &canvas).await;
    assert!(checked.ok, "{:?}", checked.problems);
    let limits = [
        "no command can",
        "note not found: Data/runs.csv",
        "vault write",
        "network access",
    ];
    assert_eq!(checked.unchecked.len(), limits.len());
    for (why, limit) in checked.unchecked.iter().zip(limits) {
        assert!(why.contains(limit), "{why}");
    }
    let config = format!("{START} yield* keys({{ 'ext:typo': 'cmd-y' }}); }});");
    let checked = check(&[("config.ts", &config)], &[]).await;
    assert!(checked.ok && checked.unchecked[0].contains("\"typo\""));
    // The usual folders are not of the draft.
    assert!(
        checked.loaded.get("settings").is_none(),
        "{}",
        checked.loaded
    );
}

#[tokio::test]
async fn the_last_plot_of_a_block_counts() {
    let plot = |rows: &str| format!("canvas.plot(dot({rows}, {{ x: 'x', y: 'y' }}));");
    let one = plot("[{ x: 1, y: 1 }]");
    let two = plot("[{ x: 1, y: 1 }, { x: 2, y: 2 }]");
    let canvas = [
        format!("{one}\nyield* Effect.sleep(50);\nnope();"),
        format!("{one}\nyield* Effect.sleep(50);\n{two}"),
        format!("while (true) {{ {one} yield* Effect.sleep(50); }}"),
    ];
    let checked = check(&[], &canvas.each_ref().map(String::as_str)).await;
    assert_eq!(checked.problems, ["canvas 1: line 3: nope is not defined"]);
    assert_eq!(checked.canvas[0]["rows"], 2);
    assert_eq!(checked.canvas[1]["rows"], 1);
}

#[tokio::test]
async fn a_draft_has_a_size_and_each_file_once() {
    let many: Vec<String> = (0..501).map(|n| format!("lib/{n}.ts")).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|name| (name.as_str(), "")).collect();
    assert_eq!(check(&many, &[]).await.problems, ["the most is 500 files"]);
    let deep = "a/".repeat(10) + "b.ts";
    assert!(check(&[(&deep, "")], &[]).await.problems[0].contains("10 folders"));
    let twice = [("config.ts", ""), (".rnote/config.ts", "")];
    assert_eq!(
        check(&twice, &[]).await.problems,
        ["\"config.ts\" is there two times"]
    );
    // A canvas block cannot import a skin.
    let checked = check(
        &[("skins/a.ts", "broken {")],
        &["canvas.plot(dot([], {}));"],
    )
    .await;
    assert!(checked.problems[0].contains("config.ts"));
}

#[tokio::test]
async fn an_error_in_lib_has_its_own_place() {
    let config = format!("import {{ words }} from 'lib/words';\n{START} words(); }});");
    let lib = (
        "lib/words.ts",
        "export const words = () => {\n  nope();\n};",
    );
    let checked = check(&[("config.ts", &config), lib], &[]).await;
    assert_eq!(checked.problems, ["lib/words.ts:2: nope is not defined"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_example_skins_have_no_problem() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/skins");
    let mut count = 0;
    for example in fs::read_dir(examples).unwrap() {
        let from = example.unwrap().path();
        let name = from.file_name().unwrap().to_str().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().canonicalize().unwrap();
        let to = folder.join(".rnote").join(name);
        fs::create_dir_all(&to).unwrap();
        for file in fs::read_dir(&from).unwrap() {
            let file = file.unwrap();
            fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
        let looks: &[&str] = match name {
            "piggy" => &["", "{ look: \"moon\" }", "{ look: \"lab\" }"],
            _ => &[""],
        };
        for look in looks {
            let config = format!(
                "import {{ config }} from \"rnote\";\nimport {{ {name} }} from \"./{name}/{name}\";\n\
                 export default config(function* () {{ yield* {name}({look}); }});\n"
            );
            let draft = Draft {
                files: [("config.ts".to_string(), config)].into(),
                ..Draft::default()
            };
            let checked = check_draft(draft, &folder).await;
            assert!(checked.ok, "{name} {look}: {:?}", checked.problems);
            assert!(checked.drawn.contains(&"window"), "{name} {look}");
            fs::remove_file(folder.join(".rnote/config.ts")).unwrap();
        }
        count += 1;
    }
    assert!(count >= 2);
}

#[tokio::test]
async fn a_refused_draft_does_not_show_its_folder() {
    let manifest = r#"{ "entry": "node_modules/x.ts" }"#;
    let files = [
        ("extensions/p/manifest.json", manifest),
        ("extensions/p/node_modules/x.ts", "export {};"),
    ];
    let checked = check(&files, &[]).await;
    let why = &checked.problems[0];
    assert!(why.starts_with("extensions/p/node_modules/x.ts "), "{why}");
}
