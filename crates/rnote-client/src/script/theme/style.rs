//! What a skin says about one part of the window, such as a row of the files.

use super::*;

/// A part that a skin can style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinPart {
    File,
    Tab,
    Button,
    /// A line in the list of the settings.
    SettingsPage,
    /// A row on a page of the settings.
    Setting,
    /// The title over a group of rows in the settings.
    SettingTitle,
    /// A line in the search.
    Result,
    /// A title of the settings with the rows under it.
    SettingGroup,
    ControlButton,
    /// A box to type in or to choose from.
    ControlField,
    ControlSwitch,
    /// The line of a slider. Its `color` is the part up to the knob.
    ControlSlider,
    ControlKnob,
    /// An open list, such as the menu of a right click. `selected` is the marked row.
    Menu,
    /// The hint that shows while the mouse rests on a thing.
    Tip,
}

/// A state with a look of its own over the plain one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartState {
    /// The note that is open, the tab in front, or a switch that is on.
    Selected,
    /// The row that the arrow keys move.
    Focus,
    Hover,
    Pressed,
}

const STYLED_COUNT: usize = SkinPart::Tip as usize + 1;
const STATE_COUNT: usize = PartState::Pressed as usize + 1;

const STATES: [(&str, PartState); STATE_COUNT] = [
    ("selected", PartState::Selected),
    ("focus", PartState::Focus),
    ("hover", PartState::Hover),
    ("pressed", PartState::Pressed),
];

impl SkinPart {
    const ALL: [(&str, SkinPart); 10] = [
        ("file", SkinPart::File),
        ("tab", SkinPart::Tab),
        ("button", SkinPart::Button),
        ("settingsPage", SkinPart::SettingsPage),
        ("setting", SkinPart::Setting),
        ("settingTitle", SkinPart::SettingTitle),
        ("result", SkinPart::Result),
        ("settingGroup", SkinPart::SettingGroup),
        ("menu", SkinPart::Menu),
        ("tip", SkinPart::Tip),
    ];
    /// The parts in `ui.controls`.
    const CONTROLS: [(&str, SkinPart); 4] = [
        ("button", SkinPart::ControlButton),
        ("field", SkinPart::ControlField),
        ("switch", SkinPart::ControlSwitch),
        ("slider", SkinPart::ControlSlider),
    ];

    fn has(self, state: PartState) -> bool {
        match self {
            SkinPart::File => true,
            SkinPart::Tab | SkinPart::SettingsPage | SkinPart::Result => state != PartState::Focus,
            SkinPart::ControlButton => state != PartState::Focus,
            SkinPart::Setting => state == PartState::Hover,
            SkinPart::Button => matches!(state, PartState::Hover | PartState::Pressed),
            SkinPart::ControlField => state == PartState::Focus,
            SkinPart::ControlSwitch | SkinPart::Menu => state == PartState::Selected,
            SkinPart::SettingTitle
            | SkinPart::SettingGroup
            | SkinPart::ControlSlider
            | SkinPart::ControlKnob
            | SkinPart::Tip => false,
        }
    }

    /// The names that only some parts have.
    fn own_names(self) -> &'static [&'static str] {
        match self {
            SkinPart::File
            | SkinPart::SettingsPage
            | SkinPart::Setting
            | SkinPart::ControlButton
            | SkinPart::ControlField => &[HEIGHT],
            SkinPart::SettingGroup => &[TITLE],
            SkinPart::ControlSwitch => &[MARK],
            SkinPart::ControlSlider => &[KNOB],
            SkinPart::ControlKnob => &[WIDTH, HEIGHT],
            SkinPart::Tab
            | SkinPart::Button
            | SkinPart::SettingTitle
            | SkinPart::Result
            | SkinPart::Menu
            | SkinPart::Tip => &[],
        }
    }
}

/// What a color can be, for a person.
pub(super) const COLOR: &str =
    "a color such as \"#1b6ca8\", \"#accent\" or { light: \"#1b6ca8\", dark: \"#9cc7ec\" }";

/// A color of a skin: its own, or one of the theme in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Own(Color),
    Theme(ColorName),
    /// One for light mode and one for dark.
    Pair(Color, Color),
}

impl Ink {
    /// Reads a color as text, or `{ light, dark }` with two plain ones.
    pub(super) fn read(value: &Value) -> Option<Ink> {
        let Some(pair) = value.as_object() else {
            return Ink::parse(value.as_str()?);
        };
        let of = |mode: &str| Color::parse(pair.get(mode)?.as_str()?);
        (pair.len() == 2).then_some(Ink::Pair(of("light")?, of("dark")?))
    }

