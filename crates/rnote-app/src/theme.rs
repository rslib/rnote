//! The look of the app: the colors, sizes and fonts that the front window's vault sets, and
//! the pick between light and dark from the window appearance.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, AsyncApp, Global, Hsla, SharedString, WindowAppearance, rgb};
use rnote_client::script::theme::{
    self, COLOR_COUNT, ColorName, FontName, Ink, MOST_PLOT_COLORS, SizeName, SkinDraws, Styles,
    ThemeCall, ThemeValues, default_palette,
};
pub use rnote_client::script::theme::{Color, ListLines, Mode};
use serde_json::Value;

use crate::fonts;
use crate::frame;
use crate::style::COLUMN_BODY;

macro_rules! palette {
    ($($field:ident $name:ident),* $(,)?) => {
        /// Every color of the UI. `TABLE` of the client says what each one is for.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Palette {
            $(pub $field: Color,)*
        }

        impl Palette {
            fn new(colors: [Color; COLOR_COUNT]) -> Palette {
                Palette { $($field: colors[ColorName::$name as usize],)* }
            }

            pub fn of(&self, name: ColorName) -> Color {
                match name {
                    $(ColorName::$name => self.$field,)*
                }
            }
        }
    };
}

palette! {
    page Page, sidebar Sidebar, text Text, accent Accent,
    muted Muted, line Line, popup Popup, error Error, agent Agent,
    link Link, selection Selection, highlight Highlight,
    note Note, tip Tip, important Important, warning Warning, caution Caution,
    keyword Keyword, string String, comment Comment, number Number, r#type Type,
}

/// The sizes that a theme can set, in px. The other sizes are in `style.rs`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    /// The text of notes. Headings and the column scale with it.
    pub text_size: f32,
    /// A factor of `text_size`.
    pub line_height: f32,
    pub title_size: f32,
    /// The text column at `COLUMN_BODY` px text. `column` gives the one in use.
    pub line_width: f32,
    /// Chrome text: tabs, tree and labels.
    pub ui_size: f32,
    /// A row of the sidebar, never lower than its text.
    pub row_height: f32,
    pub radius: f32,
}

/// The UI text that the fixed sizes of the views are made for.
const DESIGN_UI: f32 = 13.0;
const DESIGN_RADIUS: f32 = 6.0;
/// The line height that GPUI gives text by default, as a factor of its size.
const LINE: f32 = std::f32::consts::GOLDEN_RATIO;

/// The height of one line of text with this size, in px.
pub fn line_of(size: f32) -> f32 {
    (size * LINE).ceil()
}

/// The smallest and the biggest text of notes that the View menu gives, in px.
const TEXT_LIMITS: (f32, f32) = (9.0, 48.0);

impl Sizes {
    fn new(values: &ThemeValues) -> Sizes {
        let ui_size = values.size(SizeName::Ui);
        Sizes {
            text_size: values.size(SizeName::Text),
            line_height: values.size(SizeName::LineHeight),
            title_size: values.size(SizeName::Title),
            line_width: values.size(SizeName::LineWidth),
            ui_size,
            row_height: values.size(SizeName::Row).max(line_of(ui_size)),
            radius: values.size(SizeName::Radius),
        }
    }

    /// Adds `by` px to the text of notes. The title keeps its share.
    fn enlarge(&mut self, by: f32) {
        let size = (self.text_size + by).clamp(TEXT_LIMITS.0, TEXT_LIMITS.1);
        self.title_size *= size / self.text_size;
        self.text_size = size;
    }

    /// The widest that the text column gets.
    pub fn column(self) -> f32 {
        self.line_width * self.text_size / COLUMN_BODY
    }

    /// `px` of a design with corners of 6 px, scaled to the corners of the theme.
    pub fn corner(self, px: f32) -> f32 {
        px * self.radius / DESIGN_RADIUS
    }

    /// `px` of a design with 13 px UI text, moved as far as the UI text is.
    pub fn ui(self, px: f32) -> f32 {
        px + self.ui_size - DESIGN_UI
    }

