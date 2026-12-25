//! Draws each page. `RNOTE_SETTINGS_SHOTS` is the folder that takes the pictures.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{HeadlessAppContext, Window, WindowHandle, point, px, size};
use rnote_client::script::theme::{ColorName, FontName, ThemeCall, ThemeValues};
use serde_json::json;

use super::*;
use crate::engine::Engine;
use crate::state::Saved;
use crate::vault::{self, EngineHandle, Vault};

const CONFIG: &str = r#"import { attachments, config, daily, encryption, hide } from "rnote";

// The settings of this vault.

export default config(function* () {
  yield* daily({ dir: "Journal" });
  yield* encryption();
  yield* hide("Private/");
  // A paper keeps its pictures beside it.
  yield* attachments((note) => note.replace(/\.md$/, ""));
});
"#;

struct Pictures {
    cx: HeadlessAppContext,
    w: WindowHandle<Shell>,
    view: Entity<SettingsView>,
    out: Option<PathBuf>,
    theme: &'static str,
}

impl Pictures {
    fn new(theme: &'static str, size: (f32, f32)) -> Self {
        Self::with(CONFIG, theme, size)
    }

    fn with(config: &str, theme: &'static str, (width, height): (f32, f32)) -> Self {
        let root = tempfile::tempdir().unwrap().keep().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".rnote")).unwrap();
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
            let call = ThemeCall {
                at: "config.ts:1".into(),
                global: false,
                values: json!({ "mode": theme, theme: { "accent": "#1b6ca8" } }),
                problem: None,
            };
            let (values, problems) = ThemeValues::read(&[call]);
            assert_eq!(problems, [""; 0]);
            crate::theme::set_theme(cx, root.clone(), 0, values);
            cx.set_global(Saved::load_from(tempfile::tempdir().unwrap().keep()));
            cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
            cx.set_global(OwnDir(tempfile::tempdir().unwrap().keep()));
            let vault = cx.new(|cx| {
                let mut v = Vault::bare(path.clone(), cx);
                v.config.daily_dir = "Journal".into();
                v.config.lock_after_ms = Some(300_000);
                v
            });
            vault::share(&vault, cx);
            vault
        });
        let w = cx
            .open_window(size(px(width), px(height)), |window, cx| {
                cx.new(|cx| Shell::new(Some(path), None, window, cx))
            })
            .unwrap();
        let view = w.update(&mut cx, |shell, window, cx| {
            shell.toggle_settings(window, cx);
            shell.settings().unwrap().clone()
        });
        let mut this = Self {
            cx,
            w,
            view: view.unwrap(),
            out: std::env::var_os("RNOTE_SETTINGS_SHOTS").map(PathBuf::from),
            theme,
        };
        let agents = rnote_client::proto::Event::Agents {
            agents: vec!["claude".into()],
        };
        vault.update(&mut this.cx, |v, cx| v.on_event(agents, cx));
        for _ in 0..1000 {
            vault.update(&mut this.cx, |_, cx| cx.notify());
            this.settle();
            if (this.view).read_with(&this.cx, |v, _| v.facts.runs && v.settled) {
                return this;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the scripts did not load");
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.w.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
    }

    fn change(
        &mut self,
        f: impl FnOnce(&mut SettingsView, &mut Window, &mut gpui_kit::Context<SettingsView>),
    ) {
        let view = self.view.clone();
        self.w
            .update(&mut self.cx, |_, window, cx| {
                view.update(cx, |view, cx| f(view, window, cx));
            })
            .unwrap();
        self.settle();
    }

    fn take(&mut self, name: &str) {
        let image = self.cx.capture_screenshot(self.w.into()).unwrap();
        assert!(image.width() > 0);
        if let Some(out) = &self.out {
            let file = format!("{name}-{}.png", self.theme);
            image.save(out.join(file)).unwrap();
        }
    }

    fn pages(&mut self, width: &str) {
        for page in Page::ALL {
            self.change(|view, window, cx| view.go_to(page, window, cx));
            let name = page.title().to_lowercase().replace(' ', "-");
            self.take(&format!("{name}-{width}"));
        }
    }

    fn search(&mut self, text: &'static str) {
        self.change(|view, window, cx| {
            view.search
                .update(cx, |input, cx| input.set_value(text, window, cx));
            view.query = text.into();
            view.show(window, cx);
        });
    }
}

