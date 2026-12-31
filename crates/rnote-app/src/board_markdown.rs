//! The Markdown preview inside `.rboard` Text and Note cards: a line parser into block rows,
//! an inline parser into styled runs, and the GPUI elements that draw them on flat paper.

use std::ops::Range;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    FontStyle, FontWeight, Hsla, StrikethroughStyle, StyledText, TextRun, UnderlineStyle, div,
    font, px, relative,
};

use crate::board_view::TEXT_MIN_PX;
use crate::editor::blocks::heading_level;
use crate::editor::outline::{Outline, item_text};
use crate::theme::{Fonts, Skin, fill, tint};

/// The most source lines a card previews, fence lines included.
const MAX_LINES: usize = 24;
/// The most chars of one source line that are parsed; the rest is far outside a card.
const MAX_LINE_CHARS: usize = 400;
/// The deepest nesting of inline marks.
const MAX_DEPTH: u8 = 4;
const LINE_HEIGHT: f32 = 1.4;
const GAP: f32 = 2.0;
const INDENT: f32 = 10.0;
const MAX_INDENT: usize = 4;
const BOX: f32 = 0.78;
const DOT: f32 = 3.5;
const CODE_SCALE: f32 = 0.92;
const CODE_BG: f32 = 0.07;
const CODE_INK: f32 = 0.75;
const BAR_INK: f32 = 0.25;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks(u8);

impl Marks {
    const BOLD: Marks = Marks(1);
    const ITALIC: Marks = Marks(2);
    const CODE: Marks = Marks(4);
    const STRIKE: Marks = Marks(8);
    const HIGHLIGHT: Marks = Marks(16);
    const LINK: Marks = Marks(32);

    fn has(self, m: Marks) -> bool {
        self.0 & m.0 != 0
    }

    fn with(self, m: Marks) -> Marks {
        Marks(self.0 | m.0)
    }
}

/// The text of one line with its marks removed, and the marked byte ranges that cover it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub runs: Vec<(Range<usize>, Marks)>,
}

impl Inline {
    fn push(&mut self, s: &str, marks: Marks) {
        if s.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(s);
        match self.runs.last_mut() {
            Some((r, m)) if *m == marks => r.end = self.text.len(),
            _ => self.runs.push((start..self.text.len(), marks)),
        }
    }
}

/// Parses `**bold**`, `*italic*`, `` `code` ``, `~~strike~~`, `==highlight==`, `[[note|alias]]`
/// and `[label](url)`. A mark that never closes stays literal text.
pub fn parse_inline(src: &str) -> Inline {
    let mut out = Inline::default();
    let src = match src.char_indices().nth(MAX_LINE_CHARS) {
        Some((at, _)) => &src[..at],
        None => src,
    };
    emit(src, Marks::default(), 0, &mut out);
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b >= 0x80
}

fn is_space_byte(b: u8) -> bool {
    b.is_ascii_whitespace()
}

/// The byte offset in `s` of a closing run of `n` `c` bytes, or `None`. A single mark skips
/// longer runs, so `*a **b** c*` closes at its last star.
fn find_close(s: &str, c: u8, n: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut j = 0;
    while j < b.len() {
        if b[j] != c {
            j += 1;
            continue;
        }
        let run = b[j..].iter().take_while(|&&x| x == c).count();
        let at = j + run.saturating_sub(n);
        let fits = if n == 1 { run == 1 } else { run >= n };
        let after = b.get(j + run).copied();
        let closes = at > 0
            && !is_space_byte(b[at - 1])
            && (c != b'_' || after.is_none_or(|a| !is_word_byte(a)));
        if fits && closes {
            return Some(at);
        }
        j += run;
    }
    None
}

