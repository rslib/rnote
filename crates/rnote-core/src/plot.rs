//! Plots: marks over columns of data, laid out into flat shapes for one width.

use std::borrow::Cow;
use std::collections::HashMap;
use std::f64::consts::TAU;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};

pub use self::own::{Drawing, OwnShape, Region, Slot};
use crate::task::{from_days, to_days};

pub mod flame;
mod own;

/// The most rows that the marks of one plot have together.
pub const MAX_PLOT_MARKS: usize = 20_000;
/// The most boxes that [`Tree::boxes`] gives.
pub const MAX_BOXES: usize = 10_000;

const DEFAULT_HEIGHT: f32 = 260.0;
const MIN_SIZE: f32 = 40.0;
const MAX_SIZE: f32 = 2000.0;
const FONT: f32 = 11.0;
/// The width of an average char as a part of the font size.
const CHAR: f32 = 0.56;
const PAD: f32 = 6.0;
const LEGEND_ROW: f32 = 20.0;
const SWATCH: f32 = 10.0;
const TICKS: f64 = 5.0;
const DOT_R: f32 = 4.0;
const HIT: f32 = 6.0;
/// The most names a legend lists.
const LEGEND_MAX: usize = 24;
/// The px of an arc that one straight piece stands for.
const ARC_STEP: f64 = 4.0;
const NONE: u32 = u32::MAX;
const DAY_MS: f64 = 86_400_000.0;
/// The last time a JavaScript `Date` can hold.
const MAX_TIME: f64 = 8.64e15;
/// Numbers past this do not show, so that no sum or span of two overflows.
const MAX_NUMBER: f64 = 1e300;
const MAX_TICKS: usize = 50;

/// One value per row. `NaN` and `u32::MAX` are rows with no value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Column {
    /// Numbers, or milliseconds since 1970 when `time` is set.
    Num {
        #[serde(deserialize_with = "null_is_nan")]
        values: Vec<f64>,
        time: bool,
    },
    /// Texts, each as its place in `names`.
    Text { names: Vec<String>, index: Vec<u32> },
}

/// JSON has no `NaN`, so it writes one as `null`.
fn null_is_nan<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f64>, D::Error> {
    let values = Vec::<Option<f64>>::deserialize(d)?;
    Ok(values.into_iter().map(|v| v.unwrap_or(f64::NAN)).collect())
}

