//! Draws a window with a skin. `RNOTE_SKIN_SHOTS` is the folder that takes the pictures.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{App, HeadlessAppContext, MouseMoveEvent, PlatformInput, Window, point, px, size};
use serde_json::{Value, json};

use super::skin;
use crate::engine::Engine;
use crate::shell::Shell;
use crate::state::Saved;
use crate::vault::{self, EngineHandle, NoteBody, Vault};

const NOTE: &str = "# On quiet tools\n\nA good tool waits.\n\n> Less, but better.\n\n- [ ] Read\n";

/// The skin of `docs/skins.md`.
fn quiet() -> Vec<(&'static str, Value)> {
    let theme = json!({
        "base": "Paper",
        "light": { "text": "#4a3222", "accent": "#a03f2b" },
        "textFont": "Baskerville",
        "windowFont": "Baskerville",
    });
    let file = json!({
        "height": 40,
        "size": 17,
        "round": 0,
        "color": "#muted",
        "hover": { "color": "#accent" },
        "selected": { "color": "#accent", "border": "#accent", "sides": [0, 0, 0, 2] },
    });
    let tab = json!({
        "color": "#muted",
        "selected": { "color": "#text", "border": "#accent", "sides": [0, 0, 1, 0] },
    });
    let button = json!({ "hover": { "color": "#accent" } });
    vec![
        ("theme", theme),
        ("file", file),
        ("tab", tab),
        ("button", button),
    ]
}

/// Each part as a box with hard edges.
fn boxes() -> Vec<(&'static str, Value)> {
    let edge = json!({ "fill": "#dfe7f5", "border": "#4a6fa5", "color": "#203040", "round": 0 });
    let (mut file, mut tab, mut button) = (edge.clone(), edge.clone(), edge);
    file["hover"] = json!({ "fill": "#ffffff" });
    file["selected"] = json!({ "fill": "#1b6ca8", "color": "#ffffff", "bold": true });
    tab["selected"] = json!({ "fill": "#ffffff", "sides": [2, 1, 0, 1] });
    button["hover"] = json!({ "fill": "#1b6ca8", "color": "#ffffff" });
    vec![("file", file), ("tab", tab), ("button", button)]
}

