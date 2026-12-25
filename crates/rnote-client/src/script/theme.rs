//! What `theme()` in a config can set: the names with their limits and defaults, the
//! built-in themes and the check of the raw values.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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

const FONT_COUNT: usize = FontName::Window as usize + 1;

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

const SIZE_COUNT: usize = SizeName::Radius as usize + 1;

/// A built-in theme. Each mode has the page, the sidebar, the text and the accent.
#[derive(Debug, PartialEq)]
pub struct Base {
    pub name: &'static str,
    light: [u32; 4],
    dark: [u32; 4],
}

/// The built-in themes. The first is the default.
pub static BASES: [Base; 5] = [
    Base {
        name: "rnote",
        light: [0xFFFFFF, 0xF5F5F6, 0x2F3031, 0xD64545],
        dark: [0x1E1E20, 0x171718, 0xDDDDDD, 0xF0716B],
    },
    Base {
        name: "Paper",
        light: [0xFBF7EE, 0xF3ECDD, 0x3B3226, 0xA8502A],
        dark: [0x231F1A, 0x1B1814, 0xE2D8C8, 0xE08A5C],
    },
    Base {
        name: "Forest",
        light: [0xFAFCF9, 0xEEF3EC, 0x24332A, 0x2F7D4F],
        dark: [0x18201B, 0x121814, 0xD5E0D8, 0x74C493],
    },
    Base {
        name: "Ocean",
        light: [0xFAFCFE, 0xEDF3F8, 0x1F2F3D, 0x1B6CA8],
        dark: [0x16202A, 0x101820, 0xD3DEE8, 0x6FB6EA],
    },
    Base {
        name: "High contrast",
        light: [0xFFFFFF, 0xF0F0F0, 0x000000, 0xB00020],
        dark: [0x000000, 0x0C0C0C, 0xFFFFFF, 0xFF8A80],
    },
];

/// What a color is until the config sets it. A pair is for light and dark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColorDefault {
    /// The color of the built-in theme at this place.
    Main(usize),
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
    },
    /// A name inside `light` and `dark`.
    Color(ColorName, ColorDefault),
}

/// One name that `theme()` knows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setting {
    pub name: &'static str,
    pub doc: &'static str,
    pub kind: Kind,
}

const fn set(name: &'static str, doc: &'static str, kind: Kind) -> Setting {
    Setting { name, doc, kind }
}

const fn size(name: SizeName, min: f32, max: f32, default: f32) -> Kind {
    Kind::Size {
        name,
        min,
        max,
        default,
    }
}

const fn main(name: ColorName) -> Kind {
    Kind::Color(name, ColorDefault::Main(name as usize))
}

const fn text_mix(name: ColorName, light: u8, dark: u8) -> Kind {
    Kind::Color(name, ColorDefault::Mix(ColorName::Text, [light, dark]))
}

const fn fixed(name: ColorName, light: u32, dark: u32) -> Kind {
    Kind::Color(name, ColorDefault::Fixed([light, dark]))
}

