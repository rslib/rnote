//! Deterministic hand-sketch geometry for boards: seeded wobble, dashing, hatching and
//! rounded corners. Every function is pure, so a sketch never moves while the board pans
//! or zooms.

use gpui_kit::{Hsla, Rgba};
use rnote_core::{FillStyle, StrokeStyle};

/// Distance along a path between two random wobble offsets.
const WOBBLE_STEP: f32 = 24.0;
/// Most pieces one segment is cut into, so a huge shape stays cheap.
const MAX_PIECES: usize = 64;
const DASH_ON: f32 = 8.0;
const DASH_OFF: f32 = 5.0;
const DOT_ON: f32 = 1.5;
const DOT_OFF: f32 = 4.0;
/// Gap between two hatch lines, in board units.
pub const HATCH_GAP: f32 = 8.0;
/// Most hatch lines one shape gets, whatever its size.
const MAX_HATCH_LINES: f32 = 256.0;
const CORNER_STEPS: usize = 6;
/// A wobble never exceeds this share of the path length.
const WOBBLE_MAX_SHARE: f32 = 0.05;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    /// SplitMix64, public domain (Sebastiano Vigna).
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A value in `[0, 1)`.
    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A value in `[-1, 1)`.
    fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

/// A stable seed for an item id (FNV-1a, 64 bit).
pub fn seed_of(id: &str) -> u64 {
    id.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Parses `#RGB`, `#RGBA`, `#RRGGBB` and `#RRGGBBAA`, in any case.
pub fn parse_hex_color(s: &str) -> Option<Hsla> {
    hex_digits(s.strip_prefix('#')?)
}

fn hex_digits(h: &str) -> Option<Hsla> {
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let nib = |i: usize| u8::from_str_radix(&h[i..=i], 16).ok().map(|v| v * 17);
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    let (r, g, b, a) = match h.len() {
        3 => (nib(0)?, nib(1)?, nib(2)?, 255),
        4 => (nib(0)?, nib(1)?, nib(2)?, nib(3)?),
        6 => (byte(0)?, byte(2)?, byte(4)?, 255),
        8 => (byte(0)?, byte(2)?, byte(4)?, byte(6)?),
        _ => return None,
    };
    let c = |v: u8| f32::from(v) / 255.0;
    Some(
        Rgba {
            r: c(r),
            g: c(g),
            b: c(b),
            a: c(a),
        }
        .into(),
    )
}

const NAMED_COLORS: [(&str, u32); 20] = [
    ("black", 0x00_00_00),
    ("white", 0xff_ff_ff),
    ("gray", 0x80_80_80),
    ("grey", 0x80_80_80),
    ("red", 0xff_00_00),
    ("orange", 0xff_a5_00),
    ("yellow", 0xff_ff_00),
    ("green", 0x00_80_00),
    ("teal", 0x00_80_80),
    ("cyan", 0x00_ff_ff),
    ("blue", 0x00_00_ff),
    ("indigo", 0x4b_00_82),
    ("purple", 0x80_00_80),
    ("violet", 0xee_82_ee),
    ("pink", 0xff_c0_cb),
    ("magenta", 0xff_00_ff),
    ("brown", 0xa5_2a_2a),
    ("coral", 0xff_7f_50),
    ("gold", 0xff_d7_00),
    ("navy", 0x00_00_80),
];

fn named_color(name: &str) -> Option<Hsla> {
    let (_, rgb) = NAMED_COLORS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))?;
    let c = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.0;
    Some(
        Rgba {
            r: c(16),
            g: c(8),
            b: c(0),
            a: 1.0,
        }
        .into(),
    )
}

