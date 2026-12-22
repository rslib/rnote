//! Colors: a light and a dark palette, a user TOML file that overrides any color, and
//! the pick between light and dark from the window appearance.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, Global, Hsla, WindowAppearance, rgb};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::state::data_dir;

/// An opaque color, `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub u32);

impl Color {
    /// Parses `#RRGGBB` (the `#` is optional).
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.strip_prefix('#').unwrap_or(s);
        if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(h, 16).ok().map(Color)
    }

    pub fn hex(self) -> String {
        format!("#{:06X}", self.0)
    }
}

/// Which palette the window uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Follow the window appearance.
    #[default]
    System,
    Light,
    Dark,
}

/// The one ink of each mode: text and lines are this ink at a strength over the ground.
const LIGHT_INK: u32 = 0x0A0B0D;
const DARK_INK: u32 = 0xFFFFFF;

/// `ink` at `pct` percent over `ground`, as an opaque color.
const fn over(ink: u32, ground: u32, pct: i32) -> Color {
    Color(
        (chan(ink, ground, pct, 16) << 16)
            | (chan(ink, ground, pct, 8) << 8)
            | chan(ink, ground, pct, 0),
    )
}

/// One channel of `over`, rounded.
const fn chan(ink: u32, ground: u32, pct: i32, shift: u32) -> u32 {
    let i = ((ink >> shift) & 0xFF) as i32;
    let g = ((ground >> shift) & 0xFF) as i32;
    (g * 100 + (i - g) * pct + 50).div_euclid(100) as u32
}

macro_rules! palette {
    ($($field:ident: $doc:literal),* $(,)?) => {
        /// Every color of the UI.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Palette {
            $(#[doc = $doc] pub $field: Color,)*
        }

        /// A palette as it is in the theme file: each color is optional.
        #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default)]
        struct PaletteFile {
            $($field: Option<String>,)*
        }

        impl Palette {
            fn apply(&mut self, f: &PaletteFile) {
                $(if let Some(c) = f.$field.as_deref().and_then(Color::parse) {
                    self.$field = c;
                })*
            }

            fn to_file(self) -> PaletteFile {
                PaletteFile { $($field: Some(self.$field.hex()),)* }
            }
        }
    };
}

palette! {
    paper: "The page: the note and its tab strip.",
    side: "The sidebar ground.",
    ink: "Text, links and the main button.",
    muted: "Secondary text, folder paths, counts and Markdown marks.",
    hairline: "Lines under the title bar, the tab rows and between panes.",
    hair_side: "The line between Recent rows.",
    desk: "Behind popups and banners.",
    rule: "The caret, the mark and errors.",
    link_line: "The underline of a link, as ink at 35% (45% dark) over paper.",
    agent: "The ink of the first agent: its badge and its change bars.",
    callout: "Callout labels.",
    highlighter: "Search matches and PDF highlights.",
}

impl Palette {
    /// The light palette, the default.
    pub const LIGHT: Palette = Palette::of(LIGHT_INK, 0xFFFFFF, 0xF5F5F6, false);
    /// The dark palette.
    pub const DARK: Palette = Palette::of(DARK_INK, 0x1E1E20, 0x171718, true);

    /// A palette from one ink over the page and sidebar grounds: text at 85
    /// percent, secondary text at 55 and lines at 8 to 9.
    const fn of(base: u32, paper: u32, side: u32, dark: bool) -> Palette {
        let ink = over(base, paper, 85);
        Palette {
            paper: Color(paper),
            side: Color(side),
            ink,
            muted: over(base, paper, 55),
            hairline: over(base, paper, 9),
            hair_side: over(base, paper, 8),
            desk: if dark {
                over(base, paper, 6)
            } else {
                over(base, paper, 3)
            },
            rule: Color(if dark { 0xF0716B } else { 0xD64545 }),
            link_line: over(ink.0, paper, if dark { 45 } else { 35 }),
            agent: Color(if dark { 0xA98BF0 } else { 0x6943C9 }),
            callout: Color(if dark { 0x8FB0F0 } else { 0x2F5BB7 }),
            highlighter: Color(if dark { 0x5C521F } else { 0xFBEFB0 }),
        }
    }
}

/// The theme file: the mode and both palettes with the user's changes applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeConfig {
    pub mode: Mode,
    pub light: Palette,
    pub dark: Palette,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct ThemeFile {
    mode: Mode,
    light: PaletteFile,
    dark: PaletteFile,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        ThemeConfig {
            mode: Mode::System,
            light: Palette::LIGHT,
            dark: Palette::DARK,
        }
    }
}

