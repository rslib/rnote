//! LaTeX math as Typst math. Each character goes in by its number, so no text of a note
//! becomes Typst code.

use std::fmt::Write;

use rnote_core::{AccentKind, MathNode, MathStyle, MatrixKind, parse_math};

use crate::markdown::quoted;

/// Names that stand upright and apart from their neighbors.
const NAMES: [&str; 23] = [
    "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh",
    "log", "ln", "exp", "det", "Pr", "arg", "ker", "dim", "deg", "gcd", "hom",
];

pub(crate) fn math(latex: &str) -> String {
    let mut out = String::new();
    nodes(&mut out, &parse_math(latex).nodes);
    out
}

fn nodes(out: &mut String, list: &[MathNode]) {
    for n in list {
        node(out, n);
    }
}

/// `list` as an argument of a function, which must not be empty.
fn arg(out: &mut String, list: &[MathNode]) {
    let start = out.len();
    nodes(out, list);
    if out.len() == start {
        out.push_str("\"\"");
    }
}

fn call(out: &mut String, name: &str, list: &[MathNode]) {
    out.push_str(name);
    out.push('(');
    arg(out, list);
    out.push(')');
}

/// One character, or a word that has no character.
fn symbol(out: &mut String, text: &str) {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => letter(out, c),
        (None, _) => {}
        _ => out.push_str(&quoted(text)),
    }
}

fn letter(out: &mut String, c: char) {
    let c = if c == '*' { '\u{2217}' } else { c };
    let _ = write!(out, "\\u{{{:x}}}", c as u32);
}

fn node(out: &mut String, n: &MathNode) {
    match n {
        MathNode::Ident(s) | MathNode::Op(s) | MathNode::Punct(s) | MathNode::Symbol(s) => {
            symbol(out, s);
        }
        MathNode::Number(s) => s.chars().for_each(|c| letter(out, c)),
        MathNode::Text(s) if NAMES.contains(&s.as_str()) => {
            let _ = write!(out, "op({})", quoted(s));
        }
        MathNode::Text(s) => {
            let word = s.trim();
            let gap = |out: &mut String, on| {
                if on {
                    out.push_str("#h(0.25em);");
                }
            };
            gap(out, s.starts_with(char::is_whitespace));
            if !word.is_empty() {
                out.push_str(&quoted(word));
                gap(out, s.ends_with(char::is_whitespace));
            }
        }
        MathNode::Styled { style, body } => match style {
            MathStyle::Normal => nodes(out, body),
            MathStyle::Bold => {
                out.push_str("bold(");
                call(out, "upright", body);
                out.push(')');
            }
            MathStyle::Blackboard => call(out, "bb", body),
            MathStyle::Calligraphic => call(out, "cal", body),
            MathStyle::Sans => call(out, "sans", body),
            MathStyle::Mono => call(out, "mono", body),
        },
        MathNode::Frac { num, den, bar } => {
            let name = if *bar { "frac" } else { "binom" };
            two(out, name, num, den);
        }
        MathNode::Sqrt { index, radicand } => match index {
            Some(index) => two(out, "root", index, radicand),
            None => call(out, "sqrt", radicand),
        },
        MathNode::Script { base, sub, sup } => {
            let base = |out: &mut String| arg(out, std::slice::from_ref(&**base));
            scripts(out, base, sub.as_deref(), sup.as_deref());
        }
        MathNode::BigOp {
            symbol: name,
            limits,
            sub,
            sup,
        } => {
            let is_word = name.chars().count() > 1;
            let base = |out: &mut String| match (is_word, limits) {
                (true, limits) => {
                    let _ = write!(out, "op({}, limits: #{limits})", quoted(name));
                }
                // An integral takes its limits at the side unless the note says so.
                (false, true) if is_integral(name) => {
                    out.push_str("limits(");
                    symbol(out, name);
                    out.push(')');
                }
                (false, false) if !is_integral(name) => {
                    out.push_str("scripts(");
                    symbol(out, name);
                    out.push(')');
                }
                _ => symbol(out, name),
            };
            if sub.is_none() && sup.is_none() {
                base(out);
            } else {
                scripts(out, base, sub.as_deref(), sup.as_deref());
            }
        }
        MathNode::Accent { kind, body } => {
            let name = match kind {
                AccentKind::Hat => "hat",
                AccentKind::Bar => "macron",
                AccentKind::Overline => "overline",
                AccentKind::Underline => "underline",
                AccentKind::Vec => "arrow",
                AccentKind::Tilde => "tilde",
                AccentKind::Dot => "dot",
                AccentKind::Ddot => "dot.double",
            };
            call(out, name, body);
        }
        MathNode::Delimited { left, right, body } => {
            // `binom` brings its own parentheses.
            if let [frac @ MathNode::Frac { bar: false, .. }] = body.as_slice() {
                return node(out, frac);
            }
            out.push_str("lr(");
            symbol(out, left);
            arg(out, body);
            symbol(out, right);
            out.push(')');
        }
        MathNode::Matrix { kind, rows } => matrix(out, *kind, rows),
        MathNode::Space(width) => {
            let _ = write!(out, "#h({width}em);");
        }
        MathNode::Group(body) => nodes(out, body),
    }
}

fn is_integral(name: &str) -> bool {
    matches!(
        name,
        "\u{222b}" | "\u{222c}" | "\u{222d}" | "\u{222e}" | "\u{222f}" | "\u{2230}"
    )
}

fn two(out: &mut String, name: &str, a: &[MathNode], b: &[MathNode]) {
    out.push_str(name);
    out.push('(');
    arg(out, a);
    out.push_str(", ");
    arg(out, b);
    out.push(')');
}

fn scripts(
    out: &mut String,
    base: impl Fn(&mut String),
    sub: Option<&[MathNode]>,
    sup: Option<&[MathNode]>,
) {
    out.push_str("attach(");
    base(out);
    for (side, list) in [("b", sub), ("t", sup)] {
        if let Some(list) = list {
            let _ = write!(out, ", {side}: ");
            arg(out, list);
        }
    }
    out.push(')');
}

fn matrix(out: &mut String, kind: MatrixKind, rows: &[Vec<Vec<MathNode>>]) {
    let delim = match kind {
        MatrixKind::Plain => "#none",
        MatrixKind::Paren => "\"(\"",
        MatrixKind::Bracket => "\"[\"",
        MatrixKind::Brace => "\"{\"",
        MatrixKind::Pipe => "\"|\"",
        MatrixKind::DoublePipe => "\"\u{2016}\"",
        MatrixKind::Cases => return lined(out, rows, "quad&", ["cases(", ", ", ")"]),
        MatrixKind::Aligned => return lined(out, rows, "&", ["", " \\ ", ""]),
    };
    let _ = write!(out, "mat(delim: {delim}");
    for (i, row) in rows.iter().enumerate() {
        out.push_str(if i == 0 { ", " } else { "; " });
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            arg(out, cell);
        }
    }
    out.push(')');
}

/// Rows whose cells line up, with `gap` between two of them.
fn lined(
    out: &mut String,
    rows: &[Vec<Vec<MathNode>>],
    gap: &str,
    [open, between, close]: [&str; 3],
) {
    out.push_str(open);
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            out.push_str(between);
        }
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push_str(gap);
            }
            arg(out, cell);
        }
    }
    out.push_str(close);
}