fn emit(src: &str, marks: Marks, depth: u8, out: &mut Inline) {
    let b = src.as_bytes();
    let mut i = 0;
    let mut plain = 0;
    while i < b.len() {
        let c = b[i];
        if !matches!(c, b'\\' | b'`' | b'[' | b'*' | b'_' | b'~' | b'=') {
            i += 1;
            continue;
        }
        let rest = &src[i..];
        let step = match c {
            b'\\' => match b.get(i + 1) {
                Some(n) if n.is_ascii_punctuation() => {
                    out.push(&src[plain..i], marks);
                    out.push(&src[i + 1..i + 2], marks);
                    plain = i + 2;
                    2
                }
                _ => 1,
            },
            b'`' => code_span(src, i, plain, marks, out).map_or(
                rest.bytes().take_while(|&x| x == b'`').count(),
                |end| {
                    plain = end;
                    end - i
                },
            ),
            b'[' => link(src, i, plain, marks, depth, out).map_or(1, |end| {
                plain = end;
                end - i
            }),
            _ => paired(src, i, plain, marks, depth, out).map_or(
                rest.bytes().take_while(|&x| x == c).count().min(2),
                |end| {
                    plain = end;
                    end - i
                },
            ),
        };
        i += step.max(1);
    }
    out.push(&src[plain..], marks);
}

/// A `` `code` `` span at `i`: flushes the text before it, pushes the code, returns the end.
fn code_span(src: &str, i: usize, plain: usize, marks: Marks, out: &mut Inline) -> Option<usize> {
    let rest = &src[i..];
    let n = rest.bytes().take_while(|&x| x == b'`').count();
    let ticks = &rest[..n];
    let k = rest[n..].find(ticks).filter(|&k| k > 0)?;
    out.push(&src[plain..i], marks);
    out.push(&rest[n..n + k], marks.with(Marks::CODE));
    Some(i + n + k + n)
}

/// A `[[target|alias]]` or `[label](url)` at `i`; returns the end.
fn link(
    src: &str,
    i: usize,
    plain: usize,
    marks: Marks,
    depth: u8,
    out: &mut Inline,
) -> Option<usize> {
    let rest = &src[i..];
    if let Some(inner) = rest.strip_prefix("[[") {
        let k = inner.find("]]")?;
        let body = &inner[..k];
        let (target, alias) = body.split_once('|').unwrap_or((body, ""));
        let label = if alias.trim().is_empty() {
            target
        } else {
            alias
        }
        .trim();
        if label.is_empty() {
            return None;
        }
        out.push(&src[plain..i], marks);
        out.push(label, marks.with(Marks::LINK));
        return Some(i + 2 + k + 2);
    }
    let close = rest[1..].find(']')? + 1;
    let tail = rest[close + 1..].strip_prefix('(')?;
    let end = tail.find(')')?;
    let label = &rest[1..close];
    if label.is_empty() {
        return None;
    }
    out.push(&src[plain..i], marks);
    let linked = marks.with(Marks::LINK);
    if depth < MAX_DEPTH {
        emit(label, linked, depth + 1, out);
    } else {
        out.push(label, linked);
    }
    Some(i + close + 2 + end + 1)
}

/// A `**`, `__`, `*`, `_`, `~~` or `==` pair at `i`; returns the end.
fn paired(
    src: &str,
    i: usize,
    plain: usize,
    marks: Marks,
    depth: u8,
    out: &mut Inline,
) -> Option<usize> {
    let b = src.as_bytes();
    let c = b[i];
    let run = b[i..].iter().take_while(|&&x| x == c).count();
    let (n, mark) = match (c, run) {
        (b'*' | b'_', 1) => (1, Marks::ITALIC),
        (b'*' | b'_', 2) => (2, Marks::BOLD),
        (b'*' | b'_', _) => (3, Marks::BOLD.with(Marks::ITALIC)),
        (b'~', 2..) => (2, Marks::STRIKE),
        (b'=', 2..) => (2, Marks::HIGHLIGHT),
        _ => return None,
    };
    if c == b'_' && i > 0 && is_word_byte(b[i - 1]) {
        return None;
    }
    let body = &src[i + n..];
    if body.bytes().next().is_none_or(is_space_byte) {
        return None;
    }
    let k = if matches!(c, b'~' | b'=') {
        body.find(if c == b'~' { "~~" } else { "==" })
            .filter(|&k| k > 0 && !is_space_byte(body.as_bytes()[k - 1]))?
    } else {
        find_close(body, c, n)?
    };
    out.push(&src[plain..i], marks);
    let inner = marks.with(mark);
    if depth < MAX_DEPTH {
        emit(&body[..k], inner, depth + 1, out);
    } else {
        out.push(&body[..k], inner);
    }
    Some(i + n + k + n)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Blank,
    Heading { level: u8, text: String },
    Task { done: bool, text: String },
    Bullet(String),
    Ordered { label: String, text: String },
    Quote(String),
    Rule,
    Code(String),
    Paragraph(String),
}

