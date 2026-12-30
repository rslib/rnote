//! The rows of the Appearance page.

use gpui_kit::SharedString;
use rnote_client::script::settings::Page;
use rnote_client::script::theme::{
    BASES, Color, ColorName, Kind, ListLines, Part, Source, TABLE, is_hard_to_read,
};

use super::super::SettingsView;
use super::super::rows::{Item, Link};

/// The control at the end of a title.
pub enum Side {
    None,
    /// System, Light and Dark, or the link to the code that picks one.
    Mode(Option<Link>),
    /// Which set of colors shows.
    Colors,
    Code,
    /// The folder of the own skins.
    Skins,
}

/// The row of one color, font or size.
pub struct PartRow {
    pub part: Part,
    pub name: &'static str,
    pub help: &'static str,
    /// Stands in red in place of the help.
    pub problem: Option<&'static str>,
    /// The file of the scope sets it.
    pub is_own: bool,
    /// Set when code gives the value.
    pub link: Option<Link>,
    pub value: PartValue,
    pub first: bool,
    pub last: bool,
}

pub enum PartValue {
    Color {
        color: Color,
        hard: bool,
    },
    Font(SharedString),
    /// Its slider has the number.
    Size,
    ListLines(ListLines),
}

const HARD: &str = "Hard to read";
const NO_FONT: &str = "Not on this device, the system font is used";

impl SettingsView {
    pub(in super::super) fn add_appearance(&self, out: &mut Vec<Item>) {
        let page = Page::Appearance;
        let query = self.query.as_str();
        let finds = |words: &str| {
            query.is_empty()
                || words.to_lowercase().contains(query)
                || page.title().to_lowercase().contains(query)
        };
        let head = |out: &mut Vec<Item>, section, side| {
            out.extend(
                self.title(page, section)
                    .map(|title| Item::Head(title, side)),
            );
        };

        if finds(&format!("Skin look window {}", self.look.skins.words())) {
            head(out, "Skin", Side::Skins);
            self.add_skins(out);
        }

        let bases = BASES.iter().map(|base| base.name).collect::<Vec<_>>();
        if finds(&format!("Theme mode system light dark {}", bases.join(" "))) {
            head(out, "Theme", Side::Mode(self.link(Part::Mode)));
            out.push(Item::Themes(self.link(Part::Base)));
        }

        let colors = self.look.now.values.colors(self.look.dark);
        let mut section = "";
        for setting in &TABLE {
            let Kind::Color(name, _) = setting.kind else {
                continue;
            };
            let part = Part::Color {
                dark: self.look.dark,
                name,
            };
            let hidden = query.is_empty() && !self.look.all_colors && !name.is_always_listed();
            if hidden || !self.finds_part(part, name.section(), "colors", &finds) {
                continue;
            }
            if section != name.section() {
                let is_first = section.is_empty();
                section = name.section();
                let side = if is_first { Side::Colors } else { Side::None };
                close_group(out);
                head(out, section, side);
            }
            let color = colors[name as usize];
            let hard = is_hard_to_read(name, color, colors[ColorName::Page as usize]);
            let problem = self.wrong_color(name).or(hard.then_some(HARD));
            let value = PartValue::Color { color, hard };
            add(out, self.part_row(part, problem, value));
            if query.is_empty() && name == ColorName::Accent {
                out.push(Item::More);
            }
        }
        close_group(out);

        let rest = |wanted: &str, words: &str, out: &mut Vec<Item>| {
            let start = out.len();
            for part in Part::all() {
                let (section, problem, value) = match part {
                    Part::Font(name) => {
                        let label = self.font_label(name);
                        let missing = self.lacks_font(part, &self.look.now.values)
                            && self.look.fonts.is_some();
                        let problem = missing.then_some(NO_FONT);
                        ("Fonts", problem, PartValue::Font(label.into()))
                    }
                    Part::Size(_) => ("Sizes and space", None, PartValue::Size),
                    Part::ListLines => {
                        let lines = self.look.now.values.list_lines();
                        ("Sizes and space", None, PartValue::ListLines(lines))
                    }
                    _ => continue,
                };
                if section != wanted || !self.finds_part(part, section, words, &finds) {
                    continue;
                }
                if out.len() == start {
                    head(out, section, Side::None);
                }
                add(out, self.part_row(part, problem, value));
            }
            close_group(out);
        };
        rest("Fonts", "typeface", out);
        rest("Sizes and space", "", out);

        if finds("Share code copy paste theme reset everything") {
            head(out, "Share", Side::Code);
            out.push(Item::Share);
        }
    }

    fn finds_part(
        &self,
        part: Part,
        section: &str,
        words: &str,
        finds: &impl Fn(&str) -> bool,
    ) -> bool {
        let setting = part.setting();
        let all = [
            setting.label,
            setting.help,
            setting.doc,
            setting.name,
            section,
            words,
        ];
        all.iter().any(|text| finds(text))
    }

    fn link(&self, part: Part) -> Option<Link> {
        match self.look.now.source(part) {
            Source::Code(_, None) if self.is_by_skin(part) => self.look.skins.source(),
            Source::Code(scope, line) => Some((self.code_text(scope, line), scope, line)),
            _ => None,
        }
    }

    fn part_row(&self, part: Part, problem: Option<&'static str>, value: PartValue) -> PartRow {
        let setting = part.setting();
        PartRow {
            part,
            name: setting.label,
            help: setting.help,
            problem,
            is_own: self.look.now.source(part) == Source::Own,
            link: self.link(part),
            value,
            first: false,
            last: false,
        }
    }
}

/// Adds a row to the group that is open, or starts one.
fn add(out: &mut Vec<Item>, mut row: PartRow) {
    row.first = !matches!(out.last(), Some(Item::Part(_)));
    out.push(Item::Part(row));
}

fn close_group(out: &mut [Item]) {
    if let Some(Item::Part(row)) = out.last_mut() {
        row.last = true;
    }
}