/// Every name of `theme()`. The names of the colors come last.
#[rustfmt::skip]
pub const TABLE: [Setting; 15 + COLOR_COUNT] = [
    set("mode", "Light, dark or as the system.", Kind::Mode),
    set("base", "The built-in theme that the colors start from.", Kind::Base),
    set("light", "Colors for the light mode.", Kind::Colors),
    set("dark", "Colors for the dark mode.", Kind::Colors),
    set("textFont", "The font of notes.", Kind::Font(FontName::Text, FontDefault::System)),
    set("headingFont", "The font of titles and headings.", Kind::Font(FontName::Heading, FontDefault::Text)),
    set("codeFont", "The font of code.", Kind::Font(FontName::Code, FontDefault::Code)),
    set("windowFont", "The font of the sidebar, tabs and menus.", Kind::Font(FontName::Window, FontDefault::System)),
    set("textSize", "The text size of notes, in px. Headings and the line width grow with it.", size(SizeName::Text, 14.0, 22.0, 17.0)),
    set("lineHeight", "The space of a line, as a factor of the text size.", size(SizeName::LineHeight, 1.3, 2.0, 1.6)),
    set("titleSize", "The size of the title, in px.", size(SizeName::Title, 24.0, 44.0, 32.0)),
    set("lineWidth", "The longest line at a text size of 17, in px.", size(SizeName::LineWidth, 520.0, 900.0, 660.0)),
    set("uiSize", "The text size of the sidebar, tabs and menus, in px.", size(SizeName::Ui, 12.0, 16.0, 13.0)),
    set("rowHeight", "The height of a sidebar row, in px. It grows when the text needs it.", size(SizeName::Row, 24.0, 36.0, 28.0)),
    set("radius", "How round corners are, in px.", size(SizeName::Radius, 0.0, 12.0, 6.0)),
    set("page", "The note and its tabs.", main(ColorName::Page)),
    set("sidebar", "The list of notes.", main(ColorName::Sidebar)),
    set("text", "Words, icons and buttons.", main(ColorName::Text)),
    set("accent", "The caret, switches and marks.", main(ColorName::Accent)),
    set("muted", "Dates, paths and hints.", text_mix(ColorName::Muted, 72, 72)),
    set("line", "Lines between the parts.", text_mix(ColorName::Line, 10, 12)),
    set("popup", "Menus, banners and code.", text_mix(ColorName::Popup, 4, 6)),
    set("error", "Errors and late tasks.", fixed(ColorName::Error, 0xC93838, 0xF0716B)),
    set("agent", "Agents, their badges and changes.", fixed(ColorName::Agent, 0x6943C9, 0xA98BF0)),
    set("link", "The line under a link.", text_mix(ColorName::Link, 35, 45)),
    set("selection", "Selected text.", Kind::Color(ColorName::Selection, ColorDefault::Mix(ColorName::Accent, [18, 30]))),
    set("highlight", "Found text and PDF marks.", Kind::Color(ColorName::Highlight, ColorDefault::Tint([0xF2C94C, 0xE8A935], [45, 30]))),
    set("note", "Note callouts.", fixed(ColorName::Note, 0x4A6FA5, 0x8FAEDD)),
    set("tip", "Tip callouts.", fixed(ColorName::Tip, 0x2E7D5B, 0x7FC49E)),
    set("important", "Important callouts.", fixed(ColorName::Important, 0x7B4B94, 0xB99BD6)),
    set("warning", "Warning callouts.", fixed(ColorName::Warning, 0x99601B, 0xE0B063)),
    set("caution", "Caution callouts.", fixed(ColorName::Caution, 0xB83C3C, 0xE8837C)),
    set("keyword", "Keywords in code.", fixed(ColorName::Keyword, 0x7B4B94, 0xC39BD8)),
    set("string", "Strings in code.", fixed(ColorName::String, 0x3A714E, 0x8FC3A0)),
    set("comment", "Comments in code.", fixed(ColorName::Comment, 0x6E7279, 0x9A9EA6)),
    set("number", "Numbers in code.", fixed(ColorName::Number, 0xA45C27, 0xE0A070)),
    set("type", "Types in code.", fixed(ColorName::Type, 0x2F6C8F, 0x7FB5D6)),
];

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
}

/// A color by `ColorName`, or `None` while the config does not set it.
pub type Colors = [Option<Color>; COLOR_COUNT];

/// The good values of all `theme()` calls together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThemeValues {
    pub mode: Mode,
    base: Option<&'static Base>,
    light: Colors,
    dark: Colors,
    fonts: [Option<String>; FONT_COUNT],
    sizes: [Option<f32>; SIZE_COUNT],
}