impl ThemeConfig {
    /// Reads theme file text. A color that does not parse keeps its default; text
    /// that is not TOML is an error, so the caller keeps the theme it has.
    pub fn from_toml(text: &str) -> Result<ThemeConfig, String> {
        let f: ThemeFile = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut t = ThemeConfig {
            mode: f.mode,
            ..ThemeConfig::default()
        };
        t.light.apply(&f.light);
        t.dark.apply(&f.dark);
        Ok(t)
    }

    /// The file text with every current value, for the user to edit.
    pub fn to_toml(self) -> String {
        let f = ThemeFile {
            mode: self.mode,
            light: self.light.to_file(),
            dark: self.dark.to_file(),
        };
        toml::to_string_pretty(&f).unwrap_or_default()
    }

    /// Whether the dark palette is in use; `dark_window` is the window appearance.
    pub fn is_dark(&self, dark_window: bool) -> bool {
        match self.mode {
            Mode::Light => false,
            Mode::Dark => true,
            Mode::System => dark_window,
        }
    }

    pub fn palette(&self, dark_window: bool) -> Palette {
        if self.is_dark(dark_window) {
            self.dark
        } else {
            self.light
        }
    }
}

/// The theme in use, as a global: the file's config and the palette it picked.
pub struct Look {
    pub config: ThemeConfig,
    pub dark_window: bool,
    pub palette: Palette,
}

impl Global for Look {}

impl Look {
    pub fn is_dark(&self) -> bool {
        self.config.is_dark(self.dark_window)
    }

    /// Lays `patch` over the theme file's palette: `#RRGGBB` colors by field name and
    /// `mode`. Unknown keys and bad values change nothing.
    pub fn apply_ext_patch(&mut self, patch: &Map<String, Value>) {
        if let Some(mode) = patch.get("mode").and_then(|v| Mode::deserialize(v).ok()) {
            self.config.mode = mode;
        }
        self.palette = self.config.palette(self.dark_window);
        let colors = patch.iter().filter(|(_, v)| v.is_string());
        let colors = Value::Object(colors.map(|(k, v)| (k.clone(), v.clone())).collect());
        if let Ok(file) = serde_json::from_value::<PaletteFile>(colors) {
            self.palette.apply(&file);
        }
    }

    /// The theme file's palette again. A patched `mode` is the caller's to restore.
    pub fn clear_ext_patch(&mut self) {
        self.palette = self.config.palette(self.dark_window);
    }
}

/// The patch in use and the theme file's mode, which the patch may override.
struct ExtTheme {
    patch: Map<String, Value>,
    user_mode: Mode,
    /// The vault whose patch is on.
    owner: PathBuf,
}

impl Global for ExtTheme {}

fn user_config(cx: &App) -> ThemeConfig {
    let mut config = cx.global::<Look>().config;
    if let Some(ext) = cx.try_global::<ExtTheme>() {
        config.mode = ext.user_mode;
    }
    config
}

/// Puts the extension theme `patch` of the vault `owner` on screen.
pub fn set_ext_patch(cx: &mut App, owner: PathBuf, patch: Map<String, Value>) {
    let config = user_config(cx);
    let look = cx.global_mut::<Look>();
    look.config = config;
    look.apply_ext_patch(&patch);
    cx.set_global(ExtTheme {
        patch,
        user_mode: config.mode,
        owner,
    });
    sync_components(cx);
}

/// Removes the patch on screen when it is the one of the vault `owner`.
pub fn clear_ext_patch_for(cx: &mut App, owner: &Path) {
    if cx.try_global::<ExtTheme>().is_none_or(|e| e.owner != owner) {
        return;
    }
    let config = user_config(cx);
    let look = cx.global_mut::<Look>();
    look.config = config;
    look.clear_ext_patch();
    cx.remove_global::<ExtTheme>();
    sync_components(cx);
}

/// The mode and palette of the theme file, as `app.theme` reads them.
pub fn ext_theme_input(cx: &App) -> (&'static str, Value) {
    let config = user_config(cx);
    let dark_window = cx.global::<Look>().dark_window;
    let mode = if config.is_dark(dark_window) {
        "dark"
    } else {
        "light"
    };
    let palette = serde_json::to_value(config.palette(dark_window).to_file()).unwrap_or_default();
    (mode, palette)
}

fn reapply_ext_patch(cx: &mut App) {
    if let Some(patch) = cx.try_global::<ExtTheme>().map(|e| e.patch.clone()) {
        cx.global_mut::<Look>().apply_ext_patch(&patch);
    }
}