/// One preview row: a block and how far a nested list item is indented.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub indent: usize,
    pub block: Block,
}

/// True for a line of three or more backticks or tildes, up to three spaces in. In
/// the editor a tab counts as one of the three.
fn is_fence_line(line: &str) -> bool {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return false;
    }
    let Some(c) = rest.chars().next().filter(|c| matches!(c, '`' | '~')) else {
        return false;
    };
    let run = rest.chars().take_while(|&x| x == c).count();
    run >= 3 && !(c == '`' && rest[run..].contains('`'))
}

/// The rows a card shows for `src`: fence lines hidden, runs of blank lines folded into one
/// gap, cut to `MAX_LINES` source lines.
pub fn parse_rows(src: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut in_fence = false;
    // The least column of the code and the white space in front, when an item opened it.
    let mut in_item: Option<(usize, String)> = None;
    for line in src.lines().take(MAX_LINES) {
        let is_out = |(least, _): &(usize, String)| Outline::column(line) < *least;
        if in_fence && !line.trim().is_empty() && in_item.as_ref().is_some_and(is_out) {
            in_fence = false;
        }
        let lead = in_item.as_ref().filter(|_| in_fence);
        let line = lead.map_or(line, |(_, lead)| line.strip_prefix(lead).unwrap_or(line));
        if is_fence_line(line) {
            in_fence = !in_fence;
            in_item = None;
            continue;
        }
        let opener = item_text(line).filter(|item| !in_fence && is_fence_line(item.text));
        if let Some(item) = opener {
            rows.push(parse_line(&line[..line.len() - item.text.len()]));
            in_fence = true;
            in_item = Some((item.least, item.lead));
            continue;
        }
        let line = line.trim_end();
        if in_fence {
            let row = Block::Code(line.replace('\t', "    "));
            rows.push(Row {
                indent: 0,
                block: row,
            });
        } else if line.trim().is_empty() {
            let after_gap = rows.last().is_none_or(|r| r.block == Block::Blank);
            if !after_gap {
                rows.push(Row {
                    indent: 0,
                    block: Block::Blank,
                });
            }
        } else {
            rows.push(parse_line(line));
        }
    }
    while rows.last().is_some_and(|r| r.block == Block::Blank) {
        rows.pop();
    }
    rows
}

fn is_rule(body: &str) -> bool {
    let mut marks = body.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    let rest = marks.collect::<Vec<_>>();
    rest.len() >= 2 && rest.iter().all(|&c| c == first)
}

fn heading_text(body: &str) -> String {
    let text = body.trim_start_matches('#').trim();
    let closed = text.trim_end_matches('#');
    if closed.len() < text.len() && closed.ends_with(char::is_whitespace) {
        closed.trim_end().to_string()
    } else {
        text.to_string()
    }
}

fn task_of(body: &str) -> Option<(bool, &str)> {
    let rest = body.strip_prefix(['-', '*', '+'])?.strip_prefix(" [")?;
    let mark = rest.chars().next()?;
    let done = match mark {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let rest = rest[mark.len_utf8()..].strip_prefix(']')?;
    (rest.is_empty() || rest.starts_with(' ')).then(|| (done, rest.trim()))
}

fn ordered_of(body: &str) -> Option<(String, &str)> {
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=9).contains(&digits) {
        return None;
    }
    let rest = body[digits..].strip_prefix(['.', ')'])?;
    let text = rest.strip_prefix(' ')?;
    Some((format!("{}.", &body[..digits]), text.trim()))
}

