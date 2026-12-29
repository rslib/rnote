//! `rnote preview` draws with the real program.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use image::RgbaImage;
use serde_json::{Value, json};

/// Runs a preview with the folder `temp` for its files, and checks that none stays.
fn run(asked: &Value) -> Output {
    run_for(asked, 20_000)
}

fn run_for(asked: &Value, ms: u32) -> Output {
    let app = Path::new(env!("CARGO_BIN_EXE_rnote"));
    let engine = app.with_file_name("rnote-engine");
    assert!(
        engine.is_file(),
        "run `cargo build --workspace --bins` first"
    );
    // The path of a socket has to be short.
    let temp = tempfile::Builder::new()
        .prefix("rnt")
        .tempdir_in("/tmp")
        .unwrap();
    let mut child = Command::new(app)
        .arg("preview")
        .env("TMPDIR", temp.path())
        .env("RNOTE_ENGINE", &engine)
        .env("RNOTE_PREVIEW_MS", ms.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(asked.to_string().as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert_eq!(temp.path().read_dir().unwrap().count(), 0, "{asked}");
    output
}

fn picture(asked: Value) -> RgbaImage {
    let output = run(&asked);
    let why = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{asked}: {why}");
    let picture = image::load_from_memory(&output.stdout).unwrap().to_rgba8();
    let (w, h) = picture.dimensions();
    assert!(w > 1000 && h > 500, "{w} x {h}");
    picture
}

/// How many dots have one color more than the others by `by`.
fn colored(picture: &RgbaImage, by: u8) -> usize {
    let is_colored = |dot: &&image::Rgba<u8>| {
        let [r, g, b, _] = dot.0;
        r.max(g).max(b) - r.min(g).min(b) > by
    };
    picture.pixels().filter(is_colored).count()
}

fn light(picture: &RgbaImage) -> u8 {
    let (w, h) = picture.dimensions();
    picture.get_pixel(w - 20, h / 2).0[0]
}

#[test]
fn a_preview_has_the_draft_in_light_and_in_dark() {
    std::thread::scope(|all| {
        let plain = all.spawn(|| picture(json!({ "note": "Hi" })));
        let dark = all.spawn(|| picture(json!({ "note": "Hi", "dark": true })));
        let bars = "canvas.plot(bar([{ x: 'a', y: 2 }], { x: 'x', y: 'y', fill: '#ff0000' }));";
        let plot = all.spawn(move || picture(json!({ "draft": { "canvas": [bars] } })));
        let skin = "import { config } from 'rnote';\nimport { piggy } from 'rnote/skins';\nexport default config(function* () { yield* piggy(); });\n";
        let skin =
            all.spawn(move || picture(json!({ "draft": { "files": { "config.ts": skin } } })));
        let plain = plain.join().unwrap();
        assert!(light(&plain) > 200);
        picture(json!({}));
        assert!(light(&dark.join().unwrap()) < 60);
        assert!(colored(&plain, 150) < 1_000);
        assert!(colored(&plot.join().unwrap(), 150) > 5_000);
        assert!(colored(&skin.join().unwrap(), 40) > 100_000);
    });
}

#[test]
fn a_preview_has_the_pictures_of_the_draft() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join(".rnote");
    std::fs::create_dir_all(folder.join("skins")).unwrap();
    let red = image::Rgba([255, 0, 0, 255]);
    let red = RgbaImage::from_pixel(2000, 2000, red);
    red.save(folder.join("skins/red.png")).unwrap();
    let config = "import { config } from 'rnote';
import { own } from './skins/own';
export default config(function* () { yield* own(); });";
    let skin = "import { col, image, skin } from 'rnote/skin';
export const own = skin('Own', { *setup(ui) {
  yield* ui.window((w) => col({ fill: image('red.png'), pad: 100 }, w.note({ grow: true })));
} });";
    let files = json!({ "config.ts": config, "skins/own.ts": skin });
    let drawn = picture(json!({ "note": "Hi", "draft": { "files": files, "pictures": folder } }));
    assert!(colored(&drawn, 150) > 100_000);
}

#[test]
fn a_command_of_a_draft_never_runs() {
    let mark = tempfile::tempdir().unwrap();
    let file = mark.path().join("ran");
    let config = format!(
        "import {{ cmd, config }} from 'rnote';\nexport default config(function* () {{ yield* cmd('touch', {file:?}); }});\n"
    );
    let output = run(&json!({ "note": "Hi", "draft": { "files": { "config.ts": config } } }));
    assert!(output.status.success());
    assert!(!file.exists());
}

#[test]
fn a_killed_preview_leaves_no_engine_and_the_next_one_removes_its_folder() {
    // As in a desktop session, where an orphan does not go to process 1.
    #[cfg(target_os = "linux")]
    // SAFETY: it only says that this process takes the orphans of its children.
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) }, 0);
    let app = Path::new(env!("CARGO_BIN_EXE_rnote"));
    let temp = tempfile::Builder::new()
        .prefix("rnt")
        .tempdir_in("/tmp")
        .unwrap();
    let start = |note: &str| {
        let mut child = Command::new(app)
            .arg("preview")
            .env("TMPDIR", temp.path())
            .env("RNOTE_ENGINE", app.with_file_name("rnote-engine"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let text = json!({ "note": note }).to_string();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        child
    };
    let until = |what: &str, is_done: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !is_done() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let mut child = start("```canvas\nwhile (true) {}\n```\n");
    let home = temp.path().join(format!("rnp-{}", child.id()));
    let socket = home.join("run/engine.sock");
    let answers = || UnixStream::connect(&socket).is_ok();
    until("the engine starts", &answers);
    child.kill().unwrap();
    child.wait().unwrap();
    until("the engine ends", &|| !answers());
    assert!(home.exists());
    assert!(start("Hi").wait().unwrap().success());
    assert_eq!(temp.path().read_dir().unwrap().count(), 0);
}

#[test]
fn a_preview_that_takes_too_long_says_so_and_leaves_no_folder() {
    // The block runs for 2 s, so the limit comes first.
    let output = run_for(
        &json!({ "note": "```canvas\nwhile (true) {}\n```\n" }),
        1_800,
    );
    assert!(!output.status.success());
    let why = String::from_utf8_lossy(&output.stderr);
    assert!(why.contains("the preview took too long"), "{why}");
}

#[test]
fn a_draft_that_cannot_be_drawn_says_why() {
    let output = run(&json!({ "draft": { "files": { "../config.ts": "" } } }));
    assert!(!output.status.success() && output.stdout.is_empty());
    let why = String::from_utf8_lossy(&output.stderr);
    assert!(why.contains("is not a path in the .rnote folder"), "{why}");
}