/// What a start with no vault folder named opens: the key `startup` of the theme file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Startup {
    /// `"restore"`: every window of the last session.
    #[default]
    Restore,
    /// `"last_note"`: one window on the newest vault with its last note.
    LastNote,
}

/// The `startup` key of theme file text. A missing or unknown value is `Restore`, and
/// it never fails the colors, which read on their own.
pub fn startup_from(text: &str) -> Startup {
    let table: toml::Table = toml::from_str(text).unwrap_or_default();
    match table.get("startup").and_then(|v| v.as_str()) {
        Some("last_note") => Startup::LastNote,
        _ => Startup::Restore,
    }
}

/// The startup setting of the theme file in the data folder.
pub fn startup() -> Startup {
    std::fs::read_to_string(file_path()).map_or(Startup::Restore, |t| startup_from(&t))
}

/// The theme file in the data folder.
pub fn file_path() -> PathBuf {
    data_dir().join("theme.toml")
}

/// The theme file at `path`: the defaults when there is none, an error when it cannot be read.
fn read_config_at(path: &Path) -> Result<ThemeConfig, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => ThemeConfig::from_toml(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ThemeConfig::default()),
        Err(e) => Err(e.to_string()),
    }
}

/// Writes the file with `config` if it is missing; a file that is there stays as it is.
fn ensure_file(path: &Path, config: &ThemeConfig) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, config.to_toml())
}

fn is_dark(a: WindowAppearance) -> bool {
    matches!(a, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// Sets the theme global before the first window exists.
pub fn install(cx: &mut App) {
    let config = read_config_at(&file_path()).unwrap_or_else(|e| {
        eprintln!("rnote: theme file: {e}");
        ThemeConfig::default()
    });
    let dark_window = is_dark(cx.window_appearance());
    cx.set_global(Look {
        palette: config.palette(dark_window),
        config,
        dark_window,
    });
    sync_components(cx);
}

/// The window appearance changed; "follow the system" picks the other palette.
pub fn window_appearance_changed(appearance: WindowAppearance, cx: &mut App) {
    let dark_window = is_dark(appearance);
    let look = cx.global_mut::<Look>();
    if look.dark_window != dark_window {
        look.dark_window = dark_window;
        look.palette = look.config.palette(dark_window);
        reapply_ext_patch(cx);
        sync_components(cx);
    }
}

fn reload(cx: &mut App) {
    // A half-saved file keeps the theme on screen until the next save.
    let config = match read_config_at(&file_path()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rnote: theme file: {e}");
            return;
        }
    };
    let look = cx.global_mut::<Look>();
    look.palette = config.palette(look.dark_window);
    look.config = config;
    if cx.has_global::<ExtTheme>() {
        cx.global_mut::<ExtTheme>().user_mode = config.mode;
        reapply_ext_patch(cx);
    }
    sync_components(cx);
}

/// The color as GPUI draws it.
pub fn fill(c: Color) -> Hsla {
    rgb(c.0).into()
}

/// The color at strength `a` (0 to 1) over what is under it.
pub fn tint(c: Color, a: f32) -> Hsla {
    let mut h = fill(c);
    h.a = a;
    h
}

/// Paints the widgets of gpui-component (input, menus) with this palette.
fn sync_components(cx: &mut App) {
    let (p, dark) = {
        let look = cx.global::<Look>();
        (look.palette, look.is_dark())
    };
    gpui_kit::component::Theme::update(cx, |t| {
        t.mode = if dark {
            gpui_kit::component::ThemeMode::Dark
        } else {
            gpui_kit::component::ThemeMode::Light
        };
        t.background = fill(p.paper);
        t.foreground = fill(p.ink);
        t.border = fill(p.hairline);
        t.font_family = crate::fonts::UI.into();
        t.font_size = gpui_kit::px(crate::style::UI_PX);
        t.input = fill(p.hairline);
        t.popover = fill(p.desk);
        t.popover_foreground = fill(p.ink);
        t.muted = fill(p.desk);
        t.muted_foreground = fill(p.muted);
        t.accent = tint(p.ink, 0.07);
        t.accent_foreground = fill(p.ink);
        t.caret = fill(p.rule);
        t.selection = tint(p.rule, 0.25);
        t.ring = tint(p.ink, 0.0);
        t.list_hover = tint(p.ink, 0.07);
        t.list_active = tint(p.ink, 0.07);
    });
    cx.refresh_windows();
}

/// Starts watching the theme file; a save reloads the colors.
pub fn watch(cx: &mut App) {
    use notify::{RecursiveMode, Watcher};
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let name = file_path().file_name().map(|n| n.to_owned());
    let watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
        if let Ok(ev) = ev
            && ev.paths.iter().any(|p| p.file_name() == name.as_deref())
        {
            let _ = tx.send(());
        }
    })
    .and_then(|mut w| w.watch(&dir, RecursiveMode::NonRecursive).map(|()| w));
    let watcher = match watcher {
        Ok(w) => w,
        Err(e) => {
            eprintln!("rnote: cannot watch the theme file: {e}");
            return;
        }
    };
    cx.spawn(async move |cx| {
        // The watcher stops when it drops, so this task owns it.
        let _watcher = watcher;
        while rx.recv().await.is_some() {
            // An editor saves in several steps; wait for them to settle.
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            while rx.try_recv().is_ok() {}
            cx.update(reload);
        }
    })
    .detach();
}

