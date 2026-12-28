//! Two runs in one flamegraph: what each box was before and what it is after.

use super::{
    Anchor, FLAME_FOOT, FLAME_ROW, FONT, FlameColors, FlameTree, Form, HATCH, PAD, SWATCH, Scene,
    Shape, amount, fit, mix, percent, solid, text_width,
};

/// The px over the boxes of a plot with two runs.
pub const FLAME_HEAD: f32 = 36.0;
/// A change of less than this part of the value, or of the whole, is no change.
const SAME: f64 = 0.02;
const SAME_OF_WHOLE: f64 = 0.0008;
/// A change of this part of the whole has the full color.
const FULL: f64 = 0.16;
/// Two places that are nearer than this are one.
const NEAR: f64 = 1e-12;
/// How strong the color of the least change is.
const LEAST: f64 = 0.18;
/// From this ratio on, a change shows as `12x`.
const TIMES: f64 = 10.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Run {
    Before,
    #[default]
    After,
}

/// How two runs show: the one that gives the widths, and what a change is of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Versus {
    pub run: Run,
    /// Each run is 100%, for two runs that did not do the same amount of work.
    pub by_share: bool,
}

/// One value in both runs, as an amount or as a part of its run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    pub before: f64,
    pub after: f64,
    /// The larger of the two runs.
    whole: f64,
    by_share: bool,
    /// It is only a part of what both runs have, so a 0 is not new or gone.
    pub(super) is_part: bool,
}

impl Change {
    pub fn delta(&self) -> f64 {
        self.after - self.before
    }

    pub fn is_new(&self) -> bool {
        !self.is_part && self.before <= 0.0 && self.after > 0.0
    }

    pub fn is_gone(&self) -> bool {
        !self.is_part && self.after <= 0.0 && self.before > 0.0
    }

    /// Its values are parts of their runs.
    pub fn is_share(&self) -> bool {
        self.by_share
    }

    /// Too little changed to talk about it.
    pub fn is_same(&self) -> bool {
        if self.is_new() || self.is_gone() {
            return false;
        }
        let least = (self.before * SAME).max(self.whole * SAME_OF_WHOLE);
        self.delta().abs() < least || self.delta() == 0.0
    }

    /// From -1 for much less to 1 for much more.
    pub fn strength(&self) -> f64 {
        if self.is_same() || self.whole <= 0.0 {
            return 0.0;
        }
        let part = (self.delta().abs() / self.whole / FULL).sqrt().min(1.0);
        (LEAST + part * (1.0 - LEAST)).copysign(self.delta())
    }

    /// One of its two values, or their difference, with no sign.
    pub fn text(&self, v: f64) -> String {
        if self.by_share {
            percent(v.abs())
        } else {
            amount(v.abs())
        }
    }

    pub fn delta_text(&self) -> String {
        format!("{}{}", sign(self.delta()), self.text(self.delta()))
    }

    /// The change of its own value, such as `+24%`, `12x`, `new` or `gone`. Empty for no change.
    pub fn ratio(&self) -> String {
        match self.after / self.before {
            _ if self.is_same() || self.is_part && self.before <= 0.0 => String::new(),
            _ if self.is_new() => "new".into(),
            _ if self.is_gone() => "gone".into(),
            times if times >= TIMES => format!("{}x", amount(times.round())),
            times => format!("{}{:.0}%", sign(self.delta()), (times - 1.0).abs() * 100.0),
        }
    }
}

fn sign(delta: f64) -> &'static str {
    if delta < 0.0 { "\u{2212}" } else { "+" }
}

impl FlameColors {
    /// The color of a change by its [`Change::strength`]: blue for less, red for more.
    pub fn change(&self, strength: f64) -> u32 {
        let end = self.look.change[usize::from(strength >= 0.0)];
        mix(self.gray(HATCH), end, strength.abs().min(1.0))
    }
}

impl FlameTree {
    /// The same boxes with the widths of `versus`. Each box keeps its number.
    pub fn seen_as(&self, versus: Versus) -> Self {
        let mut out = self.clone();
        out.versus = versus;
        out.x = self.flame.places(versus.run);
        out
    }

    pub fn versus(&self) -> Versus {
        self.versus
    }

    /// It has a run from before.
    pub fn compares(&self) -> bool {
        self.flame.old.is_some()
    }