fn take_all(theme: &'static str) {
    let mut wide = Pictures::new(theme, (1100., 760.));
    wide.pages("1100");
    wide.search("folder");
    wide.take("search-1100");
    wide.search("nothing here");
    wide.take("nothing-1100");
    wide.change(|view, window, cx| {
        view.go_to(Page::Secret, window, cx);
        view.menu = Some(super::super::Menu { item: 1, at: 1 });
    });
    wide.take("choice-1100");
    wide.change(|view, window, cx| {
        view.go_to(Page::Notes, window, cx);
        view.say("Saved in .rnote/config.ts, line 6".into(), false, cx);
        window.focus(&view.handle(1, cx).unwrap(), cx);
    });
    wide.take("saved-1100");
    wide.change(|view, window, cx| {
        view.facts.waits = true;
        view.show(window, cx);
        let why = "Folder must be a folder in the vault, such as daily.";
        view.say(why.into(), true, cx);
    });
    wide.take("waits-1100");

    let mut small = Pictures::new(theme, (760., 600.));
    small.pages("760");
    let mut icons = Pictures::new(theme, (640., 600.));
    icons.change(|view, window, cx| view.go_to(Page::Notes, window, cx));
    icons.take("notes-640");
    icons.search("folder");
    icons.take("search-640");
}

const LOOK: &str = r##"import { config, theme } from "rnote";

export default config(function* () {
  yield* theme({
    light: { muted: "#b9b9bd" },
    dark: { muted: "#55555a" },
    textFont: "Georgia",
    codeFont: "No Such Font",
    textSize: 20,
  });
});
"##;

/// The Appearance page, with each part of it that opens.
fn take_look(theme: &'static str, size: (f32, f32)) {
    let mut p = Pictures::new(theme, size);
    let width = size.0;
    let take = |p: &mut Pictures, name: &str| p.take(&format!("look-{name}-{width}"));
    let scroll = |p: &mut Pictures, y: f32| {
        p.change(|view, _, cx| {
            view.scroll.set_offset(point(px(0.), px(-y)));
            cx.notify();
        });
    };
    let dark = theme == "dark";
    p.change(|view, window, cx| view.show_mode(dark, window, cx));
    take(&mut p, "top");
    p.change(|view, window, cx| view.open_picker(ColorName::Accent, window, cx));
    take(&mut p, "picker");
    p.change(|view, window, cx| {
        view.close_popup(window, cx);
        view.go_to_color(ColorName::Muted, window, cx);
    });
    take(&mut p, "more");
    scroll(&mut p, 900.);
    take(&mut p, "more2");
    p.change(|view, window, cx| {
        view.look.all_colors = false;
        view.show(window, cx);
    });
    scroll(&mut p, 5000.);
    take(&mut p, "sizes");
    scroll(&mut p, 380.);
    p.change(|view, window, cx| view.open_fonts(FontName::Text, window, cx));
    take(&mut p, "fonts");
    p.change(|view, window, cx| {
        view.close_popup(window, cx);
        view.look.code = Some(view.shown_code());
        view.show(window, cx);
        view.say_with("Saved".into(), false, true, cx);
    });
    scroll(&mut p, 5000.);
    take(&mut p, "code");
    p.search("size");
    take(&mut p, "search");

    let config = LOOK.replace("textFont", &format!("mode: \"{theme}\",\n    textFont"));
    let mut own = Pictures::with(&config, theme, size);
    own.change(|view, window, cx| {
        view.show_mode(dark, window, cx);
        view.go_to_color(ColorName::Muted, window, cx);
    });
    take(&mut own, "own-colors");
    own.change(|view, window, cx| {
        view.look.all_colors = false;
        view.show(window, cx);
    });
    scroll(&mut own, 380.);
    take(&mut own, "own-fonts");
}

#[test]
fn light_look_wide() {
    take_look("light", (1100., 860.));
}

#[test]
fn light_look_small() {
    take_look("light", (760., 700.));
}

#[test]
fn dark_look_wide() {
    take_look("dark", (1100., 860.));
}

#[test]
fn dark_look_small() {
    take_look("dark", (760., 700.));
}

#[test]
fn light_pictures() {
    take_all("light");
}

#[test]
fn dark_pictures() {
    take_all("dark");
}
