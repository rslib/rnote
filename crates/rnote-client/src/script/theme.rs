//! What `theme()` in a config can set: the names with their limits and defaults, the
//! built-in themes and the check of the raw values.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ConfigScope;

mod in_use;
mod node;
mod parts;
mod style;
mod suggest;
mod words;
pub use in_use::*;
pub use node::*;
pub use parts::*;
pub use style::*;
pub use suggest::*;
pub use words::*;

/// The code font of the system.
#[cfg(target_os = "macos")]
pub const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
pub const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const MONO: &str = "DejaVu Sans Mono";
/// The name that stands for the font of the system.
pub const SYSTEM: &str = "System";
/// The heading font while the config names none.
pub const SAME: &str = "Same as text";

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
        format!("#{:06x}", self.0)
    }

    /// This color at `pct` percent over `ground`, as an opaque color.
    pub fn over(self, ground: Color, pct: u8) -> Color {
        let channel = |shift: u32| {
            let of = |c: Color| f64::from((c.0 >> shift) & 0xFF);
            let mixed = of(ground) + (of(self) - of(ground)) * f64::from(pct) / 100.0;
            (mixed.round() as u32) << shift
        };
        Color(channel(16) | channel(8) | channel(0))
    }
}

/// Which colors the app uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Follow the window appearance.
    #[default]
    System,
    Light,
    Dark,
}

const MODES: [(&str, Mode); 3] = [
    ("system", Mode::System),
    ("light", Mode::Light),
    ("dark", Mode::Dark),
];

/// When the lines that join the items of a list show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListLines {
    #[default]
    Soft,
    /// Only the one around the pointer.
    Hover,
    None,
}

/// The values of `listLines`, with their names in the settings.
pub const LIST_LINES: [(&str, &str, ListLines); 3] = [
    ("soft", "Soft", ListLines::Soft),
    ("hover", "Under the mouse", ListLines::Hover),
    ("none", "None", ListLines::None),
];

/// The names of the colors, in the order of `TABLE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorName {
    Page,
    Sidebar,
    Text,
    Accent,
    Muted,
    Line,
    Popup,
    Error,
    Agent,
    Link,
    Selection,
    Highlight,
    Note,
    Tip,
    Important,
    Warning,
    Caution,
    Keyword,
    String,
    Comment,
    Number,
    Type,
}

pub const COLOR_COUNT: usize = ColorName::Type as usize + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontName {
    Text,
    Heading,
    Code,
    Window,
}

pub const FONT_COUNT: usize = FontName::Window as usize + 1;
const LONGEST_FONT: usize = 200;

