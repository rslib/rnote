//! A flamegraph: a tree of boxes that the app lays out again for each zoom.

mod compare;

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{
    Anchor, ColorScale, Column, Domain, FONT, Form, LEGEND_MAX, NONE, PAD, Paint, Plot, PlotLook,
    PlotSettings, SWATCH, Scene, Shape, Spot, fit, ink_on, label, mix, text_width,
};

pub use self::compare::{Change, FLAME_HEAD, Run, Versus};

/// The most boxes of one flamegraph.
pub const MAX_FLAME_BOXES: usize = 100_000;
/// The px of one row of boxes.
pub const FLAME_ROW: f32 = 20.0;
/// The px under the rows, with the colors and how many rows are left.
pub const FLAME_FOOT: f32 = 26.0;
/// The most rows that show when the plot sets no height.
const MAX_ROWS: usize = 12;
/// A box with fewer px joins its neighbors.
const THIN: f64 = 3.0;
/// Thin boxes with fewer px between them are one box.
const NEAR: f64 = 2.5;
/// The most deep that a stack goes.
const MAX_DEPTH: usize = 2_000;
/// What a joined box, one that is not a match and one over the view have of the text color.
const JOINED: f64 = 0.13;
const HATCH: f64 = 0.24;
const REST: f64 = 0.09;
/// The rows over and under the function in [`FlameTree::around`].
pub const CALLERS: usize = 6;
pub const CALLEES: usize = 8;
/// The px that [`FlameTree::around`] takes.
pub const AROUND_H: f32 = (CALLERS + CALLEES + 1) as f32 * FLAME_ROW + 2.0 * AROUND_GAP;
/// The px on each side of the function in [`FlameTree::around`].
const AROUND_GAP: f32 = 9.0;

/// One box as its name, the box it is in, its kind, its value and its own value.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Cell(u32, u32, u32, f64, f64);

/// What a script gives for a flamegraph. The boxes go level by level and the widest first, and
/// the first one is the whole.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Flame {
    /// What the values count, such as `seconds`.
    pub unit: String,
    names: Vec<String>,
    kinds: Vec<String>,
    cells: Vec<Cell>,
    tips: Vec<Tip>,
    /// The kinds are those of the script and not only the branches.
    has_kinds: bool,
    old: Option<Old>,
}

/// What the boxes were in the run of before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Old {
    /// The value and the own value of each box.
    cells: Vec<(f64, f64)>,
    /// One for each of [`Flame::tips`].
    tips: Vec<TipValues>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Tip {
    name: String,
    values: TipValues,
}

/// One value per box, or `None` for a box with no value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum TipValues {
    Sum(Vec<Option<f64>>),
    /// The place of the text that has the most, and how much of the box it has.
    Most(Vec<String>, Vec<Option<(u32, f64)>>),
}

/// The columns of the rows of a flamegraph. A row is one stack.
#[derive(Debug)]
pub struct FlameRows {
    pub paths: Column,
    pub values: Column,
    pub kinds: Option<Column>,
    pub tips: Vec<(String, Column)>,
    pub unit: String,
}

#[derive(Default)]
struct Names {
    list: Vec<String>,
    at: HashMap<String, u32>,
}

impl Names {
    fn add(&mut self, name: &str) -> u32 {
        if let Some(at) = self.at.get(name) {
            return *at;
        }
        let at = self.list.len() as u32;
        self.list.push(name.into());
        self.at.insert(name.into(), at);
        at
    }
}

/// The text with the most weight of each box, for the texts of the rows by their end box.
fn most(ups: &[u32], ends: &[(u32, u32, f64)]) -> Vec<Option<(u32, f64)>> {
    #[derive(Default)]
    struct Weights {
        all: HashMap<u32, f64>,
        best: Option<(u32, f64)>,
    }
    impl Weights {
        fn add(&mut self, text: u32, weight: f64) {
            let sum = self.all.entry(text).or_default();
            *sum += weight;
            if self.best.is_none_or(|(_, most)| *sum > most) {
                self.best = Some((text, *sum));
            }
        }
    }
    let mut boxes: Vec<Weights> = Vec::new();
    boxes.resize_with(ups.len(), Weights::default);
    for &(at, text, weight) in ends {
        boxes[at as usize].add(text, weight);
    }
    // A box comes after the one it is in, so the way back gives the inner ones first.
    for i in (1..boxes.len()).rev() {
        let mut inner = Weights {
            best: boxes[i].best,
            all: std::mem::take(&mut boxes[i].all),
        };
        let outer = &mut boxes[ups[i] as usize];
        if inner.all.len() > outer.all.len() {
            std::mem::swap(&mut inner, outer);
        }
        let mut texts: Vec<_> = inner.all.into_iter().collect();
        texts.sort_unstable_by_key(|(text, _)| *text);
        for (text, weight) in texts {
            outer.add(text, weight);
        }
    }
    boxes.into_iter().map(|b| b.best).collect()
}

/// The places of the runs in a pair of values.
const BEFORE: usize = 0;
const AFTER: usize = 1;