    /// Parses `#RRGGBB` or a color of the theme, such as `#accent`.
    fn parse(text: &str) -> Option<Ink> {
        let name = text.strip_prefix('#')?;
        let named = TABLE.iter().find_map(|s| match s.kind {
            Kind::Color(color, _) if s.name == name => Some(Ink::Theme(color)),
            _ => None,
        });
        named.or_else(|| Color::parse(text).map(Ink::Own))
    }
}

/// Colors that run into each other.
#[derive(Debug, Clone, PartialEq)]
pub struct Fade {
    /// Each color and its place, from 0 to 1, in order.
    pub stops: Vec<(Ink, f32)>,
    /// From the left to the right, not from the top to the bottom.
    pub is_across: bool,
}

fn is_fade(value: &Value) -> bool {
    value.get("fade").is_some()
}

const FADE_STOPS: std::ops::RangeInclusive<usize> = 2..=8;

impl Fade {
    fn read(value: &Value) -> Option<Fade> {
        let given = value["fade"].as_array()?;
        if !FADE_STOPS.contains(&given.len()) {
            return None;
        }
        let last = (given.len() - 1) as f32;
        let stops = given.iter().enumerate().map(|(i, stop)| {
            let (color, at) = match stop.as_array().map(Vec::as_slice) {
                Some([color, at]) => (color, number(at, (0.0, 1.0))?),
                Some(_) => return None,
                None => (stop, i as f32 / last),
            };
            Some((Ink::read(color)?, at))
        });
        let stops = stops.collect::<Option<Vec<_>>>()?;
        let is_across = match value["to"].as_str()? {
            "right" => true,
            "bottom" => false,
            _ => return None,
        };
        (stops.is_sorted_by(|a, b| a.1 <= b.1)).then_some(Fade { stops, is_across })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StyleLook {
    /// With a `fade` its first color.
    pub fill: Option<Ink>,
    pub fade: Option<Fade>,
    pub color: Option<Ink>,
    pub border: Option<Ink>,
    /// The width of the border at the top, right, bottom and left, in px.
    pub sides: Option<[f32; 4]>,
    /// The corners at the top left, top right, bottom right and bottom left, in px.
    pub round: Option<[f32; 4]>,
    pub opacity: Option<f32>,
    pub font: Option<String>,
    pub size: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    /// The room above a line of a note, in px. Only for the words of a note.
    pub space: Option<f32>,
    /// The room before the words of a quote, in px.
    pub indent: Option<f32>,
}

/// The names of a look.
pub const STYLE_NAMES: [&str; 10] = [
    "fill", "color", "border", "sides", "round", "opacity", "font", "size", "bold", "italic",
];
/// The border when a skin gives no `sides`.
const THIN: [f32; 4] = [1.0; 4];
const HEIGHT: &str = "height";
const WIDTH: &str = "width";
const TITLE: &str = "title";
const MARK: &str = "mark";
const KNOB: &str = "knob";
const KNOB_SIZES: (f32, f32) = (4.0, 40.0);
const HEIGHTS: (f32, f32) = (20.0, 80.0);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style {
    pub plain: StyleLook,
    states: [StyleLook; STATE_COUNT],
    /// The height of the part, in px.
    pub height: Option<f32>,
    /// The width of a knob, in px.
    pub width: Option<f32>,
    /// The title of a group is on its border, not above it.
    pub has_title_in: bool,
    /// A switch is a box with a check mark.
    pub is_check: bool,
}

impl Style {
    pub fn state(&self, state: PartState) -> &StyleLook {
        &self.states[state as usize]
    }

    /// True when the skin sets the color of the words in any state.
    pub fn has_color(&self) -> bool {
        self.looks().any(|look| look.color.is_some())
    }

    /// The border of the part in no state. With none of its own it has room for those of the
    /// states, so the words stay in place.
    pub fn border_room(&self) -> Option<[f32; 4]> {
        if self.plain.border.is_some() || self.plain.sides.is_some() && self.has_border() {
            return Some(self.plain.sides.unwrap_or(THIN));
        }
        let borders = self.looks().filter(|look| look.border.is_some());
        let sides = borders.map(|look| look.sides.unwrap_or(THIN));
        sides.reduce(|a, b| std::array::from_fn(|side| a[side].max(b[side])))
    }

    pub fn has(&self, state: PartState) -> bool {
        *self.state(state) != StyleLook::default()
    }

    pub fn has_border(&self) -> bool {
        self.looks().any(|look| look.border.is_some())
    }

    pub fn has_fill(&self) -> bool {
        self.looks().any(|look| look.fill.is_some())
    }

    /// Takes a name that only some parts have.
    fn take_own(
        &mut self,
        what: &str,
        name: &str,
        value: &Value,
        is_knob: bool,
        problem: &mut impl FnMut(String),
    ) {
        let sizes = if is_knob { KNOB_SIZES } else { HEIGHTS };
        let mut no = |need: &str| problem(wrong(what, name, need, value));
        match (name, value.as_str()) {
            (HEIGHT, _) => set(&mut self.height, number(value, sizes), || {
                no(&between(sizes));
            }),
            (WIDTH, _) => set(&mut self.width, number(value, sizes), || {
                no(&between(sizes));
            }),
            (TITLE, Some("above")) => self.has_title_in = false,
            (TITLE, Some("border")) => self.has_title_in = true,
            (TITLE, _) => no("\"above\" or \"border\""),
            (MARK, Some("knob")) => self.is_check = false,
            (MARK, Some("check")) => self.is_check = true,
            (MARK, _) => no("\"knob\" or \"check\""),
            // The slider read its knob as a part of its own.
            _ => {}
        }
    }

    /// A state with more colors in its fade than a style can paint.
    fn has_long_fade(&self) -> bool {
        self.looks().any(StyleLook::has_long_fade)
    }

    /// The biggest text size in any state, in px.
    pub fn biggest_text(&self) -> Option<f32> {
        self.looks().filter_map(|look| look.size).reduce(f32::max)
    }

    fn looks(&self) -> impl Iterator<Item = &StyleLook> {
        [&self.plain].into_iter().chain(&self.states)
    }
}

/// Words of a note with a look of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Words {
    /// The first heading, when it is the name of the note.
    Title,
    /// All headings. The others here are over it.
    Heading,
    Heading2,
    Heading3,
    Quote,
    /// The words of a task that is done.
    Done,
    /// The box of a task.
    Task,
    /// The panel of a code block and the size of its words.
    Code,
}

const WORDS: [(&str, Words, &[&str]); 8] = [
    ("title", Words::Title, TITLE_NAMES),
    ("heading", Words::Heading, HEADING_NAMES),
    ("heading2", Words::Heading2, HEADING_NAMES),
    ("heading3", Words::Heading3, HEADING_NAMES),
    (
        "quote",
        Words::Quote,
        &[
            "color", "font", "bold", "italic", "fill", "border", "sides", "round", "indent",
        ],
    ),
    ("done", Words::Done, &["color"]),
    (
        "task",
        Words::Task,
        &[
            "color", "fill", "border", "round", "size", "indent", "space",
        ],
    ),
    (
        "code",
        Words::Code,
        &["fill", "border", "round", "size", "indent"],
    ),
];
const TITLE_NAMES: &[&str] = &["color", "font", "size", "bold", "italic", "border"];
const HEADING_NAMES: &[&str] = &["color", "font", "size", "bold", "italic", "border", "space"];
/// The names of `task` that take a picture.
pub const TASK_PICTURES: [&str; 2] = ["open", "done"];
pub const NOTE_TEXT: &str = "noteText";

/// The looks of the words of a note.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoteText {
    looks: [StyleLook; WORDS.len()],
    /// The height of a line with no words, in px.
    pub gap: Option<f32>,
    /// The fold buttons show only while the pointer is in the note.
    pub hides_folds: bool,
    /// The mark of a done task is a stroke of a brush.
    pub has_brush: bool,
    /// What shows in place of the box of a task that is not done, and of one that is.
    pub open_task: Option<Picture>,
    pub done_task: Option<Picture>,
}