fn number(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// A number, or a percent that maps `0..=100` onto `0..=full`.
fn scaled(s: &str, full: f32) -> Option<f32> {
    match s.strip_suffix('%') {
        Some(p) => number(p).map(|v| v / 100.0 * full),
        None => number(s),
    }
}

fn alpha_of(s: &str) -> Option<f32> {
    scaled(s, 1.0).map(|v| v.clamp(0.0, 1.0))
}

/// Parses `rgb()`, `rgba()`, `hsl()` and `hsla()` with commas or the space and slash form.
fn parse_function(s: &str) -> Option<Hsla> {
    let (name, rest) = s.split_once('(')?;
    let inner = rest.strip_suffix(')')?;
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if !matches!(parts.len(), 3 | 4) {
        return None;
    }
    let a = parts.get(3).map_or(Some(1.0), |p| alpha_of(p))?;
    match name.trim().to_ascii_lowercase().as_str() {
        "rgb" | "rgba" => {
            let c = |i: usize| scaled(parts[i], 255.0).map(|v| v.clamp(0.0, 255.0) / 255.0);
            Some(
                Rgba {
                    r: c(0)?,
                    g: c(1)?,
                    b: c(2)?,
                    a,
                }
                .into(),
            )
        }
        "hsl" | "hsla" => {
            let hue = number(parts[0].strip_suffix("deg").unwrap_or(parts[0]))?;
            let pct = |i: usize| {
                let p = parts[i].strip_suffix('%').unwrap_or(parts[i]);
                number(p).map(|v| v.clamp(0.0, 100.0) / 100.0)
            };
            Some(Hsla {
                h: hue.rem_euclid(360.0) / 360.0,
                s: pct(1)?,
                l: pct(2)?,
                a,
            })
        }
        _ => None,
    }
}

/// Parses a CSS color: hex (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, with or without the
/// `#`), `rgb()`, `rgba()`, `hsl()`, `hsla()` and the common color names. Gives `None`
/// for anything else, including `transparent`.
pub fn parse_color(s: &str) -> Option<Hsla> {
    let s = s.trim();
    if s.contains('(') {
        return parse_function(s);
    }
    parse_hex_color(s)
        .or_else(|| hex_digits(s))
        .or_else(|| named_color(s))
}

fn path_len(pts: &[[f32; 2]]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// One wobbly pass: the path cut into short pieces, each point moved by a smooth random
/// offset of at most `amp` per axis.
fn wobble(rng: &mut Rng, pts: &[[f32; 2]], amp: f32) -> Vec<[f32; 2]> {
    let mut cut: Vec<([f32; 2], f32)> = Vec::new();
    let mut at = 0.0;
    for w in pts.windows(2) {
        let len = dist(w[0], w[1]);
        let pieces = ((len / WOBBLE_STEP).ceil() as usize).clamp(1, MAX_PIECES);
        for i in 0..pieces {
            let t = i as f32 / pieces as f32;
            cut.push((
                [
                    w[0][0] + (w[1][0] - w[0][0]) * t,
                    w[0][1] + (w[1][1] - w[0][1]) * t,
                ],
                at + len * t,
            ));
        }
        at += len;
    }
    if let Some(&last) = pts.last() {
        cut.push((last, at));
    }
    const MAX_ROUGH_KNOTS: usize = 256;
    let step = (at / MAX_ROUGH_KNOTS as f32).max(WOBBLE_STEP);
    let knots = ((at / step).ceil() as usize + 2).min(MAX_ROUGH_KNOTS + 2);
    let offsets: Vec<[f32; 2]> = (0..knots)
        .map(|_| [rng.signed() * amp, rng.signed() * amp])
        .collect();
    cut.into_iter()
        .map(|(p, s)| {
            let k = ((s / step) as usize).min(knots - 2);
            let t = smooth((s / step - k as f32).clamp(0.0, 1.0));
            let (a, b) = (offsets[k], offsets[k + 1]);
            [
                p[0] + a[0] + (b[0] - a[0]) * t,
                p[1] + a[1] + (b[1] - a[1]) * t,
            ]
        })
        .collect()
}

/// The strokes that draw `pts` by hand: the path itself at roughness 0, else two wobbly
/// passes. Roughness 1 wobbles by about 1.5 px and 2 by about 3.2 px, less on a short path.
pub fn rough_polyline(seed: u64, pts: &[[f32; 2]], roughness: u8) -> Vec<Vec<[f32; 2]>> {
    let total = path_len(pts);
    if roughness == 0 || pts.len() < 2 || total <= 0.0 {
        return vec![pts.to_vec()];
    }
    let base: f32 = if roughness == 1 { 1.5 } else { 3.2 };
    let amp = base.min(total * WOBBLE_MAX_SHARE);
    let mut rng = Rng::new(seed);
    (0..2).map(|_| wobble(&mut rng, pts, amp)).collect()
}

/// Cuts a path into the pieces that a dashed or dotted line of `width` draws.
pub fn dash_polyline(pts: &[[f32; 2]], style: StrokeStyle, width: f32) -> Vec<Vec<[f32; 2]>> {
    const MAX_DASH_SEGMENTS: usize = 2_048;
    let w = width.max(0.5);
    let (on, off) = match style {
        StrokeStyle::Solid => return vec![pts.to_vec()],
        StrokeStyle::Dashed => (DASH_ON * w, DASH_OFF * w),
        StrokeStyle::Dotted => (DOT_ON * w, DOT_OFF * w),
    };
    if path_len(pts) / (on + off) > MAX_DASH_SEGMENTS as f32 {
        return vec![pts.to_vec()];
    }
    let mut out: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut drawing = true;
    let mut left = on;
    let mut cur: Vec<[f32; 2]> = Vec::new();
    if let Some(&first) = pts.first() {
        cur.push(first);
    }
    for seg in pts.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let len = dist(a, b);
        if len == 0.0 {
            continue;
        }
        let mut from = 0.0;
        while len - from > left {
            from += left;
            let t = from / len;
            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            if drawing {
                cur.push(p);
                out.push(std::mem::take(&mut cur));
            } else {
                cur = vec![p];
            }
            drawing = !drawing;
            left = if drawing { on } else { off };
        }
        left -= len - from;
        if drawing {
            cur.push(b);
        }
    }
    if drawing && cur.len() > 1 {
        out.push(cur);
    }
    out
}

/// A closed rectangle outline with quarter-circle corners of `radius`, which is cut to
/// half the shorter side.
pub fn rounded_rect_polyline(x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> Vec<[f32; 2]> {
    let (x0, x1) = (x0.min(x1), x0.max(x1));
    let (y0, y1) = (y0.min(y1), y0.max(y1));
    let r = radius.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0).max(0.0);
    let corners = [
        ([x1 - r, y0 + r], -std::f32::consts::FRAC_PI_2),
        ([x1 - r, y1 - r], 0.0),
        ([x0 + r, y1 - r], std::f32::consts::FRAC_PI_2),
        ([x0 + r, y0 + r], std::f32::consts::PI),
    ];
    let mut out = Vec::with_capacity(4 * (CORNER_STEPS + 1) + 1);
    for (c, start) in corners {
        for i in 0..=CORNER_STEPS {
            let a = start + std::f32::consts::FRAC_PI_2 * i as f32 / CORNER_STEPS as f32;
            out.push([c[0] + r * a.cos(), c[1] + r * a.sin()]);
        }
    }
    out.push(out[0]);
    out
}

/// The chords of `poly` on the lines `sign * x + y = c`, as segments inside it.
fn chords(poly: &[[f32; 2]], sign: f32, c: f32) -> Vec<[[f32; 2]; 2]> {
    let f = |p: [f32; 2]| sign * p[0] + p[1] - c;
    let mut xs: Vec<f32> = Vec::new();
    for w in poly.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (fa, fb) = (f(a), f(b));
        if (fa <= 0.0) != (fb <= 0.0) {
            let t = fa / (fa - fb);
            xs.push(a[0] + (b[0] - a[0]) * t);
        }
    }
    xs.sort_by(f32::total_cmp);
    xs.as_chunks::<2>()
        .0
        .iter()
        .map(|[a, b]| [[*a, c - sign * a], [*b, c - sign * b]])
        .collect()
}