impl Column {
    pub fn len(&self) -> usize {
        match self {
            Column::Num { values, .. } => values.len(),
            Column::Text { index, .. } => index.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn is_text(&self) -> bool {
        matches!(self, Column::Text { .. })
    }

    fn num(&self, row: usize) -> Option<f64> {
        match self {
            Column::Num { values, time } => {
                let v = values.get(row).copied()?;
                (v.is_finite() && (!time || v.abs() <= MAX_TIME)).then_some(v)
            }
            Column::Text { .. } => None,
        }
    }

    fn name(&self, row: usize) -> Option<&str> {
        match self {
            Column::Text { names, index } => {
                names.get(*index.get(row)? as usize).map(String::as_str)
            }
            Column::Num { .. } => None,
        }
    }

    /// The value as text, also for a number.
    fn text(&self, row: usize) -> Option<String> {
        self.words(row).map(Cow::into_owned)
    }

    fn words(&self, row: usize) -> Option<Cow<'_, str>> {
        match self {
            Column::Text { .. } => self.name(row).map(Cow::Borrowed),
            Column::Num { time, .. } => self.num(row).map(|v| label(v, *time).into()),
        }
    }

    /// The place of the text of `row` in the names.
    fn name_at(&self, row: usize) -> Option<usize> {
        match self {
            Column::Text { index, .. } => index.get(row).map(|i| *i as usize),
            Column::Num { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkKind {
    Bar,
    Rect,
    Line,
    Dot,
    Text,
    Rule,
}

/// One layer of a plot. A channel that the user left out is `None`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub kind: MarkKind,
    pub rows: usize,
    pub x: Option<Column>,
    pub y: Option<Column>,
    pub x1: Option<Column>,
    pub x2: Option<Column>,
    pub y1: Option<Column>,
    pub y2: Option<Column>,
    pub r: Option<Column>,
    pub fill: Option<Column>,
    pub stroke: Option<Column>,
    pub text: Option<Column>,
    pub opacity: f32,
    /// Bars of one place stand side by side and not on top of each other.
    pub group: bool,
    /// A click on a row of the mark does something.
    pub clicks: bool,
    /// The color at the end of the fill and the angle of the gradient in degrees.
    pub fade: Option<(String, f32)>,
    /// The script draws the shapes of the mark.
    pub draws: bool,
}

impl Mark {
    pub fn new(kind: MarkKind, rows: usize) -> Self {
        Self {
            kind,
            rows,
            x: None,
            y: None,
            x1: None,
            x2: None,
            y1: None,
            y2: None,
            r: None,
            fill: None,
            stroke: None,
            text: None,
            opacity: 1.0,
            group: false,
            clicks: false,
            fade: None,
            draws: false,
        }
    }

    /// The bands of a bar are on the y axis when only `y` is text.
    fn lies(&self) -> bool {
        let text = |c: &Option<Column>| c.as_ref().is_some_and(Column::is_text);
        self.kind == MarkKind::Bar && text(&self.y) && !text(&self.x)
    }

    fn has_span(&self) -> bool {
        self.x1.is_some() && self.x2.is_some() && self.y1.is_some() && self.y2.is_some()
    }

    fn color(&self) -> Option<&Column> {
        match self.kind {
            MarkKind::Line | MarkKind::Rule => self.stroke.as_ref().or(self.fill.as_ref()),
            _ => self.fill.as_ref(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScaleKind {
    Linear,
    Log,
    Time,
    Band,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Domain {
    Range([f64; 2]),
    Names(Vec<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AxisSettings {
    pub label: Option<String>,
    pub domain: Option<Domain>,
    pub scale: Option<ScaleKind>,
    pub show: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColorSettings {
    pub domain: Option<Domain>,
    pub range: Option<Vec<String>>,
    pub legend: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlotSettings {
    pub x: AxisSettings,
    pub y: AxisSettings,
    pub color: ColorSettings,
    /// `x` goes around and `y` goes out from the middle.
    pub polar: bool,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// What a canvas block draws.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plot {
    pub marks: Vec<Mark>,
    /// Shows in place of the marks.
    pub flame: Option<Arc<flame::Flame>>,
    pub settings: PlotSettings,
}

impl Plot {
    pub fn height(&self) -> f32 {
        let own = || self.flame.as_ref().map_or(DEFAULT_HEIGHT, |f| f.height());
        let height = self.settings.height.unwrap_or_else(own);
        height.clamp(MIN_SIZE, MAX_SIZE)
    }

    /// The px that it takes of `room`.
    pub fn width(&self, room: f32) -> f32 {
        self.settings.width.unwrap_or(room).min(room).max(MIN_SIZE)
    }
}

/// `0xRRGGBB` and an opacity from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    pub rgb: u32,
    pub alpha: f32,
}

/// The colors that a plot takes from the theme.
#[derive(Debug, Clone, PartialEq)]
pub struct PlotLook {
    pub page: u32,
    pub text: u32,
    pub muted: u32,
    pub line: u32,
    /// One color per name, in this order.
    pub series: Vec<u32>,
    /// The colors that numbers run through, from low to high.
    pub ramp: Vec<u32>,
    /// The colors for less and for more than before.
    pub change: [u32; 2],
}

impl PlotLook {
    /// The colors for a page of `page`. The lists keep neighbors apart for color blind
    /// readers, so their order matters.
    pub fn new(dark: bool, page: u32, text: u32, muted: u32, line: u32) -> Self {
        let (series, ramp) = if dark {
            (
                [
                    0x338CED, 0xE76624, 0x00A888, 0xD28E05, 0xE24D8B, 0x0AAC23, 0x9887EF, 0xEB6263,
                ],
                [0x1757AC, 0x338CED, 0xCCE3FD],
            )
        } else {
            (
                [
                    0x257DE0, 0xF47230, 0x00B894, 0xF2A600, 0xEE7FAC, 0x008A17, 0x6A4CE2, 0xEC4647,
                ],
                [0x84B9F3, 0x257DE0, 0x0E3D7E],
            )
        };
        Self {
            page,
            text,
            muted,
            line,
            change: [series[0], series[series.len() - 1]],
            series: series.into(),
            ramp: ramp.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

/// The form of one shape, in px from the top left of the plot.
#[derive(Debug, Clone, PartialEq)]
pub enum Form {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// A closed form.
    Area(Vec<[f32; 2]>),
    Line {
        points: Vec<[f32; 2]>,
        width: f32,
    },
    Dot {
        x: f32,
        y: f32,
        r: f32,
    },
    /// `y` is the middle of the line.
    Text {
        x: f32,
        y: f32,
        text: String,
        anchor: Anchor,
        size: f32,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub form: Form,
    pub fill: Option<Paint>,
    /// Where the fill goes to when it is a gradient.
    pub fade: Option<Fade>,
    pub stroke: Option<Paint>,
    /// The width of the stroke. A [`Form::Line`] has its own.
    pub width: f32,
    /// The radius of the corners of a box.
    pub round: f32,
    /// The color of thin lines over a box. Paper leaves them out.
    pub hatch: Option<u32>,
}

/// The end of a gradient. An angle of 0 goes up and one of 90 goes right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    pub rgb: u32,
    pub angle: f32,
}

impl Shape {
    fn new(form: Form, fill: Option<Paint>, stroke: Option<Paint>) -> Self {
        Self {
            form,
            fill,
            fade: None,
            stroke,
            width: 1.0,
            round: 0.0,
            hatch: None,
        }
    }
}

/// A place that answers to the pointer.
#[derive(Debug, Clone, PartialEq)]
struct Spot {
    form: Form,
    mark: u32,
    row: u32,
}

/// The shapes of a plot in the order they paint.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    pub width: f32,
    pub height: f32,
    pub shapes: Vec<Shape>,
    /// The part with the marks, as x, y, width and height.
    pub frame: [f32; 4],
    /// Where the script draws, until [`Scene::fill`].
    pub slots: Vec<Slot>,
    spots: Vec<Spot>,
}

impl Scene {
    /// The mark and the row under the point, the top one first.
    pub fn hit(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let spot = self.spot(x, y)?;
        Some((spot.mark as usize, spot.row as usize))
    }

    /// The form that answers to the pointer at the point.
    pub fn form_at(&self, x: f32, y: f32) -> Option<&Form> {
        self.spot(x, y).map(|s| &s.form)
    }

    fn spot(&self, x: f32, y: f32) -> Option<&Spot> {
        self.spots.iter().rev().find(|s| s.form.covers(x, y))
    }
}

impl Form {
    fn covers(&self, px: f32, py: f32) -> bool {
        match self {
            Form::Rect { x, y, w, h } => px >= *x && px <= x + w && py >= *y && py <= y + h,
            Form::Dot { x, y, r } => (px - x).hypot(py - y) <= *r,
            Form::Line { points, .. } => points
                .windows(2)
                .any(|p| segment_distance([px, py], p[0], p[1]) <= HIT),
            Form::Area(points) => {
                let mut inside = false;
                let mut b = points.last().copied().unwrap_or_default();
                for &a in points {
                    if (a[1] > py) != (b[1] > py)
                        && px < (b[0] - a[0]) * (py - a[1]) / (b[1] - a[1]) + a[0]
                    {
                        inside = !inside;
                    }
                    b = a;
                }
                inside
            }
            Form::Text { .. } => false,
        }
    }
}

fn segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// Where a row is on one axis, in the units of the axis.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    At(f64),
    Span(f64, f64),
    /// Part `sub` of `of` parts of the band `band`.
    Slot {
        band: u32,
        sub: u32,
        of: u32,
    },
    Missing,
}

enum Scale {
    Band {
        names: Vec<String>,
        /// The part of a band that stays empty on each side.
        pad: f64,
        /// The first name is at the end, which is the top of a y axis.
        flip: bool,
    },
    /// `lo` is where the axis starts, so it is over `hi` on an axis that is turned around.
    Range { kind: ScaleKind, lo: f64, hi: f64 },
}

impl Scale {
    /// The place on the axis, from 0 at its start to 1 at its end.
    fn at(&self, v: f64) -> Option<f64> {
        let Scale::Range { kind, lo, hi } = self else {
            return None;
        };
        let (v, lo, hi) = if *kind == ScaleKind::Log {
            if v <= 0.0 {
                return None;
            }
            (v.log10(), lo.log10(), hi.log10())
        } else {
            (v, *lo, *hi)
        };
        let t = (v - lo) / (hi - lo);
        t.is_finite().then_some(t)
    }

    fn part(&self, place: Place) -> Option<[f64; 2]> {
        match (self, place) {
            (_, Place::Missing) => None,
            (Scale::Band { names, pad, flip }, Place::Slot { band, sub, of }) => {
                let step = 1.0 / names.len().max(1) as f64;
                let inner = step * (1.0 - 2.0 * pad) / f64::from(of.max(1));
                let from = f64::from(band) * step + step * pad + f64::from(sub) * inner;
                let to = from + inner;
                Some(if *flip {
                    [1.0 - to, 1.0 - from]
                } else {
                    [from, to]
                })
            }
            (_, Place::At(v)) => self.at(v).map(|t| [t, t]),
            // A bar on a log scale starts at 0, which is under every place on it.
            (Scale::Range { kind, .. }, Place::Span(a, b)) if *kind == ScaleKind::Log => {
                Some([self.at(a).unwrap_or(0.0), self.at(b)?])
            }
            (_, Place::Span(a, b)) => Some([self.at(a)?, self.at(b)?]),
            _ => None,
        }
    }

    fn middle(&self, place: Place) -> Option<f64> {
        self.part(place).map(|[a, b]| (a + b) / 2.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    X,
    Y,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::X => "x",
            Side::Y => "y",
        }
    }

    fn point(self, m: &Mark) -> Option<&Column> {
        match self {
            Side::X => m.x.as_ref(),
            Side::Y => m.y.as_ref(),
        }
    }

    fn span(self, m: &Mark) -> Option<(&Column, &Column)> {
        match self {
            Side::X => m.x1.as_ref().zip(m.x2.as_ref()),
            Side::Y => m.y1.as_ref().zip(m.y2.as_ref()),
        }
    }

    /// True when the bars of `m` stand in bands of this axis.
    fn holds_bars(self, m: &Mark) -> bool {
        m.kind == MarkKind::Bar && (self == Side::Y) == m.lies()
    }
}

/// The names of a band axis in the order they show.
#[derive(Default)]
struct Bands {
    names: Vec<String>,
    at: HashMap<String, u32>,
    numbers: HashMap<(u64, bool), u32>,
}

impl Bands {
    fn add(&mut self, name: &str) {
        if !self.at.contains_key(name) {
            self.at.insert(name.into(), self.names.len() as u32);
            self.names.push(name.into());
        }
    }

    fn add_number(&mut self, value: f64, time: bool, domain: &mut HashMap<String, u32>) {
        self.numbers
            .entry(band_key(value, time))
            .or_insert_with(|| {
                let name = label(value, time);
                if let Some(slot) = domain.remove(&name) {
                    return slot;
                }
                let slot = self.names.len() as u32;
                self.names.push(name);
                slot
            });
    }
}

fn band_key(value: f64, time: bool) -> (u64, bool) {
    (if value == 0.0 { 0 } else { value.to_bits() }, time)
}

fn is_band(plot: &Plot, side: Side, set: &AxisSettings) -> Result<bool, String> {
    let mut text = false;
    let mut band = set.scale == Some(ScaleKind::Band);
    for m in &plot.marks {
        text |= side.point(m).is_some_and(Column::is_text);
        band |= side.holds_bars(m) || (m.kind == MarkKind::Rect && !m.has_span());
    }
    if text && matches!(set.scale, Some(k) if k != ScaleKind::Band) {
        let side = side.name();
        return Err(format!(
            "the {side} axis has text, so its scale must be \"band\""
        ));
    }
    Ok(text || band)
}

fn bands(plot: &Plot, side: Side, set: &AxisSettings) -> Bands {
    let mut out = Bands::default();
    if let Some(Domain::Names(names)) = &set.domain {
        names.iter().for_each(|n| out.add(n));
    }
    let mut domain = std::mem::take(&mut out.at);
    let columns: Vec<&Column> = plot.marks.iter().filter_map(|m| side.point(m)).collect();
    if !columns.is_empty() && columns.iter().all(|c| !c.is_text()) {
        let mut values: Vec<(f64, bool)> = Vec::new();
        for c in &columns {
            let time = matches!(c, Column::Num { time: true, .. });
            values.extend((0..c.len()).filter_map(|i| Some((c.num(i)?, time))));
        }
        values.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (value, time) in values {
            out.add_number(value, time, &mut domain);
        }
        return out;
    }
    for c in columns {
        match c {
            Column::Text { names, .. } => {
                for name in names {
                    if let Some(slot) = domain.remove(name) {
                        out.at.insert(name.clone(), slot);
                    } else {
                        out.add(name);
                    }
                }
            }
            Column::Num { time, .. } => {
                (0..c.len())
                    .filter_map(|i| c.num(i))
                    .for_each(|v| out.add_number(v, *time, &mut domain));
            }
        }
    }
    out
}

/// The place in `bands` of each row of `c`.
fn slots(c: &Column, bands: &Bands) -> Vec<u32> {
    let find = |name: &str| bands.at.get(name).copied().unwrap_or(NONE);
    match c {
        Column::Text { names, index } => {
            let at: Vec<u32> = names.iter().map(|n| find(n)).collect();
            let place = |i: &u32| at.get(*i as usize).copied().unwrap_or(NONE);
            index.iter().map(place).collect()
        }
        Column::Num { time, .. } => (0..c.len())
            .map(|i| {
                c.num(i)
                    .and_then(|v| bands.numbers.get(&band_key(v, *time)))
                    .copied()
                    .unwrap_or(NONE)
            })
            .collect(),
    }
}

/// The places of the rows of `m` on one axis, apart from the lengths of bars.
fn places(m: &Mark, side: Side, bands: Option<&Bands>) -> Vec<Place> {
    if let Some((a, b)) = side.span(m).filter(|_| m.kind != MarkKind::Bar) {
        let place = |i| match (a.num(i), b.num(i)) {
            (Some(a), Some(b)) => Place::Span(a, b),
            _ => Place::Missing,
        };
        return (0..m.rows).map(place).collect();
    }
    let Some(c) = side.point(m) else {
        return vec![Place::Missing; m.rows];
    };
    let Some(bands) = bands else {
        return (0..m.rows)
            .map(|i| c.num(i).map_or(Place::Missing, Place::At))
            .collect();
    };
    let slot = |band: u32| match band {
        NONE => Place::Missing,
        band => Place::Slot {
            band,
            sub: 0,
            of: 1,
        },
    };
    slots(c, bands).into_iter().map(slot).collect()
}

/// Gives each bar its part of the band and its length from the bars before it.
fn place_bars(m: &Mark, band: &mut [Place], length: &mut [Place]) {
    if m.group {
        let mut order: HashMap<u32, u32> = HashMap::new();
        let series = |row: usize| match m.color() {
            Some(Column::Text { index, .. }) => index.get(row).copied().unwrap_or(NONE),
            _ => 0,
        };
        for row in 0..m.rows {
            let next = order.len() as u32;
            order.entry(series(row)).or_insert(next);
        }
        for row in 0..m.rows {
            if let (Place::Slot { sub, of, .. }, Some(at)) =
                (&mut band[row], order.get(&series(row)))
            {
                (*sub, *of) = (*at, order.len() as u32);
            }
            if let Place::At(v) = length[row] {
                length[row] = Place::Span(0.0, v);
            }
        }
        return;
    }
    let mut tops: HashMap<u32, [f64; 2]> = HashMap::new();
    for row in 0..m.rows {
        let (Place::Slot { band, .. }, Place::At(v)) = (band[row], length[row]) else {
            continue;
        };
        let top = &mut tops.entry(band).or_default()[usize::from(v < 0.0)];
        length[row] = Place::Span(*top, *top + v);
        *top += v;
    }
}

fn range_scale(
    side: Side,
    set: &AxisSettings,
    marks: &[Mark],
    placed: &[Vec<Place>],
) -> Result<Scale, String> {
    let is_time = |m: &Mark| {
        let columns = [side.point(m), side.span(m).map(|s| s.0)];
        let time = |c: &Column| matches!(c, Column::Num { time: true, .. });
        columns.into_iter().flatten().any(time)
    };
    let kind = match set.scale {
        Some(kind) => kind,
        None if marks.iter().any(is_time) => ScaleKind::Time,
        None => ScaleKind::Linear,
    };
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut exact = true;
    let mut add = |v: f64| {
        let fits = match kind {
            ScaleKind::Log => (1.0 / MAX_NUMBER..=MAX_NUMBER).contains(&v),
            ScaleKind::Time => v.abs() <= MAX_TIME,
            _ => v.abs() <= MAX_NUMBER,
        };
        if fits {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    };
    for (m, places) in marks.iter().zip(placed) {
        exact &= m.kind == MarkKind::Rect;
        for p in places {
            match *p {
                Place::At(v) => add(v),
                Place::Span(a, b) => {
                    add(a);
                    add(b);
                }
                _ => {}
            }
        }
    }
    match &set.domain {
        Some(Domain::Range([a, b])) if a != b && a.abs().max(b.abs()) <= MAX_NUMBER => {
            if kind == ScaleKind::Log && (*a <= 0.0 || *b <= 0.0) {
                return Err("a log scale needs a domain over 0".into());
            }
            if kind == ScaleKind::Time && a.abs().max(b.abs()) > MAX_TIME {
                return Err("the domain is not a time".into());
            }
            return Ok(Scale::Range {
                kind,
                lo: *a,
                hi: *b,
            });
        }
        None => {}
        Some(_) => {
            let side = side.name();
            return Err(format!("the {side} domain must be two different numbers"));
        }
    }
    if lo > hi {
        (lo, hi) = if kind == ScaleKind::Log {
            (1.0, 10.0)
        } else {
            (0.0, 1.0)
        };
    }
    match kind {
        ScaleKind::Log => {
            lo = 10f64.powf(lo.log10().floor());
            hi = 10f64.powf(hi.log10().ceil());
            if lo == hi {
                hi *= 10.0;
            }
        }
        _ if lo == hi => {
            let by = if lo == 0.0 { 1.0 } else { lo.abs() * 0.1 };
            (lo, hi) = (lo - by, hi + by);
        }
        ScaleKind::Linear if !exact => {
            let step = tick_step(hi - lo);
            lo = (lo / step).floor() * step;
            hi = (hi / step).ceil() * step;
        }
        _ => {}
    }
    Ok(Scale::Range { kind, lo, hi })
}

/// The gap between two ticks: 1, 2 or 5 times a power of ten.
fn tick_step(span: f64) -> f64 {
    let raw = (span / TICKS).max(f64::MIN_POSITIVE);
    let power = 10f64.powf(raw.log10().floor());
    let times = match raw / power {
        r if r < 1.5 => 1.0,
        r if r < 3.5 => 2.0,
        r if r < 7.5 => 5.0,
        _ => 10.0,
    };
    times * power
}

/// A number with no more digits than it needs, or a date with its time when it has one.
fn label(v: f64, time: bool) -> String {
    if time && v.abs() <= MAX_TIME {
        let days = (v / DAY_MS).floor();
        let (y, m, d) = from_days(days as i64);
        let minutes = ((v - days * DAY_MS) / 60_000.0) as i64;
        let date = format!("{y:04}-{m:02}-{d:02}");
        return match minutes {
            0 => date,
            _ => format!("{date} {:02}:{:02}", minutes / 60, minutes % 60),
        };
    }
    if v != 0.0 && (v.abs() >= 1e15 || v.abs() < 1e-6) {
        return format!("{v:e}");
    }
    let mut out = format!("{v:.6}");
    if out.contains('.') {
        out.truncate(out.trim_end_matches('0').trim_end_matches('.').len());
    }
    if out == "-0" { "0".into() } else { out }
}

/// A number of an axis, short: 1200000 is 1.2M.
fn short(v: f64) -> String {
    for (unit, sign) in [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e4, "k")] {
        if v.abs() >= unit {
            let unit = if sign == "k" { 1e3 } else { unit };
            return format!("{}{sign}", label((v / unit * 1e3).round() / 1e3, false));
        }
    }
    label(v, false)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn time_ticks(lo: f64, hi: f64) -> Vec<(f64, String)> {
    const SECOND: f64 = 1000.0;
    const MINUTE: f64 = 60.0 * SECOND;
    const HOUR: f64 = 60.0 * MINUTE;
    let raw = (hi - lo) / TICKS;
    let steps = [
        SECOND,
        5.0 * SECOND,
        15.0 * SECOND,
        30.0 * SECOND,
        MINUTE,
        5.0 * MINUTE,
        15.0 * MINUTE,
        30.0 * MINUTE,
        HOUR,
        3.0 * HOUR,
        6.0 * HOUR,
        12.0 * HOUR,
        DAY_MS,
        2.0 * DAY_MS,
        7.0 * DAY_MS,
        14.0 * DAY_MS,
    ];
    let day = |v: f64| from_days((v / DAY_MS).floor() as i64);
    if let Some(step) = steps.into_iter().find(|s| *s >= raw) {
        let mut out = Vec::new();
        let mut at = (lo / step).ceil() * step;
        while at <= hi {
            let (_, m, d) = day(at);
            let text = if step < DAY_MS && at % DAY_MS != 0.0 {
                let s = (at.rem_euclid(DAY_MS) / SECOND) as u32;
                let (h, m) = (s / 3600, s / 60 % 60);
                if step < MINUTE {
                    format!("{h:02}:{m:02}:{:02}", s % 60)
                } else {
                    format!("{h:02}:{m:02}")
                }
            } else {
                format!("{} {d}", MONTHS[(m as usize - 1).min(11)])
            };
            out.push((at, text));
            at += step;
        }
        return out;
    }
    let months = [1, 3, 6, 12, 24, 60, 120, 240, 600];
    let step = months
        .into_iter()
        .find(|m| f64::from(*m) * 30.4 * DAY_MS >= raw);
    let step = step.map_or(
        (raw / (30.4 * DAY_MS)) as i64 / 1200 * 1200 + 1200,
        i64::from,
    );
    let (y, m, _) = day(lo);
    let mut month = (i64::from(y) * 12 + i64::from(m) - 1).div_euclid(step) * step;
    let mut out = Vec::new();
    loop {
        let (y, m) = (month.div_euclid(12), month.rem_euclid(12));
        let at = to_days((y as i32, m as u32 + 1, 1)) as f64 * DAY_MS;
        if at > hi || out.len() == MAX_TICKS {
            return out;
        }
        if at >= lo {
            let text = if m == 0 || step >= 12 {
                y.to_string()
            } else {
                MONTHS[m as usize].to_string()
            };
            out.push((at, text));
        }
        month += step;
    }
}

fn ticks(scale: &Scale) -> Vec<(f64, String)> {
    let Scale::Range { kind, lo, hi } = scale else {
        return Vec::new();
    };
    let (a, b) = (lo.min(*hi), lo.max(*hi));
    match kind {
        ScaleKind::Time => time_ticks(a, b),
        ScaleKind::Log => {
            let (from, to) = (a.log10().ceil() as i32, b.log10().floor() as i32);
            let step = ((to - from) / 6 + 1).max(1) as usize;
            let powers = (from..=to)
                .step_by(step)
                .take(MAX_TICKS)
                .map(|e| 10f64.powi(e));
            powers.map(|v| (v, short(v))).collect()
        }
        _ => {
            let step = tick_step(b - a);
            let first = (a / step - 1e-9).ceil() as i64;
            let last = (b / step + 1e-9).floor() as i64;
            let at = (first..=last).take(MAX_TICKS).map(|i| i as f64 * step);
            at.map(|v| (v, short(v))).collect()
        }
    }
}

/// Turns places on the axes into px.
#[derive(Clone, Copy)]
struct Frame {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    polar: bool,
}

impl Frame {
    fn radius(&self) -> f64 {
        self.w.min(self.h) / 2.0
    }

    fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    fn point(&self, tx: f64, ty: f64) -> [f32; 2] {
        if self.polar {
            let (cx, cy) = self.center();
            let (sin, cos) = (tx * TAU).sin_cos();
            let r = ty.max(0.0) * self.radius();
            return [(cx + r * sin) as f32, (cy - r * cos) as f32];
        }
        [
            (self.x + tx * self.w) as f32,
            (self.y + (1.0 - ty) * self.h) as f32,
        ]
    }

    /// The part of the plot over a part of both axes. `None` when nothing is left.
    fn area(&self, x: [f64; 2], y: [f64; 2], gap: f64) -> Option<Region> {
        let cut = |[from, to]: [f64; 2]| {
            let (a, b) = (from.min(to).max(0.0), from.max(to).min(1.0));
            // A box that only touches the edge is outside, but a box with no size may show.
            (a < b || (a == b && from == to)).then_some((a, b))
        };
        let ((x1, x2), (y1, y2)) = (cut(x)?, cut(y)?);
        if self.polar {
            let (cx, cy) = self.center();
            return (y2 > 0.0 && x1 < x2).then(|| Region::Circle {
                x: cx as f32,
                y: cy as f32,
                r: (y2 * self.radius()) as f32,
                inner: (y1 * self.radius()) as f32,
                from: x1 as f32,
                to: x2 as f32,
            });
        }
        let shrink = |size: f64| if size > 3.0 * gap { size - gap } else { size };
        let (w, h) = ((x2 - x1) * self.w, (y2 - y1) * self.h);
        Some(Region::Box {
            x: (self.x + x1 * self.w) as f32,
            y: (self.y + (1.0 - y2) * self.h) as f32,
            w: shrink(w) as f32,
            h: shrink(h) as f32,
        })
    }
}

/// The color of each row of a mark.
enum Colors<'a> {
    One(u32),
    Names(&'a [u32], Vec<u32>),
    Numbers(&'a [f64], &'a ColorScale),
}

impl Colors<'_> {
    fn at(&self, row: usize) -> Option<u32> {
        match self {
            Colors::One(c) => Some(*c),
            Colors::Names(index, colors) => colors.get(*index.get(row)? as usize).copied(),
            Colors::Numbers(values, scale) => scale.of(*values.get(row)?),
        }
    }
}

/// What the colors of a plot stand for.
struct ColorScale {
    names: Bands,
    series: Vec<u32>,
    other: u32,
    range: Option<(f64, f64)>,
    ramp: Vec<u32>,
    /// The colors of the theme by name.
    theme: Theme,
}

impl ColorScale {
    fn new(plot: &Plot, look: &PlotLook) -> Result<Self, String> {
        let set = &plot.settings.color;
        let theme = theme(look);
        let custom = match &set.range {
            Some(colors) => Some(
                colors
                    .iter()
                    .map(|c| named(&theme, c))
                    .collect::<Result<Vec<_>, _>>()?,
            )
            .filter(|c| !c.is_empty()),
            None => None,
        };
        let mut names = Bands::default();
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        if let Some(Domain::Names(list)) = &set.domain {
            list.iter().for_each(|n| names.add(n));
        }
        for m in &plot.marks {
            for c in [&m.fill, &m.stroke].into_iter().flatten() {
                match c {
                    Column::Text { names: list, .. } => {
                        let plain = list.iter().filter(|n| !n.starts_with('#'));
                        plain.for_each(|n| names.add(n));
                    }
                    Column::Num { values, .. } => {
                        for v in values.iter().filter(|v| v.abs() <= MAX_NUMBER) {
                            (lo, hi) = (lo.min(*v), hi.max(*v));
                        }
                    }
                }
            }
        }
        let range = match set.domain {
            Some(Domain::Range([a, b])) => Some((a, b)),
            _ => (lo <= hi).then_some((lo, hi)),
        };
        Ok(Self {
            names,
            series: custom.clone().unwrap_or_else(|| look.series.clone()),
            other: look.muted,
            range,
            ramp: custom.unwrap_or_else(|| look.ramp.clone()),
            theme,
        })
    }

    fn name(&self, name: &str) -> Result<u32, String> {
        if name.starts_with('#') {
            return named(&self.theme, name);
        }
        Ok(self.of_name(name))
    }

    /// The color of a name that is no color.
    fn of_name(&self, name: &str) -> u32 {
        let at = self.names.at.get(name).copied().unwrap_or(NONE);
        // A color never stands for two names, so the names past the list share one gray.
        *self.series.get(at as usize).unwrap_or(&self.other)
    }

    fn of(&self, v: f64) -> Option<u32> {
        let (lo, hi) = self.range.filter(|_| v.is_finite())?;
        let t = if hi == lo { 0.5 } else { (v - lo) / (hi - lo) };
        Some(ramp(&self.ramp, t))
    }

    fn colors<'a>(&'a self, c: Option<&'a Column>, or: u32) -> Result<Colors<'a>, String> {
        Ok(match c {
            None => Colors::One(or),
            Some(Column::Text { names, index }) => {
                let colors = names
                    .iter()
                    .map(|n| self.name(n))
                    .collect::<Result<_, _>>()?;
                Colors::Names(index, colors)
            }
            Some(Column::Num { values, .. }) => Colors::Numbers(values, self),
        })
    }
}

type Theme = [(&'static str, u32); 4];

fn theme(look: &PlotLook) -> Theme {
    [
        ("#text", look.text),
        ("#muted", look.muted),
        ("#line", look.line),
        ("#page", look.page),
    ]
}

/// The color of `theme` with this name, else what `hex` gives.
fn named(theme: &[(&str, u32)], name: &str) -> Result<u32, String> {
    let found = theme.iter().find(|(n, _)| *n == name);
    found.map_or_else(|| hex(name), |(_, color)| Ok(*color))
}

/// The color of `#rgb` or `#rrggbb`.
fn hex(s: &str) -> Result<u32, String> {
    let digits = s.strip_prefix('#').unwrap_or_default();
    let long = match digits.len() {
        3 => digits.chars().flat_map(|c| [c, c]).collect(),
        6 => digits.to_string(),
        _ => String::new(),
    };
    u32::from_str_radix(&long, 16).map_err(|_| format!("\"{s}\" is not a color such as #1b6ca8"))
}

fn ramp(stops: &[u32], t: f64) -> u32 {
    let at = t.clamp(0.0, 1.0) * stops.len().saturating_sub(1) as f64;
    let i = (at as usize).min(stops.len().saturating_sub(2));
    let (a, b) = (stops[i], stops[(i + 1).min(stops.len() - 1)]);
    mix(a, b, at - i as f64)
}

fn mix(a: u32, b: u32, t: f64) -> u32 {
    let part = |shift: u32| {
        let (a, b) = (f64::from(a >> shift & 255), f64::from(b >> shift & 255));
        ((a + (b - a) * t).round() as u32) << shift
    };
    part(16) | part(8) | part(0)
}

/// Black or white, the one that reads better on `rgb`.
fn ink_on(rgb: u32) -> u32 {
    let part = |shift: u32| (f64::from(rgb >> shift & 255) / 255.0).powf(2.2);
    let light = 0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0);
    if light > 0.36 { 0x0B0B0B } else { 0xFFFFFF }
}

fn text_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * size * CHAR
}

/// `text` cut to `width` px, or `None` when not even three chars fit.
fn fit(text: &str, width: f32, size: f32) -> Option<String> {
    let room = (width / (size * CHAR)) as usize;
    let len = text.chars().count();
    if len <= room {
        return (len > 0).then(|| text.into());
    }
    (room >= 3).then(|| {
        let mut out: String = text.chars().take(room - 1).collect();
        out.push('\u{2026}');
        out
    })
}

struct Painter<'a> {
    scene: Scene,
    /// The texts of the mark at work. They go over all its forms, so they paint together.
    texts: Vec<Shape>,
    look: &'a PlotLook,
    frame: Frame,
}

impl Painter<'_> {
    fn push(&mut self, form: Form, fill: Option<Paint>, stroke: Option<Paint>) {
        self.scene.shapes.push(Shape::new(form, fill, stroke));
    }

    fn push_faded(&mut self, form: Form, fill: Paint, fade: Option<Fade>, edge: Option<Paint>) {
        let shape = Shape::new(form, Some(fill), edge);
        self.scene.shapes.push(Shape { fade, ..shape });
    }

    fn end_mark(&mut self) {
        self.scene.shapes.append(&mut self.texts);
    }

    fn text(&mut self, at: [f32; 2], text: String, anchor: Anchor, rgb: u32, alpha: f32) {
        let form = Form::Text {
            x: at[0],
            y: at[1],
            text,
            anchor,
            size: FONT,
        };
        let shape = Shape::new(form, Some(Paint { rgb, alpha }), None);
        self.texts.push(shape);
    }

    fn line(&mut self, points: Vec<[f32; 2]>, width: f32, rgb: u32, alpha: f32) {
        let form = Form::Line { points, width };
        self.push(form, None, Some(Paint { rgb, alpha }));
    }

    fn slot(&mut self, mark: usize, rows: Vec<u32>, region: Region, rgb: u32, edge: Option<Paint>) {
        self.scene.slots.push(Slot {
            mark: mark as u32,
            rows,
            region,
            rgb,
            edge: edge.map(|p| p.rgb),
            at: self.scene.shapes.len(),
        });
    }

    fn spot(&mut self, form: Form, mark: usize, row: usize) {
        self.scene.spots.push(Spot {
            form,
            mark: mark as u32,
            row: row as u32,
        });
    }
}

/// The shapes of `plot` at `width` px. `height` is for a plot that sets none.
pub fn layout_plot(
    plot: &Plot,
    width: f32,
    height: Option<f32>,
    look: &PlotLook,
) -> Result<Scene, String> {
    let set = &plot.settings;
    let width = plot.width(width);
    let height = match (set.height, height) {
        (None, Some(height)) => height.clamp(MIN_SIZE, MAX_SIZE),
        _ => plot.height(),
    };
    if let Some(flame) = &plot.flame {
        return flame::paper(flame, set, [width, height], look);
    }
    let colors = ColorScale::new(plot, look)?;

    let mut axes = Vec::with_capacity(2);
    let (band_x, band_y) = (
        is_band(plot, Side::X, &set.x)?.then(|| bands(plot, Side::X, &set.x)),
        is_band(plot, Side::Y, &set.y)?.then(|| bands(plot, Side::Y, &set.y)),
    );
    let mut xs: Vec<Vec<Place>> = Vec::new();
    let mut ys: Vec<Vec<Place>> = Vec::new();
    for m in &plot.marks {
        let mut x = places(m, Side::X, band_x.as_ref());
        let mut y = places(m, Side::Y, band_y.as_ref());
        if m.kind == MarkKind::Bar {
            let (band, length) = if m.lies() {
                (&mut y, &mut x)
            } else {
                (&mut x, &mut y)
            };
            if m.rows > 0 && matches!(length[0], Place::Slot { .. }) {
                return Err("bar: x or y must be numbers".into());
            }
            place_bars(m, band, length);
        }
        xs.push(x);
        ys.push(y);
    }
    let bars = plot.marks.iter().any(|m| m.kind == MarkKind::Bar);
    for (side, set, bands, placed) in [
        (Side::X, &set.x, band_x, &xs),
        (Side::Y, &set.y, band_y, &ys),
    ] {
        axes.push(match bands {
            Some(b) => Scale::Band {
                names: b.names,
                pad: if bars && !plot.settings.polar {
                    0.1
                } else {
                    0.0
                },
                flip: side == Side::Y && !plot.settings.polar,
            },
            None => range_scale(side, set, &plot.marks, placed)?,
        });
    }
    let (sx, sy) = (&axes[0], &axes[1]);

    let mut paint = Painter {
        scene: Scene {
            width,
            height,
            ..Scene::default()
        },
        texts: Vec::new(),
        look,
        frame: Frame {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            polar: set.polar,
        },
    };
    let top = legend(&mut paint, plot, &colors, [sx, sy], width);
    let f = frame(plot, [sx, sy], width, height, top);
    paint.frame = f;
    paint.scene.frame = [f.x, f.y, f.w, f.h].map(|v| v as f32);
    if set.polar {
        polar_axes(&mut paint, plot, sx, sy);
    } else {
        draw_axes(&mut paint, plot, sx, sy);
    }
    paint.end_mark();
    for (i, m) in plot.marks.iter().enumerate() {
        draw_mark(&mut paint, i, m, [sx, sy], [&xs[i], &ys[i]], &colors)?;
        paint.end_mark();
    }
    Ok(paint.scene)
}

fn shown(set: &AxisSettings) -> bool {
    set.show.unwrap_or(true)
}

/// The names or the ticks of an axis, each at its place from 0 to 1.
fn marks_of(scale: &Scale) -> Vec<(f64, String)> {
    match scale {
        Scale::Band { names, flip, .. } => {
            let step = 1.0 / names.len().max(1) as f64;
            let at = |i: usize| {
                let t = (i as f64 + 0.5) * step;
                if *flip { 1.0 - t } else { t }
            };
            let names = names.iter().enumerate();
            names.map(|(i, n)| (at(i), n.clone())).collect()
        }
        scale => {
            let place = |(v, text)| Some((scale.at(v)?, text));
            let on = |(t, _): &(f64, String)| (-1e-6..=1.0 + 1e-6).contains(t);
            ticks(scale)
                .into_iter()
                .filter_map(place)
                .filter(on)
                .collect()
        }
    }
}

fn frame(plot: &Plot, [sx, sy]: [&Scale; 2], width: f32, height: f32, top: f32) -> Frame {
    let set = &plot.settings;
    let mut left = 0.0;
    let mut right = 0.0;
    let mut bottom = 0.0;
    let mut head = top;
    if set.polar {
        let names = shown(&set.x) && matches!(sx, Scale::Band { .. });
        let pad = if names { FONT * 2.0 } else { 2.0 };
        (left, right, bottom, head) = (pad, pad, pad, top + pad);
    } else {
        if shown(&set.y) {
            let labels = marks_of(sy);
            let widest = labels.iter().map(|(_, t)| text_width(t, FONT));
            left = widest.fold(0.0, f32::max).min(width / 3.0) + PAD;
            head += FONT / 2.0;
            if set.y.label.is_some() {
                head += LEGEND_ROW;
            }
        }
        if shown(&set.x) {
            bottom = FONT + 2.0 * PAD;
            if set.x.label.is_some() {
                bottom += FONT + PAD;
            }
            if !matches!(sx, Scale::Band { .. }) {
                let last = marks_of(sx).pop();
                right = last.map_or(0.0, |(_, t)| text_width(&t, FONT) / 2.0);
            }
        }
    }
    Frame {
        x: f64::from(left),
        y: f64::from(head),
        w: f64::from((width - left - right).max(1.0)),
        h: f64::from((height - head - bottom).max(1.0)),
        polar: set.polar,
    }
}

fn draw_axes(paint: &mut Painter, plot: &Plot, sx: &Scale, sy: &Scale) {
    let set = &plot.settings;
    let look = paint.look;
    let f = paint.frame;
    let (x0, y0) = (f.x as f32, f.y as f32);
    let (x1, y1) = (x0 + f.w as f32, y0 + f.h as f32);
    let wide = |y: f32| vec![[x0, y], [x1, y]];
    if shown(&set.y) {
        let band = matches!(sy, Scale::Band { .. });
        let mut last = f32::INFINITY;
        for (t, text) in marks_of(sy) {
            let y = f.point(0.0, t)[1];
            if !band {
                paint.line(wide(y), 1.0, look.line, 1.0);
            }
            if (last - y).abs() < FONT * 1.2 {
                continue;
            }
            last = y;
            if let Some(text) = fit(&text, x0 - PAD, FONT) {
                paint.text([x0 - PAD, y], text, Anchor::End, look.muted, 1.0);
            }
        }
        if let Some(text) = &set.y.label {
            let at = [0.0, y0 - LEGEND_ROW / 2.0 - FONT / 2.0];
            paint.text(at, text.clone(), Anchor::Start, look.muted, 1.0);
        }
    }
    if shown(&set.x) {
        paint.line(wide(y1), 1.0, look.line, 1.0);
        let marks = marks_of(sx);
        let band = matches!(sx, Scale::Band { .. });
        let room = f.w as f32 / marks.len().max(1) as f32;
        let mut free = f32::NEG_INFINITY;
        for (t, text) in marks {
            let x = f.point(t, 0.0)[0];
            let text = if band && text_width(&text, FONT) > room {
                // A name keeps at least eight chars, and the names it covers go away.
                fit(&text, room.max(8.0 * FONT * CHAR), FONT).unwrap_or(text)
            } else {
                text
            };
            let half = text_width(&text, FONT) / 2.0;
            if x - half < free {
                continue;
            }
            free = x + half + PAD;
            let at = [x, y1 + PAD + FONT / 2.0];
            paint.text(at, text, Anchor::Middle, look.muted, 1.0);
        }
        if let Some(text) = &set.x.label {
            let at = [(x0 + x1) / 2.0, y1 + 2.0 * PAD + FONT * 1.5];
            paint.text(at, text.clone(), Anchor::Middle, look.muted, 1.0);
        }
    }
}

fn polar_axes(paint: &mut Painter, plot: &Plot, sx: &Scale, sy: &Scale) {
    let look = paint.look;
    let f = paint.frame;
    let ring =
        |t: f64| -> Vec<[f32; 2]> { (0..=90).map(|i| f.point(f64::from(i) / 90.0, t)).collect() };
    if shown(&plot.settings.y) && !matches!(sy, Scale::Band { .. }) {
        for (t, text) in marks_of(sy).into_iter().filter(|(t, _)| *t > 0.0) {
            paint.line(ring(t), 1.0, look.line, 1.0);
            let [x, y] = f.point(0.0, t);
            paint.text(
                [x + 3.0, y + FONT / 2.0],
                text,
                Anchor::Start,
                look.muted,
                1.0,
            );
        }
    }
    if let (true, Scale::Band { .. }) = (shown(&plot.settings.x), sx) {
        for (t, text) in marks_of(sx) {
            let [x, y] = f.point(t, 1.0 + f64::from(FONT) / f.radius());
            let anchor = match (t * TAU).sin() {
                s if s > 0.2 => Anchor::Start,
                s if s < -0.2 => Anchor::End,
                _ => Anchor::Middle,
            };
            paint.text([x, y], text, anchor, look.muted, 1.0);
        }
    }
}

/// Draws what the colors stand for and gives the px it takes at the top.
fn legend(
    paint: &mut Painter,
    plot: &Plot,
    colors: &ColorScale,
    axes: [&Scale; 2],
    width: f32,
) -> f32 {
    let look = paint.look;
    let wish = plot.settings.color.legend;
    let names = &colors.names.names;
    let on_axis = |s: &&Scale| matches!(s, Scale::Band { names: n, .. } if n == names);
    let few = names.len() > 1 && names.len() <= LEGEND_MAX;
    let mid = LEGEND_ROW / 2.0 - 2.0;
    if !names.is_empty() && wish.unwrap_or(few && !axes.iter().any(on_axis)) {
        let (mut x, mut y) = (0.0, mid);
        for name in names.iter().take(LEGEND_MAX) {
            let text = fit(name, width / 2.0, FONT).unwrap_or_default();
            let w = SWATCH + 4.0 + text_width(&text, FONT) + 2.0 * PAD;
            if x > 0.0 && x + w > width {
                (x, y) = (0.0, y + LEGEND_ROW);
            }
            let form = Form::Rect {
                x,
                y: y - SWATCH / 2.0,
                w: SWATCH,
                h: SWATCH,
            };
            let rgb = colors.name(name).unwrap_or(look.muted);
            paint.push(form, Some(Paint { rgb, alpha: 1.0 }), None);
            let at = [x + SWATCH + 4.0, y];
            paint.text(at, text, Anchor::Start, look.muted, 1.0);
            x += w;
        }
        return y + LEGEND_ROW / 2.0 + PAD;
    }
    let Some((lo, hi)) = colors.range.filter(|_| wish == Some(true)) else {
        return 0.0;
    };
    const STEPS: u32 = 48;
    let (low, high) = (short(lo), short(hi));
    let from = text_width(&low, FONT) + PAD;
    let cell = 120.0 / STEPS as f32;
    paint.text([0.0, mid], low, Anchor::Start, look.muted, 1.0);
    for i in 0..STEPS {
        let rgb = ramp(&colors.ramp, f64::from(i) / f64::from(STEPS - 1));
        let form = Form::Rect {
            x: from + i as f32 * cell,
            y: mid - SWATCH / 2.0,
            w: cell,
            h: SWATCH,
        };
        paint.push(form, Some(Paint { rgb, alpha: 1.0 }), None);
    }
    let at = [from + 120.0 + PAD, mid];
    paint.text(at, high, Anchor::Start, look.muted, 1.0);
    LEGEND_ROW + PAD
}

fn draw_mark(
    paint: &mut Painter,
    at: usize,
    m: &Mark,
    [sx, sy]: [&Scale; 2],
    [xs, ys]: [&[Place]; 2],
    colors: &ColorScale,
) -> Result<(), String> {
    let look = paint.look;
    let f = paint.frame;
    let or = match m.kind {
        MarkKind::Text => look.text,
        MarkKind::Rule => look.muted,
        _ => look.series.first().copied().unwrap_or(look.text),
    };
    let fills = colors.colors(m.color(), or)?;
    let edges = match &m.stroke {
        Some(c) => Some(colors.colors(Some(c), or)?),
        None => None,
    };
    let fade = match &m.fade {
        Some((to, angle)) => Some(Fade {
            rgb: named(&colors.theme, to)?,
            angle: *angle,
        }),
        None => None,
    };
    let alpha = m.opacity.clamp(0.0, 1.0);
    let painted = |rgb: u32| Paint { rgb, alpha };
    let edge = |row: usize| edges.as_ref().and_then(|e| e.at(row)).map(painted);
    let text = |row: usize| m.text.as_ref().and_then(|c| c.text(row));
    let inside = |t: f64| (-1e-9..=1.0 + 1e-9).contains(&t);
    let middle = |row: usize| {
        let (tx, ty) = (sx.middle(xs[row])?, sy.middle(ys[row])?);
        (f.polar || (inside(tx) && inside(ty))).then(|| f.point(tx, ty))
    };
    match m.kind {
        MarkKind::Bar | MarkKind::Rect => {
            for row in 0..m.rows {
                let (Some(tx), Some(ty)) = (sx.part(xs[row]), sy.part(ys[row])) else {
                    continue;
                };
                let (Some(rgb), Some(region)) = (fills.at(row), f.area(tx, ty, 1.0)) else {
                    continue;
                };
                let Some(form) = region.form() else {
                    continue;
                };
                // Neighbor wedges have no gap, so a line of the page keeps them apart.
                let page = Paint {
                    rgb: look.page,
                    alpha: 1.0,
                };
                let line = edge(row).or_else(|| f.polar.then_some(page));
                if m.draws {
                    paint.slot(at, vec![row as u32], region, rgb, line);
                } else {
                    paint.push_faded(form.clone(), painted(rgb), fade, line);
                }
                if let Some(text) = text(row) {
                    let seen = [tx, ty].map(|part| part.map(|t| t.clamp(0.0, 1.0)));
                    label_area(paint, m, &form, rgb, text, seen);
                }
                paint.spot(form, at, row);
            }
        }
        MarkKind::Line => {
            let mut lines: Vec<(u32, Vec<[f32; 2]>, Vec<u32>)> = Vec::new();
            let mut open: HashMap<u32, usize> = HashMap::new();
            for row in 0..m.rows {
                let series = match m.color() {
                    Some(Column::Text { index, .. }) => index[row],
                    _ => 0,
                };
                let (Some(p), Some(rgb)) = (middle(row), fills.at(row)) else {
                    open.remove(&series);
                    continue;
                };
                let line = *open.entry(series).or_insert_with(|| {
                    lines.push((rgb, Vec::new(), Vec::new()));
                    lines.len() - 1
                });
                lines[line].1.push(p);
                lines[line].2.push(row as u32);
                let [x, y] = p;
                paint.spot(Form::Dot { x, y, r: HIT + 2.0 }, at, row);
                if let Some(text) = text(row) {
                    paint.text([x, y - FONT], text, Anchor::Middle, look.text, alpha);
                }
            }
            for (rgb, mut points, rows) in lines {
                if f.polar && matches!(sx, Scale::Band { .. }) && points.len() > 2 {
                    points.push(points[0]);
                }
                if points.len() < 2 {
                    continue;
                }
                if m.draws {
                    paint.slot(at, rows, Region::Points(points), rgb, None);
                } else {
                    paint.line(points, 2.0, rgb, alpha);
                }
            }
        }
        MarkKind::Dot => {
            for row in 0..m.rows {
                let (Some([x, y]), Some(rgb)) = (middle(row), fills.at(row)) else {
                    continue;
                };
                let r =
                    m.r.as_ref()
                        .map_or(Some(DOT_R), |c| c.num(row).map(|r| r as f32));
                let Some(r) = r.filter(|r| *r > 0.0) else {
                    continue;
                };
                let r = r.min(MAX_SIZE);
                if m.draws {
                    paint.slot(
                        at,
                        vec![row as u32],
                        Region::circle(x, y, r),
                        rgb,
                        edge(row),
                    );
                } else {
                    paint.push_faded(Form::Dot { x, y, r }, painted(rgb), fade, edge(row));
                }
                paint.spot(
                    Form::Dot {
                        x,
                        y,
                        r: r.max(HIT),
                    },
                    at,
                    row,
                );
                if let Some(text) = text(row) {
                    let above = [x, y - r - FONT * 0.8];
                    paint.text(above, text, Anchor::Middle, look.text, alpha);
                }
            }
        }
        MarkKind::Text => {
            for row in 0..m.rows {
                if let (Some(p), Some(rgb), Some(text)) = (middle(row), fills.at(row), text(row)) {
                    let half = text_width(&text, FONT) / 2.0;
                    let region = Region::Box {
                        x: p[0] - half,
                        y: p[1] - FONT / 2.0,
                        w: 2.0 * half,
                        h: FONT,
                    };
                    let Some(form) = region.form() else {
                        continue;
                    };
                    if m.draws {
                        paint.slot(at, vec![row as u32], region, rgb, None);
                    }
                    paint.text(p, text, Anchor::Middle, rgb, alpha);
                    paint.spot(form, at, row);
                }
            }
        }
        MarkKind::Rule => {
            for row in 0..m.rows {
                let (Some(tx), Some(ty)) = (sx.part(xs[row]), sy.part(ys[row])) else {
                    continue;
                };
                let Some(rgb) = fills.at(row) else {
                    continue;
                };
                // The part that is a band or a point stands still at its middle.
                let still = |p: Place, [a, b]: [f64; 2]| match p {
                    Place::Span(..) => [a.clamp(0.0, 1.0), b.clamp(0.0, 1.0)],
                    _ => [(a + b) / 2.0; 2],
                };
                let (tx, ty) = (still(xs[row], tx), still(ys[row], ty));
                if !inside(tx[0]) || !inside(ty[0]) {
                    continue;
                }
                let steps = if f.polar && tx[0] != tx[1] { 60 } else { 1 };
                let points: Vec<_> = (0..=steps)
                    .map(|i| {
                        let t = f64::from(i) / f64::from(steps);
                        f.point(tx[0] + (tx[1] - tx[0]) * t, ty[0] + (ty[1] - ty[0]) * t)
                    })
                    .collect();
                if let (Some(text), Some([x, y])) = (text(row), points.last().copied()) {
                    paint.text([x, y - FONT * 0.8], text, Anchor::End, look.muted, alpha);
                }
                if m.draws {
                    paint.slot(
                        at,
                        vec![row as u32],
                        Region::Points(points.clone()),
                        rgb,
                        None,
                    );
                } else {
                    paint.line(points.clone(), 1.5, rgb, alpha);
                }
                paint.spot(Form::Line { points, width: 1.5 }, at, row);
            }
        }
    }
    Ok(())
}

/// The text of a box: in it, or past the end of a bar.
fn label_area(
    paint: &mut Painter,
    m: &Mark,
    form: &Form,
    rgb: u32,
    text: String,
    [tx, ty]: [[f64; 2]; 2],
) {
    let color = paint.look.text;
    let f = paint.frame;
    match form {
        Form::Rect { x, y, w, h } if m.kind == MarkKind::Bar && !stacked(m) => {
            let (at, anchor) = if m.lies() {
                ([x + w + 4.0, y + h / 2.0], Anchor::Start)
            } else {
                ([x + w / 2.0, y - FONT * 0.7], Anchor::Middle)
            };
            paint.text(at, text, anchor, color, 1.0);
        }
        Form::Rect { x, y, w, h } => {
            if *h < FONT {
                return;
            }
            // A heatmap cell and a bar have the text in the middle, a wide box at its start.
            let wide = m.has_span();
            if let Some(text) = fit(&text, w - 8.0, FONT) {
                let (at, anchor) = if wide {
                    (x + 4.0, Anchor::Start)
                } else {
                    (x + w / 2.0, Anchor::Middle)
                };
                paint.text([at, y + h / 2.0], text, anchor, ink_on(rgb), 1.0);
            }
        }
        _ => {
            let (mx, my) = ((tx[0] + tx[1]) / 2.0, (ty[0] + ty[1]) / 2.0);
            let whole = (tx[1] - tx[0]).abs() > 0.999;
            let my = if whole && ty[0].min(ty[1]) <= 0.0 {
                0.0
            } else {
                my
            };
            let depth = ((ty[1] - ty[0]).abs() * f.radius()) as f32;
            let arc = ((tx[1] - tx[0]).abs() * TAU * my * f.radius()) as f32;
            let room = if whole {
                2.0 * depth
            } else {
                // Level text runs along the ring at the top and across it at the sides.
                let (sin, cos) = (mx * TAU).sin_cos();
                let (sin, cos) = (sin.abs() as f32, cos.abs() as f32);
                let across = (depth - FONT * cos) / sin.max(1e-3);
                let bend = 2.0 * (2.0 * (my * f.radius()) as f32 * (depth - FONT).max(0.0)).sqrt();
                across.min(arc.min(bend) / cos.max(1e-3))
            };
            if !whole && arc < FONT * 1.3 {
                return;
            }
            if let Some(text) = fit(&text, room - 4.0, FONT) {
                paint.text(f.point(mx, my), text, Anchor::Middle, ink_on(rgb), 1.0);
            }
        }
    }
}

/// True when bars can stand on each other, so the end of one is not free for a text.
fn stacked(m: &Mark) -> bool {
    !m.group
        && m.color()
            .is_some_and(|c| matches!(c, Column::Text { names, .. } if names.len() > 1))
}

/// Paths with values as a tree of boxes, each as wide as its part of the whole.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    nodes: Vec<TreeBox>,
}

/// One box. `x1` and `x2` are from 0 to 1 of the whole.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeBox {
    /// The path from the top, empty for the whole.
    pub id: String,
    pub name: String,
    pub depth: u32,
    pub value: f64,
    pub x1: f64,
    pub x2: f64,
}

impl Tree {
    /// The parts of a path stand between `;` when one of the paths has it, else between `/`.
    pub fn new<'a>(rows: impl Iterator<Item = (&'a str, f64)> + Clone) -> Self {
        Self::try_new(rows, usize::MAX).unwrap()
    }

    /// Limits the space for boxes and their names, counting each shared prefix once.
    pub fn try_new<'a>(
        rows: impl Iterator<Item = (&'a str, f64)> + Clone,
        mut bytes: usize,
    ) -> Option<Self> {
        struct Node<'a> {
            name: &'a str,
            id_len: usize,
            value: f64,
            kids: Vec<usize>,
            depth: u32,
        }
        let sign = if rows.clone().any(|(p, _)| p.contains(';')) {
            ';'
        } else {
            '/'
        };
        let root = Node {
            name: "all",
            id_len: 0,
            value: 0.0,
            kids: Vec::new(),
            depth: 0,
        };
        bytes = bytes.checked_sub(size_of::<TreeBox>() + root.name.len())?;
        let mut nodes = vec![root];
        let mut at: HashMap<(usize, &str), usize> = HashMap::new();
        for (path, value) in rows.filter(|(_, v)| v.is_finite() && *v > 0.0) {
            nodes[0].value += value;
            let mut here = 0;
            for name in path.split(sign).filter(|p| !p.is_empty()) {
                let next = if let Some(&next) = at.get(&(here, name)) {
                    next
                } else {
                    let id_len = nodes[here].id_len + usize::from(here != 0) + name.len();
                    bytes = bytes.checked_sub(size_of::<TreeBox>() + name.len() + id_len)?;
                    let depth = nodes[here].depth + 1;
                    nodes.push(Node {
                        name,
                        id_len,
                        value: 0.0,
                        kids: Vec::new(),
                        depth,
                    });
                    let next = nodes.len() - 1;
                    nodes[here].kids.push(next);
                    at.insert((here, name), next);
                    next
                };
                nodes[next].value += value;
                here = next;
            }
        }
        let whole = nodes[0].value;
        let mut out = Vec::with_capacity(nodes.len());
        if whole <= 0.0 {
            return Some(Self { nodes: out });
        }
        let mut open = vec![(0, 0.0, String::new())];
        while let Some((i, from, id)) = open.pop() {
            let mut kids = std::mem::take(&mut nodes[i].kids);
            kids.sort_by(|a, b| nodes[*b].value.total_cmp(&nodes[*a].value));
            let mut x = from;
            for kid in kids {
                let name = nodes[kid].name;
                let id = match id.as_str() {
                    "" => name.to_string(),
                    id => format!("{id}{sign}{name}"),
                };
                open.push((kid, x, id));
                x += nodes[kid].value;
            }
            let n = &nodes[i];
            out.push(TreeBox {
                id,
                name: n.name.into(),
                depth: n.depth,
                value: n.value,
                x1: from / whole,
                x2: ((from + n.value) / whole).min(1.0),
            });
        }
        out.sort_by(|a, b| (b.x2 - b.x1).total_cmp(&(a.x2 - a.x1)));
        Some(Self { nodes: out })
    }

    /// The boxes in the part `view` of the whole that are wide enough to see, widest first.
    pub fn boxes(&self, view: [f64; 2]) -> impl Iterator<Item = &TreeBox> {
        let clean = |v: f64| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let (a, b) = (clean(view[0]), clean(view[1]));
        let (a, b) = if a < b { (a, b) } else { (0.0, 1.0) };
        let least = (b - a) / 2048.0;
        self.nodes
            .iter()
            .take_while(move |n| n.x2 - n.x1 >= least)
            .filter(move |n| n.x2 > a && n.x1 < b)
            .take(MAX_BOXES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(values: &[f64]) -> Option<Column> {
        Some(Column::Num {
            values: values.into(),
            time: false,
        })
    }

    fn text(values: &[&str]) -> Option<Column> {
        let mut names = Bands::default();
        values.iter().for_each(|v| names.add(v));
        Some(Column::Text {
            index: values.iter().map(|v| names.at[*v]).collect(),
            names: names.names,
        })
    }

    fn look() -> PlotLook {
        PlotLook::new(false, 0xFFFFFF, 0x191919, 0x666666, 0xE7E7E7)
    }

    fn scene(mark: Mark, set: &str) -> Scene {
        let plot = Plot {
            flame: None,
            marks: vec![mark],
            settings: serde_json::from_str(set).unwrap(),
        };
        layout_plot(&plot, 600.0, None, &look()).unwrap()
    }

    const BARE: &str = r#"{"x":{"show":false},"y":{"show":false},"color":{"legend":false}}"#;

    fn rects(s: &Scene) -> Vec<[f32; 4]> {
        let rect = |s: &Shape| match s.form {
            Form::Rect { x, y, w, h } => Some([x, y, w, h].map(f32::round)),
            _ => None,
        };
        s.shapes.iter().filter_map(rect).collect()
    }

    fn texts(s: &Scene) -> Vec<&str> {
        let mut out = Vec::new();
        for shape in &s.shapes {
            if let Form::Text { text, .. } = &shape.form {
                out.push(text.as_str());
            }
        }
        out
    }

    fn sales() -> Mark {
        Mark {
            x: text(&["Jan", "Jan", "Feb", "Feb"]),
            y: num(&[1.0, 3.0, 2.0, 2.0]),
            fill: text(&["a", "b", "a", "b"]),
            ..Mark::new(MarkKind::Bar, 4)
        }
    }

    #[test]
    fn a_named_domain_reserves_each_slot_for_one_typed_value() {
        let positions = |domain: &[&str], columns: Vec<Column>| {
            let mut plot = Plot {
                flame: None,
                settings: PlotSettings::default(),
                marks: vec![],
            };
            plot.settings.x.domain = Some(Domain::Names(
                domain.iter().map(|s| s.to_string()).collect(),
            ));
            for x in columns {
                let rows = x.len();
                plot.marks.push(Mark {
                    x: Some(x),
                    ..Mark::new(MarkKind::Bar, rows)
                });
            }
            let bands = bands(&plot, Side::X, &plot.settings.x);
            plot.marks
                .iter()
                .flat_map(|m| slots(m.x.as_ref().unwrap(), &bands))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            positions(&["2023", "2024"], vec![num(&[2024.0]).unwrap()]),
            [1]
        );
        let dates = Column::Num {
            values: vec![DAY_MS, 0.0],
            time: true,
        };
        assert_eq!(
            positions(&["1970-01-02", "1970-01-01"], vec![dates]),
            [0, 1]
        );
        assert_eq!(
            positions(
                &["1"],
                vec![num(&[1.0000001, 1.0000002, 1.0000001]).unwrap()]
            ),
            [0, 1, 0]
        );
        for reversed in [false, true] {
            let mut cols = vec![text(&["1"]).unwrap(), num(&[1.0]).unwrap()];
            if reversed {
                cols.reverse();
            }
            let at = positions(&["1"], cols);
            assert_ne!(at[0], at[1]);
            assert!(at.contains(&0));
        }
    }

    #[test]
    fn bars_share_a_position_only_for_the_same_value_and_type() {
        for (time, a, b) in [(false, 1.0000001, 1.0000002), (true, 10.0, 20.0)] {
            assert_eq!(label(a, time), label(b, time));
            let mark = Mark {
                x: Some(Column::Num {
                    values: vec![b, a, b],
                    time,
                }),
                y: num(&[2.0, 3.0, 1.0]),
                ..Mark::new(MarkKind::Bar, 3)
            };
            let bars = rects(&scene(mark, BARE));
            assert!(bars[1][0] < bars[0][0]);
            assert_eq!(bars[0][0], bars[2][0]);
            assert_eq!(bars[1][1], bars[2][1]);
        }
        let mut plot = Plot {
            flame: None,
            marks: vec![],
            settings: serde_json::from_str(BARE).unwrap(),
        };
        for x in [
            num(&[1.0, 0.0, -0.0]),
            Some(Column::Num {
                values: vec![1.0],
                time: true,
            }),
            text(&["1", "1970-01-01"]),
        ] {
            let rows = x.as_ref().unwrap().len();
            plot.marks.push(Mark {
                x,
                y: num(&vec![1.0; rows]),
                ..Mark::new(MarkKind::Bar, rows)
            });
        }
        let bars = rects(&layout_plot(&plot, 600.0, None, &look()).unwrap());
        assert_eq!(bars[1][0], bars[2][0]);
        assert_ne!(bars[0][0], bars[4][0]);
        assert_ne!(bars[3][0], bars[5][0]);
        assert_ne!(bars[0][0], bars[3][0]);
    }

    #[test]
    fn bars_stack_or_stand_side_by_side() {
        let stack = rects(&scene(sales(), BARE));
        assert_eq!(stack[0], [30.0, 195.0, 239.0, 64.0]);
        assert_eq!(stack[1], [30.0, 0.0, 239.0, 194.0]);
        let mut side = sales();
        side.group = true;
        let side = rects(&scene(side, BARE));
        assert_eq!(side[0][2], side[1][2]);
        assert_eq!(side[0][0] + side[0][2] + 1.0, side[1][0]);
        assert_eq!(side[1][3], 259.0);
    }

    #[test]
    fn bars_lie_down_when_y_is_text_and_the_first_name_is_on_top() {
        let mark = Mark {
            x: num(&[1.0, 2.0]),
            y: text(&["one", "two"]),
            ..Mark::new(MarkKind::Bar, 2)
        };
        let r = rects(&scene(mark, BARE));
        assert!(r[0][1] < r[1][1] && r[0][2] * 2.0 - r[1][2] < 2.0);
    }

    #[test]
    fn axes_show_round_numbers_and_the_names() {
        let s = scene(sales(), "{}");
        let texts = texts(&s);
        for want in ["a", "b", "Jan", "Feb", "0", "1", "4"] {
            assert!(texts.contains(&want), "{want} is not in {texts:?}");
        }
    }

    #[test]
    fn a_click_finds_the_row_under_it() {
        let s = scene(sales(), BARE);
        assert_eq!(s.hit(100.0, 250.0), Some((0, 0)));
        assert_eq!(s.hit(100.0, 100.0), Some((0, 1)));
        assert_eq!(s.hit(300.0, 100.0), None);
        let line = Mark {
            x: num(&[0.0, 1.0]),
            y: num(&[0.0, 1.0]),
            ..Mark::new(MarkKind::Line, 2)
        };
        assert_eq!(scene(line, BARE).hit(598.0, 3.0), Some((0, 1)));
    }

    fn drawn(region: Region, slot: u32) -> OwnShape {
        OwnShape {
            slot,
            region,
            fill: Some(0),
            fade: None,
            stroke: None,
            width: 1.0,
            opacity: 1.0,
            round: 0.0,
        }
    }

    #[test]
    fn a_script_draws_in_the_slots_and_the_rest_stays_in_order() {
        let mut bars = sales();
        bars.text = text(&["one", "two", "three", "four"]);
        let mut plain = scene(bars.clone(), BARE);
        bars.draws = true;
        let mut own = scene(bars, BARE);
        assert_eq!(own.slots.len(), 4);
        assert_eq!(rects(&own), Vec::<[f32; 4]>::new());
        assert_eq!(own.hit(10.0, 250.0), plain.hit(10.0, 250.0));
        let again = own.slots.iter().zip(0..);
        let shapes = again.map(|(s, i)| drawn(s.region.clone(), i)).collect();
        let colors = vec!["#text".into()];
        own.fill(Drawing { colors, shapes }, &look()).unwrap();
        for s in plain.shapes.iter_mut().take(4) {
            s.fill = Some(Paint {
                rgb: look().text,
                alpha: 1.0,
            });
        }
        assert_eq!(own, plain);
    }

    #[test]
    fn a_script_may_draw_nothing_or_nonsense() {
        let dots = Mark {
            x: num(&[1.0, 2.0]),
            y: num(&[1.0, 2.0]),
            draws: true,
            ..Mark::new(MarkKind::Dot, 2)
        };
        let base = scene(dots, BARE);
        let mut empty = base.clone();
        empty.fill(Drawing::default(), &look()).unwrap();
        assert!(empty.shapes.is_empty() && empty.slots.is_empty());

        let huge = Region::Box {
            x: -1e30,
            y: 0.0,
            w: 1e30,
            h: 4.0,
        };
        let thin = Region::circle(0.0, 0.0, -1.0);
        let line = Region::Points(vec![[0.0, 0.0], [5.0, 5.0]]);
        let mut shapes = vec![drawn(huge, 0), drawn(thin, 0), drawn(line, 1)];
        shapes[2].fill = None;
        shapes[2].stroke = Some(0);
        let colors = vec!["#fff".to_string()];
        let drawing = Drawing { colors, shapes };
        let mut own = base.clone();
        own.fill(drawing.clone(), &look()).unwrap();
        assert_eq!(rects(&own), [[-1e5, 0.0, 1e5, 4.0]]);
        assert!(matches!(own.shapes[1].form, Form::Line { width: 1.0, .. }));
        let colors = vec!["#nope".to_string()];
        let wrong = base.clone().fill(Drawing { colors, ..drawing }, &look());
        assert!(wrong.unwrap_err().contains("#nope"));
    }

    #[test]
    fn a_line_gives_one_slot_for_each_color_and_a_ring_its_part() {
        let mut lines = sales();
        (lines.kind, lines.draws) = (MarkKind::Line, true);
        let s = scene(lines, BARE);
        let rows: Vec<_> = s.slots.iter().map(|s| s.rows.clone()).collect();
        assert_eq!(rows, [[0, 2], [1, 3]]);

        let mut ring = sales();
        ring.draws = true;
        let s = scene(ring, &BARE.replacen('{', r#"{"polar":true,"#, 1));
        let Region::Circle {
            inner, from, to, ..
        } = s.slots[1].region
        else {
            panic!("not a part of a ring")
        };
        assert!(inner > 0.0 && (from, to) == (0.0, 0.5));
    }

    #[test]
    fn a_missing_value_breaks_a_line_and_hides_a_dot() {
        let xy = |kind| Mark {
            x: num(&[0.0, 1.0, 2.0, 3.0, 4.0]),
            y: num(&[0.0, 1.0, f64::NAN, 3.0, 4.0]),
            ..Mark::new(kind, 5)
        };
        assert_eq!(scene(xy(MarkKind::Line), BARE).shapes.len(), 2);
        assert_eq!(scene(xy(MarkKind::Dot), BARE).shapes.len(), 4);
    }

    #[test]
    fn a_text_with_a_hash_is_a_color_and_a_bad_one_an_error() {
        let mut mark = sales();
        mark.fill = text(&["#102030", "#abc", "#102030", "#abc"]);
        let s = scene(mark.clone(), BARE);
        let fills: Vec<u32> = s.shapes.iter().map(|s| s.fill.unwrap().rgb).collect();
        assert_eq!(fills, [0x102030, 0xAABBCC, 0x102030, 0xAABBCC]);
        mark.fill = text(&["#text", "#muted", "#line", "#page"]);
        let s = scene(mark.clone(), BARE);
        let fills: Vec<u32> = s.shapes.iter().map(|s| s.fill.unwrap().rgb).collect();
        let l = look();
        assert_eq!(fills, [l.text, l.muted, l.line, l.page]);
        mark.fill = text(&["#nope", "#abc", "#abc", "#abc"]);
        let plot = Plot {
            flame: None,
            marks: vec![mark],
            settings: PlotSettings::default(),
        };
        let e = layout_plot(&plot, 600.0, None, &look()).unwrap_err();
        assert_eq!(e, "\"#nope\" is not a color such as #1b6ca8");
    }

    #[test]
    fn numbers_give_colors_from_low_to_high_and_names_past_the_list_are_gray() {
        let cell = Mark {
            x: text(&["a", "b"]),
            y: text(&["c", "c"]),
            fill: num(&[1.0, 9.0]),
            ..Mark::new(MarkKind::Rect, 2)
        };
        let s = scene(cell, BARE);
        let fills: Vec<u32> = s.shapes.iter().map(|s| s.fill.unwrap().rgb).collect();
        assert_eq!(fills, [0x84B9F3, 0x0E3D7E]);
        let names: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let dots = Mark {
            x: num(&[1.0; 10]),
            y: num(&[1.0; 10]),
            fill: text(&names),
            ..Mark::new(MarkKind::Dot, 10)
        };
        let s = scene(dots, BARE);
        assert_eq!(s.shapes[7].fill.unwrap().rgb, 0xEC4647);
        assert_eq!(s.shapes[8].fill.unwrap().rgb, 0x666666);
        assert_eq!(s.shapes[9].fill.unwrap().rgb, 0x666666);
    }

    #[test]
    fn a_domain_cuts_the_boxes_and_can_turn_an_axis_around() {
        let boxes = Mark {
            x1: num(&[0.0, 0.5]),
            x2: num(&[1.0, 0.75]),
            y1: num(&[0.0, 1.0]),
            y2: num(&[1.0, 2.0]),
            ..Mark::new(MarkKind::Rect, 2)
        };
        let set = r#"{"x":{"show":false,"domain":[0.5,0.75]},"y":{"show":false,"domain":[2,0]}}"#;
        let r = rects(&scene(boxes, set));
        assert_eq!(r[0], [0.0, 0.0, 599.0, 129.0]);
        assert_eq!(r[1], [0.0, 130.0, 599.0, 129.0]);
    }

    #[test]
    fn a_log_scale_keeps_equal_steps_and_a_time_scale_names_days() {
        let mut dots = Mark {
            x: num(&[1.0, 10.0, 100.0]),
            y: num(&[1.0, 1.0, 1.0]),
            ..Mark::new(MarkKind::Dot, 3)
        };
        let set = r#"{"x":{"scale":"log"},"y":{"show":false}}"#;
        let s = scene(dots.clone(), set);
        let x: Vec<f32> = s
            .shapes
            .iter()
            .filter_map(|s| match s.form {
                Form::Dot { x, .. } => Some(x),
                _ => None,
            })
            .collect();
        assert!((x[1] - x[0] - (x[2] - x[1])).abs() < 0.01);
        dots.x = Some(Column::Num {
            values: vec![0.0, DAY_MS, 4.0 * DAY_MS],
            time: true,
        });
        let s = scene(dots, "{}");
        assert!(texts(&s).contains(&"Jan 3"), "{:?}", texts(&s));
        let years = time_ticks(0.0, 2920.0 * DAY_MS);
        assert_eq!(years[1].1, "1972");
        assert_eq!(years[1].0, 730.0 * DAY_MS);
    }

    #[test]
    fn huge_numbers_leave_the_other_marks_in_place() {
        let dots = Mark {
            x: num(&[1.0, 10.0, f64::INFINITY, 1e308]),
            y: num(&[1.0, 2.0, 1.0, -1e308]),
            ..Mark::new(MarkKind::Dot, 4)
        };
        for set in ["{}", r#"{"x":{"scale":"log"}}"#] {
            let s = scene(dots.clone(), set);
            let shown = s.shapes.iter().filter(|s| match s.form {
                Form::Dot { x, y, .. } => (0.0..=600.0).contains(&x) && y.is_finite(),
                _ => false,
            });
            assert_eq!(shown.count(), 2, "{set}");
        }
        let tiny = Mark {
            x: num(&[1e-320, 1e300]),
            y: num(&[1.0, 2.0]),
            ..Mark::new(MarkKind::Dot, 2)
        };
        assert!(scene(tiny, r#"{"x":{"scale":"log"}}"#).shapes.len() < 100);
    }

    #[test]
    fn a_ring_past_the_domain_shows_nothing_and_a_cut_one_keeps_its_label_inside() {
        let rings = Mark {
            x1: num(&[0.0, 0.0]),
            x2: num(&[0.5, 0.5]),
            y1: num(&[1.0, 0.0]),
            y2: num(&[2.0, 5.0]),
            text: text(&["far", "near"]),
            ..Mark::new(MarkKind::Rect, 2)
        };
        let set =
            r#"{"polar":true,"height":300,"x":{"show":false},"y":{"domain":[0,1],"show":false}}"#;
        let s = scene(rings, set);
        assert_eq!(texts(&s), ["near"]);
        let at = s.shapes.iter().find_map(|s| match s.form {
            Form::Text { x, y, .. } => Some([x - 300.0, y - 150.0]),
            _ => None,
        });
        let [x, y] = at.unwrap();
        assert!(x.hypot(y) < 150.0, "{x} {y}");
    }

    #[test]
    fn many_groups_of_bars_are_fast() {
        let n = MAX_PLOT_MARKS;
        let names: Vec<String> = (0..n).map(|i| i.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let bars = Mark {
            x: text(&vec!["a"; n]),
            y: num(&vec![1.0; n]),
            fill: text(&names),
            group: true,
            ..Mark::new(MarkKind::Bar, n)
        };
        let began = std::time::Instant::now();
        scene(bars, "{}");
        assert!(began.elapsed().as_secs() < 2, "{:?}", began.elapsed());
    }

    #[test]
    fn wrong_settings_give_a_plain_error() {
        let plot = |mark, set: &str| Plot {
            flame: None,
            marks: vec![mark],
            settings: serde_json::from_str(set).unwrap(),
        };
        let err = |p: &Plot| layout_plot(p, 600.0, None, &look()).unwrap_err();
        let log = plot(sales(), r#"{"x":{"scale":"log"}}"#);
        assert_eq!(
            err(&log),
            "the x axis has text, so its scale must be \"band\""
        );
        let flat = plot(sales(), r#"{"y":{"domain":[1,1]}}"#);
        assert_eq!(err(&flat), "the y domain must be two different numbers");
        let mut both = sales();
        both.y = text(&["a", "b", "c", "d"]);
        assert_eq!(err(&plot(both, "{}")), "bar: x or y must be numbers");
        assert!(serde_json::from_str::<PlotSettings>(r#"{"colour":{}}"#).is_err());
    }

    #[test]
    fn a_polar_plot_makes_wedges_and_closes_a_line() {
        let pie = Mark {
            x: num(&[1.0, 3.0]),
            y: text(&["", ""]),
            fill: text(&["a", "b"]),
            ..Mark::new(MarkKind::Bar, 2)
        };
        let set =
            r#"{"polar":true,"x":{"show":false},"y":{"show":false},"color":{"legend":false}}"#;
        let s = scene(pie, set);
        assert_eq!(s.shapes.len(), 2);
        // The first quarter is on the right, over the middle.
        assert_eq!(s.hit(330.0, 100.0), Some((0, 0)));
        assert_eq!(s.hit(330.0, 160.0), Some((0, 1)));
        let radar = Mark {
            x: text(&["a", "b", "c"]),
            y: num(&[1.0, 2.0, 3.0]),
            ..Mark::new(MarkKind::Line, 3)
        };
        let s = scene(radar, set);
        let Form::Line { points, .. } = &s.shapes[0].form else {
            panic!("no line");
        };
        assert_eq!((points.len(), points[0]), (4, points[3]));
    }

    #[test]
    fn an_empty_plot_and_odd_numbers_do_not_panic() {
        for kind in [
            MarkKind::Bar,
            MarkKind::Rect,
            MarkKind::Line,
            MarkKind::Dot,
            MarkKind::Text,
            MarkKind::Rule,
        ] {
            for set in [
                "{}",
                r#"{"polar":true}"#,
                r#"{"y":{"scale":"log"},"width":0}"#,
                r#"{"x":{"scale":"time"},"y":{"scale":"time"}}"#,
            ] {
                scene(Mark::new(kind, 0), set);
                let odd = [f64::INFINITY, f64::NAN, -1e300, 1e300, 0.0];
                let m = Mark {
                    x: num(&odd),
                    y: num(&odd),
                    r: num(&odd),
                    fill: num(&odd),
                    text: num(&odd),
                    ..Mark::new(kind, 5)
                };
                scene(m, set);
                let m = Mark {
                    x: num(&odd),
                    y1: num(&odd),
                    y2: num(&odd),
                    ..Mark::new(kind, 5)
                };
                scene(m, set);
            }
        }
    }

    #[test]
    fn a_tree_splits_each_box_by_its_parts() {
        let rows = [
            ("main;read", 3.0),
            ("main;write", 1.0),
            ("idle", 4.0),
            ("bad", -1.0),
        ];
        let tree = Tree::new(rows.into_iter());
        let all: Vec<_> = tree.boxes([0.0, 1.0]).collect();
        let row = |id: &str| {
            let b = all.iter().find(|b| b.id == id).unwrap();
            (b.name.as_str(), b.depth, b.value, b.x1, b.x2)
        };
        assert_eq!(all.len(), 5);
        assert_eq!(row(""), ("all", 0, 8.0, 0.0, 1.0));
        assert_eq!(row("main;read"), ("read", 2, 3.0, 0.0, 0.375));
        assert_eq!(row("main;write"), ("write", 2, 1.0, 0.375, 0.5));
        let part: Vec<&str> = tree.boxes([0.4, 0.45]).map(|b| b.name.as_str()).collect();
        assert_eq!(part, ["all", "main", "write"]);
        assert_eq!(tree.boxes([0.7, 0.2]).count(), 5);
        assert_eq!(tree.boxes([f64::NAN, 0.0]).count(), 5);
        let paths = Tree::new([("a/b.md", 1.0)].into_iter());
        assert_eq!(paths.boxes([0.0, 1.0]).last().unwrap().id, "a/b.md");
        assert_eq!(Tree::new(std::iter::empty()).boxes([0.0, 1.0]).count(), 0);
    }

    #[test]
    fn a_box_too_thin_to_see_shows_after_a_zoom() {
        let rows: Vec<(String, f64)> = (0..5000).map(|i| (format!("p;{i}"), 1.0)).collect();
        let tree = Tree::new(rows.iter().map(|(p, v)| (p.as_str(), *v)));
        assert_eq!(tree.boxes([0.0, 1.0]).count(), 2);
        assert!(tree.boxes([0.0, 0.1]).count() > 500);
    }
}