impl NoteText {
    pub fn of(&self, words: Words) -> &StyleLook {
        &self.looks[words as usize]
    }

    fn take(&mut self, values: &Map<String, Value>, problem: &mut impl FnMut(String)) {
        const WHAT: &str = "ui.noteText";
        const GAPS: (f32, f32) = (8.0, 100.0);
        for (name, value) in values {
            if name == "folds" {
                match value.as_str() {
                    Some("always") => self.hides_folds = false,
                    Some("hover") => self.hides_folds = true,
                    _ => problem(wrong(WHAT, name, "\"always\" or \"hover\"", value)),
                }
                continue;
            }
            if name == "gap" {
                set(&mut self.gap, number(value, GAPS), || {
                    problem(wrong(WHAT, name, &between(GAPS), value));
                });
                continue;
            }
            let Some((_, words, known)) = WORDS.iter().find(|(words, ..)| words == name) else {
                let names = WORDS.iter().map(|w| w.0).chain(["gap", "folds"]);
                problem(format!("{WHAT} has no {name:?}.{}", nearest(name, names)));
                continue;
            };
            let what = format!("{WHAT} {name}");
            let Some(look) = value.as_object() else {
                problem(format!("{what} needs an object, not {}", show(value)));
                continue;
            };
            for (name, value) in look {
                if name == MARK && *words == Words::Task {
                    match value.as_str() {
                        Some("check") => self.has_brush = false,
                        Some("brush") => self.has_brush = true,
                        _ => problem(wrong(&what, name, "\"check\" or \"brush\"", value)),
                    }
                } else if TASK_PICTURES.contains(&name.as_str()) && *words == Words::Task {
                    let into = match name.as_str() {
                        "open" => &mut self.open_task,
                        _ => &mut self.done_task,
                    };
                    match (Picture::read(value), value["error"].as_str()) {
                        (Some(picture), _) => *into = Some(picture),
                        (None, Some(why)) => problem(format!("{what}: {name}: {why}")),
                        (None, None) => problem(wrong(&what, name, "image(...)", value)),
                    }
                } else if known.contains(&name.as_str()) {
                    let names = known.iter().copied();
                    if is_fade(value) {
                        problem(format!("{what}: {name} takes one color, not a fade"));
                        continue;
                    }
                    if name == "round" && value.is_array() && *words != Words::Quote {
                        problem(format!("{what}: {name} takes one number"));
                        continue;
                    }
                    self.looks[*words as usize].take(&what, name, value, names, problem);
                } else {
                    let own = [MARK].into_iter().chain(TASK_PICTURES);
                    let own = own.filter(|_| *words == Words::Task);
                    let near = nearest(name, known.iter().copied().chain(own));
                    problem(format!("{what} has no {name:?}.{near}"));
                }
            }
        }
    }
}