fn parse_line(line: &str) -> Row {
    let body = line.trim_start();
    let width: usize = line[..line.len() - body.len()]
        .chars()
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum();
    let indent = (width / 2).min(MAX_INDENT);
    let row = |block| Row { indent, block };
    let plain = |block| Row { indent: 0, block };
    if let Some(level) = heading_level(line) {
        return plain(Block::Heading {
            level,
            text: heading_text(body),
        });
    }
    if is_rule(body) {
        return plain(Block::Rule);
    }
    if let Some((done, text)) = task_of(body) {
        return row(Block::Task {
            done,
            text: text.to_string(),
        });
    }
    if let Some(text) = body
        .strip_prefix(['-', '*', '+'])
        .and_then(|r| r.strip_prefix(' '))
    {
        return row(Block::Bullet(text.trim().to_string()));
    }
    if let Some((label, text)) = ordered_of(body) {
        return row(Block::Ordered {
            label,
            text: text.to_string(),
        });
    }
    if let Some(text) = body.strip_prefix('>') {
        return plain(Block::Quote(text.trim().to_string()));
    }
    plain(Block::Paragraph(body.trim().to_string()))
}

struct Base {
    heading: bool,
    weight: FontWeight,
    color: Hsla,
    strike: bool,
}

fn runs(inline: &Inline, base: &Base, p: &Skin, fonts: &Fonts) -> Vec<TextRun> {
    inline
        .runs
        .iter()
        .map(|(range, m)| {
            let family = if base.heading {
                &fonts.heading
            } else {
                &fonts.text
            };
            let mut f = font(family.clone());
            f.weight = if m.has(Marks::BOLD) {
                FontWeight::BOLD
            } else {
                base.weight
            };
            if m.has(Marks::ITALIC) {
                f.style = FontStyle::Italic;
            }
            let code = m.has(Marks::CODE);
            if code {
                f.family = fonts.code.clone();
            }
            let background_color = if code {
                Some(tint(p.text, CODE_BG))
            } else if m.has(Marks::HIGHLIGHT) {
                Some(fill(p.highlight))
            } else {
                None
            };
            let underline = m.has(Marks::LINK).then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(fill(p.link)),
                wavy: false,
            });
            let strikethrough = (base.strike || m.has(Marks::STRIKE)).then(|| StrikethroughStyle {
                thickness: px(1.0),
                color: Some(base.color),
            });
            TextRun {
                len: range.len(),
                font: f,
                color: if code && !base.strike {
                    tint(p.text, CODE_INK)
                } else {
                    base.color
                },
                background_color,
                underline,
                strikethrough,
            }
        })
        .collect()
}

fn inline_el(src: &str, base: &Base, p: &Skin, fonts: &Fonts) -> Option<gpui_kit::Div> {
    let inline = parse_inline(src);
    if inline.text.is_empty() {
        return None;
    }
    let runs = runs(&inline, base, p, fonts);
    Some(
        div()
            .flex_1()
            .min_w(px(0.0))
            .child(StyledText::new(inline.text).with_runs(runs)),
    )
}

fn base(p: &Skin) -> Base {
    Base {
        heading: false,
        weight: FontWeight::NORMAL,
        color: fill(p.text),
        strike: false,
    }
}

fn marker(font_px: f32, size: f32, top_of_line: f32) -> gpui_kit::Div {
    div()
        .flex_none()
        .mt(px((font_px * LINE_HEIGHT - size) * top_of_line))
        .size(px(size))
}