impl FontName {
    /// The name that stands for no font in the config.
    pub fn default_name(self) -> &'static str {
        match self {
            Self::Heading => SAME,
            Self::Code => MONO,
            Self::Text | Self::Window => SYSTEM,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeName {
    Text,
    LineHeight,
    Title,
    LineWidth,
    Ui,
    Row,
    Radius,
}

/// The `lineWidth` with no end. In numbers it is infinite.
pub const FULL: &str = "full";

pub const SIZE_COUNT: usize = SizeName::Radius as usize + 1;

/// The colors that each built-in theme has of its own.
pub const MAIN: [ColorName; 3] = [ColorName::Page, ColorName::Text, ColorName::Accent];

/// A built-in theme. Each mode has the `MAIN` colors.
#[derive(Debug, PartialEq)]
pub struct Base {
    pub name: &'static str,
    light: [u32; MAIN.len()],
    dark: [u32; MAIN.len()],
}

impl Base {
    /// The page, the text and the accent.
    pub fn main(&self, dark: bool) -> [Color; MAIN.len()] {
        if dark { self.dark } else { self.light }.map(Color)
    }
}

/// The built-in themes. The first is the default.
pub static BASES: [Base; 5] = [
    Base {
        name: "rnote",
        light: [0xFFFFFF, 0x2F3031, 0xD64545],
        dark: [0x1E1E20, 0xDDDDDD, 0xF0716B],
    },
    Base {
        name: "Paper",
        light: [0xFBF7EE, 0x3B3226, 0xA8502A],
        dark: [0x231F1A, 0xE2D8C8, 0xE08A5C],
    },
    Base {
        name: "Forest",
        light: [0xFAFCF9, 0x24332A, 0x2F7D4F],
        dark: [0x18201B, 0xD5E0D8, 0x74C493],
    },
    Base {
        name: "Ocean",
        light: [0xFAFCFE, 0x1F2F3D, 0x1B6CA8],
        dark: [0x16202A, 0xD3DEE8, 0x6FB6EA],
    },
    Base {
        name: "High contrast",
        light: [0xFFFFFF, 0x000000, 0xB00020],
        dark: [0x000000, 0xFFFFFF, 0xFF8A80],
    },
];

/// What a color is until the config sets it. In a pair the first is for light and the second for dark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColorDefault {
    /// The color of the built-in theme at this place of `MAIN`.
    Main(usize),
    /// The page.
    Page,
    /// Another color at these percents over the page.
    Mix(ColorName, [u8; 2]),
    /// A fixed color at these percents over the page.
    Tint([u32; 2], [u8; 2]),
    Fixed([u32; 2]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FontDefault {
    /// The font of the system.
    System,
    /// The font of the text.
    Text,
    /// The code font of the system.
    Code,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Mode,
    Base,
    /// `light` and `dark`: an object of colors by name.
    Colors,
    Font(FontName, FontDefault),
    Size {
        name: SizeName,
        min: f32,
        max: f32,
        default: f32,
        step: f32,
        unit: &'static str,
    },
    ListLines,
    /// A name inside `light` and `dark`.
    Color(ColorName, ColorDefault),
}

/// One name that `theme()` knows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setting {
    pub name: &'static str,
    pub doc: &'static str,
    /// The name in the settings of the app, and a few words after it.
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

impl Setting {
    const fn shown(self, label: &'static str, help: &'static str) -> Setting {
        Setting {
            label,
            help,
            ..self
        }
    }
}

const fn set(name: &'static str, doc: &'static str, kind: Kind) -> Setting {
    Setting {
        name,
        doc,
        label: name,
        help: "",
        kind,
    }
}

const fn px(name: SizeName, min: f32, max: f32, default: f32, step: f32) -> Kind {
    Kind::Size {
        name,
        min,
        max,
        default,
        step,
        unit: "px",
    }
}

const LINE_HEIGHT: Kind = Kind::Size {
    name: SizeName::LineHeight,
    min: 1.3,
    max: 2.0,
    default: 1.6,
    step: 0.05,
    unit: "",
};

const fn main(at: usize) -> Kind {
    Kind::Color(MAIN[at], ColorDefault::Main(at))
}

const fn text_mix(name: ColorName, light: u8, dark: u8) -> Kind {
    Kind::Color(name, ColorDefault::Mix(ColorName::Text, [light, dark]))
}

const fn fixed(name: ColorName, light: u32, dark: u32) -> Kind {
    Kind::Color(name, ColorDefault::Fixed([light, dark]))
}

/// Every name of `theme()`. The names of the colors come last.
#[rustfmt::skip]
pub const TABLE: [Setting; 16 + COLOR_COUNT] = [
    set("mode", "Light, dark or the same as the system.", Kind::Mode).shown("Mode", ""),
    set("base", "The built-in theme to start with.", Kind::Base).shown("Theme", ""),
    set("light", "Colors for light mode.", Kind::Colors),
    set("dark", "Colors for dark mode.", Kind::Colors),
    set("textFont", "Font for notes.", Kind::Font(FontName::Text, FontDefault::System)).shown("Text font", ""),
    set("headingFont", "Font for titles and headings.", Kind::Font(FontName::Heading, FontDefault::Text)).shown("Heading font", ""),
    set("codeFont", "Font for code.", Kind::Font(FontName::Code, FontDefault::Code)).shown("Code font", ""),
    set("windowFont", "Font for the sidebar, tabs and menus.", Kind::Font(FontName::Window, FontDefault::System)).shown("Window font", ""),
    set("textSize", "Note text size in px. Headings and line width scale with it.", px(SizeName::Text, 14.0, 22.0, 17.0, 1.0)).shown("Text size", ""),
    set("lineHeight", "Line height as a multiple of the text size.", LINE_HEIGHT).shown("Line height", ""),
    set("titleSize", "Title size in px.", px(SizeName::Title, 24.0, 44.0, 32.0, 1.0)).shown("Title size", ""),
    set("lineWidth", "Maximum line width in px at a text size of 17, or `full` to fill the pane.", px(SizeName::LineWidth, 520.0, 900.0, 660.0, 20.0)).shown("Text width", ""),
    set("uiSize", "Text size in px for the sidebar, tabs and menus.", px(SizeName::Ui, 12.0, 16.0, 13.0, 1.0)).shown("Sidebar text", ""),
    set("rowHeight", "Sidebar row height in px. It grows to fit the text if needed.", px(SizeName::Row, 24.0, 36.0, 28.0, 1.0)).shown("Row height", ""),
    set("radius", "Corner radius in px.", px(SizeName::Radius, 0.0, 12.0, 6.0, 1.0)).shown("Corners", ""),
    set("listLines", "The lines between the items of a list: always soft, only under the mouse or none.", Kind::ListLines).shown("List lines", "between the items of a list"),
    set("page", "The note and its tabs.", main(0)).shown("Page", "the note and its tabs"),
    set("sidebar", "The note list. The default is `page`.", Kind::Color(ColorName::Sidebar, ColorDefault::Page)).shown("Sidebar", "the list of notes"),
    set("text", "Text, icons and buttons.", main(1)).shown("Text", "words, icons and buttons"),
    set("accent", "The caret, switches and marks.", main(2)).shown("Accent", "caret, switches and marks"),
    set("muted", "Dates, paths and hints.", text_mix(ColorName::Muted, 72, 72)).shown("Quiet text", "dates, paths and hints"),
    set("line", "Lines separating parts of the app.", text_mix(ColorName::Line, 10, 12)).shown("Lines", "between the parts"),
    set("popup", "Menus, banners and code.", text_mix(ColorName::Popup, 4, 6)).shown("Popups", "menus, banners and code"),
    set("error", "Errors and overdue tasks.", fixed(ColorName::Error, 0xC93838, 0xF0716B)).shown("Errors", ""),
    set("agent", "Agents, their badges and changes.", fixed(ColorName::Agent, 0x6943C9, 0xA98BF0)).shown("Agents", "their badge and changes"),
    set("link", "Link underlines.", text_mix(ColorName::Link, 35, 45)).shown("Link line", ""),
    set("selection", "Selected text.", Kind::Color(ColorName::Selection, ColorDefault::Mix(ColorName::Accent, [18, 30]))).shown("Selection", ""),
    set("highlight", "Search matches, `==text==` in notes and the text you select in a PDF.", Kind::Color(ColorName::Highlight, ColorDefault::Tint([0xF2C94C, 0xE8A935], [45, 30]))).shown("Highlight", "search matches, PDF selection"),
    set("note", "Note callouts.", fixed(ColorName::Note, 0x4A6FA5, 0x8FAEDD)).shown("Note", ""),
    set("tip", "Tip callouts.", fixed(ColorName::Tip, 0x2E7D5B, 0x7FC49E)).shown("Tip", ""),
    set("important", "Important callouts.", fixed(ColorName::Important, 0x7B4B94, 0xB99BD6)).shown("Important", ""),
    set("warning", "Warning callouts.", fixed(ColorName::Warning, 0x99601B, 0xE0B063)).shown("Warning", ""),
    set("caution", "Caution callouts.", fixed(ColorName::Caution, 0xB83C3C, 0xE8837C)).shown("Caution", ""),
    set("keyword", "Keywords in code.", fixed(ColorName::Keyword, 0x7B4B94, 0xC39BD8)).shown("Keyword", ""),
    set("string", "Strings in code.", fixed(ColorName::String, 0x3A714E, 0x8FC3A0)).shown("String", ""),
    set("comment", "Comments in code.", fixed(ColorName::Comment, 0x6E7279, 0x9A9EA6)).shown("Comment", ""),
    set("number", "Numbers in code.", fixed(ColorName::Number, 0xA45C27, 0xE0A070)).shown("Number", ""),
    set("type", "Types in code.", fixed(ColorName::Type, 0x2F6C8F, 0x7FB5D6)).shown("Type", ""),
];

/// What the scripts of one load give for the theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeRun {
    /// The `scripts` of the state that knows them. `None` when others took their place.
    pub scripts: Option<u64>,
    pub calls: Vec<ThemeCall>,
}

/// One call of `theme()` as the scripts give it, its function already run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeCall {
    /// The file and the line, such as `config.ts:4`.
    pub at: String,
    /// True for a script of the user, false for one of the vault.
    pub global: bool,
    #[serde(default)]
    pub values: Value,
    /// Why its function gave no values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The name of the skin that gives the values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    /// The part that `values` is the style of. Without it they are values of the theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The skin whose function draws the part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw: Option<SkinSource>,
}

/// A skin with the options that the config gave it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkinSource {
    /// The file that makes it, after the number of its folder.
    pub module: String,
    pub name: String,
    pub options: Value,
    /// The load of the scripts that it is from.
    #[serde(default)]
    pub load: u64,
}