impl Flame {
    /// The tree of `rows`, which can have the rows of a run before it to compare with. A row with
    /// no value over 0 is left out.
    pub fn new(rows: &FlameRows, before: Option<&FlameRows>) -> Result<Self, String> {
        struct Node {
            name: u32,
            up: u32,
            value: [f64; 2],
            own: [f64; 2],
            depth: usize,
            kids: Vec<u32>,
        }
        let has_sign = |rows: &FlameRows| matches!(&rows.paths, Column::Text { names, .. } if names.iter().any(|p| p.contains(';')));
        let is_list = has_sign(rows) || before.is_some_and(has_sign);
        let sign = if is_list { ';' } else { '/' };
        let mut names = Names::default();
        let mut nodes = vec![Node {
            name: names.add("all"),
            up: 0,
            value: [0.0; 2],
            own: [0.0; 2],
            depth: 0,
            kids: Vec::new(),
        }];
        let mut at: HashMap<(u32, u32), u32> = HashMap::new();
        let mut ends = [Vec::new(), Vec::new()];
        for (run, run_rows) in [(AFTER, Some(rows)), (BEFORE, before)] {
            let Some(run_rows) = run_rows else {
                continue;
            };
            // Many rows can share one long text, which is read once.
            let mut known: HashMap<usize, u32> = HashMap::new();
            for i in 0..run_rows.paths.len() {
                let value = run_rows.values.num(i).filter(|v| *v > 0.0 && *v < 1e300);
                let Some(value) = value else {
                    continue;
                };
                let text = run_rows.paths.name_at(i);
                let end = text.and_then(|t| known.get(&t).copied());
                let mut here = end.unwrap_or(0);
                let path = match end {
                    Some(_) => Cow::default(),
                    None => run_rows.paths.words(i).unwrap_or_default(),
                };
                for part in path.split(sign).filter(|p| !p.is_empty()) {
                    let name = names.add(part);
                    let next = *at.entry((here, name)).or_insert_with(|| {
                        nodes.push(Node {
                            name,
                            up: here,
                            value: [0.0; 2],
                            own: [0.0; 2],
                            depth: nodes[here as usize].depth + 1,
                            kids: Vec::new(),
                        });
                        let next = nodes.len() as u32 - 1;
                        nodes[here as usize].kids.push(next);
                        next
                    });
                    here = next;
                    if nodes[here as usize].depth > MAX_DEPTH {
                        return Err(format!("flamegraph: a stack has over {MAX_DEPTH} names"));
                    }
                }
                if nodes.len() > MAX_FLAME_BOXES {
                    return Err(format!(
                        "flamegraph: the stacks have over {MAX_FLAME_BOXES} boxes. Group or filter the rows"
                    ));
                }
                known.extend(text.map(|t| (t, here)));
                nodes[here as usize].own[run] += value;
                ends[run].push((i, here, value));
            }
        }
        // A box comes after the one it is in.
        for i in (0..nodes.len()).rev() {
            for run in [BEFORE, AFTER] {
                nodes[i].value[run] += nodes[i].own[run];
                if i > 0 {
                    let (value, up) = (nodes[i].value[run], nodes[i].up);
                    nodes[up as usize].value[run] += value;
                }
            }
        }
        if ends.iter().all(Vec::is_empty) {
            return Ok(Self {
                unit: rows.unit.clone(),
                ..Self::default()
            });
        }
        let mut order = vec![0u32];
        let mut place = vec![0u32; nodes.len()];
        let mut i = 0;
        while let Some(&n) = order.get(i) {
            place[n as usize] = i as u32;
            let mut kids = std::mem::take(&mut nodes[n as usize].kids);
            // The same order for both runs, so a box stays beside its neighbors.
            let weight = |n: &u32| weight(nodes[*n as usize].value);
            kids.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
            order.extend(kids);
            i += 1;
        }
        let ups: Vec<u32> = order
            .iter()
            .map(|n| place[nodes[*n as usize].up as usize])
            .collect();
        let texts = |c: &Column, ends: &[(usize, u32, f64)]| {
            let mut texts = Names::default();
            let mut known: HashMap<usize, u32> = HashMap::new();
            let of = |&(row, end, value): &(usize, u32, f64)| {
                let text = match c.name_at(row) {
                    Some(at) => match known.get(&at) {
                        Some(text) => *text,
                        None => {
                            let text = texts.add(c.name(row)?);
                            known.insert(at, text);
                            text
                        }
                    },
                    None => texts.add(&c.words(row)?),
                };
                Some((place[end as usize], text, value))
            };
            let ends: Vec<_> = ends.iter().filter_map(of).collect();
            (texts.list, ends)
        };
        let (kinds, kind) = match &rows.kinds {
            // The colors are for what changed.
            _ if before.is_some() => (Vec::new(), vec![NONE; order.len()]),
            Some(c) => {
                let (names, ends) = texts(c, &ends[AFTER]);
                let mut sums = vec![0.0; names.len()];
                ends.iter().for_each(|(_, k, v)| sums[*k as usize] += v);
                let mut by: Vec<u32> = (0..names.len() as u32).collect();
                by.sort_by(|a, b| sums[*b as usize].total_cmp(&sums[*a as usize]));
                let mut new = vec![0; names.len()];
                by.iter()
                    .enumerate()
                    .for_each(|(i, k)| new[*k as usize] = i as u32);
                let wins = most(&ups, &ends).into_iter();
                let wins = wins.map(|best| best.map_or(NONE, |(k, _)| new[k as usize]));
                let kinds = by.iter().map(|k| names[*k as usize].clone()).collect();
                (kinds, wins.collect())
            }
            None => {
                let mut kids = vec![Vec::new(); order.len()];
                (1..ups.len()).for_each(|i| kids[ups[i] as usize].push(i));
                // Each branch has a color, from the first box with more than one part.
                let mut top = 0;
                while let [one] = kids[top][..] {
                    top = one;
                }
                let tops = match kids[top].is_empty() {
                    true => vec![top],
                    false => kids[top].clone(),
                };
                let mut kind = vec![NONE; order.len()];
                for (k, i) in tops.iter().enumerate() {
                    kind[*i] = k as u32;
                }
                for i in 1..ups.len() {
                    if kind[i] == NONE {
                        kind[i] = kind[ups[i] as usize];
                    }
                }
                let name = |i: &usize| names.list[nodes[order[*i] as usize].name as usize].clone();
                (tops.iter().map(name).collect(), kind)
            }
        };
        let tips_of = |c: &Column, ends: &[(usize, u32, f64)]| {
            if c.is_text() || matches!(c, Column::Num { time: true, .. }) {
                let (names, ends) = texts(c, ends);
                return TipValues::Most(names, most(&ups, &ends));
            }
            let mut sums = vec![None; order.len()];
            for (row, end, _) in ends {
                if let Some(v) = c.num(*row).filter(|v| v.abs() < 1e300) {
                    *sums[place[*end as usize] as usize].get_or_insert(0.0) += v;
                }
            }
            for i in (1..sums.len()).rev() {
                if let Some(v) = sums[i] {
                    *sums[ups[i] as usize].get_or_insert(0.0) += v;
                }
            }
            TipValues::Sum(sums)
        };
        let tips = rows.tips.iter().map(|(name, c)| Tip {
            name: name.clone(),
            values: tips_of(c, &ends[AFTER]),
        });
        let tips = tips.collect();
        let old = before.map(|before| Old {
            cells: order
                .iter()
                .map(|n| &nodes[*n as usize])
                .map(|n| (n.value[BEFORE], n.own[BEFORE]))
                .collect(),
            tips: before
                .tips
                .iter()
                .map(|(_, c)| tips_of(c, &ends[BEFORE]))
                .collect(),
        });
        let cells = order.iter().zip(&ups).zip(kind);
        let cells = cells.map(|((n, up), kind): ((&u32, &u32), u32)| {
            let n = &nodes[*n as usize];
            Cell(n.name, *up, kind, n.value[AFTER], n.own[AFTER])
        });
        Ok(Self {
            unit: rows.unit.clone(),
            cells: cells.collect(),
            names: names.list,
            kinds,
            tips,
            has_kinds: rows.kinds.is_some() && before.is_none(),
            old,
        })
    }

    /// The value of a box before and after.
    fn both(&self, i: u32) -> Option<[f64; 2]> {
        let old = self.old.as_ref()?.cells.get(i as usize)?;
        Some([old.0, self.cells[i as usize].3])
    }

    /// The value and the own value of a box in a run.
    fn value(&self, run: Run, i: u32) -> (f64, f64) {
        match (run, &self.old) {
            (Run::Before, Some(old)) => old.cells[i as usize],
            _ => {
                let c = &self.cells[i as usize];
                (c.3, c.4)
            }
        }
    }

    /// Where each box is from left to right, from 0 to 1.
    fn places(&self, run: Run) -> Vec<[f64; 2]> {
        let mut out: Vec<[f64; 2]> = Vec::with_capacity(self.cells.len());
        let whole = self.cells.first().map_or(0.0, |_| self.value(run, 0).0);
        let mut end = 0.0;
        for (i, c) in self.cells.iter().enumerate() {
            if i == 0 {
                out.push([0.0, 1.0]);
                continue;
            }
            let up = out[c.1 as usize];
            if i == 1 || self.cells[i - 1].1 != c.1 {
                end = up[0];
            }
            let from = end;
            if whole > 0.0 {
                end = (from + self.value(run, i as u32).0 / whole).min(up[1]);
            }
            out.push([from, end]);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The names in all stacks, each once.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// About how many bytes it takes on its way to the app.
    pub fn bytes(&self) -> usize {
        let text = |list: &[String]| list.iter().map(|n| n.len() + 24).sum::<usize>();
        let values = |v: &TipValues| match v {
            TipValues::Sum(v) => v.len() * 8,
            TipValues::Most(names, v) => text(names) + v.len() * 12,
        };
        let tips = self.tips.iter().map(|t| t.name.len() + values(&t.values));
        let old = self.old.as_ref().map_or(0, |old| {
            old.cells.len() * 16 + old.tips.iter().map(values).sum::<usize>()
        });
        self.unit.len()
            + self.cells.len() * size_of::<Cell>()
            + text(&self.names)
            + text(&self.kinds)
            + tips.sum::<usize>()
            + old
    }

    fn rows(&self) -> usize {
        let mut depths: Vec<usize> = Vec::with_capacity(self.cells.len());
        for c in &self.cells {
            let depth = depths.get(c.1 as usize).map_or(1, |d| d + 1);
            depths.push(depth);
        }
        depths.last().copied().unwrap_or(0)
    }

    /// The px of the plot when it sets none.
    pub(super) fn height(&self) -> f32 {
        let rows = self.rows().clamp(1, MAX_ROWS);
        let head = if self.old.is_some() { FLAME_HEAD } else { 0.0 };
        rows as f32 * FLAME_ROW + FLAME_FOOT + head
    }

    /// The settings with the names of the kinds, which a script can put in its own order.
    fn colors(&self, set: &PlotSettings, look: &PlotLook) -> Result<FlameColors, String> {
        let mut set = set.clone();
        if !matches!(set.color.domain, Some(Domain::Names(_))) {
            set.color.domain = Some(Domain::Names(self.kinds.clone()));
        }
        let legend = set.color.legend.unwrap_or(self.has_kinds);
        let plot = Plot {
            settings: set,
            ..Plot::default()
        };
        let scale = ColorScale::new(&plot, look)?;
        // A branch has the name of a function, which can start as a color does.
        let color = |k: &String| match self.has_kinds {
            true => scale.name(k),
            false => Ok(scale.of_name(k)),
        };
        let kinds = self.kinds.iter().map(color);
        Ok(FlameColors {
            kinds: kinds.collect::<Result<_, _>>()?,
            legend,
            look: look.clone(),
        })
    }
}

/// The colors of a flamegraph on one page.
#[derive(Debug, Clone)]
pub struct FlameColors {
    kinds: Vec<u32>,
    legend: bool,
    look: PlotLook,
}

impl FlameColors {
    fn gray(&self, part: f64) -> u32 {
        mix(self.look.page, self.look.text, part)
    }

    /// The color of a kind, or a gray for a box with no main kind.
    pub fn of(&self, kind: Option<u32>) -> u32 {
        let kind = kind.and_then(|k| self.kinds.get(k as usize));
        kind.copied().unwrap_or_else(|| self.gray(HATCH))
    }
}

/// A function: all boxes with one name.
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// Its place in [`Flame::names`].
    pub name: u32,
    pub own: f64,
    /// A box inside one of the same name does not count again.
    pub total: f64,
    /// The kind of its widest box.
    pub kind: Option<u32>,
    /// Its widest box, or the one that changed the most.
    pub widest: u32,
    /// How `own` and `total` changed.
    pub change: Option<[Change; 2]>,
}

/// What of a flamegraph shows.
#[derive(Debug, Clone, Copy)]
pub struct FlameView<'a> {
    pub width: f32,
    pub height: f32,
    /// The part of the whole, from 0 to 1.
    pub range: [f64; 2],
    /// The px that are over the top.
    pub top: f32,
    /// The boxes with a name in this list keep their color.
    pub found: Option<&'a [bool]>,
    pub picked: Option<u32>,
    /// Shows the colors and how many rows are left.
    pub foot: bool,
}