    /// The change from the first of two amounts to the second.
    pub fn change_of(&self, [before, after]: [f64; 2]) -> Option<Change> {
        let [old, new] = self.flame.both(0)?;
        let by_share = self.versus.by_share;
        let part = |v: f64, whole: f64| if whole > 0.0 { v / whole } else { 0.0 };
        Some(match by_share {
            true => Change {
                before: part(before, old),
                after: part(after, new),
                whole: 1.0,
                by_share,
                is_part: false,
            },
            false => Change {
                before,
                after,
                whole: old.max(new),
                by_share,
                is_part: false,
            },
        })
    }

    pub fn change(&self, i: u32) -> Option<Change> {
        self.change_of(self.flame.both(i)?)
    }

    /// How many branches only the run of after has, and how many only the one of before.
    pub fn new_and_gone(&self) -> [usize; 2] {
        let mut out = [0; 2];
        for i in 1..self.count() as u32 {
            let up = self.cell(i).1;
            let Some((at, up_at)) = self.flame.both(i).zip(self.flame.both(up)) else {
                break;
            };
            for (n, run) in out.iter_mut().zip([0, 1]) {
                let is_top = up == 0 || up_at[run] > 0.0;
                *n += usize::from(at[run] <= 0.0 && is_top);
            }
        }
        out
    }

    /// There is room for the words over the boxes in a plot of `height` px.
    pub fn has_head(&self, height: f32) -> bool {
        self.compares() && !self.is_empty() && height + 0.5 >= FLAME_HEAD + FLAME_ROW + FLAME_FOOT
    }

    /// What the two runs are, such as `3,110 -> 3,000 ms`, and how much that changed.
    pub fn sums(&self) -> Option<(String, Change)> {
        let change = self.change(0)?;
        let text = match self.versus.by_share {
            true => "Each run is 100%".into(),
            false => format!(
                "{} \u{2192} {} {}",
                change.text(change.before),
                change.text(change.after),
                self.flame.unit
            ),
        };
        Some((text, change))
    }

    /// The box that `i` is in, or `i`, that has a width now.
    pub fn seen(&self, i: u32) -> u32 {
        let mut at = i;
        while at != 0 && self.x[at as usize][1] <= self.x[at as usize][0] {
            at = self.cell(at).1;
        }
        at
    }

    /// `range` is that of box `i`.
    pub fn is_range(&self, i: u32, range: [f64; 2]) -> bool {
        let [from, to] = self.range(i);
        (from - range[0]).abs() < NEAR && (to - range[1]).abs() < NEAR
    }

    /// Where `range` of `old`, which has the same boxes, is now.
    pub fn follow(&self, old: &Self, range: [f64; 2]) -> [f64; 2] {
        let holds = |i: u32| {
            let [from, to] = old.range(i);
            let is_in = from - NEAR <= range[0] && to + NEAR >= range[1];
            from < to && is_in && self.seen(i) == i
        };
        let mut at = 0;
        while let Some(next) = old.kids(at).find(|k| holds(*k)) {
            at = next;
        }
        if self.is_empty() {
            return range;
        }
        let ([a, b], [c, d]) = (old.range(at), self.range(at));
        range.map(|x| c + (x - a) / (b - a) * (d - c))
    }
}

/// What the colors mean, at the left of the foot.
pub(super) fn draw_key(scene: &mut Scene, colors: &FlameColors, room: f32) {
    let mid = scene.height - FLAME_FOOT / 2.0 + 1.0;
    let mut x = 0.0;
    let word = |x: f32, text: &str| words(x, mid, text.into(), colors.look.muted);
    let width = |text: &str| text_width(text, FONT) + 6.0;
    let steps = [-1.0, -0.66, -0.33, 0.0, 0.33, 0.66, 1.0];
    if width("less") + width("more") + steps.len() as f32 * SWATCH + 6.0 > room {
        return;
    }
    scene.shapes.push(word(x, "less"));
    x += width("less");
    for step in steps {
        let form = Form::Rect {
            x,
            y: mid - SWATCH / 2.0,
            w: SWATCH,
            h: SWATCH,
        };
        let shape = Shape::new(form, solid(colors.change(step)), None);
        scene.shapes.push(shape);
        x += SWATCH;
    }
    scene.shapes.push(word(x + 6.0, "more"));
}

/// The two runs in words, over the boxes on paper.
pub(super) fn draw_head(scene: &mut Scene, tree: &FlameTree, colors: &FlameColors) {
    let Some((mut text, change)) = tree.sums() else {
        return;
    };
    let ratio = change.ratio();
    if !ratio.is_empty() {
        text = format!("{text}  ({ratio})");
    }
    let [new, gone] = tree.new_and_gone();
    for (n, name) in [(new, "new"), (gone, "gone")] {
        if n > 0 {
            text = format!("{text}  \u{b7}  {n} {name}");
        }
    }
    let y = FLAME_HEAD / 2.0;
    let text = fit(&text, scene.width - PAD, FONT);
    let text = text.map(|text| words(PAD / 2.0, y, text, colors.look.text));
    scene.shapes.extend(text);
}