/// The skins with functions, in the order of the config, and the parts that they draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkinDraws {
    pub sources: Vec<SkinSource>,
    parts: Vec<String>,
}

impl SkinDraws {
    pub fn has(&self, part: &str) -> bool {
        self.parts.iter().any(|p| p == part)
    }

    fn add(&mut self, part: &str, source: &SkinSource) {
        if !self.has(part) {
            self.parts.push(part.into());
        }
        if !self.sources.contains(source) {
            self.sources.push(source.clone());
        }
    }
}

/// Gives a skin that fails in `calls` what it said in `last`, when it last worked. A skin that
/// also has a call that works needs nothing.
pub fn mend_skins(calls: &[ThemeCall], last: &[ThemeCall]) -> Vec<ThemeCall> {
    fn key(call: &ThemeCall) -> (&Option<String>, bool) {
        (&call.skin, call.global)
    }
    let is_failed = |call: &&ThemeCall| call.skin.is_some() && call.problem.is_some();
    // The skins that need no old call: they work, or an earlier call of them took it.
    let mut done: HashSet<_> = calls.iter().filter(|c| !is_failed(c)).map(key).collect();
    let mut out: Vec<ThemeCall> = Vec::with_capacity(calls.len());
    for call in calls {
        let had = out.len();
        if is_failed(&call) {
            if !done.insert(key(call)) {
                continue;
            }
            let old = last.iter().filter(|old| !is_failed(old));
            out.extend(old.filter(|old| key(old) == key(call)).cloned());
        }
        if out.len() == had {
            out.push(call.clone());
        }
    }
    out
}