/// Parallel lines at 45 degrees that fill a closed polygon: one direction for hachure,
/// both for cross-hatch, none for a solid fill. Roughness 1 and 2 move each line a little
/// and shorten its ends, so the lines never leave the polygon.
pub fn hatch_polygon(
    seed: u64,
    poly: &[[f32; 2]],
    fill_style: FillStyle,
    roughness: u8,
) -> Vec<Vec<[f32; 2]>> {
    let signs: &[f32] = match fill_style {
        FillStyle::Solid => return Vec::new(),
        FillStyle::Hachure => &[1.0],
        FillStyle::CrossHatch => &[1.0, -1.0],
    };
    if poly.len() < 3 {
        return Vec::new();
    }
    let mut rng = Rng::new(seed);
    let rough = f32::from(roughness);
    let mut out = Vec::new();
    for &sign in signs {
        let key = |p: &[f32; 2]| sign * p[0] + p[1];
        let lo = poly.iter().map(key).fold(f32::INFINITY, f32::min);
        let hi = poly.iter().map(key).fold(f32::NEG_INFINITY, f32::max);
        let gap = (HATCH_GAP * std::f32::consts::SQRT_2).max((hi - lo) / MAX_HATCH_LINES);
        let mut c = lo + gap / 2.0;
        while c < hi {
            let jitter = rng.signed() * gap * 0.12 * rough;
            for [mut a, mut b] in chords(poly, sign, c + jitter) {
                let len = dist(a, b);
                let cut = (rng.unit() * 1.5 * rough).min(len / 4.0);
                if cut > 0.0 && len > 0.0 {
                    let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
                    a = [a[0] + ux * cut, a[1] + uy * cut];
                    b = [b[0] - ux * cut, b[1] - uy * cut];
                }
                out.push(vec![a, b]);
            }
            c += gap;
        }
    }
    out
}

