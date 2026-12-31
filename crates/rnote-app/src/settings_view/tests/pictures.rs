//! Draws each page. `RNOTE_SETTINGS_SHOTS` is the folder that takes the pictures.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{HeadlessAppContext, Window, WindowHandle, point, px, size};
use rnote_client::proto::{Event, SettingsSuggestion};
use rnote_client::script::theme::{ColorName, FontName, ThemeCall, ThemeValues};
use serde_json::{Value, json};

use super::*;
use crate::engine::Engine;
use crate::secret::MainPassword;
use crate::state::Saved;
use crate::vault::remember::store::Fake;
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
    vault: Entity<Vault>,
    out: Option<PathBuf>,
    theme: &'static str,
}

impl Pictures {
    fn new(theme: &'static str, size: (f32, f32)) -> Self {
        Self::with(CONFIG, theme, size)
    }

    fn with(config: &str, theme: &'static str, (width, height): (f32, f32)) -> Self {
        let root = crate::test_dir().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".rnote")).unwrap();
        std::fs::write(root.join(".rnote/config.ts"), config).unwrap();
        let path = root.to_str().unwrap().to_string();
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui_apple::AppleTextSystem::new()),
            Arc::new(crate::icons::Icons),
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
                skin: None,
                draw: None,
                part: None,
            };
            let (values, problems) = ThemeValues::read(&[call]);
            assert_eq!(problems, [""; 0]);
            crate::theme::set_theme(cx, root.clone(), 0, values);
            cx.set_global(Saved::load_from(crate::test_dir()));
            cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
            cx.set_global(OwnDir(crate::test_dir()));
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
            vault: vault.clone(),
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
        let why = (this.view).read_with(&this.cx, |v, _| v.facts.problem.clone());
        panic!("the scripts did not load: {why:?}");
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

    fn offer(&mut self, changes: &[Value]) {
        let cards = changes.iter().zip(1..).map(|(changes, id)| {
            let agent = if id < 3 { "claude" } else { "codex" };
            SettingsSuggestion {
                id,
                agent: agent.into(),
                keyed: agent == "claude",
                name: "Warm evening".into(),
                changes: changes.as_object().unwrap().clone(),
            }
        });
        let cards = Event::SettingsCards {
            cards: cards.collect(),
        };
        (self.vault).update(&mut self.cx, |v, cx| v.on_event(cards, cx));
        self.settle();
    }

    fn ask_remember(&mut self) {
        self.cx.update(|cx| cx.set_global(Fake::default()));
        self.change(|view, _, cx| {
            view.menu = None;
            let open = view.open.as_ref().unwrap();
            MainPassword::setup(&open.root, "first".into()).unwrap();
            let vault = &open.vault;
            vault.read(cx).remember.refresh(vault.downgrade(), cx);
        });
        self.change(|view, window, cx| view.toggle_remember(true, window, cx));
        let asks = self.view.read_with(&self.cx, |v, _| v.password.is_some());
        assert!(asks);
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

#[test]
fn configured_password_picture() {
    let mut pic = Pictures::with(
        "import {cmd,encryption} from 'rnote'; export default function*(){yield* encryption({password:cmd('op','read','path')})}",
        "light",
        (900., 640.),
    );
    pic.change(|view, window, cx| view.go_to(Page::Secret, window, cx));
    pic.take("password");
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
    wide.ask_remember();
    wide.take("remember-1100");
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

/// The About page of a package, with what it can say, and the gear in the window of the notes.
fn take_updates(theme: &'static str) {
    use crate::updates::{Now, Updates, tests as updates};
    use rnote_client::release::Channel::*;
    let mut pic = Pictures::new(theme, (1100., 620.));
    pic.cx
        .update(|cx| updates::begin(Some(updates::release(Nightly, 20)), cx));
    // The view looks at the update state from its start.
    pic.change(|_, _, cx| cx.emit(super::super::SettingsEvent::Close));
    let view = pic.w.update(&mut pic.cx, |shell, window, cx| {
        shell.toggle_settings(window, cx);
        shell.settings().unwrap().clone()
    });
    pic.view = view.unwrap();
    pic.settle();
    pic.change(|view, window, cx| view.go_to(Page::About, window, cx));
    pic.take("updates-first");
    let known = [
        ("current", Some(updates::release(Nightly, 20))),
        ("newer", Some(updates::release(Nightly, 21))),
        ("none", None),
    ];
    for (name, latest) in known {
        pic.cx.update(|cx| updates::know(latest, cx));
        pic.settle();
        pic.take(&format!("updates-{name}"));
    }
    pic.cx
        .update(|cx| updates::know(Some(updates::release(Nightly, 21)), cx));
    pic.cx.update(|cx| updates::place(None, cx));
    let why = "SHA256SUMS is not the file that was published";
    let end = pic.cx.update(|cx| cx.background_executor().now()) + Duration::from_millis(3700);
    for (name, now) in [
        ("failed", Now::Failed),
        ("by-hand", Now::Idle),
        ("getting", Now::Getting),
        ("not-updated", Now::NotUpdated(why.into())),
    ] {
        pic.cx
            .update(|cx| cx.update_global::<Updates, _>(|u, _| u.now = now));
        pic.settle();
        pic.take(&format!("updates-{name}"));
    }
    let set = |now: Now, cx: &mut gpui_kit::App| {
        cx.update_global::<Updates, _>(|u, _| {
            u.now = now;
            u.ready = Some(updates::release(Nightly, 21));
        });
    };
    pic.cx.update(|cx| set(Now::Idle, cx));
    pic.settle();
    pic.take("updates-ready");
    pic.cx.update(|cx| set(Now::Restarting(end), cx));
    pic.settle();
    pic.take("updates-restarting");
    pic.change(|_, _, cx| cx.emit(super::super::SettingsEvent::Close));
    pic.take("updates-foot-restarting");
    pic.cx.update(|cx| set(Now::Idle, cx));
    pic.settle();
    pic.take("updates-foot-ready");
    pic.cx.update(|cx| {
        cx.update_global::<Updates, _>(|u, _| {
            u.ready = None;
        })
    });
    pic.settle();
    pic.take("updates-foot-gear");
}

#[test]
fn light_updates() {
    take_updates("light");
}

#[test]
fn dark_updates() {
    take_updates("dark");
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

/// The skins to pick from, with none in use and with each one.
fn take_skins(theme: &'static str, size: (f32, f32)) {
    for (skin, call) in [
        ("none", ""),
        ("scroll", "scroll()"),
        ("xp", "xp()"),
        ("game", "game()"),
        ("piggy", "piggy({ look: \"moon\" })"),
    ] {
        let (import, call) = match call {
            "" => (String::new(), String::new()),
            _ => (
                format!("import {{ {skin} }} from \"rnote/skins\";\n"),
                format!("  yield* {call};\n"),
            ),
        };
        let config = CONFIG.replace("\n\n//", &format!("\n{import}\n//"));
        let config = config.replace("  yield* daily", &format!("{call}  yield* daily"));
        let mut p = Pictures::with(&config, theme, size);
        for _ in 0..400 {
            let drawn = p.view.read_with(&p.cx, |v, cx| v.front(cx).is_some());
            if (drawn || skin == "none")
                && p.view.read_with(&p.cx, |v, _| v.look.skins.has_pictures())
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            p.settle();
        }
        p.take(&format!("skins-{skin}-{}", size.0));
    }
}

/// The theme of an agent over a note and on the Appearance page.
fn take_offer(theme: &'static str, size: (f32, f32)) {
    let mut p = Pictures::new(theme, size);
    let width = size.0;
    let take = |p: &mut Pictures, name: &str| p.take(&format!("offer-{name}-{width}"));
    let colors = match theme {
        "dark" => ["#211c16", "#1a1611", "#ede3d2", "#d99a5b"],
        _ => ["#fbf3e4", "#f3e8d3", "#43372a", "#b8602a"],
    };
    let warm = |names: &[&str]| {
        let set = |(name, color): (&&str, &str)| (format!("theme.{theme}.{name}"), json!(color));
        let mut changes: serde_json::Map<_, _> = names.iter().zip(colors).map(set).collect();
        changes.insert("theme.textFont".into(), "Georgia".into());
        Value::Object(changes)
    };
    let good = warm(&["page", "sidebar", "text", "accent"]);
    let is_dark = theme == "dark";
    p.change(|view, window, cx| {
        view.go_to(Page::Appearance, window, cx);
        view.show_mode(is_dark, window, cx);
    });
    p.offer(std::slice::from_ref(&good));
    take(&mut p, "waits");
    p.change(|view, window, cx| view.look_at(1, window, cx));
    take(&mut p, "look");
    let more = json!({
        "theme.base": "Forest", "theme.light.accent": "#c9a27a", "theme.dark.accent": "#6b5236",
        "theme.light.muted": "#7a7a70", "theme.codeFont": "No Such Font", "theme.headingFont": "Georgia",
        "theme.textSize": 19, "theme.lineHeight": 1.7, "theme.radius": 2, "theme.mode": theme,
    });
    p.offer(&[good.clone(), more.clone()]);
    p.change(|view, window, cx| view.look_at(2, window, cx));
    take(&mut p, "many");
    p.offer(std::slice::from_ref(&good));
    p.change(|view, window, cx| view.look_at(1, window, cx));
    p.offer(&[json!({}), more]);
    take(&mut p, "newer");
    p.offer(&[]);
    p.offer(&[json!({ "theme.textSize": 99, "theme.lineHeight": 9 })]);
    take(&mut p, "wrong");

    p.vault.update(&mut p.cx, |v, _| {
        let text = "# A quiet morning\n\nCoffee, then the reading list.";
        let hash = vault::text_hash(text);
        v.notes.insert(
            "A.md".into(),
            vault::NoteBody::Text(text.into(), hash.into()),
        );
    });
    (p.w)
        .update(&mut p.cx, |shell, window, cx| {
            shell.toggle_settings(window, cx);
            let workspace = shell.workspace().unwrap().clone();
            workspace.update(cx, |w, cx| w.open_note("A.md", cx));
        })
        .unwrap();
    p.offer(&[good]);
    take(&mut p, "note");
}

const CODE: &str = r##"import { attachments, command, config, hide, theme } from "rnote";

// The settings of this vault.
export default config(function* () {
  yield* theme({
    base: "Forest",
    mode: "MODE",
    light: { accent: "#1b6ca8" },
    textSize: 18,
  });

  // Agents never see these.
  yield* hide("Private/", "Journal/health.md");

  /* A paper keeps its pictures beside it. */
  yield* attachments((note) => note.replace(/\.md$/, ""));

  yield* command("Count the runs", function* () {
    const count = 3;
    return `ran ${count} times`;
  });

});
"##;

/// The Configuration page, with each thing that it can say.
fn take_code(theme: &'static str, size: (f32, f32)) {
    let mut p = Pictures::with(&CODE.replace("MODE", theme), theme, size);
    let width = size.0;
    let take = |p: &mut Pictures, name: &str| p.take(&format!("code-{name}-{width}"));
    let go = |p: &mut Pictures, line: usize| {
        p.change(|view, window, cx| {
            view.go_to_code(ConfigScope::Vault, Some(line), window, cx);
        });
    };
    // Puts `new` in place of `old`, with the caret at its `|`, and asks for the list.
    let put = |p: &mut Pictures, old: &str, new: &str| {
        p.change(|view, window, cx| {
            view.code_editor().unwrap().update(cx, |editor, cx| {
                let at = editor.value().find(old).unwrap();
                editor.focus(window, cx);
                editor.set_selected_range(at..at + old.len(), cx);
                editor.replace(new.replace('|', ""), window, cx);
                let caret = at + new.find('|').unwrap();
                editor.set_selected_range(caret..caret, cx);
            });
        });
        p.change(|view, _, cx| view.open_list(true, cx));
    };
    p.change(|view, window, cx| view.go_to(Page::Code, window, cx));
    take(&mut p, "plain");
    go(&mut p, 13);
    take(&mut p, "line");
    put(&mut p, "\n\n});", "\n\n  yield* |\n});");
    take(&mut p, "calls");
    put(&mut p, "yield* \n", "yield* s|\n");
    take(&mut p, "under");
    p.change(|view, window, cx| view.take_new_text(window, cx));
    put(&mut p, "accent: \"#1b6ca8", "accent: \"|");
    take(&mut p, "swatches");
    put(&mut p, "accent: \"\" }", "accent: \"#1b6ca8\", | }");
    take(&mut p, "fields");
    p.change(|view, _, cx| {
        view.close_list(cx);
        view.refuse_code("config.ts has an error in line 8: expected ',', got ':'.");
    });
    take(&mut p, "error");
    p.change(|view, window, cx| view.ask_close(window, cx));
    take(&mut p, "close");
    p.change(|view, window, cx| {
        view.keep_editing(window, cx);
        view.conflict_code();
    });
    take(&mut p, "outside");
    p.change(|view, window, cx| {
        view.take_new_text(window, cx);
        view.set_scope(ConfigScope::Global, window, cx);
    });
    take(&mut p, "starter");
}

#[test]
fn light_code_wide() {
    take_code("light", (1100., 860.));
}

#[test]
fn light_code_small() {
    take_code("light", (760., 700.));
}

#[test]
fn dark_code_wide() {
    take_code("dark", (1100., 860.));
}

#[test]
fn dark_code_small() {
    take_code("dark", (760., 700.));
}

#[test]
fn light_offer_wide() {
    take_offer("light", (1100., 860.));
}

#[test]
fn light_offer_small() {
    take_offer("light", (760., 700.));
}

#[test]
fn dark_offer_wide() {
    take_offer("dark", (1100., 860.));
}

#[test]
fn dark_offer_small() {
    take_offer("dark", (760., 700.));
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

#[test]
fn light_skins_wide() {
    take_skins("light", (1100., 800.));
}

#[test]
fn light_skins_small() {
    take_skins("light", (760., 700.));
}

#[test]
fn dark_skins_wide() {
    take_skins("dark", (1100., 800.));
}

const MY_KEYS: &str = r#"import { config, keys } from "rnote";

export default config(function* () {
  yield* keys({ "new-note": "cmd-shift-j", "open-graph": ["cmd-g", "cmd-p"], "open-tasks": "cmd-k" });
});
"#;

fn take_keys(theme: &'static str, size: (f32, f32)) {
    let mut p = Pictures::with(MY_KEYS, theme, size);
    p.change(|view, window, cx| view.go_to(Page::Keyboard, window, cx));
    let take = |p: &mut Pictures, name: &str| p.take(&format!("keys-{name}-{}", size.0));
    take(&mut p, "top");
    p.change(|view, window, cx| view.press_for("open-daily-note", None, window, cx));
    take(&mut p, "asks");
    p.change(|view, window, cx| {
        view.press_for("open-daily-note", Some("cmd-shift-n"), window, cx);
    });
    take(&mut p, "taken");
    p.change(|view, window, cx| view.press_for("open-daily-note", Some("cmd-q"), window, cx));
    take(&mut p, "refused");
    p.change(|view, window, cx| {
        view.go_to(Page::Keyboard, window, cx);
        view.scroll.set_offset(point(px(0.), px(-1300.)));
        cx.notify();
    });
    take(&mut p, "view");
}

#[test]
fn light_keys() {
    take_keys("light", (1240., 860.));
    take_keys("light", (640., 600.));
}

#[test]
fn dark_keys() {
    take_keys("dark", (1240., 860.));
}