    /// Small chrome text: key hints, counts and times.
    pub fn small(self) -> f32 {
        self.ui(11.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fonts {
    pub text: SharedString,
    /// The titles and the headings.
    pub heading: SharedString,
    pub code: SharedString,
    pub window: SharedString,
}

impl Fonts {
    fn new(values: &ThemeValues) -> Fonts {
        let of = |name| values.font(name).map(family);
        let ui = || SharedString::new_static(fonts::UI);
        let text = of(FontName::Text).unwrap_or_else(ui);
        Fonts {
            heading: of(FontName::Heading).unwrap_or_else(|| text.clone()),
            text,
            code: of(FontName::Code).unwrap_or(SharedString::new_static(fonts::MONO)),
            window: of(FontName::Window).unwrap_or_else(ui),
        }
    }
}

/// The font that a config calls `name`.
pub fn family(name: &str) -> SharedString {
    match name {
        fonts::SYSTEM => SharedString::new_static(fonts::UI),
        name => name.to_string().into(),
    }
}

/// The colors and the sizes of a `Look`, to hand down while a view renders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Skin {
    pub is_dark: bool,
    pub palette: Palette,
    pub sizes: Sizes,
    pub plots: PlotInks,
}

/// The colors that a skin gives to plots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotInks {
    pub colors: Inks,
    pub ramp: Option<[Color; 3]>,
    /// For the boxes of a flamegraph, in place of `colors`.
    pub flames: Inks,
}

/// One color for each name. With none, rnote uses its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inks {
    colors: [Color; MOST_PLOT_COLORS],
    count: usize,
}

const NO_INKS: Inks = Inks {
    colors: [Color(0); MOST_PLOT_COLORS],
    count: 0,
};
const NO_PLOTS: PlotInks = PlotInks {
    colors: NO_INKS,
    ramp: None,
    flames: NO_INKS,
};

impl Inks {
    pub fn all(&self) -> Option<&[Color]> {
        (self.count > 0).then_some(&self.colors[..self.count])
    }
}

impl Skin {
    /// The color that a skin names.
    pub fn ink(&self, ink: Ink) -> Color {
        match ink {
            Ink::Own(color) => color,
            Ink::Theme(name) => self.palette.of(name),
            Ink::Pair(light, dark) => {
                if self.is_dark {
                    dark
                } else {
                    light
                }
            }
        }
    }
}

impl std::ops::Deref for Skin {
    type Target = Palette;

    fn deref(&self) -> &Palette {
        &self.palette
    }
}

impl Default for Skin {
    fn default() -> Self {
        Look::default().skin()
    }
}

/// The look in use, as a global.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    dark: bool,
    /// The appearance of the window, which the mode of a theme can overrule.
    pub dark_window: bool,
    pub palette: Palette,
    pub sizes: Sizes,
    pub fonts: Fonts,
    pub list_lines: ListLines,
    /// What the skin says about the parts of a window.
    pub styles: Arc<Styles>,
}

impl Global for Look {}

impl Default for Look {
    fn default() -> Self {
        Look::new(&ThemeValues::default(), false)
    }
}