/// Writes the theme file with the current values if it is missing, then opens it in the system editor.
pub fn open_in_editor(cx: &mut App) {
    let path = file_path();
    if let Err(e) = ensure_file(&path, &user_config(cx)) {
        eprintln!("rnote: cannot write {}: {e}", path.display());
        return;
    }
    open_path_in_editor(&path);
}

/// Opens `path` in the system's text editor.
pub fn open_path_in_editor(path: &Path) {
    let (cmd, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &["-t"])
    } else {
        ("xdg-open", &[])
    };
    if let Err(e) = std::process::Command::new(cmd).args(args).arg(path).spawn() {
        eprintln!("rnote: cannot open {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_file_writes_current_values_once() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("sub/theme.toml");
        let mut t = ThemeConfig::default();
        t.dark.rule = Color(0x112233);
        ensure_file(&f, &t).unwrap();
        assert_eq!(
            ThemeConfig::from_toml(&std::fs::read_to_string(&f).unwrap()).unwrap(),
            t
        );
        std::fs::write(&f, "mode = \"dark\"\n").unwrap();
        ensure_file(&f, &t).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "mode = \"dark\"\n");
    }

    #[test]
    fn a_missing_file_is_the_defaults_and_a_broken_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("theme.toml");
        assert_eq!(read_config_at(&f).unwrap(), ThemeConfig::default());
        std::fs::write(&f, "[light").unwrap();
        assert!(read_config_at(&f).is_err());
    }

    #[test]
    fn startup_reads_its_key_alone_and_defaults_to_restore() {
        assert_eq!(startup_from(""), Startup::Restore);
        assert_eq!(startup_from("startup = \"last_note\"\n"), Startup::LastNote);
        assert_eq!(startup_from("startup = \"restore\"\n"), Startup::Restore);
        assert_eq!(startup_from("startup = \"typo\"\n"), Startup::Restore);
        assert_eq!(startup_from("startup = 3\n"), Startup::Restore);
        let text = "startup = \"last_note\"\n[light]\npaper = \"#E8E9EC\"\n";
        assert_eq!(startup_from(text), Startup::LastNote);
        let colors = ThemeConfig::from_toml(text).unwrap();
        assert_eq!(
            colors.light.paper,
            Color(0xE8E9EC),
            "the key leaves the colors as they are"
        );
    }

    #[test]
    fn colors_parse_and_print() {
        assert_eq!(Color::parse("#D64545"), Some(Color(0xD64545)));
        assert_eq!(Color::parse("d64545"), Some(Color(0xD64545)));
        assert_eq!(Color::parse(" #fff "), None);
        assert_eq!(Color::parse("#12345"), None);
        assert_eq!(Color::parse("#GG0000"), None);
        assert_eq!(Color::parse(""), None);
        assert_eq!(Color(0x00AB12).hex(), "#00AB12");
    }

    #[test]
    fn built_in_colors_match_the_brief() {
        let (l, d) = (Palette::LIGHT, Palette::DARK);
        assert_eq!((l.paper, l.side), (Color(0xFFFFFF), Color(0xF5F5F6)));
        assert_eq!((d.paper, d.side), (Color(0x1E1E20), Color(0x171718)));
        assert_eq!((l.rule, d.rule), (Color(0xD64545), Color(0xF0716B)));
        assert_eq!(l.highlighter, Color(0xFBEFB0));
        assert_eq!((l.callout, d.callout), (Color(0x2F5BB7), Color(0x8FB0F0)));
        assert_eq!((l.agent, d.agent), (Color(0x6943C9), Color(0xA98BF0)));
    }

    /// Text at 85 percent, secondary text at 55 and lines at 9, of one ink.
    #[test]
    fn text_and_lines_are_one_ink() {
        assert_eq!(over(0x000000, 0xFFFFFF, 85), Color(0x262626));
        assert_eq!(over(0xFFFFFF, 0x000000, 55), Color(0x8C8C8C));
        assert_eq!(over(0x102030, 0x102030, 37), Color(0x102030));
        let l = Palette::LIGHT;
        assert_eq!(l.ink, over(LIGHT_INK, 0xFFFFFF, 85));
        assert_eq!(l.muted, over(LIGHT_INK, 0xFFFFFF, 55));
        assert_eq!(l.hairline, over(LIGHT_INK, 0xFFFFFF, 9));
        let d = Palette::DARK;
        assert_eq!(d.ink, over(DARK_INK, 0x1E1E20, 85));
    }

    /// The looks were removed; a file from that time still reads, and its look is ignored.
    #[test]
    fn an_old_file_with_a_look_reads_as_the_defaults() {
        let t = ThemeConfig::from_toml("look = \"desk\"\n[light]\nback = \"#E8E9EC\"\n").unwrap();
        assert_eq!(t, ThemeConfig::default());
    }

    /// `rgba(26,28,31,.35)` and `rgba(232,230,227,.45)` from the mockup, laid over paper.
    #[test]
    fn link_line_is_ink_over_paper() {
        let over = |ink: u32, paper: u32, a: f32| {
            let ch = |s: u32| {
                let (i, p) = (((ink >> s) & 0xFF) as f32, ((paper >> s) & 0xFF) as f32);
                ((p + (i - p) * a).round() as u32) << s
            };
            Color(ch(16) | ch(8) | ch(0))
        };
        let (l, d) = (Palette::LIGHT, Palette::DARK);
        assert_eq!(l.link_line, over(l.ink.0, l.paper.0, 0.35));
        assert_eq!(d.link_line, over(d.ink.0, d.paper.0, 0.45));
    }

    #[test]
    fn an_empty_file_is_the_defaults() {
        assert_eq!(ThemeConfig::from_toml("").unwrap(), ThemeConfig::default());
    }

    #[test]
    fn the_file_overrides_single_colors() {
        let t = ThemeConfig::from_toml(
            "mode = \"dark\"\n[light]\npaper = \"#FAF7F0\"\n[dark]\nrule = \"#00FF00\"\n",
        )
        .unwrap();
        assert_eq!(t.mode, Mode::Dark);
        assert_eq!(t.light.paper, Color(0xFAF7F0));
        assert_eq!(t.light.ink, Palette::LIGHT.ink);
        assert_eq!(t.dark.rule, Color(0x00FF00));
        assert_eq!(
            t.palette(false),
            t.dark,
            "an explicit mode ignores the window"
        );
    }

    #[test]
    fn a_bad_color_keeps_the_default_and_bad_toml_is_an_error() {
        let t = ThemeConfig::from_toml("[light]\nink = \"nope\"\npaper = 5\n");
        assert!(t.is_err(), "a wrong type is an error");
        let t = ThemeConfig::from_toml("[light]\nink = \"nope\"\n").unwrap();
        assert_eq!(t.light.ink, Palette::LIGHT.ink);
        assert!(ThemeConfig::from_toml("[light\n").is_err());
    }

    #[test]
    fn the_written_file_reads_back_the_same() {
        let mut t = ThemeConfig::default();
        t.light.paper = Color(0xFAF7F0);
        t.mode = Mode::Light;
        let text = t.to_toml();
        assert!(text.contains("#FAF7F0"));
        assert_eq!(ThemeConfig::from_toml(&text).unwrap(), t);
    }

    #[test]
    fn an_extension_patch_sets_good_colors_and_mode_and_clears() {
        let mut look = Look {
            config: ThemeConfig::default(),
            dark_window: false,
            palette: Palette::LIGHT,
        };
        let patch = serde_json::json!({
            "mode": "dark", "paper": "#102030", "ink": "nope", "muted": 7, "unknown": "#000000"
        });
        look.apply_ext_patch(patch.as_object().unwrap());
        let want = Palette {
            paper: Color(0x102030),
            ..Palette::DARK
        };
        assert_eq!((look.palette, look.is_dark()), (want, true));
        look.config.mode = Mode::System;
        look.clear_ext_patch();
        assert_eq!(look.palette, Palette::LIGHT);
    }

    #[test]
    fn system_mode_follows_the_window() {
        let t = ThemeConfig::default();
        assert_eq!(t.palette(false), Palette::LIGHT);
        assert_eq!(t.palette(true), Palette::DARK);
    }
}