/// Thin boxes that show as one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Joined {
    pub count: usize,
    pub value: f64,
    pub range: [f64; 2],
    /// The value before and after, for two runs.
    pub both: [f64; 2],
}

/// The thin boxes at work: what they are, their px and whether one is a match.
type Group = Option<(Joined, [f64; 2], bool)>;

/// The boxes that `find` gives.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    /// One for each of [`Flame::names`].
    pub names: Vec<bool>,
    pub boxes: Vec<u32>,
    /// What they have of the whole. A box inside another one does not count again.
    pub share: f64,
}

/// Boxes with their values before and after.
type Parts = Vec<(u32, [f64; 2])>;

/// What the pointer can be on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FlameSpot {
    Box(u32),
    Joined(u32),
}

#[derive(Debug, Clone, Default)]
pub struct FlameScene {
    pub scene: Scene,
    pub joined: Vec<Joined>,
}

impl FlameScene {
    pub fn hit(&self, x: f32, y: f32) -> Option<FlameSpot> {
        let (mark, row) = self.scene.hit(x, y)?;
        Some(match mark {
            0 => FlameSpot::Box(row as u32),
            _ => FlameSpot::Joined(row as u32),
        })
    }
}

/// A function over or under another one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AroundCell {
    /// Its place in [`Flame::names`].
    pub name: u32,
    /// What it has there.
    pub value: f64,
    pub change: Option<Change>,
}

/// The callers and the callees of one function. A hit in `scene` gives a row of `cells`.
#[derive(Debug, Clone, Default)]
pub struct Around {
    pub scene: Scene,
    pub cells: Vec<AroundCell>,
}

/// A flamegraph with the place of each box.
#[derive(Debug, Clone)]
pub struct FlameTree {
    flame: Arc<Flame>,
    x: Vec<[f64; 2]>,
    /// Where the parts of each box start, with the end of the last one after it.
    kids: Vec<u32>,
    /// Where each row starts, with the end of the last one after it.
    rows: Vec<u32>,
    /// The box is inside one of the same name.
    nested: Vec<bool>,
    versus: Versus,
}

impl FlameTree {
    /// Fails when the parts of `flame` do not fit together.
    pub fn new(flame: Arc<Flame>) -> Result<Self, String> {
        let bad = || "the flamegraph is damaged".to_string();
        let cells = &flame.cells;
        let count = cells.len();
        let old = flame.old.as_ref();
        let mut tips = flame.tips.iter().map(|t| &t.values);
        let mut tips = tips
            .by_ref()
            .chain(old.into_iter().flat_map(|old| &old.tips));
        let tips = tips.all(|t| match t {
            TipValues::Sum(v) => v.len() == count,
            TipValues::Most(names, v) => {
                v.len() == count && v.iter().flatten().all(|(i, _)| names.len() > *i as usize)
            }
        });
        let is_value = |v: f64| v.is_finite() && v >= 0.0;
        let is_old = old.is_none_or(|old| {
            old.tips.len() == flame.tips.len()
                && old.cells.len() == count
                && old.cells.iter().all(|c| is_value(c.0) && is_value(c.1))
        });
        if !is_old {
            return Err(bad());
        }
        let fits = |(i, c): (usize, &Cell)| {
            let is_in = i == 0 && c.1 == 0 || i > 0 && (c.1 as usize) < i;
            is_in
                && (c.0 as usize) < flame.names.len()
                && (c.2 == NONE || (c.2 as usize) < flame.kinds.len())
                && is_value(c.3)
                && is_value(c.4)
                && (c.3 > 0.0 || old.is_some_and(|old| old.cells[i].0 > 0.0))
        };
        let is_sorted = cells.windows(2).skip(1).all(|w| w[0].1 <= w[1].1);
        if !tips || !is_sorted || !cells.iter().enumerate().all(fits) {
            return Err(bad());
        }
        let mut kids = Vec::with_capacity(count + 1);
        let mut rows = vec![0u32];
        for (i, c) in cells.iter().enumerate().skip(1) {
            let is_first = i == 1 || cells[i - 1].1 != c.1;
            if is_first {
                kids.resize(c.1 as usize + 1, i as u32);
                // The first box that is in a box of the last row starts a new one.
                if c.1 >= *rows.last().expect("starts with one") {
                    rows.push(i as u32);
                }
            }
        }
        kids.resize(count + 1, count as u32);
        if count > 0 {
            rows.push(count as u32);
        }
        let mut tree = Self {
            nested: vec![false; count],
            x: flame.places(Run::After),
            versus: Versus::default(),
            flame,
            kids,
            rows,
        };
        tree.mark_nested();
        Ok(tree)
    }

    fn mark_nested(&mut self) {
        let mut open = vec![0u32; self.flame.names.len()];
        // The whole is no function, also when one has its name.
        let mut stack: Vec<(u32, bool)> = match self.flame.is_empty() {
            true => Vec::new(),
            false => self.kids(0).map(|k| (k, false)).collect(),
        };
        while let Some((i, is_done)) = stack.pop() {
            let depth = &mut open[self.cell(i).0 as usize];
            if is_done {
                *depth -= 1;
                continue;
            }
            self.nested[i as usize] = *depth > 0;
            *depth += 1;
            stack.push((i, true));
            stack.extend(self.kids(i).map(|k| (k, false)));
        }
    }

    pub fn flame(&self) -> &Flame {
        &self.flame
    }