/// A color by `ColorName`, or `None` while the config does not set it.
pub type Colors = [Option<Color>; COLOR_COUNT];

/// The good values of all `theme()` calls together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThemeValues {
    pub mode: Mode,
    list_lines: Option<ListLines>,
    base: Option<&'static Base>,
    light: Colors,
    dark: Colors,
    fonts: [Option<String>; FONT_COUNT],
    sizes: [Option<f32>; SIZE_COUNT],
    styles: Styles,
    draws: SkinDraws,
    /// The values without those of a skin, when there is one, and whose scripts give it.
    plain: Option<(ConfigScope, Box<ThemeValues>)>,
}

impl ThemeValues {
    /// Puts the calls together in their order, and says what is wrong in them. A value with
    /// a problem is left out.
    pub fn read(calls: &[ThemeCall]) -> (ThemeValues, Vec<String>) {
        let skins = || calls.iter().filter(|call| call.skin.is_some());
        // The skin of a vault takes the place of the user's own one.
        let in_vault = skins().any(|call| !call.global);
        let is_used = |call: &&ThemeCall| !(in_vault && call.global && call.skin.is_some());
        let (mut out, problems) = Self::merge(calls.iter().filter(is_used));
        if skins().next().is_some() {
            let plain = calls.iter().filter(|call| call.skin.is_none());
            let scope = match in_vault {
                true => ConfigScope::Vault,
                false => ConfigScope::Global,
            };
            out.plain = Some((scope, Box::new(Self::merge(plain).0)));
        }
        (out, problems)
    }

    /// The values with no skin.
    pub fn without_skin(&self) -> &ThemeValues {
        self.plain.as_ref().map_or(self, |(_, plain)| plain)
    }

    pub fn has_skin(&self) -> bool {
        self.plain.is_some()
    }

    /// The scope whose scripts give the skin.
    pub fn skin_scope(&self) -> Option<ConfigScope> {
        self.plain.as_ref().map(|(scope, _)| *scope)
    }

    pub fn styles(&self) -> &Styles {
        &self.styles
    }

    pub fn draws(&self) -> &SkinDraws {
        &self.draws
    }