/// The styles of all parts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Styles {
    parts: [Style; STYLED_COUNT],
    pub note: NoteText,
    pub plot: PlotStyle,
    /// The room that the drawings at the left and the right of a note need, in px.
    pub margins: [Option<f32>; 2],
}

/// The most colors that a skin gives to the names in a plot.
pub const MOST_PLOT_COLORS: usize = 8;
const PLOT: &str = "plot";
const CONTROLS: &str = "controls";

/// The colors of the plots.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlotStyle {
    /// One for each name, in this order. Empty for those of rnote.
    pub colors: Vec<Ink>,
    /// The colors that numbers run through, from low to high.
    pub ramp: Option<[Ink; 3]>,
    /// As `colors`, for the boxes of a flamegraph.
    pub flames: Vec<Ink>,
}

impl PlotStyle {
    fn take(&mut self, values: &Map<String, Value>, problem: &mut impl FnMut(String)) {
        let inks = |value: &Value| {
            let inks = value.as_array()?.iter().map(Ink::read);
            inks.collect::<Option<Vec<_>>>()
        };
        for (name, value) in values {
            let what = match name.as_str() {
                "colors" | "flames" => {
                    let colors = inks(value);
                    let good = colors.filter(|c| (2..=MOST_PLOT_COLORS).contains(&c.len()));
                    if let Some(colors) = good {
                        let to = match name.as_str() {
                            "colors" => &mut self.colors,
                            _ => &mut self.flames,
                        };
                        *to = colors;
                        continue;
                    }
                    "a list of 2 to 8 colors"
                }
                "ramp" => {
                    if let Some(Ok(ramp)) = inks(value).map(<[Ink; 3]>::try_from) {
                        self.ramp = Some(ramp);
                        continue;
                    }
                    "a list of 3 colors, from low to high"
                }
                _ => {
                    let near = nearest(name, ["colors", "ramp", "flames"].into_iter());
                    problem(format!("ui.{PLOT} has no {name:?}.{near}"));
                    continue;
                }
            };
            problem(wrong("ui.plot", name, what, value));
        }
    }
}