    fn cell(&self, i: u32) -> &Cell {
        &self.flame.cells[i as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.flame.is_empty()
    }

    pub fn count(&self) -> usize {
        self.flame.cells.len()
    }

    pub fn rows(&self) -> usize {
        self.rows.len() - 1
    }

    pub fn name(&self, i: u32) -> &str {
        &self.flame.names[self.cell(i).0 as usize]
    }

    /// The place of its name in [`Flame::names`].
    pub fn name_at(&self, i: u32) -> u32 {
        self.cell(i).0
    }

    pub fn value(&self, i: u32) -> f64 {
        self.flame.value(self.versus.run, i).0
    }

    fn own(&self, i: u32) -> f64 {
        self.flame.value(self.versus.run, i).1
    }

    /// The value of a box before and after, which are the same with only one run.
    fn both(&self, i: u32) -> [f64; 2] {
        self.flame.both(i).unwrap_or([self.value(i); 2])
    }

    /// Over 0, also for a run with no rows.
    pub fn whole(&self) -> f64 {
        match self.is_empty() {
            true => 1.0,
            false => Some(self.value(0)).filter(|v| *v > 0.0).unwrap_or(1.0),
        }
    }

    /// Its part of the whole, from 0 to 1.
    pub fn range(&self, i: u32) -> [f64; 2] {
        self.x[i as usize]
    }

    /// The boxes in it, the widest first.
    pub fn kids(&self, i: u32) -> Range<u32> {
        self.kids[i as usize]..self.kids[i as usize + 1]
    }

    pub fn row(&self, i: u32) -> usize {
        self.rows.partition_point(|start| *start <= i) - 1
    }

    /// The boxes from the one under the whole down to `i`.
    pub fn stack(&self, i: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut at = i;
        while at != 0 {
            out.push(at);
            at = self.cell(at).1;
        }
        out.reverse();
        out
    }

    /// The names of the stack of `i`, as one row of a script has them.
    pub fn stack_text(&self, i: u32) -> String {
        let names: Vec<&str> = self.stack(i).iter().map(|b| self.name(*b)).collect();
        names.join(";")
    }

    /// The box that has the place of box `i` of `other`.
    pub fn same_box(&self, other: &Self, i: u32) -> Option<u32> {
        let stack = other.stack(i);
        (!self.is_empty()).then_some(())?;
        stack.iter().try_fold(0, |at, b| {
            let name = other.name(*b);
            self.kids(at).find(|k| self.name(*k) == name)
        })
    }

    /// What a tip or the side says about a box, each as its name and its text.
    pub fn facts(&self, i: u32) -> Vec<(String, String)> {
        let (value, own) = (self.value(i), self.own(i));
        let of_all = |v: f64| format!("{} \u{00b7} {}", amount(v), percent(v / self.whole()));
        let mut out = match &self.flame.old {
            Some(old) => {
                let own = self.change_of([old.cells[i as usize].1, self.cell(i).4]);
                let own = own.filter(|c| c.before > 0.0 || c.after > 0.0);
                let text =
                    own.map(|c| format!("{} \u{2192} {}", c.text(c.before), c.text(c.after)));
                text.map(|text| ("own".into(), text)).into_iter().collect()
            }
            None => vec![
                (self.flame.unit.clone(), of_all(value)),
                ("own".into(), of_all(own)),
            ],
        };
        for (at, tip) in self.flame.tips.iter().enumerate() {
            let values = match (self.versus.run, &self.flame.old) {
                (Run::Before, Some(old)) => &old.tips[at],
                _ => &tip.values,
            };
            let text = match values {
                TipValues::Sum(v) => v[i as usize].map(amount),
                TipValues::Most(names, v) => v[i as usize].map(|(at, weight)| {
                    let name = &names[at as usize];
                    match weight / value {
                        part if part > 0.9995 => name.clone(),
                        part => format!("{name} \u{00b7} {}", percent(part)),
                    }
                }),
            };
            out.extend(text.map(|text| (tip.name.clone(), text)));
        }
        out
    }

    pub fn find(&self, is_match: impl Fn(&str) -> bool) -> Found {
        let names: Vec<bool> = self.flame.names.iter().map(|n| is_match(n)).collect();
        let mut covered = vec![false; self.count()];
        let (mut boxes, mut sum) = (Vec::new(), 0.0);
        for (i, c) in self.flame.cells.iter().enumerate().skip(1) {
            let is_found = names[c.0 as usize];
            covered[i] = covered[c.1 as usize] || is_found;
            // A box that is only in the other run is not here to go to.
            let i = i as u32;
            if is_found && self.seen(i) == i {
                boxes.push(i);
                if !covered[c.1 as usize] {
                    sum += self.value(i);
                }
            }
        }
        Found {
            names,
            boxes,
            share: sum / self.whole(),
        }
    }

    pub fn functions(&self) -> Vec<Function> {
        #[derive(Clone)]
        struct Sums {
            widest: u32,
            most: f64,
            own: [f64; 2],
            total: [f64; 2],
        }
        let mut sums: Vec<Option<Sums>> = vec![None; self.flame.names.len()];
        let is_after = self.versus.run == Run::After;
        for (i, c) in self.flame.cells.iter().enumerate().skip(1) {
            let i = i as u32;
            let (both, own) = (self.both(i), [self.flame.value(Run::Before, i).1, c.4]);
            let most = match self.change_of(both) {
                Some(change) => change.delta().abs(),
                None => c.3,
            };
            let f = sums[c.0 as usize].get_or_insert(Sums {
                widest: i,
                most,
                own: [0.0; 2],
                total: [0.0; 2],
            });
            for run in [BEFORE, AFTER] {
                f.own[run] += own[run];
                if !self.nested[i as usize] {
                    f.total[run] += both[run];
                }
            }
            if most > f.most {
                (f.widest, f.most) = (i, most);
            }
        }
        let functions = sums.into_iter().enumerate().filter_map(|(name, f)| {
            let f = f?;
            let now = usize::from(is_after);
            let kind = self.cell(f.widest).2;
            let change = self.change_of(f.own).zip(self.change_of(f.total));
            let change = change.map(|(mut own, total)| {
                own.is_part = !total.is_new() && !total.is_gone();
                [own, total]
            });
            Some(Function {
                name: name as u32,
                own: f.own[now],
                total: f.total[now],
                kind: (kind != NONE).then_some(kind),
                widest: f.widest,
                change,
            })
        });
        functions.collect()
    }

    /// The same boxes with each function that calls itself as one box.
    pub fn joined(&self) -> Self {
        let mut cells: Vec<Cell> = Vec::new();
        let mut old_cells = Vec::new();
        // The box of each new one that has the most, for its texts.
        let mut from: Vec<Vec<u32>> = Vec::new();
        let mut open: VecDeque<(u32, Vec<u32>)> = VecDeque::new();
        if !self.is_empty() {
            open.push_back((0, vec![0]));
        }
        while let Some((up, tops)) = open.pop_front() {
            let name = self.cell(tops[0]).0;
            let at = cells.len() as u32;
            let (mut own, mut old_own) = (0.0, 0.0);
            let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
            let mut inner = tops.clone();
            while let Some(i) = inner.pop() {
                own += self.cell(i).4;
                old_own += self.flame.value(Run::Before, i).1;
                for k in self.kids(i) {
                    match self.cell(k).0 {
                        same if same == name && i != 0 => inner.push(k),
                        other => kids.entry(other).or_default().push(k),
                    }
                }
            }
            let sum = |boxes: &[u32]| {
                let add = |[a, b]: [f64; 2], [c, d]: [f64; 2]| [a + c, b + d];
                boxes.iter().map(|b| self.both(*b)).fold([0.0; 2], add)
            };
            let widest = tops
                .iter()
                .max_by(|a, b| weight(self.both(**a)).total_cmp(&weight(self.both(**b))));
            let kind = widest.map_or(NONE, |b| self.cell(*b).2);
            let [before, after] = sum(&tops);
            cells.push(Cell(name, up, kind, after, own));
            old_cells.push((before, old_own));
            from.push(tops);
            let mut kids: Vec<(f64, Vec<u32>)> =
                kids.into_values().map(|k| (weight(sum(&k)), k)).collect();
            kids.iter_mut().for_each(|(_, k)| k.sort_unstable());
            kids.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1[0].cmp(&b.1[0])));
            open.extend(kids.into_iter().map(|(_, k)| (at, k)));
        }
        let join = |values: &TipValues| match values {
            TipValues::Sum(v) => TipValues::Sum(
                from.iter()
                    .map(|b| {
                        let mut some = b.iter().filter_map(|b| v[*b as usize]).peekable();
                        some.peek().is_some().then_some(())?;
                        Some(some.sum())
                    })
                    .collect(),
            ),
            // Only the first text of each box is known, so boxes that differ give none.
            TipValues::Most(names, v) => TipValues::Most(
                names.clone(),
                from.iter()
                    .map(|b| {
                        let mut all = b.iter().filter_map(|b| v[*b as usize]);
                        let first = all.next()?;
                        all.try_fold(first, |(text, sum), (other, weight)| {
                            (text == other).then_some((text, sum + weight))
                        })
                    })
                    .collect(),
            ),
        };
        let tips = self.flame.tips.iter().map(|t| Tip {
            name: t.name.clone(),
            values: join(&t.values),
        });
        let old = self.flame.old.as_ref().map(|old| Old {
            cells: old_cells,
            tips: old.tips.iter().map(join).collect(),
        });
        let flame = Flame {
            tips: tips.collect(),
            cells,
            unit: self.flame.unit.clone(),
            names: self.flame.names.clone(),
            kinds: self.flame.kinds.clone(),
            has_kinds: self.flame.has_kinds,
            old,
        };
        // Only sums that are too large for a number fail.
        let Ok(out) = Self::new(Arc::new(flame)) else {
            return self.clone();
        };
        match self.versus == Versus::default() {
            true => out,
            false => out.seen_as(self.versus),
        }
    }

    pub fn colors(&self, set: &PlotSettings, look: &PlotLook) -> Result<FlameColors, String> {
        self.flame.colors(set, look)
    }

    /// The px that the rows can move up in `view`.
    pub fn over(&self, view: &FlameView) -> f32 {
        let room = view.height - if view.foot { FLAME_FOOT } else { 0.0 };
        (self.rows() as f32 * FLAME_ROW - room).max(0.0)
    }

    pub fn scene(&self, view: &FlameView, colors: &FlameColors) -> FlameScene {
        let mut out = FlameScene::default();
        (out.scene.width, out.scene.height) = (view.width, view.height);
        out.scene.frame = [0.0, 0.0, view.width, view.height];
        if self.is_empty() {
            return out;
        }
        let foot = if view.foot { FLAME_FOOT } else { 0.0 };
        let bottom = view.height - foot;
        let first = (view.top.max(0.0) / FLAME_ROW) as usize;
        let last = ((view.top + bottom) / FLAME_ROW).ceil().max(0.0) as usize;
        let mut texts = Vec::new();
        for row in first..last.min(self.rows()) {
            let y = row as f32 * FLAME_ROW - view.top;
            self.scene_row(view, colors, row, y, &mut out, &mut texts);
        }
        out.scene.shapes.append(&mut texts);
        if view.foot {
            let below = self.rows_below(view.range, view.top + bottom);
            draw_foot(&mut out.scene, self, colors, below);
        }
        out
    }

    /// How many rows it takes to show the boxes in `range`.
    pub fn rows_in(&self, range: [f64; 2]) -> usize {
        self.rows_below(range, 0.0)
    }

    /// How many rows with a box in `range` start under `bottom`.
    fn rows_below(&self, range: [f64; 2], bottom: f32) -> usize {
        let seen = (bottom / FLAME_ROW).floor().max(0.0) as usize;
        let is_in = |row: &usize| self.in_view(*row, range).next().is_some();
        let last = (seen..self.rows()).rev().find(is_in);
        last.map_or(0, |last| last + 1 - seen)
    }

    /// The boxes of `row` in `range`, from left to right.
    fn in_view(&self, row: usize, [from, to]: [f64; 2]) -> impl Iterator<Item = u32> {
        let (start, end) = (self.rows[row] as usize, self.rows[row + 1] as usize);
        let first = start + self.x[start..end].partition_point(|x| x[1] <= from);
        let rest = &self.x[first..end];
        let count = rest.partition_point(|x| x[0] < to);
        let all = first as u32..(first + count) as u32;
        all.filter(|i| self.x[*i as usize][1] > self.x[*i as usize][0])
    }

    fn scene_row(
        &self,
        view: &FlameView,
        colors: &FlameColors,
        row: usize,
        y: f32,
        out: &mut FlameScene,
        texts: &mut Vec<Shape>,
    ) {
        let look = &colors.look;
        // A row that is only partly in view ends where the view does.
        let bottom = view.height - if view.foot { FLAME_FOOT } else { 0.0 };
        let (top, low) = (y.max(0.0), (y + FLAME_ROW - 1.0).min(bottom));
        let h = low - top;
        if h <= 0.0 {
            return;
        }
        let middle = y + (FLAME_ROW - 1.0) / 2.0;
        let has_text = middle > FONT / 2.0 && middle < bottom - FONT / 2.0;
        let [from, to] = view.range;
        let scale = f64::from(view.width) / (to - from);
        let px = |x: f64| ((x - from) * scale).clamp(0.0, f64::from(view.width));
        let mut group: Group = None;
        let end_group = |group: &mut Group, out: &mut FlameScene, texts: &mut Vec<Shape>| {
            let Some((joined, [a, b], is_found)) = group.take() else {
                return;
            };
            let w = (b - a - 1.0).max(1.5) as f32;
            let form = |y, h| Form::Rect {
                x: a as f32,
                y,
                w,
                h,
            };
            let change = self.change_of(joined.both).map_or(0.0, |c| c.strength());
            let is_plain = change == 0.0 || view.found.is_some() && !is_found;
            let (rgb, line) = match is_plain {
                true => (colors.gray(JOINED), colors.gray(HATCH)),
                false => {
                    let rgb = colors.change(change);
                    (rgb, mix(rgb, look.page, HATCH))
                }
            };
            let gray = solid(rgb);
            let mut shape = Shape::new(form(top, h), gray, None);
            shape.hatch = (w > 4.0).then_some(line);
            out.scene.shapes.push(shape);
            if is_found && y + FLAME_ROW - 1.0 <= bottom {
                let line = form(y + FLAME_ROW - 4.0, 3.0);
                out.scene
                    .shapes
                    .push(Shape::new(line, solid(look.text), None));
            }
            let words = format!("{} small", joined.count);
            let width = text_width(&words, FONT) + 4.0;
            if has_text && joined.count > 1 && w > width + 8.0 {
                let ground = Form::Rect {
                    x: a as f32 + 4.0,
                    y: y + 2.0,
                    w: width,
                    h: FLAME_ROW - 5.0,
                };
                out.scene.shapes.push(Shape::new(ground, gray, None));
                let ink = if is_plain { look.muted } else { ink_on(rgb) };
                texts.push(words_at(a as f32 + 6.0, y, words, ink));
            }
            out.scene.spots.push(Spot {
                form: form(top, h),
                mark: 1,
                row: out.joined.len() as u32,
            });
            out.joined.push(joined);
        };
        for i in self.in_view(row, view.range) {
            let Cell(name, _, kind, _, _) = *self.cell(i);
            let (value, both) = (self.value(i), self.both(i));
            let [x1, x2] = self.range(i);
            let (a, b) = (px(x1), px(x2));
            let is_found = view.found.is_none_or(|f| f[name as usize]);
            if b - a < THIN {
                let is_near = |g: &(Joined, [f64; 2], bool)| a - g.1[1] < NEAR;
                if !group.as_ref().is_some_and(is_near) {
                    end_group(&mut group, out, texts);
                }
                let (joined, at, has_found) = group.get_or_insert((
                    Joined {
                        count: 0,
                        value: 0.0,
                        range: [x1, x2],
                        both: [0.0; 2],
                    },
                    [a, b],
                    false,
                ));
                joined.count += 1;
                joined.value += value;
                joined.both[BEFORE] += both[BEFORE];
                joined.both[AFTER] += both[AFTER];
                joined.range[1] = x2;
                at[1] = b.max(at[1]);
                *has_found |= view.found.is_some() && is_found;
                continue;
            }
            end_group(&mut group, out, texts);
            // The boxes over the ones in view say where they are.
            let is_over = to - from < 1.0 && x1 <= from && x2 >= to && !self.kids(i).is_empty();
            let change = self.change_of(both);
            let is_gray = !is_found || change.is_none() && (i == 0 || is_over);
            let rgb = match change {
                _ if is_gray => colors.gray(REST),
                Some(change) => colors.change(change.strength()),
                None => colors.of((kind != NONE).then_some(kind)),
            };
            let form = Form::Rect {
                x: a as f32,
                y: top,
                w: (b - a - 1.0) as f32,
                h,
            };
            let edge = (view.picked == Some(i)).then_some(Paint {
                rgb: look.text,
                alpha: 1.0,
            });
            let mut shape = Shape::new(form.clone(), solid(rgb), edge);
            shape.width = 1.5;
            out.scene.shapes.push(shape);
            let text = self.name(i);
            let w = (b - a) as f32 - 9.0;
            let share = match change {
                Some(change) => change.ratio(),
                None => percent(value / self.whole()),
            };
            let share = format!("{text}  {share}");
            let share = share.trim_end().to_string();
            let words = match text_width(&share, FONT) <= w {
                true => Some(share),
                false => fit(text, w, FONT),
            };
            if let Some(words) = words.filter(|_| has_text) {
                let ink = if is_gray { look.muted } else { ink_on(rgb) };
                texts.push(words_at(a as f32 + 5.0, y, words, ink));
            }
            out.scene.spots.push(Spot {
                form,
                mark: 0,
                row: i,
            });
        }
        end_group(&mut group, out, texts);
    }

    /// The callers of the function `name` over it and its callees under it, `width` px wide.
    pub fn around(&self, name: u32, width: f32, colors: &FlameColors) -> Around {
        let is_top = |i: &u32| self.cell(*i).0 == name && !self.nested[*i as usize];
        let tops: Vec<u32> = (1..self.count() as u32).filter(is_top).collect();
        let tops: Parts = tops.iter().map(|i| (*i, self.both(*i))).collect();
        let add = |[a, b]: [f64; 2], [c, d]: [f64; 2]| [a + c, b + d];
        let total = tops.iter().map(|(_, v)| *v).fold([0.0; 2], add);
        // A share has its width by the whole of its run.
        let size = |both: [f64; 2]| match self.change_of(both) {
            Some(change) => weight([change.before, change.after]),
            None => weight(both),
        };
        let mut out = Around::default();
        let middle = CALLERS as f32 * FLAME_ROW + AROUND_GAP;
        (out.scene.width, out.scene.height) = (width, AROUND_H);
        out.scene.frame = [0.0, 0.0, width, AROUND_H];
        if tops.is_empty() {
            return out;
        }
        let mut texts = Vec::new();
        let thin = |x: f64, w: f64, y: f32| {
            let form = Form::Rect {
                x: x as f32,
                y,
                w: (w - 1.0).max(1.5) as f32,
                h: FLAME_ROW - 1.0,
            };
            let mut shape = Shape::new(form, solid(colors.gray(JOINED)), None);
            shape.hatch = (w > 5.0).then(|| colors.gray(HATCH));
            shape
        };
        #[derive(Clone, Copy, PartialEq)]
        enum Is {
            Middle,
            Caller,
            Callee,
        }
        let mut draw = |out: &mut Around, x: f64, w: f64, y: f32, row: (u32, u32, [f64; 2], Is)| {
            let (name, kind, both, is) = row;
            let form = Form::Rect {
                x: x as f32,
                y,
                w: (w - 1.0) as f32,
                h: FLAME_ROW - 1.0,
            };
            let change = self.change_of(both);
            let rgb = match change {
                Some(change) => colors.change(change.strength()),
                None if is == Is::Middle => colors.look.text,
                None => colors.of((kind != NONE).then_some(kind)),
            };
            out.scene
                .shapes
                .push(Shape::new(form.clone(), solid(rgb), None));
            let text = &self.flame.names[name as usize];
            let share = match change {
                // Only a part of the caller is here, so it is not the caller that is new.
                Some(_) if is == Is::Caller => String::new(),
                Some(change) => change.ratio(),
                None => format!("{:.0}%", both[AFTER] / total[AFTER] * 100.0),
            };
            let share = format!("{text}  {share}");
            let share = share.trim_end().to_string();
            let room = w as f32 - 9.0;
            let words = match text_width(&share, FONT) <= room {
                true => Some(share),
                false => fit(text, room, FONT),
            };
            texts.extend(words.map(|t| words_at(x as f32 + 5.0, y, t, ink_on(rgb))));
            out.scene.spots.push(Spot {
                form,
                mark: 0,
                row: out.cells.len() as u32,
            });
            let value = match self.versus.run {
                Run::Before => both[BEFORE],
                Run::After => both[AFTER],
            };
            out.cells.push(AroundCell {
                name,
                value,
                change,
            });
        };
        let row = (name, NONE, total, Is::Middle);
        draw(&mut out, 0.0, f64::from(width), middle, row);
        for is in [Is::Caller, Is::Callee] {
            let is_up = is == Is::Caller;
            // Each part of the top has the value that it brings to the function.
            let mut open = vec![(tops.clone(), size(total), 0.0, f64::from(width), 1usize)];
            while let Some((parts, most, x, room, row)) = open.pop() {
                if row > if is_up { CALLERS } else { CALLEES } {
                    continue;
                }
                let mut next: HashMap<u32, ([f64; 2], Parts)> = HashMap::new();
                let mut give = |i: u32, v: [f64; 2]| {
                    let (sum, list) = next.entry(self.cell(i).0).or_default();
                    *sum = add(*sum, v);
                    list.push((i, v));
                };
                for (i, v) in parts {
                    if !is_up {
                        self.kids(i).for_each(|k| give(k, self.both(k)));
                    } else if self.cell(i).1 != 0 {
                        give(self.cell(i).1, v);
                    }
                }
                let mut next: Vec<_> = next.into_iter().collect();
                next.sort_by(|a, b| {
                    let by = size(b.1.0).total_cmp(&size(a.1.0));
                    by.then(a.0.cmp(&b.0))
                });
                let mut x = x;
                let y = match is_up {
                    true => middle - AROUND_GAP - row as f32 * FLAME_ROW,
                    false => middle + AROUND_GAP + row as f32 * FLAME_ROW,
                };
                // Time that went from one part to the other is in both, so they can need more.
                let all: f64 = next.iter().map(|(_, (sum, _))| size(*sum)).sum();
                let px = |sum: f64| sum / all.max(most) * room;
                // The widest go first, so all after the first thin one are thin.
                let wide = next.partition_point(|(_, (sum, _))| px(size(*sum)) >= THIN);
                let rest: f64 = next.drain(wide..).map(|(_, (sum, _))| size(sum)).sum();
                for (name, (sum, list)) in next {
                    let w = px(size(sum));
                    let widest = list.iter().max_by(|a, b| size(a.1).total_cmp(&size(b.1)));
                    let kind = widest.map_or(NONE, |(i, _)| self.cell(*i).2);
                    draw(&mut out, x, w, y, (name, kind, sum, is));
                    open.push((list, size(sum), x, w, row + 1));
                    x += w;
                }
                if rest > 0.0 {
                    out.scene.shapes.push(thin(x, px(rest), y));
                }
            }
        }
        out.scene.shapes.append(&mut texts);
        out
    }
}