/// Hatch lines that fill the rectangle `(x0, y0)` to `(x1, y1)`.
pub fn hatch_rect(
    seed: u64,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    fill_style: FillStyle,
    roughness: u8,
) -> Vec<Vec<[f32; 2]>> {
    let poly = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
    hatch_polygon(seed, &poly, fill_style, roughness)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: [[f32; 2]; 5] = [
        [0.0, 0.0],
        [100.0, 0.0],
        [100.0, 60.0],
        [0.0, 60.0],
        [0.0, 0.0],
    ];

    fn seg_gap(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        dist(p, [a[0] + dx * t, a[1] + dy * t])
    }

    #[test]
    fn the_seed_of_an_id_is_stable_and_differs_between_ids() {
        assert_eq!(seed_of("shape-1"), seed_of("shape-1"));
        assert_ne!(seed_of("shape-1"), seed_of("shape-2"));
    }

    #[test]
    fn roughness_zero_returns_the_path_unchanged() {
        assert_eq!(rough_polyline(7, &RECT, 0), vec![RECT.to_vec()]);
    }

    #[test]
    fn a_rough_path_is_two_stable_passes_that_stay_near_the_path() {
        let a = rough_polyline(seed_of("a"), &RECT, 1);
        assert_eq!(a.len(), 2);
        assert_eq!(a, rough_polyline(seed_of("a"), &RECT, 1));
        assert_ne!(a, rough_polyline(seed_of("b"), &RECT, 1));
        assert_ne!(a[0], a[1]);
        assert_ne!(a[0], RECT.to_vec());
        let rougher = rough_polyline(seed_of("a"), &RECT, 2);
        assert_ne!(a, rougher);
        let reach = |passes: &[Vec<[f32; 2]>], amp: f32| {
            passes.iter().flatten().all(|p| {
                RECT.windows(2)
                    .any(|w| seg_gap(*p, w[0], w[1]) <= amp * std::f32::consts::SQRT_2 + 1e-3)
            })
        };
        assert!(reach(&a, 1.5));
        assert!(reach(&rougher, 3.2));
    }

    #[test]
    fn a_tiny_path_does_not_wobble_past_its_size() {
        let tiny = [[0.0, 0.0], [2.0, 0.0]];
        for pass in rough_polyline(3, &tiny, 2) {
            for p in pass {
                assert!(p[0].abs() <= 3.0 && p[1].abs() <= 0.2, "{p:?}");
            }
        }
        let point = [[1.0, 1.0], [1.0, 1.0]];
        assert_eq!(rough_polyline(3, &point, 2), vec![point.to_vec()]);
    }

    #[test]
    fn solid_dashing_keeps_the_path() {
        assert_eq!(
            dash_polyline(&RECT, StrokeStyle::Solid, 2.0),
            vec![RECT.to_vec()]
        );
    }

    #[test]
    fn dashes_and_dots_cut_a_line_into_pieces() {
        let line = [[0.0, 0.0], [130.0, 0.0]];
        let dashes = dash_polyline(&line, StrokeStyle::Dashed, 1.0);
        assert_eq!(dashes.len(), 10);
        assert_eq!(dashes[0], vec![[0.0, 0.0], [8.0, 0.0]]);
        assert_eq!(dashes[1][0], [13.0, 0.0]);
        let dots = dash_polyline(&line, StrokeStyle::Dotted, 2.0);
        assert_eq!(dots[0], vec![[0.0, 0.0], [3.0, 0.0]]);
        assert_eq!(dots[1][0], [11.0, 0.0]);
        assert!(dots.len() > dashes.len());
    }

    #[test]
    fn a_dash_runs_round_a_corner() {
        let bend = [[0.0, 0.0], [5.0, 0.0], [5.0, 10.0]];
        let dashes = dash_polyline(&bend, StrokeStyle::Dashed, 1.0);
        assert_eq!(dashes[0], vec![[0.0, 0.0], [5.0, 0.0], [5.0, 3.0]]);
    }

    #[test]
    fn a_rounded_rect_is_closed_and_inside_its_box() {
        let r = rounded_rect_polyline(0.0, 0.0, 100.0, 40.0, 10.0);
        assert_eq!(r.first(), r.last());
        assert!(
            r.iter()
                .all(|p| (0.0..=100.0).contains(&p[0]) && (0.0..=40.0).contains(&p[1]))
        );
        assert!(!r.contains(&[0.0, 0.0]), "the corner is cut");
        let capped = rounded_rect_polyline(0.0, 0.0, 100.0, 40.0, 500.0);
        assert!(capped.iter().all(|p| (0.0..=40.0).contains(&p[1])));
    }

    fn inside(lines: &[Vec<[f32; 2]>], x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
        let e = 1e-3;
        lines
            .iter()
            .flatten()
            .all(|p| p[0] >= x0 - e && p[0] <= x1 + e && p[1] >= y0 - e && p[1] <= y1 + e)
    }

    #[test]
    fn hachure_runs_one_way_and_cross_hatch_both_ways_inside_the_box() {
        let h = hatch_rect(1, 0.0, 0.0, 100.0, 60.0, FillStyle::Hachure, 0);
        let x = hatch_rect(1, 0.0, 0.0, 100.0, 60.0, FillStyle::CrossHatch, 0);
        assert!(!h.is_empty());
        assert!(inside(&h, 0.0, 0.0, 100.0, 60.0));
        assert!(inside(&x, 0.0, 0.0, 100.0, 60.0));
        assert!(x.len() > h.len());
        assert!(
            h.iter()
                .all(|l| ((l[1][0] - l[0][0]) + (l[1][1] - l[0][1])).abs() < 1e-3),
            "every hachure line has the slope of -1"
        );
        assert!(hatch_rect(1, 0.0, 0.0, 100.0, 60.0, FillStyle::Solid, 0).is_empty());
    }

    #[test]
    fn rough_hatching_is_stable_and_stays_inside_the_box() {
        let a = hatch_rect(9, 0.0, 0.0, 100.0, 60.0, FillStyle::CrossHatch, 2);
        assert_eq!(
            a,
            hatch_rect(9, 0.0, 0.0, 100.0, 60.0, FillStyle::CrossHatch, 2)
        );
        assert_ne!(
            a,
            hatch_rect(9, 0.0, 0.0, 100.0, 60.0, FillStyle::CrossHatch, 0)
        );
        assert!(inside(&a, 0.0, 0.0, 100.0, 60.0));
    }

    #[test]
    fn hatching_a_diamond_stays_inside_the_diamond() {
        let d = [
            [50.0, 0.0],
            [100.0, 30.0],
            [50.0, 60.0],
            [0.0, 30.0],
            [50.0, 0.0],
        ];
        let lines = hatch_polygon(1, &d, FillStyle::CrossHatch, 0);
        assert!(!lines.is_empty());
        let in_diamond =
            |p: &[f32; 2]| (p[0] - 50.0).abs() / 50.0 + (p[1] - 30.0).abs() / 30.0 <= 1.0 + 1e-3;
        assert!(lines.iter().flatten().all(in_diamond));
    }

    #[test]
    fn a_huge_box_gets_a_bounded_number_of_lines() {
        let lines = hatch_rect(1, 0.0, 0.0, 900_000.0, 900_000.0, FillStyle::CrossHatch, 0);
        assert!(lines.len() <= 2 * (MAX_HATCH_LINES as usize + 2));
    }

    #[test]
    fn hex_colors_parse_in_three_forms_and_any_case() {
        let red = parse_hex_color("#F00").unwrap();
        assert_eq!(red, parse_hex_color("#ff0000").unwrap());
        assert_eq!(parse_hex_color("#f008"), parse_hex_color("#ff000088"));
        assert_eq!(red.a, 1.0);
        let half = parse_hex_color("#FF000080").unwrap();
        assert!((half.a - 128.0 / 255.0).abs() < 1e-3);
        assert_eq!(half.h, red.h);
        assert_eq!(
            parse_hex_color("#1971c2"),
            parse_hex_color("#1971C2"),
            "case does not matter"
        );
    }

    #[test]
    fn bad_hex_colors_give_none() {
        for bad in ["", "#", "ff0000", "#ff", "#fffff", "#gg0000", "#ff00000"] {
            assert!(parse_hex_color(bad).is_none(), "{bad}");
        }
        assert!(parse_hex_color("#é12").is_none());
    }

    fn rgb_of(c: Hsla) -> [u8; 4] {
        let r: Rgba = c.into();
        [r.r, r.g, r.b, r.a].map(|v| (v * 255.0).round() as u8)
    }

    fn rgba(s: &str) -> [u8; 4] {
        rgb_of(parse_color(s).unwrap_or_else(|| panic!("{s} parses")))
    }

    #[test]
    fn parse_color_reads_every_hex_form_with_or_without_the_hash() {
        assert_eq!(rgba("#f00"), [255, 0, 0, 255]);
        assert_eq!(rgba("#f008"), [255, 0, 0, 136]);
        assert_eq!(rgba("#1971c2"), [25, 113, 194, 255]);
        assert_eq!(rgba("#FF000080"), [255, 0, 0, 128]);
        assert_eq!(rgba("1971c2"), [25, 113, 194, 255]);
        assert_eq!(rgba("F00"), [255, 0, 0, 255]);
        assert_eq!(rgba("ff000080"), [255, 0, 0, 128]);
        assert_eq!(rgba("  #1971c2  "), [25, 113, 194, 255]);
        assert_eq!(parse_color("#1971c2"), parse_hex_color("#1971c2"));
    }

    #[test]
    fn parse_color_reads_rgb_with_commas_and_with_spaces() {
        assert_eq!(rgba("rgb(255, 100, 0)"), [255, 100, 0, 255]);
        assert_eq!(rgba("rgb(255,100,0)"), [255, 100, 0, 255]);
        assert_eq!(rgba("RGB(255, 100, 0)"), [255, 100, 0, 255]);
        assert_eq!(rgba("rgba(25, 113, 194, 0.5)"), [25, 113, 194, 128]);
        assert_eq!(rgba("rgb(255 100 0 / 50%)"), [255, 100, 0, 128]);
        assert_eq!(rgba("rgb(255 100 0 / 0.5)"), [255, 100, 0, 128]);
        assert_eq!(rgba("rgb(255 100 0)"), [255, 100, 0, 255]);
        assert_eq!(rgba("rgb(100%, 0%, 50%)"), [255, 0, 128, 255]);
        assert_eq!(rgba("rgba(255, 100, 0, 50%)"), [255, 100, 0, 128]);
    }

    #[test]
    fn parse_color_clamps_rgb_and_alpha() {
        assert_eq!(rgba("rgb(300, -20, 0)"), [255, 0, 0, 255]);
        assert_eq!(rgba("rgba(0, 0, 0, 7)"), [0, 0, 0, 255]);
        assert_eq!(rgba("rgba(0, 0, 0, -1)"), [0, 0, 0, 0]);
        assert_eq!(rgba("rgba(0, 0, 0, 250%)"), [0, 0, 0, 255]);
    }

    #[test]
    fn parse_color_reads_hsl_and_wraps_the_hue() {
        assert_eq!(rgba("hsl(0, 100%, 50%)"), [255, 0, 0, 255]);
        assert_eq!(rgba("hsl(120, 100%, 25%)"), [0, 128, 0, 255]);
        assert_eq!(rgba("hsl(240 100% 50%)"), [0, 0, 255, 255]);
        assert_eq!(rgba("hsla(0, 100%, 50%, 0.5)"), [255, 0, 0, 128]);
        assert_eq!(rgba("hsl(0 100% 50% / 50%)"), [255, 0, 0, 128]);
        assert_eq!(rgba("hsl(360, 100%, 50%)"), rgba("hsl(0, 100%, 50%)"));
        assert_eq!(rgba("hsl(480, 100%, 50%)"), rgba("hsl(120, 100%, 50%)"));
        assert_eq!(rgba("hsl(-120, 100%, 50%)"), rgba("hsl(240, 100%, 50%)"));
        assert_eq!(rgba("hsl(0deg, 100%, 50%)"), [255, 0, 0, 255]);
        assert_eq!(rgba("hsl(0, 250%, -5%)"), [0, 0, 0, 255]);
        let blue = parse_color("hsl(210, 80%, 50%)").unwrap();
        assert!((blue.h - 210.0 / 360.0).abs() < 1e-6);
        assert_eq!((blue.s, blue.l, blue.a), (0.8, 0.5, 1.0));
    }

    #[test]
    fn parse_color_reads_names_in_any_case() {
        assert_eq!(rgba("red"), [255, 0, 0, 255]);
        assert_eq!(rgba("Navy"), [0, 0, 128, 255]);
        assert_eq!(rgba("GOLD"), [255, 215, 0, 255]);
        assert_eq!(rgba("gray"), rgba("grey"));
        for name in [
            "black", "white", "gray", "grey", "red", "orange", "yellow", "green", "teal", "cyan",
            "blue", "indigo", "purple", "violet", "pink", "magenta", "brown", "coral", "gold",
            "navy",
        ] {
            assert!(parse_color(name).is_some(), "{name}");
        }
    }

    #[test]
    fn parse_color_rejects_what_is_not_a_color() {
        for bad in [
            "",
            "   ",
            "#",
            "transparent",
            "nope",
            "#gg0000",
            "#ff00000",
            "ff",
            "fffff",
            "rgb(1, 2)",
            "rgb(1, 2, 3, 4, 5)",
            "rgb(1, 2, x)",
            "rgb(1, 2, 3",
            "rgb 1, 2, 3)",
            "rgb(1, 2, 3, bad)",
            "rgb(nan, 0, 0)",
            "hsl(a, 10%, 10%)",
            "hsl(10, 10%)",
            "hwb(0, 0%, 0%)",
            "red!",
        ] {
            assert!(parse_color(bad).is_none(), "{bad:?}");
        }
    }
}
