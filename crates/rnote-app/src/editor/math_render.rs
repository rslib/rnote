//! Display math: a 2D layout of a parsed LaTeX expression and the flat element that draws it.
//! Every size is set here in whole px, so the height of the layout is the height drawn.

use std::f32::consts::PI;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Hsla, SharedString, canvas, div, px};
use rnote_core::{AccentKind, MathExpr, MathNode, MathStyle, MatrixKind, parse_math};

use super::custom_blocks::stroke;
use super::style::EditorStyle;

/// The space above and below an equation.
pub const MATH_PAD: f32 = 8.0;
/// A glyph's line box as a factor of its size.
const LINE: f32 = 1.25;
const MIN_SIZE: f32 = 10.0;
const SCRIPT_SCALE: f32 = 0.72;
const FRAC_SCALE: f32 = 0.9;
const ROOT_INDEX_SCALE: f32 = 0.6;
const BIG_OP_SCALE: f32 = 1.45;
const MAX_DEPTH: usize = 32;
const OP_MARGIN: f32 = 4.0;
/// TeX's thin space, in em.
const THIN_EM: f32 = 0.17;
const FRAC_GAP: f32 = 2.0;
const FRAC_OVERHANG: f32 = 2.0;
/// The line over a radicand or an `\overline` and the room between it and the body.
const RULED_H: f32 = 2.0;
const ACCENT_EM: f32 = 0.3;
const RADICAL_EM: f32 = 0.6;
/// A body taller than this many lines takes a drawn delimiter in place of a glyph.
const GLYPH_DELIMITER_LINES: f32 = 1.5;
const MATRIX_ROW_GAP_EM: f32 = 0.3;

/// The px that the block of `expr` takes at `base_px` text, padding included.
pub fn math_block_height(expr: &MathExpr, base_px: f32) -> f32 {
    lay(expr, base_px).height() + 2.0 * MATH_PAD
}