/// What a pair of values is worth in a layout for both runs.
fn weight([before, after]: [f64; 2]) -> f64 {
    before.max(after)
}

fn solid(rgb: u32) -> Option<Paint> {
    Some(Paint { rgb, alpha: 1.0 })
}

fn words_at(x: f32, y: f32, text: String, rgb: u32) -> Shape {
    let form = Form::Text {
        x,
        y: y + (FLAME_ROW - 1.0) / 2.0,
        text,
        anchor: Anchor::Start,
        size: FONT,
    };
    Shape::new(form, solid(rgb), None)
}

/// The names of the colors, and at the right how many rows are `below`.
fn draw_foot(scene: &mut Scene, tree: &FlameTree, colors: &FlameColors, below: usize) {
    let muted = solid(colors.look.muted);
    let mid = scene.height - FLAME_FOOT / 2.0 + 1.0;
    let words = |x, text, anchor| {
        let form = Form::Text {
            x,
            y: mid,
            text,
            anchor,
            size: FONT,
        };
        Shape::new(form, muted, None)
    };
    let mut room = scene.width - PAD;
    if below > 0 {
        let text = match below {
            1 => "1 more row".to_string(),
            n => format!("{n} more rows"),
        };
        room -= text_width(&text, FONT) + 2.0 * PAD;
        scene
            .shapes
            .push(words(scene.width - PAD, text, Anchor::End));
    }
    if tree.compares() {
        return compare::draw_key(scene, colors, room);
    }
    if !colors.legend {
        return;
    }
    let mut x = 0.0;
    for (name, rgb) in tree.flame.kinds.iter().zip(&colors.kinds).take(LEGEND_MAX) {
        let text = fit(name, scene.width / 2.0, FONT).unwrap_or_default();
        let w = SWATCH + 4.0 + text_width(&text, FONT) + 2.0 * PAD;
        if x + w > room {
            break;
        }
        let form = Form::Rect {
            x,
            y: mid - SWATCH / 2.0,
            w: SWATCH,
            h: SWATCH,
        };
        scene.shapes.push(Shape::new(form, solid(*rgb), None));
        scene
            .shapes
            .push(words(x + SWATCH + 4.0, text, Anchor::Start));
        x += w;
    }
}

