//! Draws a window with a skin. `RNOTE_SKIN_SHOTS` is the folder that takes the pictures.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, HeadlessAppContext, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    PlatformInput, Point, ScrollDelta, ScrollEvent, Window, WindowHandle, point, px, size,
};
use rnote_client::proto::{Event, Presence};
use rnote_client::script::settings::Page;
use rnote_client::script::theme::{FontName, SkinNode, SkinNodeKind};
use serde_json::{Value, json};

use super::skin;
use crate::drawn::Part;
use crate::editor::EditorView;
use crate::engine::Engine;
use crate::shell::Shell;
use crate::state::Saved;
use crate::vault::{self, EngineHandle, NoteBody, Vault};
use crate::workspace::Workspace;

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

type Plain = (HeadlessAppContext, WindowHandle<Shell>);

/// A window with no script program that shows `note`.
fn plain(mode: &str, parts: &[(&str, Value)], note: &str) -> Plain {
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
            let body = NoteBody::Text(note.into(), vault::text_hash(note).into());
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
    (cx, w)
}

/// Draws the window with the mouse at `x` and `y`, after `events` there.
fn point_at((cx, w): &mut Plain, (x, y): (f32, f32), events: &[PlatformInput]) {
    let moved = PlatformInput::MouseMove(MouseMoveEvent {
        position: point(px(x), px(y)),
        ..Default::default()
    });
    for i in 0..4 {
        cx.run_until_parked();
        cx.update_window((*w).into(), |_, window, cx| {
            window.dispatch_event(moved.clone(), cx);
            for event in events.iter().filter(|_| i == 1) {
                window.dispatch_event(event.clone(), cx);
            }
            window.draw(cx).clear(cx);
        })
        .unwrap();
    }
}

fn shoot((cx, w): &mut Plain, name: &str) {
    let image = cx.capture_screenshot((*w).into()).unwrap();
    assert!(image.width() > 0);
    if let Some(out) = std::env::var_os("RNOTE_SKIN_SHOTS").map(PathBuf::from) {
        image.save(out.join(format!("{name}.png"))).unwrap();
    }
}

fn take(name: &str, mode: &str, parts: &[(&str, Value)]) {
    let mut it = plain(mode, parts, NOTE);
    // The mouse is over `Garden`.
    point_at(&mut it, (100., 150.), &[]);
    shoot(&mut it, &format!("{name}-{mode}"));
}

const TRIP: &str = "# Trip to the reef

What we take, and who brings it.

| Item | Who | Cost | Notes |
| --- | --- | ---: | --- |
| **Rope** | [[Mara]] | 40 | Two of 30 m, the `9 mm` one |
| Water | Ivo | 12 | Enough for twelve days, and one more day to be safe on the way back |
| Old maps | [[Mara]] | 0 | In the blue box |

The text of the note goes on here.

| Run | Nodes | Read MB/s | Write MB/s | Measurements | Compression | Cache | Commit |
| - | -: | -: | -: | - | - | - | - |
| base | 1 | 1,204 | 610 | sequential | uncompressed | cold | `a91f3c` |
| wide | 8 | 9,480 | 4,730 | interleaved | uncompressed | warm | `b02e77` |
";

#[test]
fn a_table_of_a_note() {
    for mode in ["light", "dark"] {
        let mut it = plain(mode, &[], TRIP);
        point_at(&mut it, (100., 500.), &[]);
        shoot(&mut it, &format!("table-{mode}"));
        for (name, button) in [("open", MouseButton::Left), ("menu", MouseButton::Right)] {
            let press = PlatformInput::MouseDown(MouseDownEvent {
                position: point(px(700.), px(425.)),
                button,
                click_count: 1,
                ..Default::default()
            });
            point_at(&mut it, (700., 425.), &[press]);
            shoot(&mut it, &format!("table-{name}-{mode}"));
        }
        let mut it = plain(mode, &[], TRIP);
        let wheel = |x, y| {
            PlatformInput::Scroll(ScrollEvent {
                position: point(px(600.), px(325.)),
                delta: ScrollDelta::Pixels(point(px(x), px(y))),
                ..Default::default()
            })
        };
        point_at(&mut it, (600., 325.), &[wheel(0., -400.)]);
        shoot(&mut it, &format!("table-wide-{mode}"));
        point_at(&mut it, (600., 325.), &[wheel(-90., 0.)]);
        shoot(&mut it, &format!("table-side-{mode}"));
    }
}

const PLANS: &str = "# Plans

- Trip to the reef
  - What we take with us, and who brings it, also for the way back when the wind turns
    - Rope
    - Water for twelve days
  - Boat
    1. Ask the pilot
    2. Load it
  - [ ] Send the letters
- Paper
  - Method

    A line of text under the method.
    ```python
    water = 12
    ```
- Garden
";

const LIST_LINE: (f32, f32) = (299., 440.);
const LIST_DOT: (f32, f32) = (323., 304.);

#[test]
fn a_list_of_a_note() {
    for mode in ["light", "dark"] {
        let mut it = plain(mode, &[], PLANS);
        point_at(&mut it, (600., 300.), &[]);
        shoot(&mut it, &format!("list-{mode}"));
        let editor =
            |(cx, w): &mut Plain, run: &dyn Fn(&mut EditorView, &mut Context<EditorView>)| {
                let view = w.update(cx, |shell, _, cx| {
                    let ws = shell.workspace().unwrap().read(cx);
                    ws.focused_editor().unwrap()
                });
                view.unwrap().update(cx, |v, cx| run(v, cx));
            };
        // The mouse is over the line along the items of `Trip to the reef`.
        point_at(&mut it, LIST_LINE, &[]);
        shoot(&mut it, &format!("list-line-{mode}"));
        editor(&mut it, &|v, cx| v.toggle_fold(3, cx));
        point_at(&mut it, LIST_DOT, &[]);
        shoot(&mut it, &format!("list-folded-{mode}"));
        editor(&mut it, &|v, cx| v.zoom_to(Some(6), cx));
        point_at(&mut it, (600., 500.), &[]);
        shoot(&mut it, &format!("list-zoomed-{mode}"));
    }
}

#[test]
fn an_item_that_the_mouse_takes_along() {
    for mode in ["light", "dark"] {
        let mut it = plain(mode, &[], PLANS);
        point_at(&mut it, (600., 300.), &[]);
        let (cx, w) = &mut it;
        let spots = w.update(cx, |shell, _, cx| {
            let ws = shell.workspace().unwrap().read(cx);
            let view = ws.focused_editor().unwrap().read(cx);
            [6, 4].map(|line| view.handle_of(line).unwrap().center())
        });
        let [from, to] = spots.unwrap();
        point_at(&mut it, (from.x.into(), from.y.into()), &[]);
        let press = PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            click_count: 1,
            ..Default::default()
        });
        let drag = |at: Point<Pixels>| {
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            })
        };
        let mut send = |events: &[PlatformInput], name: &str| {
            let (cx, w) = &mut it;
            for event in events {
                cx.update_window((*w).into(), |_, window, cx| {
                    window.dispatch_event(event.clone(), cx);
                    window.draw(cx).clear(cx);
                })
                .unwrap();
                cx.run_until_parked();
            }
            shoot(&mut it, &format!("drag-{name}-{mode}"));
        };
        let near = from + point(px(5.), px(5.));
        let to = to + point(px(0.), px(9.));
        send(&[press, drag(near), drag(to), drag(to)], "line");
        for (name, y) in [("folder", 122.), ("note", 150.), ("none", 500.)] {
            let at = point(px(100.), px(y));
            send(&[drag(at), drag(at)], name);
        }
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
const REPORT: &str = r##"# Passage report

## Wind, 9 days

```canvas
const wind = [[9, 7], [14, 11], [12, 16], [17, 20], [15, 12], [19, 16], [14, 18], [10, 13], [12, 9]];
const rows = wind.flatMap(([forecast, measured], i) => [
  { day: i + 1, knots: forecast, what: "Forecast" },
  { day: i + 1, knots: measured, what: "Measured" },
]);
canvas.plot([
  line(rows, { x: "day", y: "knots", stroke: "what" }),
  dot(rows, { x: "day", y: "knots", fill: "what" }),
]);
```

## Daily log

| Day | Distance | Weather |
|---|---|---|
| 1 | 82 nmi | Clear |
| 2 | 111 nmi | Cloudy |
| 3 | 138 nmi | Rain |

```python
water = 12
for day in range(1, 10):
    water -= 1
```

## Where the time went

```canvas
const hours = [
  { stack: "Passage;Under way;Sailing;Reaching", h: 96 },
  { stack: "Passage;Under way;Sailing;Beating", h: 48 },
  { stack: "Passage;Under way;Drift", h: 36 },
  { stack: "Passage;At rest", h: 36 },
];
canvas.plot(flamegraph(hours, { path: "stack", value: "h" }));
```
"##;
const FILES: [&str; 6] = [
    "Crew.md",
    "Harbour fees.md",
    "Old maps.md",
    "Supplies.md",
    "Voyage plan.md",
    "Weather log.md",
];

struct Drawn {
    cx: HeadlessAppContext,
    w: WindowHandle<Shell>,
    ws: Entity<Workspace>,
    vault: Entity<Vault>,
}