    fn merge<'a>(calls: impl Iterator<Item = &'a ThemeCall>) -> (ThemeValues, Vec<String>) {
        let mut out = ThemeValues::default();
        // The light and dark colors of the user's own scripts, then those of the vault.
        let mut scopes = [[Colors::default(); 2]; 2];
        let mut problems = Vec::new();
        for call in calls {
            let own = if call.global { "global:" } else { "" };
            let mut problem = |what: String| problems.push(format!("{own}{}: {what}", call.at));
            if let Some(why) = &call.problem {
                let what = call.skin.as_ref().map(|name| format!("the skin {name:?}"));
                let what = what.unwrap_or_else(|| "theme".into());
                problem(format!("{what} failed: {why}"));
                continue;
            }
            if let Some(part) = &call.part {
                if let Some(source) = &call.draw {
                    out.draws.add(part, source);
                }
                out.styles.take(part, &call.values, &mut problem);
                continue;
            }
            let Some(values) = call.values.as_object() else {
                let got = show(&call.values);
                problem(format!("theme needs an object, not {got}"));
                continue;
            };
            if !call.global && values.get("base").is_some_and(|name| base(name).is_some()) {
                scopes[0] = Default::default();
            }
            let into = &mut scopes[usize::from(!call.global)];
            for (name, value) in values {
                out.take(name, value, into, &mut problem);
            }
        }
        let [own, vault] = scopes;
        let merged = |mode: usize| std::array::from_fn(|c| vault[mode][c].or(own[mode][c]));
        (out.light, out.dark) = (merged(0), merged(1));
        (out, problems)
    }

    /// Takes one value of a call, or says what is wrong with it.
    fn take(
        &mut self,
        name: &str,
        value: &Value,
        colors: &mut [Colors; 2],
        problem: &mut impl FnMut(String),
    ) {
        let known = || TABLE.iter().filter(|s| !matches!(s.kind, Kind::Color(..)));
        let Some(setting) = known().find(|s| s.name == name) else {
            let near = nearest(name, known().map(|s| s.name));
            let is_color = TABLE.iter().any(|s| s.name == name);
            let hint = if is_color {
                " A color goes in \"light\" or \"dark\".".into()
            } else {
                near
            };
            problem(format!("theme has no {name:?}.{hint}"));
            return;
        };
        let got = || show(value);
        match setting.kind {
            Kind::Mode => match MODES.iter().find(|(m, _)| value == m) {
                Some((_, mode)) => self.mode = *mode,
                None => problem(unknown("mode", value, MODES.iter().map(|m| m.0))),
            },
            Kind::Base => match base(value) {
                Some(base) => self.base = Some(base),
                None => problem(unknown("base", value, BASES.iter().map(|b| b.name))),
            },
            Kind::Colors => match value.as_object() {
                Some(set) => {
                    take_colors(name, set, &mut colors[usize::from(name == "dark")], problem);
                }
                None => problem(format!("{name} needs an object of colors, not {}", got())),
            },
            Kind::Font(font, _) => match value.as_str().map(str::trim) {
                Some(family) if family.chars().count() > LONGEST_FONT => {
                    problem(format!("{name} has more than {LONGEST_FONT} letters"));
                }
                Some(family) if !family.is_empty() => {
                    self.fonts[font as usize] = Some(family.into());
                }
                _ => problem(format!("{name} needs the name of a font, not {}", got())),
            },
            Kind::Size {
                name: size,
                min,
                max,
                ..
            } => match value.as_f64() {
                _ if size == SizeName::LineWidth && value == FULL => {
                    self.sizes[size as usize] = Some(f32::INFINITY);
                }
                Some(n) if (f64::from(min)..=f64::from(max)).contains(&round(n)) => {
                    self.sizes[size as usize] = Some(n as f32);
                }
                _ => {
                    let got = got();
                    let or = match size {
                        SizeName::LineWidth => format!(" or {FULL:?}"),
                        _ => String::new(),
                    };
                    problem(format!(
                        "{name} needs a number from {min} to {max}{or}, not {got}"
                    ));
                }
            },
            Kind::ListLines => match LIST_LINES.iter().find(|(name, ..)| value == name) {
                Some((.., lines)) => self.list_lines = Some(*lines),
                None => problem(unknown("listLines", value, LIST_LINES.iter().map(|l| l.0))),
            },
            Kind::Color(..) => {}
        }
    }

    pub fn size(&self, name: SizeName) -> f32 {
        self.sizes[name as usize].unwrap_or_else(|| {
            let default = TABLE.iter().find_map(|s| match s.kind {
                Kind::Size {
                    name: n, default, ..
                } if n == name => Some(default),
                _ => None,
            });
            default.expect("each size is in the table")
        })
    }

    pub fn list_lines(&self) -> ListLines {
        self.list_lines.unwrap_or_default()
    }

    /// The font that the config names, or `None` for the default.
    pub fn font(&self, name: FontName) -> Option<&str> {
        self.fonts[name as usize].as_deref()
    }

    pub fn has_fonts(&self) -> bool {
        self.fonts.iter().any(Option::is_some) || self.styles.has_fonts()
    }

    /// Leaves out each font that `has` does not know, and says so.
    pub fn drop_missing_fonts(&mut self, has: &dyn Fn(&str) -> bool) -> Vec<String> {
        let mut gone = Vec::new();
        if let Some((_, plain)) = &mut self.plain {
            plain.drop_missing_fonts(has);
        }
        for font in self.fonts.iter_mut().chain(self.styles.fonts()) {
            if let Some(name) = font.take_if(|name| !has(name)) {
                let warning = format!("The font {name} is not on this device");
                if !gone.contains(&warning) {
                    gone.push(warning);
                }
            }
        }
        gone
    }

    /// Every color by `ColorName`. The ones that the config does not set follow from the rest.
    pub fn colors(&self, dark: bool) -> [Color; COLOR_COUNT] {
        let base = self.base.unwrap_or(&BASES[0]);
        let (base, set) = if dark {
            (base.dark, &self.dark)
        } else {
            (base.light, &self.light)
        };
        let of = usize::from(dark);
        let mut out = [Color(0); COLOR_COUNT];
        // A mix takes only main colors, which come first in the table.
        for setting in &TABLE {
            let Kind::Color(name, default) = setting.kind else {
                continue;
            };
            let page = out[ColorName::Page as usize];
            out[name as usize] = set[name as usize].unwrap_or_else(|| match default {
                ColorDefault::Main(n) => Color(base[n]),
                ColorDefault::Page => page,
                ColorDefault::Mix(from, pct) => out[from as usize].over(page, pct[of]),
                ColorDefault::Tint(from, pct) => Color(from[of]).over(page, pct[of]),
                ColorDefault::Fixed(color) => Color(color[of]),
            });
        }
        out
    }
}