/// The part as a percentage, with more digits for a small one.
pub fn percent(part: f64) -> String {
    let v = part * 100.0;
    match v {
        0.0 => "0%".into(),
        v if v > 0.0 && v < 0.01 => "<0.01%".into(),
        v if v < 0.1 => format!("{v:.2}%"),
        v => format!("{v:.1}%"),
    }
}

/// A value to read, such as 282,490 or 3.25.
pub fn amount(v: f64) -> String {
    let size = v.abs();
    if !(1000.0..1e15).contains(&size) {
        let digits = match size {
            s if s >= 100.0 => 1,
            s if s >= 1.0 => 2,
            _ => return label(format!("{v:.2e}").parse().unwrap_or(v), false),
        };
        return label(format!("{v:.digits$}").parse().unwrap_or(v), false);
    }
    let digits = format!("{size:.0}");
    let mut out = String::from(if v < 0.0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The picture on paper, which nobody can zoom.
pub(super) fn paper(
    flame: &Arc<Flame>,
    set: &PlotSettings,
    [width, height]: [f32; 2],
    look: &PlotLook,
) -> Result<Scene, String> {
    let tree = FlameTree::new(flame.clone())?;
    let has_head = tree.has_head(height);
    let view = FlameView {
        width,
        height,
        range: [0.0, 1.0],
        // A row over the top leaves room for the words.
        top: if has_head { -FLAME_HEAD } else { 0.0 },
        found: None,
        picked: None,
        foot: true,
    };
    let colors = tree.colors(set, look)?;
    let mut scene = tree.scene(&view, &colors).scene;
    if has_head {
        compare::draw_head(&mut scene, &tree, &colors);
    }
    Ok(scene)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn texts(list: &[&str]) -> Column {
        let mut names = Names::default();
        let index = list.iter().map(|t| names.add(t)).collect();
        Column::Text {
            names: names.list,
            index,
        }
    }

    pub(super) fn nums(list: &[f64]) -> Column {
        Column::Num {
            values: list.into(),
            time: false,
        }
    }

    pub(super) fn rows(list: &[(&str, f64)]) -> FlameRows {
        let paths: Vec<&str> = list.iter().map(|(p, _)| *p).collect();
        let values: Vec<f64> = list.iter().map(|(_, v)| *v).collect();
        FlameRows {
            paths: texts(&paths),
            values: nums(&values),
            kinds: None,
            tips: Vec::new(),
            unit: "ms".into(),
        }
    }

    fn tree(rows: &FlameRows) -> FlameTree {
        FlameTree::new(Arc::new(Flame::new(rows, None).unwrap())).unwrap()
    }

    pub(super) fn at(t: &FlameTree, stack: &str) -> u32 {
        let found = (1..t.count() as u32).find(|i| t.stack_text(*i) == stack);
        found.unwrap_or_else(|| panic!("no {stack}"))
    }

    pub(super) fn view(width: f32) -> FlameView<'static> {
        FlameView {
            width,
            height: 200.0,
            range: [0.0, 1.0],
            top: 0.0,
            found: None,
            picked: None,
            foot: true,
        }
    }

    pub(super) fn look() -> PlotLook {
        PlotLook::new(true, 0, 0xffffff, 0x888888, 0x333333)
    }

    pub(super) fn words(s: &Scene) -> Vec<&str> {
        let text = |s: &Shape| matches!(s.form, Form::Text { .. });
        s.shapes
            .iter()
            .filter(|s| text(s))
            .map(|s| match &s.form {
                Form::Text { text, .. } => text.as_str(),
                _ => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn a_box_knows_its_place_its_own_value_and_its_facts() {
        let mut r = rows(&[
            ("main;read;copy", 30.0),
            ("main;read;parse", 10.0),
            ("main;solve", 50.0),
            ("main", 10.0),
            ("main;bad", f64::NAN),
            ("main;none", 0.0),
        ]);
        r.kinds = Some(texts(&["io", "cpu", "cpu", "cpu", "x", "y"]));
        r.tips = vec![
            (
                "file".into(),
                texts(&["a.rs", "b.rs", "c.rs", "c.rs", "", ""]),
            ),
            (
                "bytes".into(),
                nums(&[1500.0, f64::NAN, f64::NAN, 1.0, 9.0, 9.0]),
            ),
        ];
        let t = tree(&r);
        assert_eq!((t.count(), t.rows(), t.whole()), (6, 4, 100.0));
        let (read, main) = (at(&t, "main;read"), at(&t, "main"));
        assert_eq!(t.range(read), [0.5, 0.9]);
        assert_eq!((t.row(0), t.row(main), t.row(read)), (0, 1, 2));
        let facts = |i| {
            let list = t
                .facts(i)
                .into_iter()
                .map(|(name, text)| format!("{name} {text}"));
            list.collect::<Vec<_>>()
        };
        assert_eq!(
            facts(read),
            [
                "ms 40 \u{b7} 40.0%",
                "own 0 \u{b7} 0%",
                "file a.rs \u{b7} 75.0%",
                "bytes 1,500"
            ]
        );
        assert_eq!(
            facts(main)[1..],
            [
                "own 10 \u{b7} 10.0%",
                "file c.rs \u{b7} 60.0%",
                "bytes 1,501"
            ]
        );
        assert_eq!(facts(at(&t, "main;solve")).len(), 3, "no bytes");
        assert_eq!(t.flame().kinds, ["cpu", "io"]);
        let kinds: Vec<u32> = ["main", "main;read", "main;solve"]
            .map(|s| t.cell(at(&t, s)).2)
            .into();
        assert_eq!(kinds, [0, 1, 0]);
    }

    #[test]
    fn a_branch_has_a_color_when_the_rows_have_none() {
        let t = tree(&rows(&[("a;b;c;x", 2.0), ("a;b;d", 1.0)]));
        assert_eq!(t.flame().kinds, ["c", "d"]);
        let kind = |s: &str| t.cell(at(&t, s)).2;
        assert_eq!(
            [kind("a"), kind("a;b"), kind("a;b;c;x"), kind("a;b;d")],
            [NONE, NONE, 0, 1]
        );
        assert_eq!(tree(&rows(&[("a;b", 1.0)])).flame().kinds, ["b"]);
    }

    #[test]
    fn find_counts_a_match_in_a_match_once() {
        let t = tree(&rows(&[("a;b;a", 3.0), ("c;a", 1.0), ("d", 4.0)]));
        let found = t.find(|n| n == "a");
        assert_eq!((found.boxes.len(), found.share), (3, 0.5));
        let functions = t.functions();
        let of = |name: &str| {
            let f = functions
                .iter()
                .find(|f| t.flame().names()[f.name as usize] == name);
            f.map(|f| (f.own, f.total)).unwrap()
        };
        assert_eq!(
            (of("a"), of("b"), of("d")),
            ((4.0, 4.0), (0.0, 3.0), (4.0, 4.0))
        );
        assert_eq!(functions.len(), 4, "the whole is no function");
    }

    #[test]
    fn a_function_that_calls_itself_joins_into_one_box() {
        let mut r = rows(&[
            ("main;walk;walk;walk;read", 4.0),
            ("main;walk;read", 2.0),
            ("main;walk;walk", 1.0),
            ("main;walk;stat;walk", 1.0),
        ]);
        r.tips = vec![("n".into(), nums(&[1.0, 2.0, 4.0, 8.0]))];
        let t = tree(&r);
        let j = t.joined();
        let stacks: Vec<String> = (1..j.count() as u32).map(|i| j.stack_text(i)).collect();
        assert_eq!(
            stacks,
            [
                "main",
                "main;walk",
                "main;walk;read",
                "main;walk;stat",
                "main;walk;stat;walk"
            ]
        );
        assert_eq!(j.value(at(&j, "main;walk;read")), 6.0);
        assert_eq!(j.cell(at(&j, "main;walk")).4, 1.0);
        assert_eq!(j.facts(at(&j, "main;walk;read"))[2].1, "3");
        assert_eq!(j.facts(at(&j, "main;walk"))[2].1, "15");
        assert_eq!(
            j.same_box(&t, at(&t, "main;walk;read")),
            Some(at(&j, "main;walk;read"))
        );
        assert_eq!(j.same_box(&t, at(&t, "main;walk;walk;walk")), None);
    }

    #[test]
    fn thin_boxes_join_and_open_with_a_zoom() {
        let small: Vec<String> = (0..500).map(|i| format!("main;f{i}")).collect();
        let mut list: Vec<(&str, f64)> = small.iter().map(|s| (s.as_str(), 1.0)).collect();
        list.push(("main;big", 500.0));
        let t = tree(&rows(&list));
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let shown = t.scene(&view(400.0), &colors);
        assert_eq!(shown.joined.len(), 1);
        let j = shown.joined[0];
        assert_eq!((j.count, j.value), (500, 500.0));
        assert!(words(&shown.scene).contains(&"500 small"));
        assert_eq!(shown.hit(300.0, 50.0), Some(FlameSpot::Joined(0)));
        assert_eq!(
            shown.hit(10.0, 50.0),
            Some(FlameSpot::Box(at(&t, "main;big")))
        );
        let mut close = view(400.0);
        close.range = [0.5, 0.51];
        let near = t.scene(&close, &colors);
        assert!(near.joined.is_empty());
        assert_eq!(near.scene.spots.len(), 2 + 10);
        let found = t.find(|n| n == "f3");
        let mut look_for = view(400.0);
        look_for.found = Some(&found.names);
        let marked = t.scene(&look_for, &colors);
        assert_eq!(marked.scene.shapes.len(), shown.scene.shapes.len() + 1);
    }

    #[test]
    fn the_foot_says_how_many_rows_are_left_in_view() {
        let deep = vec!["x"; 30].join(";");
        let t = tree(&rows(&[(&deep, 9.0), ("y", 1.0)]));
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let mut v = view(400.0);
        v.height = 5.0 * FLAME_ROW + FLAME_FOOT;
        let last = |v: &FlameView| {
            let s = t.scene(v, &colors).scene;
            words(&s).last().unwrap().to_string()
        };
        assert_eq!(last(&v), "26 more rows");
        v.range = [0.95, 1.0];
        assert!(!last(&v).contains("more"));
        v.range = [0.0, 1.0];
        v.top = t.over(&v);
        assert_eq!(v.top, 26.0 * FLAME_ROW);
        assert!(!last(&v).contains("more"));
    }

    #[test]
    fn a_function_shows_who_calls_it_and_what_it_calls() {
        let t = tree(&rows(&[
            ("a;f;x", 3.0),
            ("b;f;y", 1.0),
            ("b;f;f;x", 4.0),
            ("c", 9.0),
        ]));
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let names = t.flame().names();
        let f = names.iter().position(|n| n == "f").unwrap() as u32;
        let around = t.around(f, 400.0, &colors);
        let mut cells: Vec<String> = around
            .cells
            .iter()
            .map(|c| format!("{}{}", names[c.name as usize], c.value))
            .collect();
        assert_eq!(cells.remove(0), "f8");
        cells.sort();
        assert_eq!(cells, ["a3", "b5", "f4", "x3", "x4", "y1"]);
        let (_, row) = around.scene.hit(10.0, 7.0 * FLAME_ROW - 25.0).unwrap();
        assert_eq!(names[around.cells[row].name as usize], "b");
    }

    #[test]
    fn a_function_can_have_the_name_of_the_whole_or_start_as_a_color_does() {
        let t = tree(&rows(&[("main;all;x", 1.0), ("main;#init", 3.0)]));
        let all = t.name_at(at(&t, "main;all"));
        let total = |t: &FlameTree| t.functions().iter().find(|f| f.name == all).unwrap().total;
        assert_eq!((total(&t), total(&t.joined())), (1.0, 1.0));
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        assert_eq!(t.around(all, 400.0, &colors).cells.len(), 3);
    }

    #[test]
    fn rows_can_share_one_long_text() {
        let text = format!("main;{}", "x".repeat(4 << 20));
        let count = 200_000;
        let column = Column::Text {
            names: vec![text],
            index: vec![0; count],
        };
        let r = FlameRows {
            paths: column.clone(),
            values: nums(&vec![1.0; count]),
            kinds: Some(column.clone()),
            tips: vec![("t".into(), column)],
            unit: "n".into(),
        };
        let t = tree(&r);
        assert_eq!((t.count(), t.whole()), (3, count as f64));
        assert_eq!(t.value(2), count as f64);
    }

    #[test]
    fn a_text_of_joined_boxes_shows_only_when_it_is_sure() {
        let mut r = rows(&[
            ("f;g", 6.0),
            ("f;g", 5.0),
            ("f;f;g", 6.0),
            ("f;f;g", 5.0),
            ("f;h", 1.0),
            ("f;f;h", 2.0),
        ]);
        r.tips = vec![("t".into(), texts(&["x", "y", "z", "y", "k", "k"]))];
        let j = tree(&r).joined();
        assert_eq!(j.facts(at(&j, "f;g")).len(), 2);
        assert_eq!(j.facts(at(&j, "f;h"))[2].1, "k");
    }

    #[test]
    fn many_thin_callees_are_one_shape() {
        let names: Vec<String> = (0..5000).map(|i| format!("main;f{i}")).collect();
        let list: Vec<(&str, f64)> = names.iter().map(|n| (n.as_str(), 1.0)).collect();
        let t = tree(&rows(&list));
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let around = t.around(t.name_at(1), 400.0, &colors);
        assert_eq!((around.cells.len(), around.scene.spots.len()), (1, 1));
        assert!(around.scene.shapes.len() <= 3);
    }

    #[test]
    fn no_row_goes_over_the_foot_or_the_top() {
        let t = tree(&rows(&[("a;b;c;d;e;f", 1.0)]));
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let view = FlameView {
            width: 400.0,
            height: 90.0,
            range: [0.0, 1.0],
            top: 13.0,
            found: None,
            picked: None,
            foot: true,
        };
        let s = t.scene(&view, &colors);
        let bottom = view.height - FLAME_FOOT;
        assert_eq!(s.hit(9.0, bottom + 1.0), None);
        for spot in &s.scene.spots {
            let Form::Rect { y, h, .. } = spot.form else {
                panic!("{:?}", spot.form);
            };
            assert!(y >= 0.0 && y + h <= bottom, "{y} {h}");
        }
    }

    #[test]
    fn a_damaged_tree_is_refused() {
        let good = Flame::new(&rows(&[("a;b", 1.0), ("a;c", 2.0)]), None).unwrap();
        assert!(FlameTree::new(Arc::new(good.clone())).is_ok());
        let spoil: [fn(&mut Flame); 5] = [
            |f| f.cells[1].0 = 99,
            |f| f.cells[1].1 = 3,
            |f| f.cells[2].3 = f64::NAN,
            |f| f.cells[3].2 = 7,
            |f| {
                f.tips = vec![Tip {
                    name: "x".into(),
                    values: TipValues::Sum(vec![]),
                }]
            },
        ];
        for (i, spoil) in spoil.iter().enumerate() {
            let mut bad = good.clone();
            spoil(&mut bad);
            assert!(FlameTree::new(Arc::new(bad)).is_err(), "{i}");
        }
        let none = Flame::new(&rows(&[]), None).unwrap();
        let t = FlameTree::new(Arc::new(none)).unwrap();
        assert!(t.is_empty() && t.functions().is_empty() && t.joined().is_empty());
        let deep = vec!["x"; MAX_DEPTH + 1].join(";");
        assert!(Flame::new(&rows(&[(&deep, 1.0)]), None).is_err());
    }

    #[test]
    fn values_are_short_to_read() {
        let of = [282_490.4, 1500.0, -2000.0, 775.34, 3.257, 0.012345, 0.0].map(amount);
        assert_eq!(
            of,
            ["282,490", "1,500", "-2,000", "775.3", "3.26", "0.0123", "0"]
        );
        assert_eq!(
            [0.42849, 0.0004, 1e-9, 0.0].map(percent),
            ["42.8%", "0.04%", "<0.01%", "0%"]
        );
    }
}
