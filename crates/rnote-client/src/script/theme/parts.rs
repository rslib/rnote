//! The values of a theme one by one, as the Appearance page shows, changes and shares them.

use super::*;
use crate::script::config_edit::{Found, literal, read_pasted};

/// One value that `theme()` can set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Mode,
    Base,
    Color { dark: bool, name: ColorName },
    Font(FontName),
    Size(SizeName),
    ListLines,
}

impl Part {
    /// Every part, in the order that a config names them.
    pub fn all() -> impl Iterator<Item = Part> {
        let colors = |dark| {
            TABLE.iter().filter_map(move |s| match s.kind {
                Kind::Color(name, _) => Some(Part::Color { dark, name }),
                _ => None,
            })
        };
        let rest = TABLE.iter().filter_map(|s| match s.kind {
            Kind::Font(name, _) => Some(Part::Font(name)),
            Kind::Size { name, .. } => Some(Part::Size(name)),
            Kind::ListLines => Some(Part::ListLines),
            _ => None,
        });
        let first = [Part::Mode, Part::Base].into_iter();
        first.chain(colors(false)).chain(colors(true)).chain(rest)
    }

    pub fn setting(self) -> &'static Setting {
        let is_it = |s: &&Setting| match (self, s.kind) {
            (Part::Mode, Kind::Mode)
            | (Part::Base, Kind::Base)
            | (Part::ListLines, Kind::ListLines) => true,
            (Part::Color { name, .. }, Kind::Color(n, _)) => n == name,
            (Part::Font(name), Kind::Font(n, _)) => n == name,
            (Part::Size(name), Kind::Size { name: n, .. }) => n == name,
            _ => false,
        };
        TABLE.iter().find(is_it).expect("each part is in the table")
    }

    /// The place in the call, such as `light.page`.
    pub fn field(self) -> String {
        let name = self.setting().name;
        match self {
            Part::Color { dark, .. } => format!("{}.{name}", group(dark)),
            _ => name.into(),
        }
    }

    /// The place in a config, such as `theme.light.page`.
    pub fn path(self) -> String {
        format!("theme.{}", self.field())
    }
}

fn group(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

impl ColorName {
    /// The title over the color in the settings.
    pub fn section(self) -> &'static str {
        match self {
            Self::Page | Self::Sidebar | Self::Text | Self::Accent => "Colors",
            Self::Muted | Self::Line | Self::Popup | Self::Error | Self::Agent => "Window",
            Self::Link | Self::Selection | Self::Highlight => "Note",
            Self::Note | Self::Tip | Self::Important | Self::Warning | Self::Caution => "Callouts",
            Self::Keyword | Self::String | Self::Comment | Self::Number | Self::Type => "Code",
        }
    }

    /// The settings list it before a click shows all colors.
    pub fn is_always_listed(self) -> bool {
        self as usize <= Self::Accent as usize
    }

    /// The contrast with the page that eyes need. `None` for a color that is no text or mark.
    pub fn need(self) -> Option<f64> {
        match self {
            Self::Page
            | Self::Sidebar
            | Self::Line
            | Self::Popup
            | Self::Link
            | Self::Selection
            | Self::Highlight => None,
            Self::Accent | Self::Agent => Some(3.0),
            _ => Some(4.5),
        }
    }
}

impl Color {
    fn luminance(self) -> f64 {
        let part = |shift: u32| {
            let x = f64::from((self.0 >> shift) & 0xFF) / 255.0;
            if x <= 0.03928 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    }

    /// The contrast of WCAG, from 1 to 21.
    pub fn contrast(self, other: Color) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}

/// True when `color` for `name` is too close to `page`. A step of rounding is fine.
pub fn is_hard_to_read(name: ColorName, color: Color, page: Color) -> bool {
    const ROUNDING: f64 = 0.05;
    name.need()
        .is_some_and(|need| color.contrast(page) < need - ROUNDING)
}

/// `color` moved to black or white until it is easy to read on `page`.
pub fn readable(name: ColorName, color: Color, page: Color) -> Color {
    const STEP: u8 = 5;
    const MOST: usize = 60;
    let (white, black) = (Color(0xFF_FFFF), Color(0));
    let end = if white.contrast(page) > black.contrast(page) {
        white
    } else {
        black
    };
    let need = name.need().unwrap_or(0.0);
    let mut out = color;
    for _ in 0..MOST {
        if out.contrast(page) >= need {
            return out;
        }
        out = end.over(out, STEP);
    }
    // The steps round to a color just before the end.
    end
}

/// A theme from a pasted text.
#[derive(Debug, Clone, PartialEq)]
pub struct PastedTheme {
    pub values: Vec<(Part, Value)>,
    /// What the text has more, by name.
    pub left_out: Vec<String>,
}

impl ThemeValues {
    /// The built-in theme that the colors start from.
    pub fn base(&self) -> &'static Base {
        self.base.unwrap_or(&BASES[0])
    }

