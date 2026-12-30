use super::*;
use std::os::unix::fs::PermissionsExt;

const DIR: &str = "/tmp/draft";

#[test]
fn a_problem_names_the_file_and_the_line_of_the_draft() {
    let text = "\
.rnote/config.ts(3,58): error TS2345: Argument of type 'number' is wrong.
  Type 'number' has no 'x'.
    More.
canvas-2.ts(8,74): error TS18048: 'p' is possibly 'undefined'.
error TS5012: Cannot read file.
/tmp/draft/rnote.d.ts
/data/tsc/7.1.2/lib/lib.es2022.d.ts
/tmp/draft/.rnote/config.ts
";
    let found = read(text, Path::new(DIR), Path::new("/data/tsc/7.1.2/lib")).unwrap();
    assert_eq!(
        found,
        [
            "config.ts:3: Argument of type 'number' is wrong. Type 'number' has no 'x'. More.",
            "canvas 2: line 8: 'p' is possibly 'undefined'.",
            "TS5012: Cannot read file.",
        ]
    );
}

#[test]
fn a_draft_that_reads_another_file_gets_no_answer() {
    let text = "\
.rnote/config.ts(1,1): error TS2322: Type 'Secret' is wrong.
/tmp/draft/rnote.d.ts
/home/me/keys.ts
";
    let why = read(text, Path::new(DIR), Path::new("/data/tsc/7.1.2/lib")).unwrap_err();
    assert_eq!(why, "a script reads a file outside of the draft");
    let package = "\
.rnote/config.ts(1,1): error TS7016: Cannot find '/home/me/x'. '/home/me/x/dist/secret.js' has any.
/tmp/draft/rnote.d.ts
";
    let lib = Path::new("/data/tsc/7.1.2/lib");
    let hidden = [format!("config.ts:1: {HIDDEN}")];
    assert_eq!(read(package, Path::new(DIR), lib).unwrap(), hidden);
    let later = "\
.rnote/config.ts(1,1): error TS1: No.
  It is '/home/me/x/dist/secret.js'.
    Its token is wrong.
.rnote/config.ts(2,1): error TS2: Operator '/' is wrong.
/tmp/draft/rnote.d.ts
";
    let found = read(later, Path::new(DIR), lib).unwrap();
    assert_eq!(found[0], hidden[0]);
    assert_eq!(found[1], "config.ts:2: Operator '/' is wrong.");
    let beside = "/tmp/draft/rnote.d.ts\n/data/tsc/7.1.2/lib/keys.ts\n";
    assert!(read(beside, Path::new(DIR), lib).is_err());
    let like_lib = "/tmp/draft/rnote.d.ts\n/home/me/lib.keys.d.ts\n";
    assert!(read(like_lib, Path::new(DIR), Path::new("/data/tsc/7.1.2/lib")).is_err());
    let cut = ".rnote/config.ts(1,1): error TS2322: Type 'Secret' is wrong.\n";
    assert!(read(cut, Path::new(DIR), Path::new("/data/tsc/7.1.2/lib")).is_err());
}

#[test]
fn it_runs_the_program_in_the_folder_of_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let tsc = folder.join("fake");
    fs::write(
        &tsc,
        "#!/bin/sh\necho \"config.ts(1,2): error TS1: $2 $HOME.\"\necho \"$(pwd -P)/rnote.d.ts\"\n",
    )
    .unwrap();
    fs::set_permissions(&tsc, fs::Permissions::from_mode(0o755)).unwrap();
    // The program gets nothing from the environment.
    let found = run(&tsc, &folder, SCRIPTS).unwrap();
    assert_eq!(found, ["config.ts:1: scripts.json ."]);
}

/// Downloads `tsc` from npm: `cargo test -p rnote-ext real_types -- --ignored`.
#[test]
#[ignore = "it needs the internet"]
fn real_types() {
    let dir = DraftDir::new().unwrap();
    let place = |name: &str, text: &str| {
        let path = dir.path().join(RNOTE_DIR).join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    place("lib/one.js", "export const one = 1;\n");
    place("lib/rows.ts", "export const rows = [{ a: 1, b: 2 }];\n");
    let config = "import { config, keys } from \"rnote\";\nimport { rows } from \"lib/rows\"; import { one } from \"lib/one.js\";\n\
                  export default config(function* () {\n  yield* keys({ bold: rows[0].a + one });\n});\n";
    place("config.ts", config);
    // A draft can bring its own copy of what rnote writes.
    place("tsconfig.json", "{ \"extends\": \"/none.json\" }");
    place("rnote.d.ts", "declare module \"rnote\" {}");
    let good = "import { rows } from \"lib/rows\";\n// c\n\
                canvas.plot(dot(rows, { x: 'a', y: 'b', tip: (r) => `${r.a}` }));";
    let typed = "const e: Effect.Effect<number> = Effect.succeed(1);\nyield* e;";
    let own = format!("import {{ Effect }} from \"effect\";\n{typed}");
    let blocks = [
        good.to_string(),
        "\n\ncanvas.plott(1);".into(),
        typed.into(),
        own,
    ];
    let found = check_draft_types(dir.path(), true, &blocks);
    assert_eq!(found.unchecked, None);
    assert_eq!(found.problems.len(), 2, "{found:?}");
    assert!(found.problems[0].starts_with("config.ts:4: Argument of type 'number'"));
    assert!(found.problems[1].starts_with("canvas 2: line 3: Property 'plott'"));

    for way in [
        "import x from \"{}\";",
        "/// <reference path=\"{}\" />",
        "import { a } from \"../../../../../../../../../../../{}\";",
    ] {
        let other = tempfile::tempdir().unwrap();
        let other = other.path().canonicalize().unwrap();
        for name in ["keys.ts", "keys.json", "lib.keys.d.ts", "keys.js"] {
            fs::write(other.join(name), "{ \"secret\": 1 }").unwrap();
            place(
                "config.ts",
                &way.replace("{}", other.join(name).to_str().unwrap()),
            );
            let found = check_draft_types(dir.path(), true, &[]);
            let told = format!("{found:?}");
            assert!(told.contains("outside of the draft"), "{way}: {told}");
            assert!(!told.contains("secret"), "{way}: {told}");
        }
    }
}