impl ThemeValues {
    /// Puts the calls together in their order, and says what is wrong in them. A value with
    /// a problem is left out.
    pub fn read(calls: &[ThemeCall]) -> (ThemeValues, Vec<String>) {
        let mut out = ThemeValues::default();
        // The light and dark colors of the user's own scripts, then those of the vault.
        let mut scopes = [[Colors::default(); 2]; 2];
        let mut problems = Vec::new();
        for call in calls {
            let own = if call.global { "global:" } else { "" };
            let mut problem = |what: String| problems.push(format!("{own}{}: {what}", call.at));
            if let Some(why) = &call.problem {
                problem(format!("theme failed: {why}"));
                continue;
            }
            let Some(values) = call.values.as_object() else {
                let got = show(&call.values);
                problem(format!("theme needs an object, not {got}"));
                continue;
            };
            for (name, value) in values {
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
                    continue;
                };
                let got = || show(value);
                match setting.kind {
                    Kind::Mode => match MODES.iter().find(|(m, _)| value == m) {
                        Some((_, mode)) => out.mode = *mode,
                        None => problem(unknown("mode", value, MODES.iter().map(|m| m.0))),
                    },
                    Kind::Base => match BASES.iter().find(|b| value == b.name) {
                        Some(base) => {
                            out.base = Some(base);
                            if !call.global {
                                scopes[0] = Default::default();
                            }
                        }
                        None => problem(unknown("base", value, BASES.iter().map(|b| b.name))),
                    },
                    Kind::Colors => match value.as_object() {
                        Some(colors) => {
                            let mode = usize::from(name == "dark");
                            let into = &mut scopes[usize::from(!call.global)][mode];
                            take_colors(name, colors, into, &mut problem);
                        }
                        None => problem(format!("{name} needs an object of colors, not {}", got())),
                    },
                    Kind::Font(font, _) => match value.as_str().map(str::trim) {
                        Some(family) if !family.is_empty() => {
                            out.fonts[font as usize] = Some(family.into());
                        }
                        _ => problem(format!("{name} needs the name of a font, not {}", got())),
                    },
                    Kind::Size {
                        name: size,
                        min,
                        max,
                        ..
                    } => match value.as_f64() {
                        Some(n) if (f64::from(min)..=f64::from(max)).contains(&round(n)) => {
                            out.sizes[size as usize] = Some(n as f32);
                        }
                        _ => {
                            let got = got();
                            problem(format!(
                                "{name} needs a number from {min} to {max}, not {got}"
                            ));
                        }
                    },
                    Kind::Color(..) => {}
                }
            }
        }
        let [own, vault] = scopes;
        let merged = |mode: usize| std::array::from_fn(|c| vault[mode][c].or(own[mode][c]));
        (out.light, out.dark) = (merged(0), merged(1));
        (out, problems)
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

    /// The font that the config names, or `None` for the default.
    pub fn font(&self, name: FontName) -> Option<&str> {
        self.fonts[name as usize].as_deref()
    }

    pub fn has_fonts(&self) -> bool {
        self.fonts.iter().any(Option::is_some)
    }