impl Look {
    pub fn new(values: &ThemeValues, dark_window: bool) -> Look {
        let dark = match values.mode {
            Mode::Light => false,
            Mode::Dark => true,
            Mode::System => dark_window,
        };
        Look {
            dark,
            dark_window,
            palette: Palette::new(values.colors(dark)),
            sizes: Sizes::new(values),
            fonts: Fonts::new(values),
            list_lines: values.list_lines(),
            styles: Arc::new(values.styles().clone()),
        }
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    pub fn skin(&self) -> Skin {
        let mut skin = Skin {
            is_dark: self.dark,
            palette: self.palette,
            sizes: self.sizes,
            plots: NO_PLOTS,
        };
        let plot = &self.styles.plot;
        let inks = |from: &[Ink]| {
            let mut inks = NO_INKS;
            for (color, ink) in inks.colors.iter_mut().zip(from) {
                *color = skin.ink(*ink);
                inks.count += 1;
            }
            inks
        };
        let plots = PlotInks {
            colors: inks(&plot.colors),
            ramp: plot.ramp.map(|ramp| ramp.map(|ink| skin.ink(ink))),
            flames: inks(&plot.flames),
        };
        skin.plots = plots;
        skin
    }
}

/// The font of the windows.
pub fn window_font(cx: &App) -> SharedString {
    cx.try_global::<Look>()
        .map_or(SharedString::new_static(fonts::UI), |l| {
            l.fonts.window.clone()
        })
}

/// Which theme is on screen.
#[derive(Debug, Default, PartialEq)]
enum Front {
    /// No window said yet that it is in front.
    #[default]
    Unknown,
    /// The front window shows no vault.
    NoVault,
    Vault(PathBuf),
}

thread_local! {
    static NO_DRAWS: Arc<SkinDraws> = Arc::default();
}

/// What the scripts of each open vault set.
#[derive(Default)]
struct Themes {
    values: HashMap<PathBuf, ThemeValues>,
    front: Front,
    /// The last ticket given out, and the one of the run or the clear that each vault shows.
    last: u64,
    shown: HashMap<PathBuf, u64>,
    /// The px that Bigger Text and Smaller Text add to the text of notes in this run.
    enlarged: f32,
    /// What the skins of each vault said when they last worked, and the run that said it.
    skins: HashMap<PathBuf, (u64, Vec<ThemeCall>)>,
    /// The parts that functions of the skins of each vault draw.
    draws: HashMap<PathBuf, Arc<SkinDraws>>,
    /// The user turned the skin off in this run.
    skin_off: bool,
}

impl Global for Themes {}

impl Themes {
    /// The theme of the front window, before the View menu makes its text bigger.
    fn front_values(&self) -> Cow<'_, ThemeValues> {
        let values = match &self.front {
            Front::Vault(root) => self.values.get(root),
            Front::Unknown | Front::NoVault => None,
        };
        values.map_or_else(
            || Cow::Owned(ThemeValues::default()),
            |values| Cow::Borrowed(self.in_use(values)),
        )
    }

    /// True when functions of a skin draw parts of the front window.
    fn draws_front(&self) -> bool {
        let Front::Vault(root) = &self.front else {
            return false;
        };
        let draws = self.draws.get(root).filter(|_| !self.skin_off);
        draws.is_some_and(|draws| !draws.sources.is_empty())
    }

    fn in_use<'a>(&self, values: &'a ThemeValues) -> &'a ThemeValues {
        if self.skin_off {
            values.without_skin()
        } else {
            values
        }
    }
}

/// A number for a run of the theme that starts now. Each window of a vault runs it, and
/// the later run wins.
pub fn next_run(cx: &mut App) -> u64 {
    let themes = cx.default_global::<Themes>();
    themes.last += 1;
    themes.last
}

/// Takes the theme that `run` gave for the vault `owner`, unless a later one is there. It
/// shows while a window of that vault is in front.
pub fn set_theme(cx: &mut App, owner: PathBuf, run: u64, values: ThemeValues) {
    let themes = cx.default_global::<Themes>();
    if themes.shown.get(&owner).is_some_and(|&shown| shown > run) {
        return;
    }
    themes.shown.insert(owner.clone(), run);
    if themes.front == Front::Unknown {
        themes.front = Front::Vault(owner.clone());
    }
    let old = themes.draws.get(&owner).map(Arc::as_ref);
    let has_new = old.unwrap_or(&SkinDraws::default()) != values.draws();
    if has_new {
        let draws = Arc::new(values.draws().clone());
        themes.draws.insert(owner.clone(), draws);
    }
    themes.values.insert(owner, values);
    show(cx);
    if has_new {
        cx.refresh_windows();
    }
}

/// What functions of the skins of the vault `owner` draw, also while another one is in front.
pub fn draws_of(owner: &Path, cx: &App) -> Arc<SkinDraws> {
    let themes = cx.try_global::<Themes>().filter(|themes| !themes.skin_off);
    let draws = themes.and_then(|themes| themes.draws.get(owner));
    draws.map_or_else(|| NO_DRAWS.with(Arc::clone), Arc::clone)
}

/// Gives each skin that fails in `calls` the look that it had, and keeps this for the next run.
pub fn mend_skins(cx: &mut App, owner: &Path, run: u64, calls: Vec<ThemeCall>) -> Vec<ThemeCall> {
    let themes = cx.default_global::<Themes>();
    let last = themes.skins.get(owner);
    let mended = theme::mend_skins(&calls, last.map_or(&[], |(_, calls)| calls.as_slice()));
    let is_late = themes.shown.get(owner).is_some_and(|&shown| shown > run);
    if !is_late && last.is_none_or(|(old, _)| *old <= run) {
        themes.skins.insert(owner.into(), (run, mended.clone()));
    }
    mended
}