fn take(name: &str, mode: &str, parts: &[(&str, Value)]) {
    let root = crate::test_dir().canonicalize().unwrap();
    let path = root.to_str().unwrap().to_string();
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_apple::AppleTextSystem::new()),
        Arc::new(gpui_kit::assets::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    let vault = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::fonts::register(cx);
        crate::actions::bind_keys(cx);
        let mut parts = parts.to_vec();
        parts.push(("theme", json!({ "mode": mode })));
        crate::theme::set_theme(cx, root.clone(), 0, skin(&parts));
        cx.set_global(Saved::load_from(crate::test_dir()));
        cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
        let vault = cx.new(|cx| Vault::bare(path.clone(), cx));
        vault::share(&vault, cx);
        vault
    });
    let open =
        |window: &mut Window, cx: &mut App| cx.new(|cx| Shell::new(Some(path), None, window, cx));
    let w = cx.open_window(size(px(1000.), px(620.)), open).unwrap();
    cx.run_until_parked();
    vault.update(&mut cx, |v, _| {
        v.error = None;
        let files = ["Essays/Draft.md", "Garden.md", "Quiet tools.md", "Walks.md"];
        v.files = Arc::new(files.iter().collect());
        v.tree_rev += 1;
        for file in ["Quiet tools.md", "Walks.md"] {
            let body = NoteBody::Text(NOTE.into(), vault::text_hash(NOTE).into());
            v.notes.insert(file.into(), body);
        }
    });
    w.update(&mut cx, |shell, _, cx| {
        let ws = shell.workspace().unwrap().clone();
        ws.update(cx, |w, cx| {
            for note in ["Walks.md", "Quiet tools.md"] {
                w.open_note(note, cx);
            }
        });
    })
    .unwrap();
    let mouse = |position| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        })
    };
    // The mouse is over `Garden`.
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(w.into(), |_, window, cx| {
            window.dispatch_event(mouse(point(px(100.), px(150.))), cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
    }
    let image = cx.capture_screenshot(w.into()).unwrap();
    assert!(image.width() > 0);
    if let Some(out) = std::env::var_os("RNOTE_SKIN_SHOTS").map(PathBuf::from) {
        image.save(out.join(format!("{name}-{mode}.png"))).unwrap();
    }
}

#[test]
fn pictures() {
    for mode in ["light", "dark"] {
        take("plain", mode, &[]);
        take("quiet", mode, &quiet());
        take("boxes", mode, &boxes());
    }
}

const VOYAGE: &str = "# Voyage plan

We leave at first light, when the wind turns to the east. Two stops for water, then nine days of open sea.

## Before we sail

- [x] Check the ropes and the sails
- [x] Load water for twelve days
- [ ] Ask the pilot about the reef
- [ ] Send the last letters

> \u{201c}The sea does not wait for a finished plan.\u{201d}
";
const FILES: [&str; 6] = [
    "Voyage plan.md",
    "Crew.md",
    "Supplies.md",
    "Old maps.md",
    "Weather log.md",
    "Harbour fees.md",
];

/// Draws the skin of `examples/skins/{name}` with the real script program.
fn take_example(name: &str, call: &str, (width, height): (f32, f32)) {
    let root = crate::test_dir().canonicalize().unwrap().join("Sea scroll");
    let to = root.join(".rnote").join(name);
    std::fs::create_dir_all(&to).unwrap();
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/skins");
    for file in std::fs::read_dir(from.join(name)).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), to.join(file.file_name())).unwrap();
    }
    let config = format!(
        "import {{ config }} from \"rnote\";\nimport {{ {name} }} from \"./{name}/{name}\";\n\
         export default config(function* () {{ yield* {name}({call}); }});\n"
    );
    std::fs::write(root.join(".rnote/config.ts"), config).unwrap();
    let path = root.to_str().unwrap().to_string();
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_apple::AppleTextSystem::new()),
        Arc::new(gpui_kit::assets::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    let vault = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::fonts::register(cx);
        crate::actions::bind_keys(cx);
        cx.set_global(crate::theme::Look::default());
        cx.set_global(Saved::load_from(crate::test_dir()));
        cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
        cx.set_global(crate::settings_view::OwnDir(crate::test_dir()));
        let vault = cx.new(|cx| Vault::bare(path.clone(), cx));
        vault::share(&vault, cx);
        vault
    });
    let open =
        |window: &mut Window, cx: &mut App| cx.new(|cx| Shell::new(Some(path), None, window, cx));
    let w = cx.open_window(size(px(width), px(height)), open).unwrap();
    cx.run_until_parked();
    vault.update(&mut cx, |v, _| {
        v.error = None;
        v.files = Arc::new(FILES.iter().collect());
        v.tree_rev += 1;
        for file in FILES {
            let body = NoteBody::Text(VOYAGE.into(), vault::text_hash(VOYAGE).into());
            v.notes.insert(file.into(), body);
        }
    });
    let ws = w.update(&mut cx, |shell, _, cx| {
        let ws = shell.workspace().unwrap().clone();
        ws.update(cx, |w, cx| {
            for note in ["Voyage plan.md", "Crew.md", "Voyage plan.md"] {
                w.open_note(note, cx);
            }
        });
        ws
    });
    let ws = ws.unwrap();
    let mut still = 0;
    for _ in 0..1000 {
        vault.update(&mut cx, |_, cx| cx.notify());
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
        let is_done = ws.read_with(&cx, |w, cx| w.drawn.read(cx).is_settled(cx));
        still = if is_done { still + 1 } else { 0 };
        if still == 20 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // The caret and the mouse are out of the way.
    cx.update_window(w.into(), |_, window, cx| {
        let editor = ws.read(cx).focused_editor().unwrap();
        editor.update(cx, |ed, cx| {
            ed.go_to_byte(VOYAGE.len(), cx);
            ed.scroll_to_line(0, cx);
        });
        let position = point(px(12.), px(12.));
        let out = MouseMoveEvent {
            position,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseMove(out), cx);
        window.blur(cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    })
    .unwrap();
    let notice = ws.read_with(&cx, |w, cx| w.notice(cx));
    assert_eq!(notice, None);
    assert_eq!(still, 20, "the skin did not draw the window");
    let image = cx.capture_screenshot(w.into()).unwrap();
    if let Some(out) = std::env::var_os("RNOTE_SKIN_SHOTS").map(PathBuf::from) {
        let name = format!("{name}-{width}.png");
        image.save(out.join(name)).unwrap();
    }
}

#[test]
fn examples() {
    take_example("scroll", "", (1440., 900.));
    take_example("scroll", "{ coast: false }", (700., 620.));
}