fn base(name: &Value) -> Option<&'static Base> {
    BASES.iter().find(|b| name == b.name)
}

/// `1.3` as `f32` is a little more than as `f64`, so both sides round to `f32`.
fn round(n: f64) -> f64 {
    f64::from(n as f32)
}

fn take_colors(
    mode: &str,
    colors: &Map<String, Value>,
    into: &mut Colors,
    problem: &mut impl FnMut(String),
) {
    let known = || {
        TABLE.iter().filter_map(|s| match s.kind {
            Kind::Color(color, _) => Some((s.name, color)),
            _ => None,
        })
    };
    for (name, value) in colors {
        let Some((_, color)) = known().find(|(n, _)| n == name) else {
            let near = nearest(name, known().map(|(n, _)| n));
            problem(format!("theme has no color {name:?}.{near}"));
            continue;
        };
        match value.as_str().and_then(Color::parse) {
            Some(value) => into[color as usize] = Some(value),
            None => {
                let got = show(value);
                problem(format!(
                    "{mode}.{name} needs a color such as \"#1b6ca8\", not {got}"
                ));
            }
        }
    }
}

fn unknown(what: &str, value: &Value, names: impl Iterator<Item = &'static str>) -> String {
    let near = value
        .as_str()
        .map_or_else(String::new, |v| nearest(v, names));
    format!("theme has no {what} {}.{near}", show(value))
}

/// The value as JSON, cut to fit a notice.
fn show(value: &Value) -> String {
    const MOST: usize = 40;
    let text = value.to_string();
    match text.char_indices().nth(MOST) {
        Some((at, _)) => format!("{}...", &text[..at]),
        None => text,
    }
}

/// ` Did you mean "page"?` for the closest of `names`, or nothing when none is close.
pub fn nearest<N: AsRef<str>>(name: &str, names: impl Iterator<Item = N>) -> String {
    let len = name.chars().count();
    let most = (len / 3).max(2).min(len.saturating_sub(1));
    let near = names
        .map(|n| (distance(name, n.as_ref()), n))
        .min_by_key(|(d, _)| *d);
    match near {
        Some((d, near)) if d <= most => format!(" Did you mean {:?}?", near.as_ref()),
        _ => String::new(),
    }
}

/// How many letters to add, drop or change to get from `a` to `b`, in any case.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.to_lowercase().chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let changed = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests;