/// The equation of `latex`, centered in the width it gets. A wider one scrolls sideways.
pub fn render_math_block(latex: &str, style: &EditorStyle) -> AnyElement {
    let eq = lay(&parse_math(latex), style.body_size.as_f32());
    let h = eq.height() + 2.0 * MATH_PAD;
    let ink = style.text;
    div()
        .id("math-scroll")
        .flex()
        .items_start()
        .w_full()
        .h(px(h))
        .py(px(MATH_PAD))
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .font_family(style.text_family.clone())
        .text_color(ink)
        .child(
            div()
                .debug_selector(|| "math-equation".into())
                .mx_auto()
                .flex_shrink_0()
                .child(element(eq, ink, &style.mono_family)),
        )
        .into_any_element()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Face {
    italic: bool,
    bold: bool,
    mono: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Paren,
    Bracket,
    Brace,
    Pipe,
    DoublePipe,
    Angle,
    Floor,
    Ceil,
    Radical,
    Hat,
    Tilde,
    Bar,
    Arrow,
    Dot,
    Ddot,
}

/// A laid out part. `above` and `below` are its reach from the math axis, the middle of a
/// line of text, so the parts of a row line up their operators and fraction bars.
#[derive(Debug, Clone)]
struct Piece {
    above: f32,
    below: f32,
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Glyphs {
        text: String,
        size: f32,
        face: Face,
        margin: f32,
    },
    /// Empty room this wide; it may be negative.
    Space(f32),
    Row(Vec<Piece>),
    /// Top to bottom, each part centered or at the left.
    Column {
        items: Vec<Piece>,
        center: bool,
    },
    /// A 1px line over the width of its column.
    Rule,
    /// A body with a line over or under it.
    Ruled {
        body: Box<Piece>,
        over: bool,
    },
    /// A drawn shape; `width` is None for one that spans its column.
    Shape {
        form: Form,
        mirror: bool,
        width: Option<f32>,
    },
}

impl Piece {
    fn height(&self) -> f32 {
        self.above + self.below
    }
}

fn line_box(size: f32) -> (f32, f32) {
    let half = (size * LINE / 2.0).ceil();
    (half, half)
}

fn shrink(size: f32, scale: f32) -> f32 {
    (size * scale).max(MIN_SIZE)
}

fn glyphs(text: impl Into<String>, size: f32, face: Face) -> Piece {
    let (above, below) = line_box(size);
    Piece {
        above,
        below,
        kind: Kind::Glyphs {
            text: text.into(),
            size,
            face,
            margin: 0.0,
        },
    }
}

fn space(width: f32) -> Piece {
    Piece {
        above: 0.0,
        below: 0.0,
        kind: Kind::Space(width),
    }
}

/// Empty room `h` tall in a column.
fn gap(h: f32) -> Piece {
    Piece {
        above: h,
        ..space(0.0)
    }
}

/// `items` side by side on one axis; a row with no height takes a line of `size`.
fn row(items: Vec<Piece>, size: f32) -> Piece {
    let above = items.iter().map(|p| p.above).fold(0.0, f32::max);
    let below = items.iter().map(|p| p.below).fold(0.0, f32::max);
    let (above, below) = if above + below > 0.0 {
        (above, below)
    } else {
        line_box(size)
    };
    Piece {
        above,
        below,
        kind: Kind::Row(items),
    }
}

fn column(items: Vec<Piece>, center: bool, above: f32, below: f32) -> Piece {
    Piece {
        above,
        below,
        kind: Kind::Column { items, center },
    }
}

fn ruled(body: Piece, over: bool) -> Piece {
    let (above, below) = if over {
        (body.above + RULED_H, body.below)
    } else {
        (body.above, body.below + RULED_H)
    };
    Piece {
        above,
        below,
        kind: Kind::Ruled {
            body: Box::new(body),
            over,
        },
    }
}

fn shape(form: Form, mirror: bool, width: Option<f32>, above: f32, below: f32) -> Piece {
    Piece {
        above,
        below,
        kind: Kind::Shape {
            form,
            mirror,
            width,
        },
    }
}

/// Where a node sits: its text size, the style command around it and the nesting.
#[derive(Debug, Clone, Copy)]
struct Ctx {
    size: f32,
    style: Option<MathStyle>,
    depth: usize,
}

impl Ctx {
    fn scaled(self, scale: f32) -> Ctx {
        Ctx {
            size: shrink(self.size, scale),
            ..self
        }
    }

    /// The face of a letter when `letter`, else of a digit, a symbol or a word.
    fn face(self, letter: bool) -> Face {
        Face {
            italic: match self.style {
                None => letter,
                Some(MathStyle::Normal | MathStyle::Calligraphic) => true,
                Some(_) => false,
            },
            bold: self.style == Some(MathStyle::Bold),
            mono: self.style == Some(MathStyle::Mono),
        }
    }
}

fn lay(expr: &MathExpr, base_px: f32) -> Piece {
    let ctx = Ctx {
        size: base_px,
        style: None,
        depth: 0,
    };
    lay_row(&expr.nodes, ctx)
}

fn lay_row(nodes: &[MathNode], ctx: Ctx) -> Piece {
    let thin = (ctx.size * THIN_EM).round();
    let mut items = Vec::with_capacity(nodes.len());
    let mut prev: Option<&MathNode> = None;
    for (i, node) in nodes.iter().enumerate() {
        let mut piece = lay_node(node, ctx);
        match node {
            MathNode::Op(op) => {
                if let Kind::Glyphs { margin, .. } = &mut piece.kind
                    && !is_unary(op, prev)
                {
                    *margin = OP_MARGIN;
                }
                items.push(piece);
            }
            MathNode::Punct(p) if p == "," || p == ";" => {
                items.push(piece);
                items.push(space(thin));
            }
            MathNode::Text(_) => {
                if matches!(prev, Some(MathNode::Ident(_) | MathNode::Number(_))) {
                    items.push(space(thin));
                }
                items.push(piece);
                let bracketed = match nodes.get(i + 1) {
                    None | Some(MathNode::Delimited { .. }) => true,
                    Some(MathNode::Punct(p)) => p == "(" || p == "[",
                    Some(_) => false,
                };
                if !bracketed {
                    items.push(space(thin));
                }
            }
            _ => items.push(piece),
        }
        if !matches!(node, MathNode::Space(_)) {
            prev = Some(node);
        }
    }
    row(items, ctx.size)
}

/// True for a sign such as the `-` of `-x`, which sits against what it signs.
fn is_unary(op: &str, prev: Option<&MathNode>) -> bool {
    matches!(op, "+" | "\u{2212}" | "\u{00b1}" | "\u{2213}")
        && match prev {
            None | Some(MathNode::Op(_)) => true,
            Some(MathNode::Punct(p)) => matches!(p.as_str(), "(" | "[" | "," | ";" | ":"),
            Some(_) => false,
        }
}

fn lay_node(node: &MathNode, ctx: Ctx) -> Piece {
    if ctx.depth > MAX_DEPTH {
        return glyphs("\u{2026}", ctx.size, ctx.face(false));
    }
    let ctx = Ctx {
        depth: ctx.depth + 1,
        ..ctx
    };
    match node {
        MathNode::Ident(s) => {
            let text = match ctx.style {
                Some(MathStyle::Blackboard) => {
                    rnote_core::format_inline_math(&format!("\\mathbb{{{s}}}"))
                }
                _ => s.clone(),
            };
            glyphs(text, ctx.size, ctx.face(true))
        }
        MathNode::Number(s)
        | MathNode::Op(s)
        | MathNode::Punct(s)
        | MathNode::Symbol(s)
        | MathNode::Text(s) => glyphs(s.clone(), ctx.size, ctx.face(false)),
        MathNode::Space(em) => space((em * ctx.size).round()),
        MathNode::Group(nodes) => lay_row(nodes, ctx),
        MathNode::Styled { style, body } => lay_row(
            body,
            Ctx {
                style: Some(*style),
                ..ctx
            },
        ),
        MathNode::Frac { num, den, bar } => lay_frac(num, den, *bar, ctx),
        MathNode::Sqrt { index, radicand } => lay_sqrt(index.as_deref(), radicand, ctx),
        MathNode::Script { base, sub, sup } => {
            lay_script(lay_node(base, ctx), sub.as_deref(), sup.as_deref(), ctx)
        }
        MathNode::BigOp {
            symbol,
            limits,
            sub,
            sup,
        } => lay_big_op(symbol, *limits, sub.as_deref(), sup.as_deref(), ctx),
        MathNode::Accent { kind, body } => lay_accent(*kind, lay_row(body, ctx), ctx),
        MathNode::Delimited { left, right, body } => delimit(left, right, lay_row(body, ctx), ctx),
        MathNode::Matrix { kind, rows } => lay_matrix(*kind, rows, ctx),
    }
}

fn lay_frac(num: &[MathNode], den: &[MathNode], bar: bool, ctx: Ctx) -> Piece {
    let part = |nodes: &[MathNode]| {
        let inner = ctx.scaled(FRAC_SCALE);
        let body = lay_row(nodes, inner);
        row(
            vec![space(FRAC_OVERHANG), body, space(FRAC_OVERHANG)],
            inner.size,
        )
    };
    let (num, den) = (part(num), part(den));
    let line = if bar {
        Piece {
            above: 1.0,
            below: 0.0,
            kind: Kind::Rule,
        }
    } else {
        gap(1.0)
    };
    // The axis is the bottom of the bar, so every offset stays a whole px.
    let above = num.height() + FRAC_GAP + 1.0;
    let below = den.height() + FRAC_GAP;
    let stack = column(
        vec![num, gap(FRAC_GAP), line, gap(FRAC_GAP), den],
        true,
        above,
        below,
    );
    row(vec![space(1.0), stack, space(1.0)], ctx.size)
}

fn lay_sqrt(index: Option<&[MathNode]>, radicand: &[MathNode], ctx: Ctx) -> Piece {
    let body = ruled(lay_row(radicand, ctx), true);
    let width = (ctx.size * RADICAL_EM).round();
    let sign = shape(Form::Radical, false, Some(width), body.above, body.below);
    let mut items = Vec::new();
    if let Some(index) = index {
        let index = lay_row(index, ctx.scaled(ROOT_INDEX_SCALE));
        let h = index.height();
        items.push(column(vec![index], false, h, 0.0));
        items.push(space(-(width / 6.0).round()));
    }
    items.push(sign);
    items.push(body);
    row(items, ctx.size)
}

fn lay_script(base: Piece, sub: Option<&[MathNode]>, sup: Option<&[MathNode]>, ctx: Ctx) -> Piece {
    let small = ctx.scaled(SCRIPT_SCALE);
    let sup = sup.map(|n| lay_row(n, small));
    let sub = sub.map(|n| lay_row(n, small));
    // How far the middle of a script sits from the axis, far enough not to cross it.
    let offset = |reach: f32, p: &Piece| {
        let half = (p.height() / 2.0).ceil();
        ((reach - ctx.size * 0.25).ceil().max(half), half)
    };
    let top = sup.as_ref().map(|p| offset(base.above, p));
    let bottom = sub.as_ref().map(|p| offset(base.below, p));
    let (items, above, below) = match (sup, sub, top, bottom) {
        (Some(sup), Some(sub), Some((c, h)), Some((d, k))) => {
            let above = c - h + sup.height();
            let below = d - k + sub.height();
            let room = gap(c - h + d - k);
            (vec![sup, room, sub], above, below)
        }
        (Some(sup), None, Some((c, h)), _) => {
            let low = c - h;
            let above = low + sup.height();
            (vec![sup], above, -low)
        }
        (None, Some(sub), _, Some((d, k))) => {
            let high = d - k;
            let below = high + sub.height();
            (vec![sub], -high, below)
        }
        _ => return base,
    };
    let scripts = column(items, false, above, below);
    row(vec![base, scripts], ctx.size)
}

fn lay_big_op(
    symbol: &str,
    limits: bool,
    sub: Option<&[MathNode]>,
    sup: Option<&[MathNode]>,
    ctx: Ctx,
) -> Piece {
    // A word such as `lim` keeps the text size; only a sign grows.
    let word = symbol.chars().all(|c| c.is_ascii_alphabetic());
    let size = if word {
        ctx.size
    } else {
        ctx.size * BIG_OP_SCALE
    };
    let sign = glyphs(symbol, size, ctx.face(false));
    let op = if limits {
        let small = ctx.scaled(SCRIPT_SCALE);
        let sup = sup.map(|n| lay_row(n, small));
        let sub = sub.map(|n| lay_row(n, small));
        let above = sign.above + sup.as_ref().map_or(0.0, Piece::height);
        let below = sign.below + sub.as_ref().map_or(0.0, Piece::height);
        let items = sup.into_iter().chain([sign]).chain(sub).collect();
        column(items, true, above, below)
    } else {
        lay_script(sign, sub, sup, ctx)
    };
    row(vec![op, space((ctx.size * THIN_EM).round())], ctx.size)
}

fn lay_accent(kind: AccentKind, body: Piece, ctx: Ctx) -> Piece {
    let form = match kind {
        AccentKind::Overline => return ruled(body, true),
        AccentKind::Underline => return ruled(body, false),
        AccentKind::Hat => Form::Hat,
        AccentKind::Bar => Form::Bar,
        AccentKind::Vec => Form::Arrow,
        AccentKind::Tilde => Form::Tilde,
        AccentKind::Dot => Form::Dot,
        AccentKind::Ddot => Form::Ddot,
    };
    let h = (ctx.size * ACCENT_EM).ceil();
    let mark = shape(form, false, None, h, 0.0);
    let (above, below) = (body.above + h, body.below);
    column(vec![mark, body], true, above, below)
}

/// The shape of a delimiter, whether it is its mirror image and its width in em.
fn delimiter_shape(d: &str) -> Option<(Form, bool, f32)> {
    Some(match d {
        "(" => (Form::Paren, false, 0.4),
        ")" => (Form::Paren, true, 0.4),
        "[" => (Form::Bracket, false, 0.35),
        "]" => (Form::Bracket, true, 0.35),
        "{" => (Form::Brace, false, 0.5),
        "}" => (Form::Brace, true, 0.5),
        "|" => (Form::Pipe, false, 0.3),
        "\u{2016}" => (Form::DoublePipe, false, 0.5),
        "\u{27e8}" => (Form::Angle, false, 0.4),
        "\u{27e9}" => (Form::Angle, true, 0.4),
        "\u{230a}" => (Form::Floor, false, 0.35),
        "\u{230b}" => (Form::Floor, true, 0.35),
        "\u{2308}" => (Form::Ceil, false, 0.35),
        "\u{2309}" => (Form::Ceil, true, 0.35),
        _ => return None,
    })
}

/// `body` between `left` and `right`; an empty one draws nothing.
fn delimit(left: &str, right: &str, body: Piece, ctx: Ctx) -> Piece {
    let tall = body.height() > 2.0 * line_box(ctx.size).0 * GLYPH_DELIMITER_LINES;
    let side = |d: &str| {
        if d.is_empty() {
            return None;
        }
        Some(match delimiter_shape(d) {
            Some((form, mirror, em)) if tall => {
                let width = (ctx.size * em).round();
                shape(form, mirror, Some(width), body.above, body.below)
            }
            _ => glyphs(d, ctx.size, ctx.face(false)),
        })
    };
    let (left, right) = (side(left), side(right));
    row(
        left.into_iter().chain([body]).chain(right).collect(),
        ctx.size,
    )
}

fn lay_matrix(kind: MatrixKind, rows: &[Vec<Vec<MathNode>>], ctx: Ctx) -> Piece {
    let (left, right, gap_em, center) = match kind {
        MatrixKind::Plain => ("", "", 0.9, true),
        MatrixKind::Paren => ("(", ")", 0.9, true),
        MatrixKind::Bracket => ("[", "]", 0.9, true),
        MatrixKind::Brace => ("{", "}", 0.9, true),
        MatrixKind::Pipe => ("|", "|", 0.9, true),
        MatrixKind::DoublePipe => ("\u{2016}", "\u{2016}", 0.9, true),
        MatrixKind::Cases => ("{", "", 1.0, false),
        MatrixKind::Aligned => ("", "", 0.2, false),
    };
    const MAX_MATRIX_ROWS: usize = 32;
    const MAX_MATRIX_COLS: usize = 32;
    let capped_rows = &rows[..rows.len().min(MAX_MATRIX_ROWS)];
    let cells: Vec<Vec<Piece>> = capped_rows
        .iter()
        .map(|r| {
            r.iter()
                .take(MAX_MATRIX_COLS)
                .map(|c| lay_row(c, ctx))
                .collect()
        })
        .collect();
    let (line_above, line_below) = line_box(ctx.size);
    let reach: Vec<(f32, f32)> = cells
        .iter()
        .map(|r| {
            (
                r.iter().map(|p| p.above).fold(line_above, f32::max),
                r.iter().map(|p| p.below).fold(line_below, f32::max),
            )
        })
        .collect();
    let row_gap = (ctx.size * MATRIX_ROW_GAP_EM).round();
    let total = reach.iter().map(|(a, b)| a + b).sum::<f32>()
        + row_gap * reach.len().saturating_sub(1) as f32;
    let above = (total / 2.0).ceil();
    let below = total - above;

    let count = cells.iter().map(Vec::len).max().unwrap_or(0);
    let mut cells: Vec<_> = cells.into_iter().map(Vec::into_iter).collect();
    let mut columns = Vec::new();
    for n in 0..count {
        if n > 0 {
            columns.push(space((ctx.size * gap_em).round()));
        }
        let mut items = Vec::new();
        for (r, (row_cells, &(a, b))) in cells.iter_mut().zip(&reach).enumerate() {
            if r > 0 {
                items.push(gap(row_gap));
            }
            let mut cell = row(row_cells.next().into_iter().collect(), ctx.size);
            (cell.above, cell.below) = (a, b);
            items.push(cell);
        }
        columns.push(column(items, center, above, below));
    }
    let grid = if columns.is_empty() {
        row(columns, ctx.size)
    } else {
        Piece {
            above,
            below,
            kind: Kind::Row(columns),
        }
    };
    delimit(left, right, grid, ctx)
}

/// The polylines of `form` in a box `w` by `h`.
fn shape_lines(form: Form, mirror: bool, w: f32, h: f32) -> Vec<Vec<[f32; 2]>> {
    let (mid, half, cx) = (w / 2.0, h / 2.0, w / 2.0);
    // Half the width of an accent that keeps its own size over a wide body.
    let r = (w / 2.0).min(h);
    let wave = |n: usize, at: &dyn Fn(f32) -> [f32; 2]| -> Vec<[f32; 2]> {
        (0..=n).map(|i| at(i as f32 / n as f32)).collect()
    };
    let mut lines = match form {
        Form::Paren => vec![wave(16, &|t| {
            [(w - 1.0) - (w - 2.0) * (PI * t).sin(), 0.5 + (h - 1.0) * t]
        })],
        Form::Bracket => vec![vec![
            [w - 1.0, 0.5],
            [1.0, 0.5],
            [1.0, h - 0.5],
            [w - 1.0, h - 0.5],
        ]],
        Form::Floor => vec![vec![[1.0, 0.0], [1.0, h - 0.5], [w - 1.0, h - 0.5]]],
        Form::Ceil => vec![vec![[w - 1.0, 0.5], [1.0, 0.5], [1.0, h]]],
        Form::Brace => {
            let q = w.min(h / 4.0);
            vec![vec![
                [w - 1.0, 0.5],
                [mid + 0.5, q * 0.4],
                [mid, q],
                [mid, half - q],
                [mid - 1.0, half - q * 0.4],
                [1.0, half],
                [mid - 1.0, half + q * 0.4],
                [mid, half + q],
                [mid, h - q],
                [mid + 0.5, h - q * 0.4],
                [w - 1.0, h - 0.5],
            ]]
        }
        Form::Pipe => vec![vec![[cx, 0.0], [cx, h]]],
        Form::DoublePipe => vec![
            vec![[cx - 1.5, 0.0], [cx - 1.5, h]],
            vec![[cx + 1.5, 0.0], [cx + 1.5, h]],
        ],
        Form::Angle => vec![vec![[w - 1.0, 0.0], [1.0, half], [w - 1.0, h]]],
        Form::Radical => vec![vec![
            [0.5, h * 0.6],
            [w * 0.25, h * 0.55],
            [w * 0.55, h - 1.0],
            [w, 0.5],
        ]],
        Form::Hat => vec![vec![[cx - r, h - 0.5], [cx, 1.0], [cx + r, h - 0.5]]],
        Form::Tilde => vec![wave(12, &|t| {
            [cx - r + 2.0 * r * t, half - (2.0 * PI * t).sin() * h / 4.0]
        })],
        Form::Bar => vec![vec![[1.0, h - 1.5], [w - 1.0, h - 1.5]]],
        Form::Arrow => vec![
            vec![[1.0, half], [w - 1.0, half]],
            vec![
                [w - 4.0, half - 2.5],
                [w - 1.0, half],
                [w - 4.0, half + 2.5],
            ],
        ],
        Form::Dot => vec![vec![[cx - 1.0, half], [cx + 1.0, half]]],
        Form::Ddot => vec![
            vec![[cx - 3.5, half], [cx - 1.5, half]],
            vec![[cx + 1.5, half], [cx + 3.5, half]],
        ],
    };
    if mirror {
        for p in lines.iter_mut().flatten() {
            p[0] = w - p[0];
        }
    }
    if w <= 1.0 || h <= 1.0 {
        return Vec::new();
    }
    for p in lines.iter_mut().flatten() {
        p[0] = p[0].clamp(0.0, w);
        p[1] = p[1].clamp(0.0, h);
    }
    lines
}

fn element(piece: Piece, ink: Hsla, mono: &SharedString) -> Div {
    let h = px(piece.height());
    let base = || div().flex_shrink_0().h(h);
    match piece.kind {
        Kind::Glyphs {
            text,
            size,
            face,
            margin,
        } => base()
            .mx(px(margin))
            .text_size(px(size))
            .line_height(h)
            .whitespace_nowrap()
            .when(face.italic, |d| d.italic())
            .when(face.bold, |d| d.font_weight(gpui_kit::FontWeight::BOLD))
            .when(face.mono, |d| d.font_family(mono.clone()))
            .child(text),
        Kind::Space(w) if w < 0.0 => base().ml(px(w)),
        Kind::Space(w) => base().w(px(w)),
        Kind::Row(items) => {
            let above = piece.above;
            base()
                .flex()
                .items_start()
                .children(items.into_iter().map(|p| {
                    let top = above - p.above;
                    element(p, ink, mono).mt(px(top))
                }))
        }
        Kind::Column { items, center } => {
            base()
                .flex()
                .flex_col()
                .children(items.into_iter().map(|p| {
                    let stretches = matches!(p.kind, Kind::Rule | Kind::Shape { width: None, .. });
                    let child = element(p, ink, mono);
                    if stretches {
                        child
                    } else {
                        div()
                            .flex()
                            .flex_shrink_0()
                            .when(center, |d| d.justify_center())
                            .child(child)
                    }
                }))
        }
        Kind::Rule => base().bg(ink),
        Kind::Ruled { body, over } => base()
            .border_color(ink)
            .map(|d| {
                if over {
                    d.border_t_1().pt(px(RULED_H - 1.0))
                } else {
                    d.border_b_1().pb(px(RULED_H - 1.0))
                }
            })
            .child(element(*body, ink, mono)),
        Kind::Shape {
            form,
            mirror,
            width,
        } => {
            let thick = if matches!(form, Form::Dot | Form::Ddot) {
                2.0
            } else {
                1.0
            };
            let paint = canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                    for line in shape_lines(form, mirror, w, h) {
                        stroke(window, bounds.origin, &line, thick, ink);
                    }
                },
            )
            .size_full();
            base().when_some(width, |d, w| d.w(px(w))).child(paint)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: f32 = 15.5;

    fn height(latex: &str) -> f32 {
        math_block_height(&parse_math(latex), BASE)
    }

    fn walk(p: &Piece, f: &mut impl FnMut(&Piece)) {
        f(p);
        match &p.kind {
            Kind::Row(items) | Kind::Column { items, .. } => {
                items.iter().for_each(|p| walk(p, f));
            }
            Kind::Ruled { body, .. } => walk(body, f),
            _ => {}
        }
    }

    fn pieces(latex: &str) -> Vec<Piece> {
        let mut out = Vec::new();
        walk(&lay(&parse_math(latex), BASE), &mut |p| out.push(p.clone()));
        out
    }

    fn texts(latex: &str) -> Vec<(String, f32, Face, f32)> {
        pieces(latex)
            .into_iter()
            .filter_map(|p| match p.kind {
                Kind::Glyphs {
                    text,
                    size,
                    face,
                    margin,
                } => Some((text, size, face, margin)),
                _ => None,
            })
            .collect()
    }

    fn forms(latex: &str) -> Vec<Form> {
        pieces(latex)
            .into_iter()
            .filter_map(|p| match p.kind {
                Kind::Shape { form, .. } => Some(form),
                _ => None,
            })
            .collect()
    }

    fn rules(latex: &str) -> usize {
        pieces(latex)
            .iter()
            .filter(|p| matches!(p.kind, Kind::Rule))
            .count()
    }

    #[test]
    fn a_fraction_stacks_its_parts_around_a_bar() {
        let line = height("x");
        assert_eq!(line, 2.0 * line_box(BASE).0 + 2.0 * MATH_PAD);
        assert!(height("\\frac{a}{b}") > line + 15.0);
        assert!(height("\\frac{\\frac{a}{b}}{c}") > height("\\frac{a}{b}"));
        assert_eq!(rules("\\frac{a}{b}"), 1);
        assert_eq!(rules("\\binom{n}{k}"), 0, "a binomial has no bar");
        assert_eq!(height("\\binom{n}{k}"), height("\\frac{n}{k}"));
    }

    #[test]
    fn roots_nest_and_draw_a_radical_under_a_line() {
        assert!(height("\\sqrt{x}") > height("x"));
        assert!(height("\\sqrt{\\sqrt{x}}") > height("\\sqrt{x}"));
        assert!(height("\\sqrt[3]{\\frac{a}{b}}") >= height("\\frac{a}{b}") + RULED_H);
        assert_eq!(forms("\\sqrt{\\sqrt{x}}"), [Form::Radical, Form::Radical]);
    }

    #[test]
    fn limits_stack_over_and_under_a_sum_and_sit_beside_an_integral() {
        let stacked = height("\\sum_{i=1}^{n}");
        assert!(stacked > height("\\sum\\nolimits_{i=1}^{n}"));
        assert!(stacked > height("\\int_{0}^{1}"));
        let sum = texts("\\sum_{i}^{n}");
        let size = |t: &str| sum.iter().find(|g| g.0 == t).map(|g| g.1);
        assert_eq!(size("\u{2211}"), Some(BASE * BIG_OP_SCALE));
        assert_eq!(size("n"), Some(BASE * SCRIPT_SCALE));
        assert_eq!(texts("\\lim_{x}")[0].1, BASE, "a word does not grow");
    }

    #[test]
    fn scripts_reach_above_and_below_the_line() {
        let x = lay(&parse_math("x"), BASE);
        let sup = lay(&parse_math("x^2"), BASE);
        let sub = lay(&parse_math("x_2"), BASE);
        let both = lay(&parse_math("x_i^2"), BASE);
        assert!(sup.above > x.above && sup.below == x.below);
        assert!(sub.below > x.below && sub.above == x.above);
        assert_eq!((both.above, both.below), (sup.above, sub.below));
        assert!(height("^2") > 0.0 && height("e^{\\frac{a}{b}}") > height("e^x"));
    }

    #[test]
    fn matrices_and_cases_grow_by_row_and_take_drawn_delimiters() {
        let two = height("\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}");
        let three = height("\\begin{pmatrix} a \\\\ b \\\\ c \\end{pmatrix}");
        assert!(two > height("x") && three > two);
        assert_eq!(
            forms("\\begin{bmatrix} a \\\\ b \\end{bmatrix}"),
            [Form::Bracket, Form::Bracket]
        );
        assert_eq!(
            forms("\\begin{Vmatrix} a \\\\ b \\end{Vmatrix}"),
            [Form::DoublePipe, Form::DoublePipe]
        );
        assert_eq!(
            forms("\\begin{cases} 1 & x \\\\ 0 & y \\end{cases}"),
            [Form::Brace]
        );
        assert!(forms("\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}").is_empty());
        assert!(forms("\\left( x \\right)").is_empty(), "a glyph for a line");
        assert_eq!(
            forms("\\left\\{ \\frac{a}{b} \\right."),
            [Form::Brace],
            "a dot draws nothing"
        );
    }

    #[test]
    fn accents_add_a_mark_or_a_line() {
        for a in ["hat", "bar", "vec", "tilde", "dot", "ddot"] {
            let latex = format!("\\{a}{{x}}");
            assert!(height(&latex) > height("x"), "{a}");
            assert_eq!(forms(&latex).len(), 1, "{a}");
        }
        for a in ["overline", "underline"] {
            assert_eq!(height(&format!("\\{a}{{AB}}")), height("AB") + RULED_H);
        }
    }

    #[test]
    fn letters_are_italic_and_style_commands_change_the_face() {
        let faces = |latex: &str| {
            texts(latex)
                .into_iter()
                .map(|g| (g.0, g.2))
                .collect::<Vec<_>>()
        };
        let upright = Face::default();
        let italic = Face {
            italic: true,
            ..upright
        };
        assert_eq!(
            faces("x 2 \\alpha"),
            [
                ("x".into(), italic),
                ("2".into(), upright),
                ("\u{3b1}".into(), upright)
            ]
        );
        assert!(faces("\\mathbf{x}")[0].1.bold && !faces("\\mathbf{x}")[0].1.italic);
        assert!(faces("\\mathtt{x}")[0].1.mono);
        let doubled: String = faces("\\mathbb{RNZQCPE}")
            .into_iter()
            .map(|f| f.0)
            .collect();
        assert_eq!(
            doubled,
            "\u{211d}\u{2115}\u{2124}\u{211a}\u{2102}\u{2119}\u{1d53c}"
        );
    }

    #[test]
    fn binary_operators_get_room_and_signs_do_not() {
        let margins = |latex: &str| {
            texts(latex)
                .into_iter()
                .filter(|g| g.0 == "=" || g.0 == "\u{2212}")
                .map(|g| g.3)
                .collect::<Vec<_>>()
        };
        assert_eq!(margins("a - b"), [OP_MARGIN]);
        assert_eq!(margins("-b"), [0.0]);
        assert_eq!(margins("(-b) = -c"), [0.0, OP_MARGIN, 0.0]);
        assert_eq!(margins("&= b"), [OP_MARGIN]);
    }

    #[test]
    fn empty_and_malformed_input_still_has_a_line() {
        let line = height("x");
        for latex in [
            "",
            "   ",
            "{",
            "}}}",
            "\\",
            "\\frac",
            "\\left(",
            "\\begin{pmatrix}",
            "\\sqrt[",
            "^^__",
            "\\unknown",
        ] {
            let h = height(latex);
            assert!(h >= line && h.is_finite(), "{latex:?}: {h}");
        }
    }

    #[test]
    fn deep_nesting_keeps_a_readable_size_and_every_offset_in_range() {
        for latex in [
            "\\frac{".repeat(200),
            "x^{".repeat(200),
            "\\sqrt{".repeat(200),
            "\\frac{1}{".repeat(30) + "x" + &"}".repeat(30),
        ] {
            assert!(texts(&latex).iter().all(|g| g.1 >= MIN_SIZE));
            for p in pieces(&latex) {
                assert!(p.height() >= 0.0 && p.height().fract() == 0.0, "{p:?}");
                if let Kind::Row(items) = &p.kind {
                    assert!(items.iter().all(|i| i.above <= p.above));
                }
            }
        }
    }

    #[test]
    fn shapes_stay_in_their_box_and_mirror() {
        for form in [
            Form::Paren,
            Form::Bracket,
            Form::Brace,
            Form::Pipe,
            Form::DoublePipe,
            Form::Angle,
            Form::Floor,
            Form::Ceil,
            Form::Radical,
            Form::Hat,
            Form::Tilde,
            Form::Bar,
            Form::Arrow,
            Form::Dot,
            Form::Ddot,
        ] {
            let (w, h) = (10.0, 40.0);
            for mirror in [false, true] {
                for p in shape_lines(form, mirror, w, h).concat() {
                    assert!(
                        (0.0..=w).contains(&p[0]) && (0.0..=h).contains(&p[1]),
                        "{form:?} {p:?}"
                    );
                }
            }
        }
        assert_eq!(shape_lines(Form::Angle, true, 8.0, 8.0)[0][1], [7.0, 4.0]);
    }
}