/// The theme that the scripts of the vault `owner` gave in `run` or later.
pub fn given_theme(cx: &App, owner: &Path, run: u64) -> Option<ThemeValues> {
    let themes = cx.try_global::<Themes>()?;
    let is_there = themes.shown.get(owner).is_some_and(|&shown| shown >= run);
    is_there.then(|| {
        let values = themes.values.get(owner);
        values.map_or_else(ThemeValues::default, |v| themes.in_use(v).clone())
    })
}

/// Forgets the theme of the vault `owner`.
pub fn clear_theme(cx: &mut App, owner: &Path) {
    let run = next_run(cx);
    let themes = cx.default_global::<Themes>();
    themes.shown.insert(owner.into(), run);
    themes.skins.remove(owner);
    let had_draws = themes.draws.remove(owner).is_some();
    if themes.values.remove(owner).is_some() {
        show(cx);
    }
    if had_draws {
        cx.refresh_windows();
    }
}

/// Shows the theme of `vault`, whose window came to the front. `None` is a window with no vault.
pub fn bring_to_front(cx: &mut App, vault: Option<PathBuf>) {
    let front = vault.map_or(Front::NoVault, Front::Vault);
    let themes = cx.default_global::<Themes>();
    if themes.front != front {
        themes.front = front;
        show(cx);
    }
}

/// True until a window came to the front.
pub fn no_front(cx: &App) -> bool {
    cx.try_global::<Themes>()
        .is_none_or(|t| t.front == Front::Unknown)
}

/// Makes the text of notes `by` px bigger until the app quits, up to `TEXT_LIMITS`.
pub fn step_text(by: f32, cx: &mut App) {
    let size = cx.default_global::<Look>().sizes.text_size;
    let themes = cx.default_global::<Themes>();
    let own = themes.front_values().size(SizeName::Text);
    themes.enlarged = (size + by).clamp(TEXT_LIMITS.0, TEXT_LIMITS.1) - own;
    show(cx);
}

/// Gives the text of notes the size of the theme again.
pub fn reset_text(cx: &mut App) {
    cx.default_global::<Themes>().enlarged = 0.0;
    show(cx);
}

/// True when the vault `owner` has a skin, also while it is off.
pub fn has_skin(cx: &App, owner: &Path) -> bool {
    let themes = cx.try_global::<Themes>();
    let values = themes.and_then(|themes| themes.values.get(owner));
    values.is_some_and(ThemeValues::has_skin)
}

pub fn is_skin_off(cx: &App) -> bool {
    cx.try_global::<Themes>().is_some_and(|t| t.skin_off)
}

/// Turns the skins off or on until the app quits.
pub fn turn_skin(off: bool, cx: &mut App) {
    cx.default_global::<Themes>().skin_off = off;
    show(cx);
    // The settings show the values of the other mode too, so they follow with the same look.
    let look = cx.default_global::<Look>().clone();
    cx.set_global(look);
    cx.refresh_windows();
}

/// Puts the theme of the front window on screen, if it is not there yet.
fn show(cx: &mut App) {
    let dark_window = dark_window(cx);
    show_in(dark_window, cx);
}

fn show_in(dark_window: bool, cx: &mut App) {
    let themes = cx.default_global::<Themes>();
    let mut look = Look::new(&themes.front_values(), dark_window);
    look.sizes.enlarge(themes.enlarged);
    if cx.try_global::<Look>() != Some(&look) {
        cx.set_global(look);
        sync_components(cx);
    }
    // A skin draws up to the corners.
    let is_round = cfg!(target_os = "linux") && !cx.global::<Themes>().draws_front();
    let radius = gpui_kit::px(if is_round { frame::CORNER } else { 0. });
    if gpui_kit::component::Theme::global(cx).window_radius != radius {
        gpui_kit::component::Theme::update(cx, |t| t.window_radius = radius);
        cx.refresh_windows();
    }
}

fn dark_window(cx: &App) -> bool {
    cx.try_global::<Look>().is_some_and(|l| l.dark_window)
}

/// The mode of the window and the default colors in it, as the function of `theme` reads them.
pub fn theme_input(cx: &App) -> (&'static str, Value) {
    let dark = dark_window(cx);
    let mode = if dark { "dark" } else { "light" };
    (mode, default_palette(dark))
}