/// The drawings beside a note, which need a width too.
const MARGINS: [&str; 2] = ["marginLeft", "marginRight"];
const MARGIN_WIDTHS: (f32, f32) = (40.0, 600.0);
/// The parts that only a function draws.
const DRAWN: [&str; 4] = ["window", "note", "settings", "popup"];

impl Styles {
    pub fn of(&self, part: SkinPart) -> &Style {
        &self.parts[part as usize]
    }

    /// Puts a style over the ones before it, name by name.
    pub(super) fn take(&mut self, part: &str, values: &Value, problem: &mut impl FnMut(String)) {
        if part == NOTE_TEXT {
            return match values.as_object() {
                Some(values) => self.note.take(values, problem),
                None => problem(format!("ui.{part} needs an object, not {}", show(values))),
            };
        }
        if part == PLOT {
            return match values.as_object() {
                Some(values) => self.plot.take(values, problem),
                None => problem(format!("ui.{part} needs an object, not {}", show(values))),
            };
        }
        if DRAWN.contains(&part) {
            if values.as_object().is_none_or(|values| !values.is_empty()) {
                problem(format!("ui.{part} needs a function"));
            }
            return;
        }
        if let Some(side) = MARGINS.iter().position(|name| *name == part) {
            match number(&values["width"], MARGIN_WIDTHS) {
                Some(width) => self.margins[side] = Some(width),
                None => {
                    let need = between(MARGIN_WIDTHS);
                    problem(wrong("ui.margin", "width", &need, &values["width"]));
                }
            }
            return;
        }
        let what = format!("ui.{part}");
        if part == CONTROLS {
            let Some(values) = values.as_object() else {
                return problem(format!("{what} needs an object, not {}", show(values)));
            };
            for (name, value) in values {
                match SkinPart::CONTROLS.iter().find(|(known, _)| known == name) {
                    Some((_, styled)) => {
                        self.take_part(*styled, &format!("{what} {name}"), value, problem);
                    }
                    None => {
                        let near = nearest(name, SkinPart::CONTROLS.iter().map(|c| c.0));
                        problem(format!("{what} has no {name:?}.{near}"));
                    }
                }
            }
            return;
        }
        match SkinPart::ALL.iter().find(|(name, _)| *name == part) {
            Some((_, styled)) => self.take_part(*styled, &what, values, problem),
            None => problem(format!("a skin has no part {part:?}")),
        }
    }

    fn take_part(
        &mut self,
        styled: SkinPart,
        what: &str,
        values: &Value,
        problem: &mut impl FnMut(String),
    ) {
        let Some(values) = values.as_object() else {
            return problem(format!("{what} needs an object, not {}", show(values)));
        };
        if let (SkinPart::ControlSlider, Some(knob)) = (styled, values.get(KNOB)) {
            self.take_part(
                SkinPart::ControlKnob,
                &format!("{what} {KNOB}"),
                knob,
                &mut *problem,
            );
        }
        let style = &mut self.parts[styled as usize];
        let states = STATES.iter().filter(|(_, state)| styled.has(*state));
        let own = styled.own_names();
        let is_knob = styled == SkinPart::ControlKnob;
        for (name, value) in values {
            if let Some((_, state)) = states.clone().find(|(state, _)| state == name) {
                let what = format!("{what} {name}");
                match value.as_object() {
                    Some(look) => {
                        for (name, value) in look {
                            let into = &mut style.states[*state as usize];
                            into.take(&what, name, value, STYLE_NAMES.iter().copied(), problem);
                        }
                    }
                    None => problem(format!("{what} needs an object, not {}", show(value))),
                }
            } else if styled == SkinPart::SettingGroup && name == "fill" && is_fade(value) {
                problem(format!("{what}: fill takes one color, not a fade"));
            } else if own.contains(&name.as_str()) {
                style.take_own(what, name, value, is_knob, problem);
            } else {
                let names = STYLE_NAMES
                    .iter()
                    .copied()
                    .chain(states.clone().map(|s| s.0));
                let names = names.chain(own.iter().copied());
                style.plain.take(what, name, value, names, problem);
            }
        }
        if style.has_long_fade() {
            problem(format!(
                "{what}: a fade has 2 colors in a style. Draw a box for one with more"
            ));
        }
    }

    pub(super) fn fonts(&mut self) -> impl Iterator<Item = &mut Option<String>> {
        let parts = self.parts.iter_mut().flat_map(|style| {
            let looks = [&mut style.plain].into_iter().chain(&mut style.states);
            looks.map(|look| &mut look.font)
        });
        parts.chain(self.note.looks.iter_mut().map(|look| &mut look.font))
    }