    /// Leaves out each font that `has` does not know, and says so.
    pub fn drop_missing_fonts(&mut self, has: impl Fn(&str) -> bool) -> Vec<String> {
        let mut gone = Vec::new();
        for font in &mut self.fonts {
            if let Some(name) = font.take_if(|name| !has(name)) {
                gone.push(format!("The font {name} is not on this device"));
            }
        }
        gone.dedup();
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
                ColorDefault::Mix(from, pct) => out[from as usize].over(page, pct[of]),
                ColorDefault::Tint(from, pct) => Color(from[of]).over(page, pct[of]),
                ColorDefault::Fixed(color) => Color(color[of]),
            });
        }
        out
    }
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
fn nearest(name: &str, names: impl Iterator<Item = &'static str>) -> String {
    let len = name.chars().count();
    let most = (len / 3).max(2).min(len.saturating_sub(1));
    let near = names
        .map(|n| (distance(name, n), n))
        .min_by_key(|(d, _)| *d);
    match near {
        Some((d, near)) if d <= most => format!(" Did you mean {near:?}?"),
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
mod tests {
    use serde_json::json;

    use super::*;

    fn call(global: bool, line: u32, values: Value) -> ThemeCall {
        ThemeCall {
            at: format!("config.ts:{line}"),
            global,
            values,
            problem: None,
        }
    }

    fn color(values: &ThemeValues, dark: bool, name: ColorName) -> Color {
        values.colors(dark)[name as usize]
    }

    #[test]
    fn colors_parse_and_print() {
        assert_eq!(Color::parse("#D64545"), Some(Color(0xD64545)));
        assert_eq!(Color::parse("d64545"), Some(Color(0xD64545)));
        for bad in [" #fff ", "#12345", "#GG0000", ""] {
            assert_eq!(Color::parse(bad), None, "{bad:?}");
        }
        assert_eq!(Color(0x00AB12).hex(), "#00ab12");
        assert_eq!(Color(0).over(Color(0xFFFFFF), 85), Color(0x262626));
        assert_eq!(Color(0xFFFFFF).over(Color(0), 55), Color(0x8C8C8C));
    }

    #[test]
    fn colors_are_in_the_order_of_their_names() {
        let names = TABLE.iter().filter_map(|s| match s.kind {
            Kind::Color(name, _) => Some(name as usize),
            _ => None,
        });
        assert!(names.eq(0..COLOR_COUNT));
    }

    /// The values that the script of the approved drawing gives for its own look.
    #[test]
    fn the_default_colors_are_those_of_the_drawing() {
        let hex = |dark| {
            ThemeValues::default()
                .colors(dark)
                .map(Color::hex)
                .join(" ")
        };
        assert_eq!(
            hex(false),
            "#ffffff #f5f5f6 #2f3031 #d64545 #696a6b #eaeaea #f7f7f7 #c93838 #6943c9 #b6b7b7 \
             #f8dede #f9e7ae #4a6fa5 #2e7d5b #7b4b94 #99601b #b83c3c #7b4b94 #3a714e #6e7279 \
             #a45c27 #2f6c8f"
        );
        assert_eq!(
            hex(true),
            "#1e1e20 #171718 #dddddd #f0716b #a8a8a8 #353537 #29292b #f0716b #a98bf0 #747475 \
             #5d3737 #5b4826 #8faedd #7fc49e #b99bd6 #e0b063 #e8837c #c39bd8 #8fc3a0 #9a9ea6 \
             #e0a070 #7fb5d6"
        );
    }

    #[test]
    fn later_calls_win_by_name_and_by_color() {
        let (values, problems) = ThemeValues::read(&[
            call(
                true,
                1,
                json!({ "textSize": 20, "mode": "dark", "light": { "page": "#111111", "text": "#222222" } }),
            ),
            call(
                false,
                1,
                json!({ "textSize": 18, "light": { "page": "#333333" }, "dark": { "page": "#444444" } }),
            ),
            call(
                false,
                2,
                json!({ "light": { "accent": "#555555" }, "codeFont": "Monaco" }),
            ),
        ]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            (values.mode, values.size(SizeName::Text)),
            (Mode::Dark, 18.0)
        );
        assert_eq!(values.size(SizeName::Title), 32.0);
        assert_eq!(values.font(FontName::Code), Some("Monaco"));
        assert_eq!(values.font(FontName::Text), None);
        let got = [ColorName::Page, ColorName::Text, ColorName::Accent];
        let got = got.map(|name| color(&values, false, name).0);
        assert_eq!(got, [0x333333, 0x222222, 0x555555]);
        assert_eq!(color(&values, true, ColorName::Page), Color(0x444444));
    }

    #[test]
    fn colors_follow_the_main_ones_until_they_are_set() {
        let light = json!({ "light": { "text": "#000000", "accent": "#0000ff" } });
        let (values, _) = ThemeValues::read(&[call(false, 1, light)]);
        assert_eq!(color(&values, false, ColorName::Line), Color(0xE6E6E6));
        assert_eq!(color(&values, false, ColorName::Selection), Color(0xD1D1FF));
        let set = json!({ "light": { "text": "#000000", "line": "#123456" } });
        let (values, _) = ThemeValues::read(&[call(false, 1, set)]);
        assert_eq!(color(&values, false, ColorName::Line), Color(0x123456));
    }

    #[test]
    fn a_base_of_the_vault_clears_the_colors_of_the_user() {
        let own = call(
            true,
            1,
            json!({ "light": { "accent": "#111111" }, "dark": { "accent": "#222222" }, "textSize": 20 }),
        );
        let vault = call(false, 1, json!({ "light": { "page": "#333333" } }));
        let forest = call(false, 2, json!({ "base": "Forest" }));
        let (values, _) = ThemeValues::read(&[own.clone(), vault, forest]);
        assert_eq!(color(&values, false, ColorName::Accent), Color(0x2F7D4F));
        assert_eq!(color(&values, true, ColorName::Accent), Color(0x74C493));
        assert_eq!(color(&values, false, ColorName::Page), Color(0x333333));
        assert_eq!(values.size(SizeName::Text), 20.0);

        for (global, base) in [(true, "Forest"), (false, "Forrest")] {
            let later = call(global, 2, json!({ "base": base }));
            let (values, _) = ThemeValues::read(&[own.clone(), later]);
            assert_eq!(
                color(&values, false, ColorName::Accent),
                Color(0x111111),
                "{base}"
            );
        }
    }

    #[test]
    fn a_problem_names_the_place_and_the_nearest_name() {
        for (values, want) in [
            (
                json!({ "light": { "papr": "#111111" } }),
                r#"theme has no color "papr". Did you mean "page"?"#,
            ),
            (
                json!({ "dark": { "zzzzzz": "#111111" } }),
                r#"theme has no color "zzzzzz"."#,
            ),
            (
                json!({ "textsize": 18 }),
                r#"theme has no "textsize". Did you mean "textSize"?"#,
            ),
            (
                json!({ "accent": "#111111" }),
                r#"theme has no "accent". A color goes in "light" or "dark"."#,
            ),
            (
                json!({ "base": "Forrest" }),
                r#"theme has no base "Forrest". Did you mean "Forest"?"#,
            ),
            (json!({ "base": 3 }), "theme has no base 3."),
            (
                json!({ "mode": "drak" }),
                r#"theme has no mode "drak". Did you mean "dark"?"#,
            ),
            (
                json!({ "light": { "page": "red" } }),
                r##"light.page needs a color such as "#1b6ca8", not "red""##,
            ),
            (
                json!({ "dark": { "page": 7 } }),
                r##"dark.page needs a color such as "#1b6ca8", not 7"##,
            ),
            (
                json!({ "light": "#ffffff" }),
                r##"light needs an object of colors, not "#ffffff""##,
            ),
            (
                json!({ "textSize": 40 }),
                "textSize needs a number from 14 to 22, not 40",
            ),
            (
                json!({ "textSize": "18" }),
                r#"textSize needs a number from 14 to 22, not "18""#,
            ),
            (
                json!({ "lineHeight": null }),
                "lineHeight needs a number from 1.3 to 2, not null",
            ),
            (
                json!({ "codeFont": " " }),
                r#"codeFont needs the name of a font, not " ""#,
            ),
            (json!(5), "theme needs an object, not 5"),
        ] {
            let (read, problems) = ThemeValues::read(&[call(false, 4, values)]);
            assert_eq!(problems, [format!("config.ts:4: {want}")]);
            assert_eq!(read, ThemeValues::default(), "{want}");
        }
        let (_, problems) = ThemeValues::read(&[call(true, 2, json!([]))]);
        assert_eq!(
            problems,
            ["global:config.ts:2: theme needs an object, not []"]
        );
    }

    #[test]
    fn a_problem_stops_no_other_value() {
        let values =
            json!({ "light": { "papr": "#111111", "page": "#222222" }, "uiSize": 99, "radius": 0 });
        let (values, problems) = ThemeValues::read(&[
            call(false, 1, values),
            call(false, 2, json!({ "titleSize": 40 })),
        ]);
        assert_eq!(problems.len(), 2);
        assert_eq!(color(&values, false, ColorName::Page), Color(0x222222));
        assert_eq!(values.size(SizeName::Ui), 13.0);
        assert_eq!(
            (values.size(SizeName::Radius), values.size(SizeName::Title)),
            (0.0, 40.0)
        );
    }

    #[test]
    fn a_size_takes_both_of_its_limits_and_nothing_past_them() {
        for setting in &TABLE {
            let Kind::Size { name, min, max, .. } = setting.kind else {
                continue;
            };
            for (value, good) in [
                (min, true),
                (max, true),
                (min - 0.05, false),
                (max + 0.05, false),
            ] {
                // The number as a config has it, such as 1.3.
                let value: Value = serde_json::from_str(&value.to_string()).unwrap();
                let (read, problems) =
                    ThemeValues::read(&[call(false, 1, json!({ setting.name: value }))]);
                assert_eq!(problems.is_empty(), good, "{} {value}", setting.name);
                if good {
                    assert_eq!(read.size(name), value.as_f64().unwrap() as f32);
                }
            }
        }
    }

    #[test]
    fn a_missing_font_is_left_out_with_a_problem() {
        let fonts = json!({ "textFont": "Nope", "headingFont": "Nope", "codeFont": "Menlo" });
        let (mut values, _) = ThemeValues::read(&[call(false, 1, fonts)]);
        let problems = values.drop_missing_fonts(|name| name == "Menlo");
        assert_eq!(problems, ["The font Nope is not on this device"]);
        assert_eq!(values.font(FontName::Text), None);
        assert_eq!(values.font(FontName::Code), Some("Menlo"));
    }
}
