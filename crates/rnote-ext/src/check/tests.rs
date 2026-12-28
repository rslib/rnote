use super::*;

async fn check(files: &[(&str, &str)], canvas: &[&str]) -> Checked {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let files = files
        .iter()
        .map(|(name, text)| (name.to_string(), text.to_string()));
    let draft = Draft {
        files: files.collect(),
        canvas: canvas.iter().map(ToString::to_string).collect(),
    };
    check_draft(draft, &folder).await
}

#[tokio::test]
async fn a_good_draft_says_what_it_adds() {
    let config = r#"import { command, config, guard, deny, key, Ui } from "rnote";
import { hello } from "lib/words";
export default config(function* () {
  console.log("loading");
  yield* command("hello", function* () { const ui = yield* Ui; yield* ui.notice(hello); });
  yield* key("cmd-alt-y", "ext:hello");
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
    assert_eq!(checked.loaded["keys"][0]["key"], json!("cmd-alt-y"));
    assert_eq!(checked.loaded["rules"]["guards"], json!(["path:Journal/"]));
    assert!(checked.loaded.get("blocks").is_none() && checked.drawn.is_empty());
    assert_eq!(checked.log, ["loading"]);
}

#[tokio::test]
async fn a_bad_draft_names_the_file_and_the_line() {
    let start = "import { command, config, cmd, theme, Vault } from \"rnote\";\nexport default config(function* () {\n";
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
        ("yield* cmd('ls');", "no command can run here"),
    ] {
        let config = format!("{start}{config}\n}});");
        let checked = check(&[("config.ts", &config)], &[]).await;
        assert_eq!(checked.problems, [why]);
    }
    assert!(!check(&[("config.ts", &long)], &[]).await.ok);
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
        "FileRow",
        "Tab",
        "AppSettings",
        "SettingsPage",
        "Popup",
    ]) {
        let (_, text) = crate::RNOTE_DTS
            .split_once(&format!("export interface {name} {{"))
            .unwrap();
        let (text, _) = text.split_once("\n  }").unwrap();
        let fields = text.lines().filter_map(|line| line.trim().split_once(": "));
        let facts = fields.filter(|(name, kind)| !name.contains('*') && !kind.ends_with("Piece;"));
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