fn row_el(row: &Row, font_px: f32, z: f32, p: &Skin, fonts: &Fonts) -> gpui_kit::Div {
    let text_row = || h_flex().w_full().items_start().gap(px(5.0 * z));
    let pad = px(row.indent as f32 * INDENT * z);
    let body = |src: &str, b: &Base| inline_el(src, b, p, fonts);
    match &row.block {
        Block::Blank => div().h(px(font_px * 0.4)),
        Block::Rule => div().w_full().my(px(4.0 * z)).h(px(1.0)).bg(fill(p.line)),
        Block::Heading { level, text } => {
            let scale = match level {
                1 => 1.25,
                2 => 1.14,
                _ => 1.05,
            };
            let b = Base {
                heading: true,
                weight: FontWeight::BOLD,
                ..base(p)
            };
            div()
                .w_full()
                .text_size(px(font_px * scale))
                .children(body(text, &b).map(|d| d.w_full()))
        }
        Block::Paragraph(text) => div().w_full().children(body(text, &base(p))),
        Block::Bullet(text) => {
            let dot = DOT * z.max(0.5);
            text_row()
                .pl(pad)
                .child(marker(font_px, dot, 0.5).rounded_full().bg(fill(p.muted)))
                .children(body(text, &base(p)))
        }
        Block::Ordered { label, text } => text_row()
            .pl(pad)
            .child(
                div()
                    .flex_none()
                    .min_w(px(font_px * 1.2))
                    .text_color(fill(p.muted))
                    .child(label.clone()),
            )
            .children(body(text, &base(p))),
        Block::Task { done, text } => {
            let side = font_px * BOX;
            let mut check = marker(font_px, side, 0.5)
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.0 * z))
                .border(px(1.0))
                .border_color(fill(p.muted));
            if *done {
                check = check
                    .bg(fill(p.muted))
                    .text_size(px(side * 0.8))
                    .text_color(fill(p.page))
                    .child("\u{2713}");
            }
            let b = Base {
                color: if *done { fill(p.muted) } else { fill(p.text) },
                strike: *done,
                ..base(p)
            };
            text_row().pl(pad).child(check).children(body(text, &b))
        }
        Block::Quote(text) => {
            let b = Base {
                color: fill(p.muted),
                ..base(p)
            };
            text_row()
                .child(
                    div()
                        .flex_none()
                        .self_stretch()
                        .w(px((2.0 * z).max(1.0)))
                        .bg(tint(p.text, BAR_INK)),
                )
                .children(body(text, &b))
        }
        Block::Code(line) => div()
            .w_full()
            .whitespace_nowrap()
            .font_family(fonts.code.clone())
            .text_size(px(font_px * CODE_SCALE))
            .text_color(tint(p.text, CODE_INK))
            .child(if line.is_empty() {
                " ".to_string()
            } else {
                line.clone()
            }),
    }
}