/// Leaves out the fonts that this device does not have, and says so.
pub async fn check_fonts(values: &mut ThemeValues, cx: &AsyncApp) -> Vec<String> {
    if !values.has_fonts() {
        return Vec::new();
    }
    let names = fonts::list(cx).await;
    values.drop_missing_fonts(&|name| names.has(name))
}

fn is_dark(a: WindowAppearance) -> bool {
    matches!(a, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// Sets the theme global before the first window exists.
pub fn install(cx: &mut App) {
    show_in(is_dark(cx.window_appearance()), cx);
}

/// The window appearance changed; "follow the system" picks the other palette.
pub fn window_appearance_changed(appearance: WindowAppearance, cx: &mut App) {
    show_in(is_dark(appearance), cx);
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
    let look = cx.global::<Look>().clone();
    let p = look.palette;
    let mode = if look.dark {
        gpui_kit::component::ThemeMode::Dark
    } else {
        gpui_kit::component::ThemeMode::Light
    };
    // A new mode loads its own colors over those of the same update, so it goes first.
    gpui_kit::component::Theme::update(cx, |t| t.mode = mode);
    gpui_kit::component::Theme::update(cx, |t| {
        t.background = fill(p.page);
        t.foreground = fill(p.text);
        t.border = fill(p.line);
        t.font_family = look.fonts.window.clone();
        t.font_size = gpui_kit::px(look.sizes.ui_size);
        t.radius = gpui_kit::px(look.sizes.radius);
        t.input = fill(p.line);
        t.popover = fill(p.popup);
        t.popover_foreground = fill(p.text);
        t.muted = fill(p.popup);
        t.muted_foreground = fill(p.muted);
        t.accent = tint(p.text, 0.07);
        t.accent_foreground = fill(p.text);
        t.caret = fill(p.accent);
        t.selection = fill(p.selection);
        t.ring = tint(p.text, 0.0);
        t.list_hover = tint(p.text, 0.07);
        t.list_active = tint(p.text, 0.07);
        let code = &mut std::sync::Arc::make_mut(&mut t.highlight_theme).style;
        code.editor_gutter_background = Some(fill(p.page));
        code.editor_active_line = None;
    });
    cx.refresh_windows();
}

/// Opens `path` in the system's text editor.
#[cfg(not(test))]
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
    use gpui_kit::TestAppContext;
    use serde_json::json;

    use super::*;

    fn values(values: Value) -> ThemeValues {
        let call = ThemeCall {
            at: "config.ts:1".into(),
            global: false,
            values,
            problem: None,
            skin: None,
            part: None,
            draw: None,
        };
        let (values, problems) = ThemeValues::read(&[call]);
        assert!(problems.is_empty(), "{problems:?}");
        values
    }

    #[test]
    fn the_mode_wins_over_the_window() {
        let dark = |mode: &str, window| Look::new(&values(json!({ "mode": mode })), window).dark;
        assert!(dark("dark", false) && !dark("light", true));
        assert!(dark("system", true) && !dark("system", false));
        assert_ne!(
            Look::new(&ThemeValues::default(), true).palette,
            Look::default().palette
        );
    }

    #[test]
    fn the_heading_font_follows_the_text_font() {
        let fonts = |v| Look::new(&values(v), false).fonts;
        let f = fonts(json!({ "textFont": "Georgia", "windowFont": "System" }));
        assert_eq!((f.text, f.heading), ("Georgia".into(), "Georgia".into()));
        assert_eq!((f.window, f.code), (fonts::UI.into(), fonts::MONO.into()));
        let f = fonts(json!({ "headingFont": "Georgia" }));
        assert_eq!((f.text, f.heading), (fonts::UI.into(), "Georgia".into()));
    }

    #[test]
    fn small_text_keeps_its_distance_and_a_row_holds_its_text() {
        let sizes = |v| Look::new(&values(v), false).sizes;
        let s = sizes(json!({}));
        assert_eq!((s.ui_size, s.small(), s.row_height), (13.0, 11.0, 28.0));
        assert_eq!(s.corner(10.0), 10.0);
        assert_eq!(sizes(json!({ "radius": 0 })).corner(10.0), 0.0);
        for (ui, row, small, got) in [
            (12, 24, 10.0, 24.0),
            (16, 24, 14.0, 26.0),
            (16, 36, 14.0, 36.0),
        ] {
            let s = sizes(json!({ "uiSize": ui, "rowHeight": row }));
            assert_eq!((s.small(), s.row_height), (small, got), "{ui} {row}");
            assert!(s.row_height >= s.ui_size * LINE);
        }
    }

    #[gpui_kit::test]
    fn the_menus_keep_our_colors_when_the_mode_changes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            for dark in [false, true, false] {
                show_in(dark, cx);
                let p = cx.global::<Look>().palette;
                let t = cx.global::<gpui_kit::component::Theme>();
                assert_eq!(t.mode.is_dark(), dark);
                assert_eq!((t.popover, t.caret), (fill(p.popup), fill(p.accent)));
            }
        });
    }

    #[gpui_kit::test]
    fn the_app_has_the_theme_of_the_front_vault(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            let page = |cx: &App| cx.global::<Look>().palette.page.0;
            let set = |cx: &mut App, root: &str, page: &str| {
                let run = next_run(cx);
                set_theme(
                    cx,
                    root.into(),
                    run,
                    values(json!({ "light": { "page": page } })),
                );
            };
            set(cx, "/a", "#111111");
            assert_eq!(page(cx), 0x111111, "no window is in front yet");
            set(cx, "/b", "#222222");
            assert_eq!(page(cx), 0x111111);
            bring_to_front(cx, Some("/b".into()));
            assert_eq!(page(cx), 0x222222);
            bring_to_front(cx, Some("/plain".into()));
            assert_eq!(page(cx), 0xFFFFFF);
            bring_to_front(cx, Some("/a".into()));
            clear_theme(cx, Path::new("/b"));
            assert_eq!(page(cx), 0x111111);
            clear_theme(cx, Path::new("/a"));
            assert_eq!(page(cx), 0xFFFFFF);
            bring_to_front(cx, None);
            set(cx, "/a", "#111111");
            assert_eq!(page(cx), 0xFFFFFF, "the front window has no vault");
            bring_to_front(cx, Some("/a".into()));
            let slow = next_run(cx);
            set(cx, "/a", "#222222");
            let old = || values(json!({ "light": { "page": "#333333" } }));
            set_theme(cx, "/a".into(), slow, old());
            assert_eq!(page(cx), 0x222222, "a slow run of another window is old");
            let slow = next_run(cx);
            clear_theme(cx, Path::new("/a"));
            set_theme(cx, "/a".into(), slow, old());
            assert_eq!(page(cx), 0xFFFFFF, "a slow run does not undo a clear");
        });
    }

    #[gpui_kit::test]
    fn each_vault_keeps_the_functions_of_its_own_skins(cx: &mut TestAppContext) {
        let call: ThemeCall = serde_json::from_value(json!({
            "at": "skin.ts:1", "global": false, "values": {}, "skin": "Own", "part": "window",
            "draw": { "module": "0/skin.ts", "name": "Own", "options": {} },
        }))
        .unwrap();
        let (drawn, _) = ThemeValues::read(&[call]);
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            let has = |owner: &str, cx: &App| draws_of(Path::new(owner), cx).has("window");
            let run = next_run(cx);
            set_theme(cx, "/a".into(), run, drawn);
            assert!(has("/a", cx) && !has("/b", cx));
            bring_to_front(cx, Some("/b".into()));
            assert!(has("/a", cx) && !has("/b", cx));
            turn_skin(true, cx);
            assert!(!has("/a", cx));
            turn_skin(false, cx);
            clear_theme(cx, Path::new("/a"));
            assert!(!has("/a", cx));
        });
    }

    #[gpui_kit::test]
    fn a_step_of_the_text_shows_after_a_change_of_vault(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            let size = |cx: &App| cx.global::<Look>().sizes.text_size;
            let own = size(cx);
            let run = next_run(cx);
            let big = values(json!({ "textSize": 22 }));
            set_theme(cx, "/a".into(), run, big);
            for _ in 0..20 {
                step_text(-1.0, cx);
            }
            assert_eq!(size(cx), TEXT_LIMITS.0);
            bring_to_front(cx, Some("/plain".into()));
            assert_eq!(size(cx), TEXT_LIMITS.0);
            step_text(1.0, cx);
            assert_eq!(size(cx), TEXT_LIMITS.0 + 1.0);
            reset_text(cx);
            assert_eq!(size(cx), own);
        });
    }
}