fn words(x: f32, y: f32, text: String, rgb: u32) -> Shape {
    let form = Form::Text {
        x,
        y,
        text,
        anchor: Anchor::Start,
        size: FONT,
    };
    Shape::new(form, solid(rgb), None)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::tests::{at, look, nums, rows, view, words};
    use super::super::{Flame, FlameSpot, paper};
    use super::*;
    use crate::plot::{PlotLook, PlotSettings};

    const BEFORE: Versus = Versus {
        run: Run::Before,
        by_share: false,
    };

    /// `old` is gone, `new` is new, `slow` doubles and `rest` stays.
    fn two() -> FlameTree {
        let after = rows(&[
            ("main;new;x", 20.0),
            ("main;slow", 40.0),
            ("main;rest", 100.0),
        ]);
        let before = rows(&[
            ("main;old;y;z", 60.0),
            ("main;slow", 20.0),
            ("main;rest", 100.0),
        ]);
        tree(&after, &before)
    }

    fn tree(after: &super::super::FlameRows, before: &super::super::FlameRows) -> FlameTree {
        FlameTree::new(Arc::new(Flame::new(after, Some(before)).unwrap())).unwrap()
    }

    fn ratio(t: &FlameTree, stack: &str) -> String {
        t.change(at(t, stack)).unwrap().ratio()
    }

    #[test]
    fn less_is_blue_and_more_is_red_with_any_colors_of_the_boxes() {
        let colors = |look: &PlotLook| {
            let colors = two().colors(&PlotSettings::default(), look).unwrap();
            [-1.0, 1.0].map(|strength| colors.change(strength))
        };
        let mut pale = look();
        pale.series = vec![0xC0CFC8, 0xC9D3B0];
        assert_eq!(colors(&pale), [0x338CED, 0xEB6263]);
    }

    #[test]
    fn a_box_has_its_width_in_the_run_that_shows_and_keeps_its_number() {
        let t = two();
        let old = t.seen_as(BEFORE);
        let i = |s| at(&t, s);
        assert_eq!((t.whole(), old.whole()), (160.0, 180.0));
        assert_eq!(t.range(i("main;rest")), [0.0, 0.625]);
        assert_eq!(old.range(i("main;old")), [100.0 / 180.0, 160.0 / 180.0]);
        assert_eq!(old.stack_text(i("main;slow")), "main;slow");
        let gone = i("main;old;y");
        assert_eq!((t.seen(gone), old.seen(gone)), (i("main"), gone));
        let ratios = ["main", "main;rest", "main;slow", "main;old;y", "main;new"];
        let ratios = ratios.map(|s| ratio(&t, s));
        assert_eq!(ratios, ["\u{2212}11%", "", "+100%", "gone", "new"]);
        assert_eq!(t.new_and_gone(), [1, 1], "only the top of a branch counts");
        assert_eq!(t.find(|n| n == "z").boxes.len(), 0);
        assert_eq!(old.find(|n| n == "z").boxes.len(), 1);
        assert_eq!(
            t.follow(&old, old.range(i("main;slow"))),
            t.range(i("main;slow"))
        );
    }

    #[test]
    fn a_share_compares_runs_that_did_not_do_the_same_work() {
        let after = rows(&[("a", 200.0), ("b", 600.0)]);
        let before = rows(&[("a", 50.0), ("b", 50.0)]);
        let t = tree(&after, &before);
        assert_eq!(ratio(&t, "a"), "+300%");
        assert_eq!(ratio(&t, "b"), "12x");
        let t = t.seen_as(Versus {
            run: Run::After,
            by_share: true,
        });
        assert_eq!(ratio(&t, "a"), "\u{2212}50%");
        let change = t.change(at(&t, "b")).unwrap();
        assert_eq!(change.delta_text(), "+25.0%");
        assert_eq!(t.sums().unwrap().0, "Each run is 100%");
    }

    #[test]
    fn a_function_adds_up_its_changes_and_finds_the_largest() {
        let after = rows(&[("a;f", 10.0), ("b;f;f", 50.0), ("b;f", 5.0)]);
        let before = rows(&[("a;f", 40.0), ("b;f;f", 55.0), ("c;g", 1.0)]);
        for t in [tree(&after, &before), tree(&after, &before).joined()] {
            let functions = t.functions();
            let of = |name: &str| {
                let is_it =
                    |f: &&super::super::Function| t.flame().names()[f.name as usize] == name;
                functions.iter().find(is_it).unwrap()
            };
            let [own, total] = of("f").change.unwrap();
            assert_eq!((own.before, own.after), (95.0, 65.0));
            assert_eq!((total.before, total.after), (95.0, 65.0));
            assert_eq!(t.stack_text(of("f").widest), "a;f");
            assert!(of("g").change.unwrap()[1].is_gone());
        }
        let after = rows(&[("f;g", 95.0), ("f", 5.0)]);
        let t = tree(&after, &rows(&[("f;g", 100.0)]));
        for (t, sign) in [
            (t, "+5"),
            (tree(&rows(&[("f;g", 1.0)]), &after), "\u{2212}5"),
        ] {
            let [own, _] = t.functions()[0].change.unwrap();
            assert_eq!(own.delta_text(), sign);
            assert!(!own.is_new() && !own.is_gone(), "both runs have it");
            assert!(["", "\u{2212}100%"].contains(&own.ratio().as_str()));
        }
    }

    #[test]
    fn callers_and_callees_have_room_for_both_runs() {
        let t = two();
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let around = t.around(t.name_at(at(&t, "main")), 400.0, &colors);
        let names = t.flame().names();
        let cells = around.cells.iter().map(|c| names[c.name as usize].as_str());
        assert_eq!(
            cells.collect::<Vec<_>>(),
            ["main", "rest", "old", "slow", "new", "x", "y", "z"]
        );
        for spot in &around.scene.spots {
            let Form::Rect { x, w, .. } = spot.form else {
                panic!("{:?}", spot.form);
            };
            assert!(x >= 0.0 && x + w <= 400.0, "{x} {w}");
        }
    }

    #[test]
    fn the_color_is_the_change_and_the_words_say_it() {
        let t = two();
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let shown = t.scene(&view(600.0), &colors);
        let all = words(&shown.scene);
        for word in ["slow  +100%", "new  new", "rest", "less", "more"] {
            assert!(all.contains(&word), "{word} in {all:?}");
        }
        assert!(!all.iter().any(|w| w.starts_with("old")));
        let color = |x: f32| {
            let Some(FlameSpot::Box(i)) = shown.hit(x, 50.0) else {
                panic!("no box at {x}");
            };
            t.change(i).unwrap().strength()
        };
        assert_eq!(color(10.0), 0.0);
        assert!(color(400.0) > 0.5);
        assert!(t.change(at(&t, "main;old")).unwrap().strength() < -0.9);
        assert!(colors.change(-1.0) != colors.change(1.0));

        let set = PlotSettings::default();
        let height = t.flame().height();
        let paper = paper(&Arc::new(t.flame().clone()), &set, [600.0, height], &look()).unwrap();
        let head = "180 \u{2192} 160 ms  (\u{2212}11%)  \u{b7}  1 new  \u{b7}  1 gone";
        assert!(words(&paper).contains(&head), "{:?}", words(&paper));
        assert!(paper.hit(10.0, FLAME_HEAD - 4.0).is_none());
        assert!(paper.hit(10.0, FLAME_HEAD + 30.0).is_some());
        let small = |size| super::super::paper(&Arc::new(t.flame().clone()), &set, size, &look());
        for shape in small([140.0, height]).unwrap().shapes {
            if let Form::Text { x, text, .. } = &shape.form {
                assert!(
                    x + text_width(text, FONT) <= 140.0 || text.contains("more"),
                    "{text}"
                );
            }
        }
        let low = small([600.0, 60.0]).unwrap();
        assert!(!words(&low).iter().any(|w| w.contains("ms")));
        assert!(
            low.hit(10.0, 10.0).is_some(),
            "the boxes take the room of the words"
        );
    }

    #[test]
    fn a_small_branch_that_is_new_is_not_the_same() {
        let after = rows(&[("main;rest", 10_000.0), ("main;init", 5.0), ("main;x", 2.0)]);
        let before = rows(&[("main;rest", 10_000.0), ("main;x", 1.0)]);
        let t = tree(&after, &before);
        assert_eq!(
            (ratio(&t, "main;init"), t.new_and_gone()),
            ("new".into(), [1, 0])
        );
        assert_eq!(ratio(&t, "main;x"), "", "too small to matter");
    }

    #[test]
    fn a_switch_finds_the_box_of_a_range_that_was_rounded() {
        let t = tree(
            &rows(&[("a", 1.0), ("b", 9.0)]),
            &rows(&[("a", 20.0), ("b", 5.0)]),
        );
        let b = at(&t, "b");
        let [from, to] = t.range(b);
        let part = to - from;
        let range = [to - part, to];
        assert!(range != t.range(b) && t.is_range(b, range));
        let old = t.seen_as(BEFORE);
        let [from, to] = old.follow(&t, range);
        assert!(
            (from - 0.8).abs() < 1e-9 && (to - 1.0).abs() < 1e-9,
            "{from} {to}"
        );
    }

    #[test]
    fn callers_and_callees_by_share_have_the_width_of_their_share() {
        let t = tree(&rows(&[("main;new", 100.0)]), &rows(&[("main;old", 1e5)]));
        let colors = t.colors(&PlotSettings::default(), &look()).unwrap();
        let count = |t: &FlameTree| t.around(t.name_at(1), 400.0, &colors).cells.len();
        assert_eq!(count(&t), 2, "one of them is too thin");
        let by_share = Versus {
            by_share: true,
            ..Versus::default()
        };
        assert_eq!(count(&t.seen_as(by_share)), 3);
    }

    #[test]
    fn a_tip_has_the_columns_of_the_run_that_shows() {
        let mut after = rows(&[("a;b", 1.0)]);
        let mut before = rows(&[("a;b", 2.0), ("a;c", 3.0)]);
        after.tips = vec![("bytes".into(), nums(&[10.0]))];
        before.tips = vec![("bytes".into(), nums(&[7.0, 8.0]))];
        let t = tree(&after, &before);
        let facts = |t: &FlameTree, s| {
            let facts = t.facts(at(t, s)).into_iter();
            facts.map(|(a, b)| format!("{a} {b}")).collect::<Vec<_>>()
        };
        assert_eq!(facts(&t, "a;b"), ["own 2 \u{2192} 1", "bytes 10"]);
        assert_eq!(facts(&t, "a;c"), ["own 3 \u{2192} 0"]);
        assert_eq!(facts(&t.seen_as(BEFORE), "a"), ["bytes 15"]);
        assert_eq!(facts(&t.seen_as(BEFORE).joined(), "a")[0], "bytes 15");
    }

    #[test]
    fn a_run_can_be_empty() {
        let some = rows(&[("a;b", 1.0)]);
        let none = rows(&[]);
        let gone = tree(&none, &some);
        assert_eq!(
            (gone.count(), gone.whole(), gone.new_and_gone()),
            (3, 1.0, [0, 1])
        );
        let colors = gone.colors(&PlotSettings::default(), &look()).unwrap();
        assert_eq!(gone.scene(&view(300.0), &colors).scene.spots.len(), 1);
        assert_eq!(gone.seen_as(BEFORE).range(2), [0.0, 1.0]);
        assert_eq!(gone.follow(&gone.seen_as(BEFORE), [0.0, 0.5]), [0.0, 0.5]);
        assert_eq!(tree(&some, &none).new_and_gone(), [1, 0]);
        let empty = tree(&none, &none);
        assert!(empty.is_empty() && empty.sums().is_none() && empty.joined().is_empty());
    }

    #[test]
    fn a_damaged_run_is_refused() {
        let good = two().flame().clone();
        let spoil: [fn(&mut super::super::Old); 4] = [
            |old| old.cells[1].1 = f64::NAN,
            |old| old.cells.truncate(2),
            |old| old.cells[1].0 = f64::NAN,
            |old| old.tips.push(super::super::TipValues::Sum(vec![])),
        ];
        for (i, spoil) in spoil.iter().enumerate() {
            let mut bad = good.clone();
            spoil(bad.old.as_mut().unwrap());
            assert!(FlameTree::new(Arc::new(bad)).is_err(), "{i}");
        }
        let mut huge = tree(
            &rows(&[("f", 1.0), ("f;f;g", 1.0), ("f;g", 1.0)]),
            &rows(&[]),
        )
        .flame()
        .clone();
        huge.cells.iter_mut().for_each(|c| c.3 = 1e308);
        let huge = FlameTree::new(Arc::new(huge)).unwrap();
        assert_eq!(huge.joined().count(), huge.count(), "the sum is no number");
        let mut alone = good;
        alone.old = None;
        assert!(
            FlameTree::new(Arc::new(alone)).is_err(),
            "a box with no value"
        );
    }
}