    /// The value that the config sets, as the config has it.
    pub fn get(&self, part: Part) -> Option<Value> {
        match part {
            Part::Mode => {
                let mode = MODES.iter().find(|m| m.1 == self.mode)?;
                (self.mode != Mode::System).then(|| mode.0.into())
            }
            Part::Base => self.base.map(|base| base.name.into()),
            Part::Color { dark, name } => {
                let set = if dark { &self.dark } else { &self.light };
                set[name as usize].map(|color| color.hex().into())
            }
            Part::Font(name) => self.font(name).map(Value::from),
            Part::Size(name) => self.sizes[name as usize].map(size_value),
            Part::ListLines => {
                let lines = self.list_lines?;
                let of = LIST_LINES.iter().find(|(.., l)| *l == lines)?;
                Some(of.0.into())
            }
        }
    }

    /// Takes `value` for `part`, or its default with `None`. A wrong value changes nothing.
    pub fn put(&mut self, part: Part, value: Option<&Value>) -> Result<(), String> {
        let Some(value) = value else {
            match part {
                Part::Mode => self.mode = Mode::System,
                Part::Base => self.base = None,
                Part::Color { dark, name } => {
                    let set = if dark {
                        &mut self.dark
                    } else {
                        &mut self.light
                    };
                    set[name as usize] = None;
                }
                Part::Font(name) => self.fonts[name as usize] = None,
                Part::Size(name) => self.sizes[name as usize] = None,
                Part::ListLines => self.list_lines = None,
            }
            return Ok(());
        };
        let (mut colors, mut problem) = ([self.light, self.dark], None);
        let mut say = |why: String| problem = Some(why);
        let setting = part.setting().name;
        match part {
            Part::Color { dark, .. } => {
                let one = Map::from_iter([(setting.to_string(), value.clone())]);
                self.take(group(dark), &one.into(), &mut colors, &mut say);
            }
            _ => self.take(setting, value, &mut colors, &mut say),
        }
        [self.light, self.dark] = colors;
        problem.map_or(Ok(()), Err)
    }

    /// The call that makes this look. The mode is the choice of a person and no part of it.
    pub fn code(&self) -> Option<String> {
        let line = |name: &str, value: &Value| format!("  {name}: {},\n", literal(value));
        let colors = |dark| {
            let all = Part::all()
                .filter(|part| matches!(part, Part::Color { dark: d, .. } if *d == dark));
            let all: Vec<String> = all
                .filter_map(|part| {
                    let value = literal(&self.get(part)?);
                    Some(format!("{}: {value}", part.setting().name))
                })
                .collect();
            match all.is_empty() {
                true => String::new(),
                false => format!("  {}: {{ {} }},\n", group(dark), all.join(", ")),
            }
        };
        let mut out = String::new();
        if self.base() != &BASES[0] {
            out.push_str(&line("base", &self.base().name.into()));
        }
        out.push_str(&colors(false));
        out.push_str(&colors(true));
        for part in Part::all()
            .filter(|part| matches!(part, Part::Font(_) | Part::Size(_) | Part::ListLines))
        {
            if let Some(value) = self.get(part) {
                out.push_str(&line(part.setting().name, &value));
            }
        }
        (!out.is_empty()).then(|| format!("yield* theme({{\n{out}}});"))
    }

    /// The theme in `text`, which is what [`ThemeValues::code`] gives or a whole config.
    pub fn read_code(text: &str) -> Result<PastedTheme, String> {
        const MOST_BYTES: usize = 64 * 1024;
        if text.len() > MOST_BYTES {
            return Err("The text in the clipboard is too long for a theme.".into());
        }
        let pasted = read_pasted(text, "theme").ok_or("There is no theme in the clipboard.")?;
        let fields = match pasted.found {
            Found::Fields(fields) => fields,
            _ => return Err("Code makes this theme, so rnote cannot paste it.".into()),
        };
        let mut left_out = pasted.left_out;
        let mut values = Vec::new();
        for field in fields {
            let part = Part::all().find(|part| part.field() == field.path);
            match (part, field.value) {
                (Some(Part::Mode), _) => left_out.push(field.path),
                (Some(part), Some(value)) => {
                    let mut one = ThemeValues::default();
                    let taken = one
                        .put(part, Some(&value))
                        .ok()
                        .and_then(|()| one.get(part));
                    match taken {
                        Some(value) => values.push((part, value)),
                        None => left_out.push(field.path),
                    }
                }
                _ => left_out.push(field.path),
            }
        }
        if values.is_empty() {
            return Err("The theme in the clipboard has no value that rnote knows.".into());
        }
        Ok(PastedTheme { values, left_out })
    }
}

/// The number as a person writes it, so 1.35 is not 1.350000023841858.
pub fn size_value(size: f32) -> Value {
    if size.is_infinite() {
        return FULL.into();
    }
    let exact: f64 = size.to_string().parse().expect("a number is a number");
    match exact.fract() == 0.0 {
        true => (exact as i64).into(),
        false => exact.into(),
    }
}

#[cfg(test)]
mod tests;