impl Drawn {
    /// A window with the skin that `config` adds, from the real script program. `files` go in the
    /// folder `skin` beside the config.
    fn new(files: &[(PathBuf, Vec<u8>)], call: &str, (width, height): (f32, f32)) -> Self {
        let root = crate::test_dir().canonicalize().unwrap().join("Sea scroll");
        let to = root.join(".rnote/skin");
        std::fs::create_dir_all(&to).unwrap();
        for (name, bytes) in files {
            std::fs::write(to.join(name), bytes).unwrap();
        }
        let config = format!(
            "import {{ config }} from \"rnote\";\nimport {{ own }} from \"./skin/own\";\n\
             export default config(function* () {{ yield* own({call}); }});\n"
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
        let open = |window: &mut Window, cx: &mut App| {
            cx.new(|cx| Shell::new(Some(path), None, window, cx))
        };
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
        Self { cx, w, ws, vault }
    }

    fn draw(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.w.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
    }

    /// Draws until `is_done` holds for a while.
    fn until(&mut self, what: &str, is_done: impl Fn(&Workspace, &App) -> bool) {
        let mut still = 0;
        for _ in 0..1000 {
            self.vault.update(&mut self.cx, |_, cx| cx.notify());
            self.cx.advance_clock(std::time::Duration::from_millis(50));
            self.draw();
            let is_done = self.ws.read_with(&self.cx, |w, cx| is_done(w, cx));
            let faces = |w: &Workspace, _: &App| w.canvases().map(|all| all.faces());
            let faces = self.ws.read_with(&self.cx, faces).unwrap_or_default();
            let error = faces.iter().find(|face| face.starts_with("error"));
            assert_eq!(error, None, "{what}");
            still = if is_done { still + 1 } else { 0 };
            if still == 20 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let notice = self.ws.read_with(&self.cx, |w, cx| w.notice(cx));
        let state = |w: &Workspace, cx: &App| w.drawn.read(cx).state(cx);
        let state = self.ws.read_with(&self.cx, state);
        panic!("{what}: {notice:?}, {state}");
    }

    fn until_drawn(&mut self) {
        self.until("the skin did not draw the window", |w, cx| {
            w.drawn.read(cx).is_settled(cx)
        });
        let notice = self.ws.read_with(&self.cx, |w, cx| w.notice(cx));
        assert_eq!(notice, None);
    }

    fn go_dark(&mut self) {
        let dark = gpui_kit::WindowAppearance::Dark;
        self.cx
            .update(|cx| crate::theme::window_appearance_changed(dark, cx));
        self.until_drawn();
    }

    fn click(&mut self, x: f32, y: f32) {
        self.click_only(x, y);
        self.draw();
    }

    fn scroll(&mut self, x: f32, y: f32, down: f32) {
        let wheel = gpui_kit::ScrollEvent {
            position: point(px(x), px(y)),
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-down))),
            ..Default::default()
        };
        self.cx
            .update_window(self.w.into(), |_, window, cx| {
                window.dispatch_event(PlatformInput::Scroll(wheel), cx);
            })
            .unwrap();
        self.draw();
    }

    /// A click with no frame after it but those that the window asks for.
    fn click_only(&mut self, x: f32, y: f32) {
        let position = point(px(x), px(y));
        self.cx
            .update_window(self.w.into(), |_, window, cx| {
                let moved = MouseMoveEvent {
                    position,
                    ..Default::default()
                };
                window.dispatch_event(PlatformInput::MouseMove(moved), cx);
                window.draw(cx).clear(cx);
                let down = gpui_kit::MouseDownEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                let up = gpui_kit::MouseUpEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            })
            .unwrap();
    }

    fn key(&mut self, key: &'static str) {
        let key = gpui_kit::Keystroke::parse(key).unwrap();
        self.cx
            .update_window(self.w.into(), |_, window, cx| {
                window.dispatch_keystroke(key, cx);
            })
            .unwrap();
        self.draw();
    }

    fn right_press(&mut self, x: f32, y: f32) {
        let at = point(px(x), px(y));
        self.cx
            .update_window(self.w.into(), |_, window, cx| {
                let down = gpui_kit::MouseDownEvent {
                    button: gpui_kit::MouseButton::Right,
                    position: at,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// Presses the right button at a point, then rests the mouse over the row `below` it.
    fn right_click(&mut self, x: f32, y: f32, below: f32) {
        self.right_press(x, y);
        self.draw();
        self.move_to(x + 30., y + below);
    }

    /// Moves the mouse and waits for what shows after a while.
    fn move_to(&mut self, x: f32, y: f32) {
        let moved = MouseMoveEvent {
            position: point(px(x), px(y)),
            ..Default::default()
        };
        self.cx
            .update_window(self.w.into(), |_, window, cx| {
                window.dispatch_event(PlatformInput::MouseMove(moved), cx);
            })
            .unwrap();
        self.draw();
        self.cx.advance_clock(std::time::Duration::from_secs(1));
        self.draw();
    }

    fn current(&self) -> Option<String> {
        let current = |w: &Workspace, _: &App| w.current().map(str::to_string);
        self.ws.read_with(&self.cx, current)
    }

    fn shot(&mut self, name: &str) {
        let image = self.cx.capture_screenshot(self.w.into()).unwrap();
        if let Some(out) = std::env::var_os("RNOTE_SKIN_SHOTS").map(PathBuf::from) {
            let name = format!("{name}-{}.png", image.width() / 2);
            image.save(out.join(name)).unwrap();
        }
    }
}

/// The skin of `examples/skins/{name}`.
fn take_example(name: &str, call: &str, room: (f32, f32)) {
    take_all(&mut example(name, call, room), name, room);
}

fn example(name: &str, call: &str, room: (f32, f32)) -> Drawn {
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/skins");
    let files = std::fs::read_dir(from.join(name)).unwrap().map(|file| {
        let path = file.unwrap().path();
        let name = PathBuf::from(path.file_name().unwrap());
        (name, std::fs::read(path).unwrap())
    });
    let mut files: Vec<_> = files.collect();
    let own = format!("export {{ {name} as own }} from \"./{name}\";\n");
    files.push(("own.ts".into(), own.into()));
    let mut it = Drawn::new(&files, call, room);
    let agents = ["claude", "codex", "gemini"];
    let seen = [
        ("Old maps.md", "read"),
        ("Supplies.md", "edit"),
        ("Crew.md", "read"),
    ];
    let seen = agents.iter().zip(seen);
    let presence = seen
        .map(|(name, (path, kind))| presence(name, path, kind))
        .collect();
    it.vault.update(&mut it.cx, |v, cx| {
        let agents = agents.map(String::from).to_vec();
        v.on_event(Event::Agents { agents }, cx);
        v.on_event(Event::Presence { presence }, cx);
    });
    it.until_drawn();
    // The caret and the mouse are out of the way.
    let ws = it.ws.clone();
    it.cx
        .update_window(it.w.into(), |_, window, cx| {
            let editor = ws.read(cx).focused_editor().unwrap();
            editor.update(cx, |ed, cx| {
                ed.go_to_byte(VOYAGE.len(), cx);
                ed.scroll_to_line(0, cx);
            });
            window.blur(cx);
        })
        .unwrap();
    it.click(12., 12.);
    it
}

fn take_all(it: &mut Drawn, name: &str, room: (f32, f32)) {
    it.shot(name);
    take_menu(it, name, room);
    take_rooms(it, name);
}

/// The menu of a tab, which is at another place in each skin.
fn take_menu(it: &mut Drawn, name: &str, (width, height): (f32, f32)) {
    let places = (1..height as i32 / 12).flat_map(|y| (1..width as i32 / 40).map(move |x| (x, y)));
    for (x, y) in places {
        let (x, y) = (x as f32 * 40., y as f32 * 12.);
        it.right_press(x, y);
        if it.ws.read_with(&it.cx, |w, _| w.has_menu()) {
            it.move_to(x + 30., y + 50.);
            break;
        }
    }
    assert!(it.ws.read_with(&it.cx, |w, _| w.has_menu()));
    it.shot(&format!("{name}-menu"));
    it.key("escape");
    assert!(!it.ws.read_with(&it.cx, |w, _| w.has_menu()));
}

/// The other rooms of the window: the settings and the search.
fn take_rooms(it: &mut Drawn, name: &str) {
    it.w.update(&mut it.cx, |shell, window, cx| {
        shell.toggle_settings(window, cx);
    })
    .unwrap();
    it.until_drawn();
    it.shot(&format!("{name}-settings"));
    it.w.update(&mut it.cx, |shell, window, cx| {
        let view = shell.settings().unwrap().clone();
        view.update(cx, |view, cx| view.open_fonts(FontName::Code, window, cx));
    })
    .unwrap();
    it.until_drawn();
    it.shot(&format!("{name}-settings-list"));
    it.key("escape");
    it.w.update(&mut it.cx, |shell, window, cx| {
        let view = shell.settings().unwrap().clone();
        view.update(cx, |view, cx| view.go_to(Page::Notes, window, cx));
    })
    .unwrap();
    it.until_drawn();
    it.shot(&format!("{name}-settings-notes"));
    it.w.update(&mut it.cx, |shell, window, cx| {
        shell.toggle_settings(window, cx);
    })
    .unwrap();
    it.draw();
    let ws = it.ws.clone();
    let body = NoteBody::Text(REPORT.into(), vault::text_hash(REPORT).into());
    it.vault
        .update(&mut it.cx, |v, _| v.notes.insert("Crew.md".into(), body));
    ws.update(&mut it.cx, |w, cx| {
        for block in REPORT.split("```canvas\n").skip(1) {
            let (source, _) = block.split_once("\n```").unwrap();
            w.canvases().unwrap().user_edited("", source);
        }
        w.open_note("Crew.md", cx);
    });
    it.until("the plots did not draw", |w, cx| {
        let faces = w.canvases().unwrap().faces();
        faces.contains(&"drawn".into()) && w.drawn.read(cx).is_settled(cx)
    });
    it.shot(&format!("{name}-plots"));
    ws.update(&mut it.cx, |w, cx| {
        let editor = w.focused_editor().unwrap();
        editor.update(cx, |ed, cx| ed.scroll_to_line(24, cx));
    });
    it.until("the flamegraph did not draw", |w, cx| {
        let is_drawn = !w.canvases().unwrap().flames().is_empty();
        is_drawn && w.drawn.read(cx).is_settled(cx)
    });
    it.shot(&format!("{name}-plots-end"));
    let room = it
        .cx
        .update_window(it.w.into(), |_, window, _| window.viewport_size());
    let room = room.unwrap();
    it.move_to(room.width.as_f32() * 0.4, room.height.as_f32() * 0.68);
    it.shot(&format!("{name}-tip"));
    let find = Box::new(crate::actions::OpenFinder);
    it.cx
        .update_window(it.w.into(), |_, window, cx| {
            window.dispatch_action(find, cx)
        })
        .unwrap();
    it.until_drawn();
    it.shot(&format!("{name}-search"));
}

/// A room that is wide enough for the drawings beside the words.
#[test]
fn wide_rooms() {
    let looks = [
        ("scroll", "", "scroll"),
        ("xp", "", "xp"),
        ("game", "", "game"),
        ("piggy", "", "piggy"),
        ("piggy", "{ look: \"moon\" }", "piggy-moon"),
        ("piggy", "{ look: \"lab\" }", "piggy-lab"),
    ];
    for (name, call, shot) in looks {
        let mut it = example(name, call, (1720., 960.));
        it.shot(shot);
        let sides = |w: &Workspace, cx: &App| {
            let sides = [Part::MarginLeft, Part::MarginRight];
            sides.map(|side| w.drawn.read(cx).draws(side, cx))
        };
        let want = match shot {
            "piggy-lab" => [true, true],
            "xp" | "game" => [false, false],
            _ => [false, true],
        };
        assert_eq!(it.ws.read_with(&it.cx, sides), want, "{shot}");
    }
}

#[test]
fn the_scroll() {
    take_example("scroll", "", (1440., 900.));
    take_example("scroll", "{ coast: false }", (700., 620.));
}

#[test]
fn windows_of_2001() {
    take_example("xp", "{ desktop: true }", (1400., 880.));
    take_example("xp", "", (1440., 900.));
    take_example("xp", "", (700., 620.));
}

#[test]
fn a_piggy() {
    take_example("piggy", "", (1440., 900.));
    take_example("piggy", "", (1000., 700.));
    take_example("piggy", "", (700., 620.));
}

#[test]
fn a_piggy_that_naps() {
    take_example("piggy", "{ look: \"moon\" }", (1400., 880.));
}

#[test]
fn a_small_piggy() {
    take_example("piggy", "{ look: \"lab\" }", (1440., 900.));
    take_example("piggy", "{ look: \"lab\" }", (1200., 760.));
    take_example("piggy", "{ look: \"lab\" }", (1000., 700.));
    take_example("piggy", "{ look: \"lab\" }", (700., 620.));
}

#[test]
fn a_small_piggy_in_the_dark() {
    let mut it = example("piggy", "{ look: \"lab\" }", (1440., 900.));
    it.go_dark();
    take_all(&mut it, "piggy-dark", (1440., 900.));
    it.key("escape");
    for _ in 0..2 {
        it.cx
            .update_window(it.w.into(), |_, window, cx| {
                window.dispatch_action(Box::new(crate::actions::CloseTab), cx);
            })
            .unwrap();
        it.draw();
    }
    it.until_drawn();
    it.shot("piggy-dark-empty");
}

#[test]
fn a_game() {
    take_example("game", "", (1440., 900.));
    take_example("game", "", (1280., 720.));
    take_example("game", "", (1000., 700.));
    take_example("game", "{ party: false }", (700., 620.));
}

/// Clicks the switch of the list at `open`, then the one at `shut`.
fn click_list_switch(name: &str, call: &str, open: (f32, f32), shut: (f32, f32)) {
    let mut it = example(name, call, (1440., 900.));
    let is_hidden = |it: &Drawn| it.ws.read_with(&it.cx, |w, _| w.sidebar_hidden());
    assert!(!is_hidden(&it));
    it.click(open.0, open.1);
    it.until_drawn();
    it.shot(&format!("{name}{}-shut", call.len()));
    assert!(is_hidden(&it), "{name} hides the list");
    it.click(shut.0, shut.1);
    it.until_drawn();
    it.shot(&format!("{name}{}-open", call.len()));
    assert!(!is_hidden(&it), "{name} shows the list");
}

#[test]
fn the_scroll_hides_its_list() {
    click_list_switch("scroll", "", (119., 20.), (119., 20.));
}

#[test]
fn a_window_of_2001_hides_its_list() {
    click_list_switch("xp", "", (330., 50.), (330., 50.));
}

#[test]
fn a_piggy_hides_its_list() {
    click_list_switch("piggy", "", (267., 32.), (140., 44.));
}

#[test]
fn a_small_piggy_hides_its_list() {
    click_list_switch("piggy", "{ look: \"lab\" }", (274., 32.), (106., 32.));
}

#[test]
fn a_game_hides_its_list() {
    click_list_switch("game", "", (295., 48.), (148., 66.));
}

/// A picture of one color.
fn png(color: [u8; 3]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let image = image::RgbImage::from_pixel(20, 20, image::Rgb(color));
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn a_task_shows_the_pictures_of_a_skin() {
    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    let text = "import { image, skin } from \"rnote/skin\";\n\
         export const own = skin(\"Own\", { *setup(ui) {\n\
         yield* ui.noteText({ task: { size: 20, done: image('done.png'), \
         open: image({ light: 'open.png', dark: 'open-dark.png' }) } });\n\
         yield* ui.window((w) => w.note());\n} });\n";
    let files = [
        ("own.ts", text.into()),
        ("done.png", png(RED)),
        ("open.png", png(GREEN)),
        ("open-dark.png", png(BLUE)),
    ];
    let files = files.map(|(name, bytes)| (PathBuf::from(name), bytes));
    let mut it = Drawn::new(&files, "", (1000., 620.));
    it.until_drawn();
    assert!(spot(&mut it, RED).is_some() && spot(&mut it, GREEN).is_some());
    assert_eq!(spot(&mut it, BLUE), None);
    it.go_dark();
    assert!(spot(&mut it, BLUE).is_some() && spot(&mut it, GREEN).is_none());

    let root = it.ws.read_with(&it.cx, |w, cx| w.vault_root(cx));
    let done = root.join(".rnote/skin/done.png");
    std::fs::write(done, png(GREEN)).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while spot(&mut it, RED).is_some() || spot(&mut it, GREEN).is_none() {
        assert!(
            std::time::Instant::now() < end,
            "the new picture did not come"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        it.cx.advance_clock(std::time::Duration::from_millis(50));
        it.draw();
    }
}

fn own(parts: &str) -> Vec<(PathBuf, Vec<u8>)> {
    let text = format!(
        "import {{ box, clock, col, fade, label, row, skin }} from \"rnote/skin\";\n\
         export const own = skin(\"Own\", {{ *setup(ui) {{\n{parts}\n}} }});\n"
    );
    vec![("own.ts".into(), text.into())]
}

const WORDS: &str = r##"# Garden TODO

Ask @ana for the seeds, then #TODO the beds before #later. A TODO in a word such as TODOS stays.

- [ ] TODO water the beans, see ABC-1432
- [x] TODO buy a hose
- **TODO** and `TODO` and [TODO list](https://a.b/TODO)

> TODO in a quote, and a long line that wraps so that the box of these words here goes on over the end of the row

| Bed | Work |
| --- | ---: |
| One | TODO dig |
| Two | #later |
"##;

#[test]
fn words_have_the_look_that_highlight_gives() {
    let mut it = Drawn::new(&own(""), "", (900., 640.));
    let config = r##"import { config, highlight } from "rnote";
export default config(function* () {
  yield* highlight("TODO", { color: "#ffffff", fill: "#ff0000", bold: true });
  yield* highlight("#TODO", { color: "#warning", bold: true });
  yield* highlight("#later", { color: "#muted", border: "#line", round: 9 });
  yield* highlight(/@\w+/, { color: "#accent", italic: true });
  yield* highlight(/[A-Z]+-\d+/, { fill: { light: "#fff1a8", dark: "#5c4d00" } });
  yield* highlight("the box of these words here goes on over the end", { fill: "#highlight" });
});
"##;
    let root = it.vault.read_with(&it.cx, |v, _| PathBuf::from(&v.path));
    std::fs::write(root.join(".rnote/config.ts"), config).unwrap();
    it.vault.update(&mut it.cx, |v, cx| {
        let body = NoteBody::Text(WORDS.into(), vault::text_hash(WORDS).into());
        v.notes.insert("Supplies.md".into(), body);
        cx.notify();
    });
    it.ws
        .update(&mut it.cx, |w, cx| w.open_note("Supplies.md", cx));
    it.until("the rules", |w, _| w.word_rules() == 6);
    it.shot("words-light");
    let reds = |it: &mut Drawn| {
        let image = it.cx.capture_screenshot(it.w.into()).unwrap();
        let is_red = |px: &&image::Rgba<u8>| px[0] > 220 && px[1] < 40 && px[2] < 40;
        image.pixels().filter(is_red).count()
    };
    let before = reds(&mut it);
    assert!(before > 4000, "{before}");
    // The words of the right cell end at its right side.
    assert!(is_red(&mut it, 694, 593) && !is_red(&mut it, 686, 593));
    let dark = gpui_kit::WindowAppearance::Dark;
    it.cx
        .update(|cx| crate::theme::window_appearance_changed(dark, cx));
    it.draw();
    it.shot("words-dark");
}

#[test]
fn a_box_with_press_works() {
    let parts = "yield* ui.window((w) => { const list = w.toggle('list'); \
         const button = { width: 100, height: 40, disabled: { opacity: 0.5 } }; \
         return col({ align: 'stretch' }, \
         row({ height: 40, fill: fade(['#ffffff', '#cccccc', '#888888']) }, \
         box({ ...button, press: list }), \
         box({ ...button, press: 'go-back' }), \
         box({ ...button, press: 'bold', pressed: { fill: '#ff0000' } }), \
         box({ ...button, press: 'go-forward' }), clock()), \
         row({ grow: true, align: 'stretch' }, \
         list.isOn && w.files({ width: 200 }), w.note({ grow: true }))); });";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    let has_files = |it: &Drawn| {
        it.ws.read_with(&it.cx, |w, cx| {
            let drawn = w.drawn.read(cx);
            drawn
                .last(Part::Window, cx)
                .is_some_and(|t| t.has_piece("files"))
        })
    };
    assert!(has_files(&it));
    it.click(50., 20.);
    it.until_drawn();
    assert!(!has_files(&it));
    it.click(50., 20.);
    it.until_drawn();
    assert!(has_files(&it));

    let ws = it.ws.clone();
    let text = |it: &Drawn| {
        let text = |w: &Workspace, cx: &App| w.focused_editor().unwrap().read(cx).text();
        it.ws.read_with(&it.cx, text)
    };
    it.cx
        .update_window(it.w.into(), |_, window, cx| {
            let editor = ws.read(cx).focused_editor().unwrap();
            window.focus(&gpui_kit::Focusable::focus_handle(&editor, cx), cx);
            editor.update(cx, |ed, cx| ed.go_to_byte(VOYAGE.len(), cx));
        })
        .unwrap();
    it.draw();
    let before = text(&it);
    it.click(250., 20.);
    assert_eq!(
        text(&it).len(),
        before.len() + 4,
        "the note has the keyboard"
    );

    // The list has the keyboard, and then it goes away.
    let focus_files = |it: &mut Drawn| {
        it.cx
            .update_window(it.w.into(), |_, window, cx| {
                window.dispatch_action(Box::new(crate::actions::FocusSidebar), cx)
            })
            .unwrap();
        it.draw();
    };
    focus_files(&mut it);
    let with_bold = text(&it);
    it.click(250., 20.);
    assert_eq!(text(&it), with_bold, "the note does not have the keyboard");
    it.click_only(50., 20.);
    // From here nothing but the window itself asks for a frame.
    for _ in 0..200 {
        it.cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!has_files(&it));
    let ready = it.cx.update_window(it.w.into(), |_, window, cx| {
        window.is_action_available(&crate::editor::Format::Bold, cx)
    });
    assert!(ready.unwrap(), "the note takes keys again");
    it.click(250., 20.);
    assert_ne!(text(&it), with_bold, "the note has the keyboard again");

    // Forward has nowhere to go before a step back.
    ws.update(&mut it.cx, |w, cx| w.open_note("Crew.md", cx));
    it.until_drawn();
    let (plan, crew) = (Some("Voyage plan.md"), Some("Crew.md"));
    for (x, there) in [(350., crew), (150., plan), (350., crew)] {
        it.click(x, 20.);
        it.until_drawn();
        assert_eq!(it.current().as_deref(), there);
    }
}

fn presence(agent: &str, path: &str, kind: &str) -> Presence {
    Presence {
        agent: agent.into(),
        path: path.into(),
        kind: kind.into(),
        line: None,
        time_ms: 0,
        left: false,
    }
}

#[test]
fn a_skin_shows_the_agents_and_the_checkboxes_as_they_change() {
    let parts = "yield* ui.window((w) => col({ align: 'stretch' }, \
         row({ height: 40 }, ...w.agents.map((a) => \
         label(`${a.name} ${a.last} ${a.title}`, { width: 200, press: { open: a.path } })), \
         label('gone', { width: 50, press: { open: 'No.md' } })), \
         label(`${w.tasks.done} of ${w.tasks.total}`, { height: 20 }), \
         row({ grow: true, align: 'stretch' }, w.files({ width: 200 }), w.note({ grow: true })))); \
         yield* ui.settings((s) => col({ align: 'stretch' }, \
         label('crew', { height: 40, press: { open: 'Crew.md' } }), s.page({ grow: true })));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    let event = |it: &mut Drawn, event| {
        it.vault.update(&mut it.cx, |v, cx| v.on_event(event, cx));
        it.until_drawn();
    };
    let words = |it: &Drawn| {
        fn of(node: &SkinNode, out: &mut Vec<String>) {
            if let SkinNodeKind::Label(text) = &node.kind {
                out.push(text.clone());
            }
            node.children.iter().for_each(|child| of(child, out));
        }
        let mut out = Vec::new();
        it.ws.read_with(&it.cx, |w, cx| {
            of(w.drawn.read(cx).last(Part::Window, cx).unwrap(), &mut out)
        });
        out
    };
    let agents = |list: &[&str]| Event::Agents {
        agents: list.iter().map(|name| name.to_string()).collect(),
    };
    it.until_drawn();
    assert_eq!(words(&it), ["gone", "2 of 4"]);

    event(&mut it, agents(&["claude", "codex", "other"]));
    let seen = vec![
        presence("claude", "Crew.md", "edit"),
        presence("codex", "Old maps.md", "read"),
        presence("left", "Crew.md", "read"),
    ];
    event(&mut it, Event::Presence { presence: seen });
    let party = ["claude edit Crew", "codex read Old maps", "gone", "2 of 4"];
    assert_eq!(words(&it), party);
    // The engine forgets an agent that is quiet, but it is still connected.
    let seen = vec![presence("codex", "No.md", "read")];
    event(&mut it, Event::Presence { presence: seen });
    assert_eq!(words(&it), ["claude edit Crew", "gone", "2 of 4"]);

    it.click(20., 20.);
    it.until_drawn();
    assert_eq!(it.current().as_deref(), Some("Crew.md"));
    it.click(220., 20.);
    assert_eq!(it.current().as_deref(), Some("Crew.md"), "no such file");

    it.ws.clone().update(&mut it.cx, |w, cx| {
        let editor = w.focused_editor().unwrap();
        editor.update(cx, |ed, cx| {
            ed.go_to_byte(VOYAGE.len(), cx);
            ed.insert("\n- [x] One more\n", cx);
        });
    });
    it.until_drawn();
    assert_eq!(words(&it), ["claude edit Crew", "gone", "3 of 5"]);

    event(&mut it, agents(&[]));
    assert_eq!(words(&it), ["gone", "3 of 5"]);
    event(&mut it, agents(&["claude"]));
    assert_eq!(words(&it), ["gone", "3 of 5"], "it is a new agent");

    it.ws
        .clone()
        .update(&mut it.cx, |w, cx| w.open_note("Supplies.md", cx));
    open_settings(&mut it);
    it.click(PANEL.0 + 20., PANEL.1 + 20.);
    it.until_drawn();
    assert_eq!(it.current().as_deref(), Some("Crew.md"));
    let is_shut = |shell: &mut Shell, _: &mut Window, _: &mut gpui_kit::Context<Shell>| {
        shell.settings().is_none()
    };
    assert!(it.w.update(&mut it.cx, is_shut).unwrap(), "the notes show");

    let long = format!("{VOYAGE}\n{}", "Nine days of open sea.\n".repeat(4000));
    for (note, body, tasks) in [
        (
            "Supplies.md",
            NoteBody::Text(long.into(), "1".into()),
            "2 of 4",
        ),
        (
            "Old maps.md",
            NoteBody::Sealed(VOYAGE.into(), "2".into()),
            "0 of 0",
        ),
    ] {
        it.vault
            .update(&mut it.cx, |v, _| v.notes.insert(note.into(), body));
        it.ws
            .clone()
            .update(&mut it.cx, |w, cx| w.open_note(note, cx));
        it.until_drawn();
        assert_eq!(words(&it).last().map(String::as_str), Some(tasks), "{note}");
    }

    let many: Vec<_> = (0..9).map(|i| format!("a{i}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    event(&mut it, agents(&many));
    let seen = many.iter().map(|name| presence(name, "Crew.md", "read"));
    let presence = seen.collect();
    event(&mut it, Event::Presence { presence });
    assert_eq!(words(&it).len(), 8 + 2);
}

#[test]
fn a_question_brings_the_buttons_of_the_window_back() {
    let parts = "yield* ui.window((w) => col({ align: 'stretch' }, \
         row({ height: 40 }, box({ width: 40, height: 40, press: 'close-window' })), \
         w.files({ height: 100 }), w.note({ grow: true })));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    let hides = |it: &Drawn| it.w.read_with(&it.cx, |s, _| s.hides_lights()).unwrap();
    assert!(hides(&it));
    let ask = rnote_client::script::CommandAsk {
        program: "/bin/date".into(),
        args: Vec::new(),
        folder: "/".into(),
        by_user: false,
    };
    for ask in [Some(ask), None] {
        let hides_now = ask.is_none();
        it.ws
            .update(&mut it.cx, |w, cx| w.take_command(ask.clone(), cx));
        it.cx.run_until_parked();
        assert_eq!(hides(&it), hides_now);
    }
    it.click_only(20., 20.);
    assert!(it.w.read_with(&it.cx, |_, _| ()).is_err(), "it closes");
}

#[test]
fn the_sidebar_over_a_skin_brings_the_buttons_of_the_window_back() {
    let parts = "yield* ui.window((w) => col({ align: 'stretch' }, \
         row({ height: 40 }, box({ width: 40, height: 40, press: 'close-window' })), \
         w.hasSidebar && w.files({ height: 100 }), w.note({ grow: true }))); \
         yield* ui.settings((s) => col({ align: 'stretch' }, \
         box({ width: 40, height: 40, press: 'close-window' }), s.page));";
    // The settings are a panel over the skin, or all of a small window.
    for (width, is_page) in [(900., false), (800., true)] {
        let mut it = Drawn::new(&own(parts), "", (width, 620.));
        it.until_drawn();
        let hides = |it: &Drawn| it.w.read_with(&it.cx, |s, _| s.hides_lights()).unwrap();
        assert!(hides(&it));
        for is_over in [true, false] {
            it.w.update(&mut it.cx, |shell, window, cx| {
                shell.toggle_sidebar(window, cx);
            })
            .unwrap();
            it.until_drawn();
            assert_eq!(hides(&it), !is_over);
            open_settings(&mut it);
            assert_eq!(hides(&it), is_page || !is_over);
            it.w.update(&mut it.cx, |shell, window, cx| {
                shell.toggle_settings(window, cx);
            })
            .unwrap();
            it.until_drawn();
            assert_eq!(hides(&it), !is_over);
        }
    }
}

#[test]
fn the_parts_of_a_drawn_window_work() {
    let parts = "yield* ui.window((w) => row({ align: 'stretch' }, \
         col({ width: 200 }, w.newNote({ height: 40 }, 'New'), w.files({ grow: true })), \
         col({ grow: true }, w.tabs({ height: 40, gap: 10 }), w.note({ grow: true })))); \
         yield* ui.file({ height: 40 }, (file) => label(file.title)); \
         yield* ui.tab((tab) => row({ width: 100 }, label(tab.title, { grow: true }), tab.close()));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    assert_eq!(it.current().as_deref(), Some("Voyage plan.md"));
    // The rows are 40 px high and start under the button.
    it.click(60., 40. + 40. * 2.5);
    assert_eq!(it.current().as_deref(), Some("Old maps.md"));
    // The preview is the third tab. Its cross is at the right end.
    it.until_drawn();
    it.click(200. + 110. * 2. + 90., 20.);
    let tabs = |w: &Workspace, _: &App| w.current().map(str::to_string);
    let left = it.ws.read_with(&it.cx, tabs);
    assert_ne!(left.as_deref(), Some("Old maps.md"));
    it.shot("parts");
}

#[test]
fn the_menus_of_rnote() {
    let mut it = Drawn::new(&own(""), "", (1000., 620.));
    it.draw();
    let (x, y) = crate::style::first_tab_point(true, 0.);
    it.right_click(x, y, 50.);
    it.shot("menu-tab");
    it.click(700., 500.);
    it.right_click(80., 200., 15.);
    it.shot("menu-file");
    it.click(700., 500.);
    it.move_to(40., 605.);
    it.shot("menu-tip");
}

#[test]
fn the_vaults_of_rnote() {
    let mut it = Drawn::new(&own(""), "", (1160., 660.));
    let mut vaults = vec![it.vault.read_with(&it.cx, |v, _| v.path.clone())];
    for name in ["Paper drafts", "Personal"] {
        let folder = crate::test_dir().canonicalize().unwrap().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        vaults.push(folder.to_string_lossy().into_owned());
    }
    it.cx.update(|cx| {
        cx.global_mut::<Saved>().app.recent = vaults;
        cx.refresh_windows();
    });
    it.vault.update(&mut it.cx, |v, cx| {
        let more = [
            "Logs/2026/June.md",
            "Logs/2026/May.md",
            "Logs/Repairs.md",
            "Ports/Oban.md",
        ];
        let mut files = [&FILES[..], &more].concat();
        files.sort_unstable();
        v.files = Arc::new(files.into_iter().collect());
        let open = ["Logs", "Logs/2026", "Ports"].map(String::from);
        v.state.open_folders.extend(open);
        v.tree_rev += 1;
        cx.notify();
    });
    it.draw();
    it.shot("vaults");
    it.right_click(18., 80., 14.);
    it.shot("vaults-menu");
    it.click(700., 500.);
    let dark = gpui_kit::WindowAppearance::Dark;
    it.cx
        .update(|cx| crate::theme::window_appearance_changed(dark, cx));
    it.draw();
    it.shot("vaults-dark");
    let toggle = |shell: &mut Shell, window: &mut Window, cx: &mut gpui_kit::Context<Shell>| {
        shell.toggle_sidebar(window, cx);
    };
    it.w.update(&mut it.cx, toggle).unwrap();
    it.draw();
    it.shot("vaults-dark-sidebar");
    let settings = |shell: &mut Shell, window: &mut Window, cx: &mut gpui_kit::Context<Shell>| {
        shell.toggle_settings(window, cx);
    };
    it.w.update(&mut it.cx, settings).unwrap();
    it.draw();
    it.shot("vaults-dark-settings");
    let light = gpui_kit::WindowAppearance::Light;
    it.cx
        .update(|cx| crate::theme::window_appearance_changed(light, cx));
    it.draw();
    it.shot("vaults-settings");
}

#[test]
fn the_vault_bar_of_a_skin_has_no_line_between_the_window_buttons() {
    let parts = "yield* ui.window((w, before) => box({ fill: '#4a6fa5' }, before()));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    let other = crate::test_dir().to_string_lossy().into_owned();
    let vaults = vec![it.vault.read_with(&it.cx, |v, _| v.path.clone()), other];
    it.cx.update(|cx| {
        cx.global_mut::<Saved>().app.recent = vaults;
        cx.refresh_windows();
    });
    it.draw();
    it.shot("vaults-skin");
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    let has_line = |y: u32| image.get_pixel(35 * 2, y * 2) != image.get_pixel(33 * 2, y * 2);
    assert!(!has_line(20), "the buttons are here");
    assert!(has_line(300));
}

#[test]
fn a_skin_can_put_a_frame_around_what_rnote_draws() {
    let parts = "yield* ui.window((w, before) => box({ fill: '#4a6fa5', pad: 20 }, before())); \
         yield* ui.note((note, before) => box({ border: '#accent' }, before())); \
         yield* ui.file((file, before) => row({ border: '#line' }, before())); \
         yield* ui.tab((tab, before) => row({ border: '#line' }, before()));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    it.shot("frame");
}

/// Red all over the window and out of it, with the note under it.
const COVER: &str = "yield* ui.window((w) => box(w.note(), w.files(), w.files(), \
     box({ fill: '#ff0000', at: { top: -300, left: -300, right: 0, bottom: 0 } })));";

fn is_red(it: &mut Drawn, x: u32, y: u32) -> bool {
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    let px = image.get_pixel(x * 2, y * 2).0;
    px[0] > 200 && px[1] < 60 && px[2] < 60
}

#[test]
fn a_drawing_beside_the_words_shows_only_where_it_fits() {
    let parts = "yield* ui.window((w) => row(w.files({ width: 200 }), w.note)); \
         yield* ui.margin('left', { width: 100 }, () => box({ fill: '#00ff00' })); \
         yield* ui.margin('left', { width: 100 }, (note) => \
         box(box({ at: { left: 0, top: 0, bottom: 0 }, width: 500, fill: note.title === 'Voyage plan' && note.tasks.total > 0 ? '#ff0000' : undefined }))); \
         yield* ui.margin('right', { width: 200 }, (note) => { const lamp = note.toggle('lamp'); \
         return box({ press: lamp, fill: lamp.isOn ? '#ff0000' : undefined }); });";
    let start = |width: f32| {
        let mut it = Drawn::new(&own(parts), "", (width, 620.));
        it.until_drawn();
        it
    };
    // The words are 660 px wide, so each side is 270 px.
    let mut it = start(1400.);
    for (x, is_in) in [(336, false), (340, true), (436, true), (440, false)] {
        assert_eq!(is_red(&mut it, x, 300), is_in, "left at {x}");
    }
    for (x, is_in) in [(1160, false), (1164, true), (1360, true), (1364, false)] {
        assert_eq!(is_red(&mut it, x, 300), is_in, "right at {x}");
    }
    it.scroll(800., 300., 200.);
    assert!(is_red(&mut it, 1200, 100) && is_red(&mut it, 1200, 610));
    it.click(1200., 300.);
    it.until_drawn();
    assert!(!is_red(&mut it, 1200, 300), "a click turns the lamp off");
    it.click(1200., 300.);
    it.until_drawn();
    assert!(is_red(&mut it, 1200, 300));

    let ws = it.ws.clone();
    ws.update(&mut it.cx, |w, cx| {
        w.split(crate::workspace::layout::Axis::Row, cx);
    });
    it.draw();
    assert!(!is_red(&mut it, 1200, 300), "each half is too narrow");

    let mut it = start(1200.);
    assert!(is_red(&mut it, 300, 300), "one fits");
    assert!(!is_red(&mut it, 1100, 300), "the other is too wide");
    it.vault.update(&mut it.cx, |v, cx| {
        let text = format!("---\nwidth: full\n---\n{VOYAGE}");
        let body = NoteBody::Text(text.as_str().into(), vault::text_hash(&text).into());
        v.notes.insert("Harbour fees.md".into(), body);
        cx.notify();
    });
    let ws = it.ws.clone();
    ws.update(&mut it.cx, |w, cx| w.open_note("Harbour fees.md", cx));
    it.draw();
    assert!(!is_red(&mut it, 300, 300), "the words take all the room");
}

#[test]
fn a_skin_cannot_hide_a_question() {
    let mut it = Drawn::new(&own(COVER), "", (1000., 620.));
    it.until_drawn();
    assert!(is_red(&mut it, 500, 50) && is_red(&mut it, 500, 600));
    let ask = rnote_client::script::CommandAsk {
        program: "/bin/echo".into(),
        args: vec!["hi".into()],
        folder: "/tmp".into(),
        by_user: false,
    };
    let ws = it.ws.clone();
    ws.update(&mut it.cx, |w, cx| w.take_command(Some(ask), cx));
    it.draw();
    assert!(!is_red(&mut it, 500, 50), "the question shows");
    assert!(is_red(&mut it, 500, 600));
    ws.update(&mut it.cx, |w, cx| w.take_command(None, cx));
    it.draw();
    assert!(is_red(&mut it, 500, 50));
    let vault = it.vault.clone();
    vault.update(&mut it.cx, |v, _| v.config.lock_after_ms = Some(60_000));
    ws.update(&mut it.cx, |w, cx| w.note_password(cx));
    it.draw();
    assert!(!is_red(&mut it, 500, 600), "the form that locks a note");
    ws.update(&mut it.cx, |w, cx| w.note_password(cx));
    it.draw();
    assert!(is_red(&mut it, 500, 600));
    ws.update(&mut it.cx, |w, cx| w.new_secret(cx));
    it.draw();
    assert!(!is_red(&mut it, 500, 600), "the page of a new password");
}

#[test]
fn the_box_of_a_note_can_reach_into_the_window() {
    let parts = "yield* ui.window((w) => col({ pad: [100, 0, 0, 0] }, w.tabs({ at: { top: 0 } }), \
         w.note({ grow: true }))); \
         yield* ui.note((note) => box(note.body(), \
         box({ at: { top: -60, left: 0 }, width: 900, height: 40, fill: '#ff0000' })));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    assert!(is_red(&mut it, 500, 60));
}

#[test]
fn the_note_fills_a_plain_row_and_a_column() {
    for own_window in [
        "row(w.files({ width: 200 }), w.note)",
        "col(w.note({ width: 990 }))",
        "col({ align: 'start' }, w.note())",
        "row(b({ height: 610 }))",
    ] {
        let parts = format!(
            "yield* ui.window((w, b) => {own_window}); \
             yield* ui.note((note) => row({{ fill: '#ff0000' }}, note.body({{ width: 20 }})));"
        );
        let mut it = Drawn::new(&own(&parts), "", (1000., 620.));
        it.until_drawn();
        for (x, y) in [(900, 100), (900, 590)] {
            assert!(is_red(&mut it, x, y), "{own_window} at {x}, {y}");
        }
    }
}

#[test]
fn the_skin_and_the_size_are_right_with_no_other_frame() {
    let parts = "yield* ui.window((w) => row(w.hasSidebar && w.files({ width: 200 }), w.note));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    let (ws, vault) = (it.ws.clone(), it.vault.clone());
    let width = |it: &Drawn| ws.read_with(&it.cx, |w, _| w.skin_width());
    assert_eq!(width(&it), Some(800.));
    let toggle = |it: &mut Drawn| {
        it.w.update(&mut it.cx, |shell, window, cx| {
            shell.toggle_sidebar(window, cx);
            cx.notify();
        })
        .unwrap();
        // The script program answers outside of the test clock.
        for _ in 0..40 {
            it.cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    toggle(&mut it);
    assert_eq!(width(&it), Some(1000.));
    toggle(&mut it);
    assert_eq!(width(&it), Some(800.));
    vault.update(&mut it.cx, |v, _| v.config.lock_after_ms = Some(60_000));
    ws.update(&mut it.cx, |w, cx| w.note_password(cx));
    it.cx.run_until_parked();
    assert_eq!(width(&it), None, "rnote draws the form");
    ws.update(&mut it.cx, |w, cx| w.open_note("Crew.md", cx));
    it.cx.run_until_parked();
    assert_eq!(width(&it), Some(800.), "the skin is back");
}

#[test]
fn a_new_connection_draws_the_skin_again() {
    let mut it = Drawn::new(&own(COVER), "", (1000., 620.));
    it.until_drawn();
    let script = it.ws.read_with(&it.cx, |w, _| w.script().unwrap());
    let drawn = it.ws.read_with(&it.cx, |w, _| w.drawn.clone());
    drawn.update(&mut it.cx, |d, cx| d.set_script(None, cx));
    it.draw();
    assert!(is_red(&mut it, 500, 600), "what it drew stays");
    let is_settled = |it: &Drawn| drawn.read_with(&it.cx, |d, cx| d.is_settled(cx));
    assert!(!is_settled(&it));
    drawn.update(&mut it.cx, |d, cx| d.set_script(Some(script), cx));
    it.until_drawn();
}

#[test]
fn a_skin_that_never_ends_stops_with_a_notice() {
    let mut it = Drawn::new(
        &own("yield* ui.window((w) => { for (;;); });"),
        "",
        (1000., 620.),
    );
    it.until("no notice", |w, cx| {
        let notice = w.notice(cx).map(|(text, _)| text);
        notice.is_some_and(|text| text.contains("took too long"))
    });
}

#[test]
fn a_narrow_window_shows_the_files_over_the_skin() {
    let parts = "yield* ui.window((w) => box({ fill: '#ff0000' }, w.hasSidebar && w.files(), \
         w.note({ pad: 300 })));";
    let mut it = Drawn::new(&own(parts), "", (500., 620.));
    it.until_drawn();
    assert!(is_red(&mut it, 100, 400));
    it.w.update(&mut it.cx, |shell, window, cx| {
        shell.toggle_sidebar(window, cx);
        cx.notify();
    })
    .unwrap();
    it.draw();
    assert!(!is_red(&mut it, 100, 400), "the files are over it");
}

#[test]
fn the_box_of_a_code_block_ends_at_its_last_line() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.noteText({ code: { fill: '#ff0000', round: 0 } });";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    let red = [("Crew.md", "A\n\n```\n```"), ("Supplies.md", "A\n\n```\nx")].map(|(note, text)| {
        let body = NoteBody::Text(text.into(), vault::text_hash(text).into());
        it.vault
            .update(&mut it.cx, |v, _| v.notes.insert(note.into(), body));
        let ws = it.ws.clone();
        ws.update(&mut it.cx, |w, cx| w.open_note(note, cx));
        it.until_drawn();
        let image = it.cx.capture_screenshot(it.w.into()).unwrap();
        let is_red = |y: &u32| image.get_pixel(1400, *y).0[..3] == [255, 0, 0];
        (0..image.height()).filter(is_red).count()
    });
    assert!(red[0] > 0);
    assert_eq!(red[0], red[1], "with and without the closing fence");
}

/// The settings with the pages at the left and red under the rest.
const SETTINGS: &str = "yield* ui.window((w, before) => before()); \
     yield* ui.settings((s) => row({ align: 'stretch', fill: '#ff0000' }, \
     col({ width: 200 }, s.back({ height: 40 }, box()), s.pages), \
     col({ grow: true, pad: [300, 0, 0, 0] }, label(s.title), s.page({ height: 100 })))); \
     yield* ui.settingsPage({ height: 40 }, (page) => label(page.title));";

fn open_settings(it: &mut Drawn) -> Entity<crate::settings_view::SettingsView> {
    let view = it.w.update(&mut it.cx, |shell, window, cx| {
        shell.toggle_settings(window, cx);
        shell.settings().unwrap().clone()
    });
    it.until_drawn();
    let view = view.unwrap();
    for _ in 0..400 {
        if view.read_with(&it.cx, |view, _| view.is_settled()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        it.until_drawn();
    }
    view
}

/// The corner of the settings in a window of 1200 by 700.
const PANEL: (f32, f32) = (48., 40.);

#[test]
fn a_skin_draws_the_settings_and_the_pages_work() {
    let mut it = Drawn::new(&own(SETTINGS), "", (1200., 700.));
    it.until_drawn();
    let view = open_settings(&mut it);
    it.shot("settings-parts");
    assert!(is_red(&mut it, 1100, 140));
    let page = |it: &Drawn| view.read_with(&it.cx, |view, _| view.page());
    for (i, one) in Page::ALL.into_iter().enumerate().skip(1) {
        it.click(PANEL.0 + 60., PANEL.1 + 40. + 40. * (i as f32 + 0.5));
        assert_eq!(page(&it), one);
    }
    it.click(PANEL.0 + 150., PANEL.1 + 20.);
    let is_open =
        it.w.update(&mut it.cx, |shell, _, _| shell.settings().is_some());
    assert!(!is_open.unwrap());
}

/// The settings that ask for a password and tell that one was wrong.
fn asking_settings(parts: &str) -> Vec<u8> {
    let mut it = Drawn::new(&own(parts), "", (1200., 700.));
    it.until_drawn();
    let view = open_settings(&mut it);
    let is_drawn = parts.contains("ui.settings(");
    assert_eq!(is_red(&mut it, 1100, 100), is_drawn);
    let root = it.vault.read_with(&it.cx, |v, _| PathBuf::from(&v.path));
    crate::secret::MainPassword::setup(&root, "first".into()).unwrap();
    let vault = it.vault.clone();
    vault.update(&mut it.cx, |v, cx| {
        cx.set_global(crate::vault::remember::store::Fake::default());
        v.remember.refresh(cx.weak_entity(), cx);
    });
    it.draw();
    it.w.update(&mut it.cx, |_, window, cx| {
        view.update(cx, |view, cx| view.toggle_remember(true, window, cx));
    })
    .unwrap();
    it.draw();
    it.w.update(&mut it.cx, |_, window, cx| {
        view.update(cx, |view, cx| view.say("Wrong password.".into(), true, cx));
        window.blur(cx);
    })
    .unwrap();
    it.until_drawn();
    it.shot(if is_drawn {
        "settings-ask"
    } else {
        "settings-ask-plain"
    });
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    image.into_raw()
}

#[test]
fn no_skin_changes_the_settings_while_they_ask_for_a_password() {
    let window = "yield* ui.window((w, before) => before());";
    let skinned = format!(
        "{SETTINGS} yield* ui.setting({{ opacity: 0 }}); yield* ui.settingTitle({{ opacity: 0 }}); \
         yield* ui.settingGroup({{ fill: '#ff0000', title: 'border' }}); \
         yield* ui.controls({{ button: {{ opacity: 0 }}, field: {{ opacity: 0 }}, \
         switch: {{ opacity: 0 }}, slider: {{ opacity: 0, knob: {{ opacity: 0 }} }} }}); \
         yield* ui.popup((popup) => box({{ fill: '#ff0000' }}, popup.body, \
         box({{ fill: '#ff0000', width: 2000, height: 2000, at: {{ right: 0, bottom: 0 }} }})));"
    );
    let (own, plain) = (asking_settings(&skinned), asking_settings(window));
    // The edges of letters can differ a bit from one run to the next.
    let is_same = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 16;
    assert_eq!(own.len(), plain.len());
    assert!(
        own.iter().zip(&plain).all(is_same),
        "it looks as with no skin"
    );
}

#[test]
fn a_frame_around_the_settings_keeps_all_of_them() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.settings((s, before) => box({ fill: '#ff0000', pad: 20 }, before()));";
    let mut it = Drawn::new(&own(parts), "", (1200., 700.));
    it.until_drawn();
    let view = open_settings(&mut it);
    it.shot("settings-frame");
    assert!(is_red(&mut it, 58, 300) && !is_red(&mut it, 1100, 300));
    // The second page in the list of rnote.
    it.click(PANEL.0 + 100., PANEL.1 + 20. + 10. + 28. + 10. + 45.);
    let page = view.read_with(&it.cx, |view, _| view.page());
    assert_eq!(page, Page::ALL[1]);
}

#[test]
fn the_list_of_the_settings_has_a_style_in_the_place_of_rnote() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.settingsPage({ height: 40, fill: '#ff0000' });";
    let mut it = Drawn::new(&own(parts), "", (1200., 700.));
    it.until_drawn();
    let view = open_settings(&mut it);
    it.shot("settings-nav");
    let y = 44. + 28. + 10. + 40. * 1.5;
    assert!(is_red(&mut it, 180, y as u32));
    it.click(100., y);
    let page = view.read_with(&it.cx, |view, _| view.page());
    assert_eq!(page, Page::ALL[1]);
}

/// The first point with this color, in px of the window.
fn spot(it: &mut Drawn, color: [u8; 3]) -> Option<(f32, f32)> {
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    let mut pixels = image.enumerate_pixels();
    let (x, y, _) = pixels.find(|(_, _, pixel)| pixel.0[..3] == color)?;
    Some((x as f32 / 2., y as f32 / 2.))
}

#[test]
fn the_pages_of_the_settings_scroll_in_a_low_window() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.settings((s) => row({ align: 'stretch' }, \
         col({ width: 200 }, s.pages({ grow: true }), s.back({ height: 40 })), s.page)); \
         yield* ui.settingsPage({ height: 80 }, (page) => label(page.title));";
    let mut it = Drawn::new(&own(parts), "", (1200., 440.));
    it.until_drawn();
    let view = open_settings(&mut it);
    it.click(1100., 430.);
    it.scroll(60., 200., 5000.);
    it.click(60., 380.);
    let page = view.read_with(&it.cx, |view, _| view.page());
    assert_eq!(Some(&page), Page::ALL.last());
}

#[test]
fn the_pages_of_the_settings_are_tabs_in_a_row() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.settings((s) => col({ align: 'stretch' }, s.pages({ flow: 'row' }), s.page)); \
         yield* ui.settingsPage({ height: 40 }, (page) => \
         box({ width: 100, height: 40, fill: page.isOpen ? '#ff0000' : '#ffffff' }));";
    let mut it = Drawn::new(&own(parts), "", (1200., 700.));
    it.until_drawn();
    let view = open_settings(&mut it);
    for (i, one) in Page::ALL.into_iter().enumerate().rev() {
        it.click(PANEL.0 + 100. * i as f32 + 50., PANEL.1 + 20.);
        it.until_drawn();
        assert_eq!(view.read_with(&it.cx, |view, _| view.page()), one);
        assert!(is_red(&mut it, 48 + 100 * i as u32 + 50, 60));
    }
}

#[test]
fn the_controls_of_the_settings_wear_a_skin() {
    const BUTTON: [u8; 3] = [255, 0, 0];
    const PICKED: [u8; 3] = [255, 0, 255];
    const FIELD: [u8; 3] = [0, 255, 255];
    const LINE: [u8; 3] = [0, 255, 0];
    const KNOB: [u8; 3] = [0, 0, 255];
    const SWITCH: [u8; 3] = [255, 255, 0];
    const GROUP: [u8; 3] = [17, 34, 51];
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.settingGroup({ title: 'border', border: '#112233', sides: 2 }); \
         yield* ui.controls({ button: { fill: '#ff0000', selected: { fill: '#ff00ff' } }, \
         field: { fill: '#00ffff' }, switch: { mark: 'check', fill: '#ffff00' }, \
         slider: { fill: '#00ff00', knob: { fill: '#0000ff', width: 20, height: 20 } } });";
    let mut it = Drawn::new(&own(parts), "", (1200., 1400.));
    it.until_drawn();
    let view = open_settings(&mut it);
    let pages = [
        (
            Page::Appearance,
            vec![BUTTON, PICKED, FIELD, LINE, KNOB, GROUP],
        ),
        (Page::Scripts, vec![BUTTON, SWITCH, GROUP]),
    ];
    for (page, colors) in pages {
        it.w.update(&mut it.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.go_to(page, window, cx));
        })
        .unwrap();
        it.until_drawn();
        it.shot(&format!("settings-controls-{}", page.title()));
        // The page is longer than the panel.
        let mut left = colors;
        for _ in 0..6 {
            left.retain(|color| spot(&mut it, *color).is_none());
            it.scroll(700., 900., 300.);
        }
        assert!(left.is_empty(), "{page:?} {left:?}");
    }
}

#[test]
fn a_slider_with_a_wide_knob_goes_to_its_end() {
    const LINE: [u8; 3] = [0, 255, 0];
    const KNOB: [u8; 3] = [0, 0, 255];
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.controls({ slider: { fill: '#00ff00', round: 0, sides: 0, \
         knob: { fill: '#0000ff', width: 40, height: 40, round: 0 } } });";
    let mut it = Drawn::new(&own(parts), "", (1200., 1700.));
    it.until_drawn();
    open_settings(&mut it);
    // It is under the end of the panel.
    it.scroll(700., 900., 900.);
    let (_, y) = spot(&mut it, LINE).expect("the first slider");
    // The right end of `color` at the height of the first line.
    let end = |it: &mut Drawn, color: [u8; 3]| {
        let image = it.cx.capture_screenshot(it.w.into()).unwrap();
        let row = (y * 2.) as u32;
        let has = |x: &u32| image.get_pixel(*x, row).0[..3] == color;
        (0..image.width()).rev().find(has).unwrap() as f32 / 2.
    };
    let (line, knob) = (end(&mut it, LINE), end(&mut it, KNOB));
    assert!(knob + 20. < line);
    // Higher than the line, where only a tall knob takes the click.
    it.click(line - 1., y - 15.);
    assert!(
        (end(&mut it, KNOB) - line).abs() < 2.,
        "the knob is at the end"
    );
}

#[test]
fn the_controls_stay_readable_when_a_skin_says_little() {
    const WORDS: [u8; 3] = [0, 255, 0];
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.controls({ button: { fill: '#ff0000', color: '#ffffff' }, \
         field: { fill: '#000080', color: '#00ff00', size: 24, sides: 0 } });";
    let mut it = Drawn::new(&own(parts), "", (1200., 1200.));
    it.until_drawn();
    let view = open_settings(&mut it);
    it.shot("settings-little");
    // The words of the button that is on, at 18 % over its ground.
    assert!(spot(&mut it, [255, 46, 46]).is_some(), "the one that is on");
    it.scroll(700., 700., 300.);
    assert!(spot(&mut it, WORDS).is_some(), "the color codes");

    let words = |it: &mut Drawn| {
        let image = it.cx.capture_screenshot(it.w.into()).unwrap();
        image.pixels().filter(|px| px.0[..3] == WORDS).count()
    };
    it.scroll(700., 700., 600.);
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    let mut points = image.enumerate_pixels();
    // The fonts are under the colors, and each is a list to choose from.
    let (x, y, _) = points
        .find(|(x, y, px)| *x > 600 && *y > 1060 && px.0[..3] == [0, 0, 128])
        .expect("the heading font");
    let before = words(&mut it);
    it.click(x as f32 / 2. + 10., y as f32 / 2. + 10.);
    assert!(view.read_with(&it.cx, |view, _| view.has_popup()));
    it.shot("settings-little-open");
    assert!(words(&mut it) <= before, "the open list has its own words");
}

#[test]
fn a_popup_of_a_skin_has_a_button_that_closes_it() {
    const RED: [u8; 3] = [255, 0, 0];
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.popup((popup) => col(popup.close({ width: 40, height: 40, \
         fill: '#ff0000' }, box()), popup.body));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    let close = |it: &mut Drawn| {
        it.until_drawn();
        it.shot("popup-close");
        let (x, y) = spot(it, RED).expect("the button");
        it.click(x + 20., y + 20.);
        assert_eq!(spot(it, RED), None);
    };
    let find = Box::new(crate::actions::OpenFinder);
    it.cx
        .update_window(it.w.into(), |_, window, cx| {
            window.dispatch_action(find, cx)
        })
        .unwrap();
    close(&mut it);
    let view = open_settings(&mut it);
    view.update(&mut it.cx, |view, cx| view.say("Saved.".into(), false, cx));
    close(&mut it);
}

#[test]
fn a_skin_draws_what_is_behind_the_search() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.popup((popup) => col({ fill: '#ff0000' }, \
         box({ height: 60 }), popup.body));";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    let find = Box::new(crate::actions::OpenFinder);
    it.cx
        .update_window(it.w.into(), |_, window, cx| {
            window.dispatch_action(find, cx)
        })
        .unwrap();
    it.until_drawn();
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    let is_red = |y: &u32| {
        let px = image.get_pixel(1000, *y).0;
        px[0] > 200 && px[1] < 60 && px[2] < 60
    };
    let red = (0..image.height()).filter(is_red).count();
    assert!(red >= 100, "{red} red px over the search");
}

#[test]
fn the_small_text_of_the_picked_result_goes_with_its_color() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.result({ selected: { fill: '#000000', color: '#00ff00' } });";
    let mut it = Drawn::new(&own(parts), "", (1000., 620.));
    it.until_drawn();
    it.vault.update(&mut it.cx, |v, _| {
        v.files = Arc::new(["Harbour/Boat names.md"].into_iter().collect());
        v.tree_rev += 1;
    });
    let find = Box::new(crate::actions::OpenFinder);
    it.cx
        .update_window(it.w.into(), |_, window, cx| {
            window.dispatch_action(find, cx)
        })
        .unwrap();
    it.until_drawn();
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    // The path has 70 % of the green, and at most some edges of the title have that too.
    let is_faded = |px: &&image::Rgba<u8>| px.0[..3] == [0, 178, 0] || px.0[..3] == [0, 179, 0];
    let faded = image.pixels().filter(is_faded).count();
    assert!(faded > 60, "{faded} px");
}

#[test]
fn the_search_of_a_skin_ends_inside_a_low_window() {
    let parts = "yield* ui.window((w, before) => before()); \
         yield* ui.popup((popup) => col({ fill: '#ff0000', pad: [70, 30, 30, 30] }, popup.body));";
    let mut it = Drawn::new(&own(parts), "", (1000., 560.));
    it.until_drawn();
    let find = Box::new(crate::actions::OpenFinder);
    it.cx
        .update_window(it.w.into(), |_, window, cx| {
            window.dispatch_action(find, cx)
        })
        .unwrap();
    it.until_drawn();
    let image = it.cx.capture_screenshot(it.w.into()).unwrap();
    let is_red = |y: &u32| image.get_pixel(1000, *y).0[..3] == [255, 0, 0];
    let last = (0..image.height()).rev().find(is_red).unwrap() / 2;
    assert!((535..556).contains(&last), "the search ends at {last}");
}

#[test]
fn a_skin_must_place_the_page_of_the_settings_and_the_body_of_a_popup() {
    for (parts, why) in [
        (
            "yield* ui.settings((s) => col(s.pages));",
            "ui.settings must hold settings.page",
        ),
        (
            "yield* ui.popup((p) => label(p.kind));",
            "ui.popup must hold popup.body",
        ),
    ] {
        let mut it = Drawn::new(&own(parts), "", (1000., 620.));
        it.w.update(&mut it.cx, |shell, window, cx| {
            shell.toggle_settings(window, cx)
        })
        .unwrap();
        if parts.contains("popup") {
            let find = Box::new(crate::actions::OpenFinder);
            it.w.update(&mut it.cx, |shell, window, cx| {
                shell.toggle_settings(window, cx)
            })
            .unwrap();
            it.cx
                .update_window(it.w.into(), |_, window, cx| {
                    window.dispatch_action(find, cx)
                })
                .unwrap();
        }
        it.until("no notice", |w, cx| {
            let notice = w.notice(cx).map(|(text, _)| text);
            notice.is_some_and(|text| text.contains(why))
        });
    }
}

#[test]
fn a_skin_that_cannot_draw_leaves_the_window_of_rnote() {
    let mut it = Drawn::new(
        &own("yield* ui.window((w) => label(w.vault));"),
        "",
        (1000., 620.),
    );
    it.until("no notice", |w, cx| {
        let notice = w.notice(cx).map(|(text, _)| text);
        notice.is_some_and(|text| text.contains("ui.window must hold w.note"))
    });
    it.shot("broken");
}

#[test]
fn a_note_with_its_folder_in_one_row() {
    for mode in ["light", "dark"] {
        let mut it = plain(mode, &[], PLANS);
        let (cx, w) = &mut it;
        w.update(cx, |shell, _, cx| {
            let ws = shell.workspace().unwrap();
            let vault = ws.read(cx).vault().clone();
            vault.update(cx, |v, cx| {
                let paths = [
                    "Ideas.md",
                    "Letters/Reef.md",
                    "Plans.md",
                    "Plans/Method.md",
                    "Plans/Results.md",
                    "Trip.md",
                    "Trip/Boat.md",
                ];
                v.files = Arc::new(paths.iter().collect());
                v.tree_rev += 1;
                v.set_folder_open("Plans", true, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        point_at(&mut it, (600., 560.), &[]);
        shoot(&mut it, &format!("pair-{mode}"));
    }
}

#[test]
fn code_and_math_on_the_line_of_an_item() {
    let note = "# Reef\n\n- Read the depth\n- ```js\n  let depth = 12;\n  if (depth > 10) {\n    warn(depth);\n  }\n  ```\n- $$\n  \\frac{a}{b} + \\sqrt{x}\n  $$\n- Then **swim**\n  1. ```\n     plain code\n     ```\n  2. Back to the boat\n";
    for mode in ["light", "dark"] {
        let mut it = plain(mode, &[], note);
        point_at(&mut it, (600., 560.), &[]);
        shoot(&mut it, &format!("item-blocks-{mode}"));
    }
}

#[test]
fn the_box_that_names_a_note_from_an_item() {
    for mode in ["light", "dark"] {
        let mut it = plain(mode, &[], PLANS);
        let (cx, w) = &mut it;
        w.update(cx, |shell, window, cx| {
            let ws = shell.workspace().unwrap();
            let view = ws.read(cx).focused_editor().unwrap();
            let line = |name: &str| PLANS.lines().position(|l| l.contains(name)).unwrap();
            ws.update(cx, |w, cx| {
                w.ask_own_note(&view, line("Method"), window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        point_at(&mut it, (600., 560.), &[]);
        shoot(&mut it, &format!("own-note-{mode}"));
    }
}