    pub(super) fn has_fonts(&self) -> bool {
        let parts = self.parts.iter().flat_map(Style::looks);
        parts.chain(&self.note.looks).any(|l| l.font.is_some())
    }
}

impl StyleLook {
    /// True for a fade that takes a picture of its own.
    pub fn has_long_fade(&self) -> bool {
        self.fade.as_ref().is_some_and(|fade| fade.stops.len() > 2)
    }

    /// The size of the corners of a part whose corners are all the same.
    pub fn corner(&self) -> Option<f32> {
        self.round.map(|[first, ..]| first)
    }

    pub(super) fn take(
        &mut self,
        what: &str,
        name: &str,
        value: &Value,
        names: impl Iterator<Item = &'static str> + Clone,
        problem: &mut impl FnMut(String),
    ) {
        const ROUND: (f32, f32) = (0.0, 40.0);
        const WIDTHS: (f32, f32) = (0.0, 8.0);
        const SIZES: (f32, f32) = (9.0, 96.0);
        const SPACES: (f32, f32) = (0.0, 200.0);
        const OPACITY: (f32, f32) = (0.0, 1.0);
        const FADE: &str =
            "2 to 8 colors in fade([...]), each one a color or [color, 0 to 1] in order";
        let ink = || Ink::read(value);
        let mut no = |need: &str| problem(wrong(what, name, need, value));
        match name {
            "fill" if is_fade(value) => match Fade::read(value) {
                Some(fade) => (self.fill, self.fade) = (Some(fade.stops[0].0), Some(fade)),
                None => no(FADE),
            },
            "fill" => match ink() {
                Some(ink) => (self.fill, self.fade) = (Some(ink), None),
                None => no(COLOR),
            },
            "color" => set(&mut self.color, ink(), || no(COLOR)),
            "border" => set(&mut self.border, ink(), || no(COLOR)),
            "sides" => set(&mut self.sides, four(value, WIDTHS), || {
                no("a width from 0 to 8, or four as [top, right, bottom, left]");
            }),
            "round" => set(&mut self.round, four(value, ROUND), || {
                no(&format!(
                    "{}, or four from the top left around",
                    between(ROUND)
                ));
            }),
            "size" => set(&mut self.size, number(value, SIZES), || no(&between(SIZES))),
            "opacity" => set(&mut self.opacity, number(value, OPACITY), || {
                no(&between(OPACITY));
            }),
            "font" => {
                let font = value.as_str().map(str::trim);
                let font = font.filter(|f| !f.is_empty() && f.chars().count() <= LONGEST_FONT);
                set(&mut self.font, font.map(String::from), || {
                    no("the name of a font")
                });
            }
            "space" if names.clone().any(|known| known == name) => {
                set(&mut self.space, number(value, SPACES), || {
                    no(&between(SPACES));
                });
            }
            "indent" if names.clone().any(|known| known == name) => {
                set(&mut self.indent, number(value, SPACES), || {
                    no(&between(SPACES));
                });
            }
            "bold" => set(&mut self.bold, value.as_bool(), || no("true or false")),
            "italic" => set(&mut self.italic, value.as_bool(), || no("true or false")),
            _ => problem(format!("{what} has no {name:?}.{}", nearest(name, names))),
        }
    }
}

fn set<T>(into: &mut Option<T>, value: Option<T>, no: impl FnOnce()) {
    match value {
        Some(value) => *into = Some(value),
        None => no(),
    }
}

pub(super) fn wrong(what: &str, name: &str, need: &str, value: &Value) -> String {
    format!("{what}: {name} needs {need}, not {}", show(value))
}

pub(super) fn between((min, max): (f32, f32)) -> String {
    format!("a number from {min} to {max}")
}

pub(super) fn number(value: &Value, (min, max): (f32, f32)) -> Option<f32> {
    let n = value.as_f64()? as f32;
    (min..=max).contains(&n).then_some(n)
}

fn four(value: &Value, room: (f32, f32)) -> Option<[f32; 4]> {
    if let Some(all) = number(value, room) {
        return Some([all; 4]);
    }
    let four: Option<Vec<f32>> = value.as_array()?.iter().map(|v| number(v, room)).collect();
    four?.try_into().ok()
}

#[cfg(test)]
mod tests;