/// The Markdown in `src` as a column of rows at `font` px (zoom `z` scales gaps and indents).
/// It draws nothing below `TEXT_MIN_PX`.
pub fn render_markdown(src: &str, font: f32, z: f32, p: Skin, fonts: &Fonts) -> gpui_kit::Div {
    let col = v_flex()
        .w_full()
        .gap(px(GAP * z))
        .line_height(relative(LINE_HEIGHT));
    if font < TEXT_MIN_PX {
        return col;
    }
    col.children(
        parse_rows(src)
            .iter()
            .map(|row| row_el(row, font, z, &p, fonts))
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(src: &str) -> Block {
        let rows = parse_rows(src);
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows[0].block.clone()
    }

    fn spans(src: &str) -> Vec<(String, Marks)> {
        let i = parse_inline(src);
        i.runs
            .iter()
            .map(|(r, m)| (i.text[r.clone()].to_string(), *m))
            .collect()
    }

    #[test]
    fn a_heading_has_the_heading_font() {
        let (p, mut fonts) = (Skin::default(), crate::theme::Look::default().fonts);
        fonts.heading = "Georgia".into();
        let family = |heading| {
            let b = Base {
                heading,
                ..base(&p)
            };
            runs(&parse_inline("Plan"), &b, &p, &fonts)[0]
                .font
                .family
                .clone()
        };
        assert_eq!(family(true), "Georgia");
        assert_eq!(family(false), fonts.text);
    }

    fn assert_covers(src: &str) {
        let i = parse_inline(src);
        let mut at = 0;
        for (r, _) in &i.runs {
            assert_eq!(r.start, at, "{src:?}");
            assert!(r.end > r.start, "{src:?}");
            assert!(i.text.is_char_boundary(r.start) && i.text.is_char_boundary(r.end));
            at = r.end;
        }
        assert_eq!(at, i.text.len(), "{src:?}");
    }

    #[test]
    fn headings_lose_their_hashes() {
        assert_eq!(
            row("## Goals ##"),
            Block::Heading {
                level: 2,
                text: "Goals".into()
            }
        );
        assert_eq!(
            row("# C#"),
            Block::Heading {
                level: 1,
                text: "C#".into()
            }
        );
        assert_eq!(row("#nospace"), Block::Paragraph("#nospace".into()));
    }

    #[test]
    fn lists_quotes_and_rules() {
        assert_eq!(row("- item"), Block::Bullet("item".into()));
        assert_eq!(row("* item"), Block::Bullet("item".into()));
        assert_eq!(row("+ item"), Block::Bullet("item".into()));
        assert_eq!(
            row("12. step"),
            Block::Ordered {
                label: "12.".into(),
                text: "step".into()
            }
        );
        assert_eq!(row("> quoted"), Block::Quote("quoted".into()));
        for rule in ["---", "***", "___", "* * *"] {
            assert_eq!(row(rule), Block::Rule, "{rule}");
        }
        assert_eq!(
            row("**bold** start"),
            Block::Paragraph("**bold** start".into())
        );
        assert_eq!(parse_rows("    - deep")[0].indent, 2);
    }

    #[test]
    fn tasks_have_a_state() {
        assert_eq!(
            row("- [ ] todo"),
            Block::Task {
                done: false,
                text: "todo".into()
            }
        );
        assert_eq!(
            row("* [x] done"),
            Block::Task {
                done: true,
                text: "done".into()
            }
        );
        assert_eq!(
            row("- [X] done"),
            Block::Task {
                done: true,
                text: "done".into()
            }
        );
        assert_eq!(row("- [?] odd"), Block::Bullet("[?] odd".into()));
    }

    #[test]
    fn fences_hide_and_code_lines_stay_verbatim() {
        let rows = parse_rows("a\n```rust\nlet x = **1**;\n\n```\nb");
        let blocks: Vec<_> = rows.iter().map(|r| r.block.clone()).collect();
        assert_eq!(
            blocks,
            [
                Block::Paragraph("a".into()),
                Block::Code("let x = **1**;".into()),
                Block::Code(String::new()),
                Block::Paragraph("b".into()),
            ]
        );
        let open = parse_rows("```\nnever closed");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].block, Block::Code("never closed".into()));
    }

    #[test]
    fn a_fence_on_the_line_of_an_item_ends_with_the_item() {
        for src in [
            "- ```js\n  let a;\n  ```\n- b",
            "- ```js\n  let a;\n- b",
            "  - ```js\n    let a;\n    ```\n- b",
        ] {
            let blocks: Vec<_> = parse_rows(src).into_iter().map(|r| r.block).collect();
            let want = [
                Block::Bullet(String::new()),
                Block::Code("let a;".into()),
                Block::Bullet("b".into()),
            ];
            assert_eq!(blocks, want, "{src}");
        }
    }

    #[test]
    fn fence_lines_need_three_marks_and_little_indent() {
        for yes in ["```", "```rust", "~~~", "   ```", "````js"] {
            assert!(is_fence_line(yes), "{yes}");
        }
        for no in ["``", "    ```", "text ```", "``` a`b", "`code`"] {
            assert!(!is_fence_line(no), "{no}");
        }
    }

    #[test]
    fn blank_lines_fold_and_the_ends_are_trimmed() {
        let blocks: Vec<_> = parse_rows("\n\na\n\n\n\nb\n\n")
            .into_iter()
            .map(|r| r.block)
            .collect();
        assert_eq!(
            blocks,
            [
                Block::Paragraph("a".into()),
                Block::Blank,
                Block::Paragraph("b".into())
            ]
        );
    }

    #[test]
    fn long_notes_are_cut() {
        let src = "line\n".repeat(100);
        assert_eq!(parse_rows(&src).len(), MAX_LINES);
    }

    #[test]
    fn inline_marks() {
        assert_eq!(
            spans("a **b** c"),
            [
                ("a ".into(), Marks::default()),
                ("b".into(), Marks::BOLD),
                (" c".into(), Marks::default())
            ]
        );
        assert_eq!(spans("__b__"), [("b".into(), Marks::BOLD)]);
        assert_eq!(spans("*i*"), [("i".into(), Marks::ITALIC)]);
        assert_eq!(spans("_i_"), [("i".into(), Marks::ITALIC)]);
        assert_eq!(spans("`x * y`"), [("x * y".into(), Marks::CODE)]);
        assert_eq!(spans("~~gone~~"), [("gone".into(), Marks::STRIKE)]);
        assert_eq!(spans("==hot=="), [("hot".into(), Marks::HIGHLIGHT)]);
        assert_eq!(
            spans("***both***"),
            [("both".into(), Marks::BOLD.with(Marks::ITALIC))]
        );
        assert_eq!(
            spans("**a *b***"),
            [
                ("a ".into(), Marks::BOLD),
                ("b".into(), Marks::BOLD.with(Marks::ITALIC))
            ]
        );
    }

    #[test]
    fn links_show_their_label() {
        assert_eq!(
            spans("[[Spec|the spec]]"),
            [("the spec".into(), Marks::LINK)]
        );
        assert_eq!(
            spans("[[Spec#Goals]]"),
            [("Spec#Goals".into(), Marks::LINK)]
        );
        assert_eq!(
            spans("see [docs](https://x.org/a_b) now"),
            [
                ("see ".into(), Marks::default()),
                ("docs".into(), Marks::LINK),
                (" now".into(), Marks::default())
            ]
        );
        assert_eq!(
            spans("[**b**](u)"),
            [("b".into(), Marks::LINK.with(Marks::BOLD))]
        );
    }

    #[test]
    fn unclosed_and_odd_marks_stay_literal() {
        for src in [
            "**open",
            "*open",
            "`open",
            "~~open",
            "==open",
            "[[open",
            "[open](",
            "[a]",
            "snake_case_name",
            "2 * 3 * 4",
            "a ** b ** c",
            "trailing \\",
            "\\*not italic\\*",
            "****",
            "``",
            "[]()",
            "[[]]",
        ] {
            assert_covers(src);
        }
        assert_eq!(spans("**open"), [("**open".into(), Marks::default())]);
        assert_eq!(
            spans("snake_case_name"),
            [("snake_case_name".into(), Marks::default())]
        );
        assert_eq!(spans("2 * 3 * 4"), [("2 * 3 * 4".into(), Marks::default())]);
        assert_eq!(
            spans("\\*not italic\\*"),
            [("*not italic*".into(), Marks::default())]
        );
    }

    #[test]
    fn multibyte_text_never_panics_or_splits_a_char() {
        for src in [
            "**caf\u{e9}** \u{65e5}\u{672c}\u{8a9e} *\u{1f600}*",
            "\u{1f600}**\u{1f600}",
            "`\u{e9}",
            "[[\u{e9}|\u{65e5}]] [\u{e9}](\u{e9})",
            "_\u{e9}_ \u{e9}_x_",
            "~~\u{65e5}~~==\u{672c}==",
            "\\\u{e9}",
            "\u{e9}\\",
        ] {
            assert_covers(src);
        }
        assert_eq!(spans("**caf\u{e9}**"), [("caf\u{e9}".into(), Marks::BOLD)]);
        let long = "\u{65e5}*".repeat(2000);
        assert_covers(&long);
        assert!(parse_inline(&long).text.chars().count() <= MAX_LINE_CHARS);
        let rows = parse_rows("- [\u{e9}] text\n- [\u{2713}] done");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn deep_nesting_is_bounded() {
        assert_covers(&"**a *b ~~c ==d **e** d== c~~ b* a**".repeat(20));
        assert_covers(&format!("{}x{}", "*".repeat(50), "*".repeat(50)));
    }
}
