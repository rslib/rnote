//! One source line, styled and wrapped, and the cache of those lines.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Font, FontStyle, FontWeight, Hsla, Pixels, Point,
    SharedString, StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, WrappedLine,
    font, point, px, quad, size,
};
use rnote_core::{Citation, Link};
use rnote_editor::Buffer;

use super::blocks::{self, CalloutKind, TokenKind};
use super::grid::{self, CellBox, RowLook, Side};
use super::outline::{self, Outline};
use super::style::{EditorStyle, Face};

/// The corners of a box behind words, and its room at each side of them.
const WORD_ROUND: Pixels = px(4.0);
const WORD_ROOM: Pixels = px(2.0);

/// How a line looks as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Blank,
    Body,
    /// Level 1 to 6; levels past 3 use the body size.
    Heading(u8),
}

/// What the parser finds in one line.
pub struct LineMarks {
    pub kind: LineKind,
    /// The end of the leading `#` marks and the space after them.
    pub heading_marks: usize,
    pub wiki_links: Vec<Link>,
    pub citations: Vec<Citation>,
    /// `[label](url)` links and bare `http://` and `https://` URLs, by position.
    pub urls: Vec<MdLink>,
}

/// An external link in a line. A bare URL has `label == range`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdLink {
    /// The whole link in the line, brackets and URL included.
    pub range: Range<usize>,
    /// The text that shows when the marks hide.
    pub label: Range<usize>,
    pub url: String,
}

/// What a click on a link opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Wiki(String),
    /// The key of a citation.
    Cite(String),
    External(String),
}

/// The link under byte `at` of `text`: a wiki link first, then a citation, then an
/// external one.
pub fn link_at_byte(text: &str, m: &LineMarks, at: usize) -> Option<LinkTarget> {
    if at >= text.len() {
        return None;
    }
    m.wiki_links
        .iter()
        .find(|l| l.range.contains(&at))
        .map(|l| {
            LinkTarget::Wiki(match &l.subpath {
                Some(rnote_core::Subpath::Heading(h)) => format!("{}#{h}", l.target),
                Some(rnote_core::Subpath::Block(id)) => format!("{}#^{id}", l.target),
                None => l.target.clone(),
            })
        })
        .or_else(|| {
            m.citations
                .iter()
                .find(|c| c.range.contains(&at))
                .map(|c| LinkTarget::Cite(c.key.clone()))
        })
        .or_else(|| {
            m.urls
                .iter()
                .find(|u| u.range.contains(&at))
                .map(|u| LinkTarget::External(u.url.clone()))
        })
}

/// Parses one line with the note parser. A line out of its note loses multi-line context,
/// such as a fenced code block; source mode accepts that.
pub fn marks(text: &str) -> LineMarks {
    if text.is_empty() {
        return plain(text);
    }
    let note = rnote_core::parse(text);
    let level = note.headings.first().map(|h| h.level);
    let heading_marks = match level {
        Some(_) => {
            let skip = |at: usize, p: &[char]| text.len() - text[at..].trim_start_matches(p).len();
            skip(skip(skip(0, &[' ', '\t']), &['#']), &[' ', '\t'])
        }
        None => 0,
    };
    let wiki_links: Vec<Link> = note
        .links
        .into_iter()
        .filter(|l| {
            l.range.end <= text.len()
                && text
                    .get(l.range.clone())
                    .is_some_and(|s| s.starts_with("[[") || s.starts_with("![["))
        })
        .collect();
    let urls = urls_of(text, &wiki_links);
    LineMarks {
        kind: level.map_or(LineKind::Body, LineKind::Heading),
        heading_marks,
        wiki_links,
        citations: note.citations,
        urls,
    }
}

/// The code spans of `b` as (open, tick count, close), left to right. `shut` says a byte
/// that cannot open a span.
fn code_spans(b: &[u8], shut: impl Fn(usize) -> bool) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'`' || shut(i) {
            i += 1;
            continue;
        }
        let n = b[i..].iter().take_while(|&&c| c == b'`').count();
        let mut j = i + n;
        let mut close = None;
        while j < b.len() {
            if b[j] == b'`' {
                let k = b[j..].iter().take_while(|&&c| c == b'`').count();
                if k == n {
                    close = Some(j);
                    break;
                }
                j += k;
            } else {
                j += 1;
            }
        }
        match close {
            Some(j) => {
                out.push((i, n, j));
                i = j + n;
            }
            None => i += n,
        }
    }
    out
}

/// The `[label](url)` links and the bare URLs of a line, outside code spans and wiki
/// links. An image is skipped with its URL.
fn urls_of(text: &str, wiki: &[Link]) -> Vec<MdLink> {
    let b = text.as_bytes();
    let wiki: Vec<Range<usize>> = wiki.iter().map(|l| l.range.clone()).collect();
    let mut taken: Vec<Range<usize>> = code_spans(b, |i| wiki.iter().any(|r| r.contains(&i)))
        .into_iter()
        .map(|(i, n, j)| i..j + n)
        .collect();
    taken.extend(wiki.iter().cloned());
    let inside = |taken: &[Range<usize>], i: usize| taken.iter().any(|r| r.contains(&i));

    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'[' || inside(&taken, i) {
            i += 1;
            continue;
        }
        let Some((range, label, url)) = md_link(text, i, &taken, &wiki) else {
            i += 1;
            continue;
        };
        i = range.end;
        taken.push(range.clone());
        if !text[..range.start].ends_with('!') {
            out.push(MdLink { range, label, url });
        }
    }

    let mut i = 0;
    while i < b.len() {
        let scheme = if b[i] == b'h' {
            ["https://", "http://"]
                .into_iter()
                .find(|s| b[i..].starts_with(s.as_bytes()))
        } else {
            None
        };
        let Some(scheme) = scheme else {
            i += 1;
            continue;
        };
        let body = i + scheme.len();
        let after_word = text[..i]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        if after_word || inside(&taken, i) {
            i = body;
            continue;
        }
        let mut end = body;
        while end < b.len()
            && !matches!(b[end], b' ' | b'\t' | b'<' | b'>' | b'"' | b'`')
            && !inside(&taken, end)
        {
            end += 1;
        }
        while end > body {
            let t = &b[i..end];
            let count = |c: u8| t.iter().filter(|&&x| x == c).count();
            let trim = match t[t.len() - 1] {
                b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'*' | b'~' => true,
                b')' => count(b')') > count(b'('),
                b']' => count(b']') > count(b'['),
                _ => false,
            };
            if !trim {
                break;
            }
            end -= 1;
        }
        if end > body {
            out.push(MdLink {
                range: i..end,
                label: i..end,
                url: text[i..end].to_string(),
            });
        }
        i = end.max(body);
    }
    out.sort_by_key(|l| l.range.start);
    out
}

/// True when `url` starts with `http://` or `https://` (ASCII case-insensitive)
/// and has at least one byte after the scheme.
pub(super) fn is_http_url(url: &str) -> bool {
    (url.len() > 7
        && url
            .as_bytes()
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"http://")))
        || (url.len() > 8
            && url
                .as_bytes()
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"https://")))
}

/// Where the target of each `[label](target)` link and image of `text` is, outside code and math.
pub(super) fn link_targets(text: &str) -> Vec<Range<usize>> {
    let blocks = code_and_math(&Buffer::new(text));
    let mut out = Vec::new();
    let mut start = 0;
    for (ix, line) in text.split('\n').enumerate() {
        let at = start;
        start += line.len() + 1;
        if !line.contains("](") || blocks.iter().any(|block| block.contains(&ix)) {
            continue;
        }
        let code = code_spans(line.as_bytes(), |_| false);
        for (i, _) in line.match_indices("](") {
            if code
                .iter()
                .any(|(open, n, close)| (*open..close + n).contains(&i))
            {
                continue;
            }
            let from = i + 2;
            let rest = &line[from..];
            let mut depth = 0;
            let len = match rest.starts_with('<') {
                true => rest.find('>').map(|end| end + 1),
                false => rest.find(|c: char| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    depth < 0 || c.is_whitespace()
                }),
            };
            if let Some(len) = len {
                out.push(at + from..at + from + len);
            }
        }
    }
    out
}

/// The link whose label opens at the `[` at byte `i`: its range, label and URL. The URL
/// has no whitespace and its parens balance; the label is not empty and holds no wiki link.
fn md_link(
    text: &str,
    i: usize,
    taken: &[Range<usize>],
    wiki: &[Range<usize>],
) -> Option<(Range<usize>, Range<usize>, String)> {
    let b = text.as_bytes();
    let mut depth = 0;
    let mut j = i;
    let close = loop {
        match *b.get(j)? {
            _ if taken.iter().any(|r| r.contains(&j)) => {}
            b'\\' => j += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break j;
                }
            }
            _ => {}
        }
        j += 1;
    };
    if close == i + 1 || b.get(close + 1) != Some(&b'(') {
        return None;
    }
    let start = close + 2;
    let mut depth = 0;
    let mut k = start;
    let end = loop {
        match *b.get(k)? {
            b' ' | b'\t' => return None,
            b'\\' => k += 1,
            b'(' => depth += 1,
            b')' if depth == 0 => break k,
            b')' => depth -= 1,
            _ => {}
        }
        k += 1;
    };
    let range = i..end + 1;
    let url = &text[start..end];
    if !is_http_url(url)
        || wiki
            .iter()
            .any(|r| r.start < range.end && range.start < r.end)
    {
        return None;
    }
    Some((range, i + 1..close, url.to_string()))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Attr {
    muted: bool,
    /// A mark that hides off the caret line.
    hide: bool,
    strong: bool,
    em: bool,
    link: bool,
    strike: bool,
    highlight: bool,
    /// Inside an inline code span.
    code: bool,
    /// Code spans and links: emphasis does not reach in.
    shut: bool,
    marked: bool,
    /// The text of a done task: muted in color only.
    done: bool,
    /// Set in the mono family: code, tables and math.
    mono: bool,
    /// The syntax color of a fenced code token.
    tok: Option<TokenKind>,
    /// The title of a callout: set in the callout's color.
    accent: Option<CalloutKind>,
    /// Text that `highlight` never looks at, such as a URL.
    apart: bool,
    /// One more than the rule of `highlight` that colors it, or 0.
    ink: u8,
    /// What `highlight` says about the letters.
    bold: Option<bool>,
    italic: Option<bool>,
}

/// A fill and a border behind some words of a line, from `highlight`.
#[derive(Debug, Clone, PartialEq)]
struct WordBox {
    at: Range<usize>,
    fill: Option<Hsla>,
    border: Option<Hsla>,
    round: Pixels,
}

impl Attr {
    /// `highlight` sees a space here.
    fn is_masked(&self) -> bool {
        self.hide || self.code || self.apart
    }
}

/// The parts of the match `at` that get a box: not the marks at its ends, and nothing around
/// text such as code.
fn pieces(line: &str, attr: &[Attr], at: Range<usize>) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut is_cut = true;
    for x in at {
        let a = &attr[x];
        if a.code || a.apart {
            is_cut = true;
        } else if !a.hide {
            match out.last_mut().filter(|_| !is_cut) {
                Some(last) => last.end = x + 1,
                None => out.push(x..x + 1),
            }
            is_cut = false;
        }
    }
    if out.len() > 1 {
        for piece in &mut out {
            let words = &line[piece.clone()];
            let start = piece.start + words.len() - words.trim_start().len();
            *piece = start..start + words.trim().len();
        }
        out.retain(|piece| !piece.is_empty());
    }
    out
}

/// Gives the words that a rule of `highlight` fits their letters, and the boxes behind them.
/// Marks and code count as spaces, so the caret on a line changes nothing.
fn give_words(text: &str, attr: &mut [Attr], style: &EditorStyle) -> Vec<WordBox> {
    let words = &style.words;
    let mut boxes: Vec<WordBox> = Vec::new();
    if words.rules.is_empty() {
        return boxes;
    }
    // The address of a link that shows as typed, such as one to a file.
    for (at, _) in text.match_indices("](") {
        let (mut depth, mut escaped) = (0, false);
        let end = text[at + 1..].find(|c| {
            let counts = !escaped;
            escaped = counts && c == '\\';
            depth += i32::from(counts && c == '(') - i32::from(counts && c == ')');
            depth == 0
        });
        let is_link = text[..at].contains('[') && !attr[at].is_masked();
        if let Some(end) = end.filter(|_| is_link) {
            set(attr, at + 2..at + 1 + end, &|a| a.apart = true);
        }
    }
    let mut line = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        match attr[at].is_masked() {
            true => line.extend(std::iter::repeat_n(' ', c.len_utf8())),
            false => line.push(c),
        }
    }
    words.rules.find(&line, |rule, at| {
        let look = &words.looks[rule];
        for a in attr[at.clone()].iter_mut().filter(|a| !a.is_masked()) {
            if look.color.is_some() {
                a.ink = rule as u8 + 1;
            }
            a.bold = look.bold.or(a.bold);
            a.italic = look.italic.or(a.italic);
        }
        if look.fill.is_none() && look.border.is_none() && look.round.is_none() {
            return;
        }
        for at in pieces(&line, attr, at) {
            // The later rule goes on top.
            let old = boxes.iter().position(|b| b.at == at);
            let old = old.map(|old| boxes.remove(old));
            let (fill, border, round) = old.map_or((None, None, WORD_ROUND), |old| {
                (old.fill, old.border, old.round)
            });
            boxes.push(WordBox {
                at,
                fill: look.fill.or(fill),
                border: look.border.or(border),
                round: look.round.unwrap_or(round),
            });
        }
    });
    boxes.retain(|b| b.fill.is_some() || b.border.is_some());
    boxes
}

/// True when `text` is the note's first line and an H1 whose text is the note's title.
fn is_title(text: &str, first: bool, m: &LineMarks, style: &EditorStyle) -> bool {
    first
        && m.kind == LineKind::Heading(1)
        && style
            .title
            .as_ref()
            .is_some_and(|t| text[m.heading_marks.min(text.len())..].trim_end() == t.as_ref())
}

/// The space above a line: a heading's, none for the title or another line.
pub fn space_above(text: &str, first: bool, m: &LineMarks, style: &EditorStyle) -> Pixels {
    match m.kind {
        LineKind::Heading(l @ 1..=3) if !is_title(text, first, m, style) => {
            style.heading_space[usize::from(l - 1)]
        }
        LineKind::Body if style.task_space > px(0.0) => match lead(text) {
            Some((_, Lead::Task)) => style.task_space,
            _ => px(0.0),
        },
        _ => px(0.0),
    }
}

/// The look of the words of a heading, and none for another line.
fn head_of<'a>(text: &str, first: bool, m: &LineMarks, style: &'a EditorStyle) -> Option<&'a Face> {
    match m.kind {
        LineKind::Heading(1) if is_title(text, first, m, style) => Some(&style.heads[0]),
        LineKind::Heading(level) => Some(&style.heads[usize::from(level.min(3))]),
        LineKind::Body | LineKind::Blank => None,
    }
}

/// The width of the bar left of a quote line that hides its `>`.
pub const QUOTE_BAR: Pixels = px(2.0);
/// The indent of the text of that line.
pub const QUOTE_INDENT: Pixels = px(12.0);
/// The room for the line under a heading, which is in its middle.
pub const HEAD_LINE_ROOM: Pixels = px(7.0);
/// The room under the title of an item in view.
const TITLE_ROOM: Pixels = px(12.0);

/// A mark at the start of a line, after the indent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lead {
    /// `- `, `* ` or `+ `: drawn as a bullet.
    Bullet,
    /// `- [ ] ` or `- [x] `: drawn as a box.
    Task,
    /// `>` and a space after it, if any: hidden, with a bar left of the text.
    Quote,
    /// Digits, a dot and a space: muted, never hidden.
    Ordered,
}

impl Lead {
    /// The text that stands for the mark when the line hides its marks.
    fn sign(self) -> Option<&'static str> {
        match self {
            Lead::Bullet => Some(BULLET),
            Lead::Task => Some(TASK_SLOT),
            Lead::Quote | Lead::Ordered => None,
        }
    }
}

const BULLET: &str = "\u{2022} ";
/// An em space, the slot the task box is drawn in: a box of the cap height (about 0.7 em)
/// leaves about one space after it.
const TASK_SLOT: &str = "\u{2003}";
/// A narrower slot, as a part of the text size, leaves no room for the box.
const THIN_SLOT: f32 = 0.9;
/// The task box side as a part of the text size: about the cap height.
const TASK_BOX: f32 = 0.7;

/// The width of [`TASK_SLOT`], because some fonts, such as Avenir Next, have a thin one.
fn slot_width(st: &Styled, window: &Window) -> Pixels {
    let Some(first) = st.runs.first() else {
        return st.size;
    };
    let run = TextRun {
        len: TASK_SLOT.len(),
        ..first.clone()
    };
    let system = window.text_system();
    system.layout_line(TASK_SLOT, st.size, &[run], None).width
}

fn lead(text: &str) -> Option<(Range<usize>, Lead)> {
    let b = text.as_bytes();
    let at = b.iter().take_while(|c| matches!(c, b' ' | b'\t')).count();
    let rest = &b[at..];
    if rest.first() == Some(&b'>') {
        let n = if rest.get(1) == Some(&b' ') { 2 } else { 1 };
        return Some((at..at + n, Lead::Quote));
    }
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    if (1..=9).contains(&digits) && rest.get(digits..digits + 2) == Some(b". ") {
        return Some((at..at + digits + 2, Lead::Ordered));
    }
    if rest.len() < 2 || !matches!(rest[0], b'-' | b'*' | b'+') || rest[1] != b' ' {
        return None;
    }
    let boxed = matches!(rest.get(2..5), Some(b"[ ]" | b"[x]" | b"[X]"));
    if boxed && rest.get(5).is_none_or(|&c| c == b' ') {
        return Some((at..at + rest.len().min(6), Lead::Task));
    }
    Some((at..at + 2, Lead::Bullet))
}

/// The byte between the brackets of a task line's box, when the line leads with one.
pub fn task_mark(text: &str) -> Option<usize> {
    lead(text).and_then(|(r, k)| (k == Lead::Task).then_some(r.start + 3))
}

/// What a line shows when its marks hide, and the byte maps both ways.
pub struct Shown {
    pub text: String,
    attr: Vec<Attr>,
    /// For each source byte and the end, its display byte.
    to_disp: Vec<u32>,
    /// For each display byte and the end, its source byte. Where marks hide, that is the
    /// byte after them; in a sign, the byte after its mark.
    to_src: Vec<u32>,
}

/// The text shown when the marks hide; `sign` replaces the mark over its range.
fn shown(text: &str, attr: &[Attr], sign: Option<(Range<usize>, &str, Attr)>) -> Shown {
    let mut out = Shown {
        text: String::with_capacity(text.len()),
        attr: Vec::with_capacity(text.len()),
        to_disp: vec![0; text.len() + 1],
        to_src: Vec::with_capacity(text.len() + 1),
    };
    let mut chars = text.char_indices().peekable();
    while let Some(&(i, c)) = chars.peek() {
        let d = out.text.len() as u32;
        if let Some((r, s, a)) = sign.as_ref().filter(|(r, ..)| r.start == i) {
            out.text.push_str(s);
            out.attr.extend(std::iter::repeat_n(*a, s.len()));
            out.to_src
                .extend(std::iter::repeat_n(r.end as u32, s.len()));
            out.to_disp[r.clone()].fill(d);
            while chars.next_if(|&(j, _)| j < r.end).is_some() {}
            continue;
        }
        chars.next();
        let n = c.len_utf8();
        out.to_disp[i..i + n].fill(d);
        if attr[i].hide {
            continue;
        }
        out.text.push(c);
        out.attr.extend_from_slice(&attr[i..i + n]);
        out.to_src.extend((i..i + n).map(|j| j as u32));
    }
    out.to_disp[text.len()] = out.text.len() as u32;
    out.to_src.push(text.len() as u32);
    out
}

/// One line styled.
pub struct Styled {
    pub size: Pixels,
    pub row_h: Pixels,
    pub runs: Vec<TextRun>,
    /// None when the line shows its source as typed.
    pub shown: Option<Shown>,
    /// The line hides a `> ` and draws a bar.
    pub quote: bool,
    /// The task mark that the line draws as a box, and whether it is checked.
    pub task: Option<(Range<usize>, bool)>,
    /// The line is the header of a callout, which draws its quote bar in the callout's color.
    pub callout: Option<CalloutKind>,
    boxes: Vec<WordBox>,
}

/// How a line treats its Markdown marks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Show {
    /// The marks hide, and a list or quote mark turns into a sign.
    Preview,
    /// As `Preview` for an item whose text opens a block of code or math, such as `- ```js`. The
    /// text hides when `drawn`.
    Opener { drawn: bool },
    /// The marks show, muted: the line holds the caret, a selection or IME text.
    Marks,
    /// The line is in the front matter: no mark is styled.
    Verbatim,
    /// The line is in a code fence, fence lines included, with the fence's language tag.
    Code(Option<SharedString>),
    /// The line of a fence whose custom block is drawn: no text and no row, with this many
    /// px of room for the block on the fence's last line.
    CustomBlock(u32),
    /// The line of a `$$` block shows its source; `raw` when the block is open for editing.
    Math { raw: bool },
    /// The line of a `$$` block whose equation is drawn: no text and no row, with this many
    /// px of room for the equation on the block's last line.
    MathBlock(u32),
    /// As `Preview`, with this many px of room under the rows for an embedded image or note.
    Embed(u32),
    /// A row of a drawn table.
    Row(Rc<RowLook>),
    /// The separator row of a drawn table: no text and no row.
    Separator,
}

/// Where a line of a list goes. The default is the left edge, with all its white space.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Place {
    /// The px from the left edge.
    pub left: u32,
    /// The bytes of white space in front, which hide.
    pub lead: usize,
    /// The line is the title of the page: the item that the note is zoomed in to.
    pub is_title: bool,
}

impl Show {
    fn previews(&self) -> bool {
        matches!(self, Show::Preview | Show::Opener { .. } | Show::Embed(_))
    }

    /// True when the line's Markdown marks are parsed.
    pub fn parses(&self) -> bool {
        self.previews() || *self == Show::Marks
    }

    fn extra(&self) -> Pixels {
        match self {
            Show::Embed(h) | Show::MathBlock(h) | Show::CustomBlock(h) => px(*h as f32),
            Show::Row(look) if look.is_last => grid::ROOM,
            _ => px(0.0),
        }
    }
}

/// The marks of a line drawn as `show` gives: a line that is not parsed has none.
pub fn line_marks(text: &str, show: &Show) -> LineMarks {
    if show.parses() {
        marks(text)
    } else {
        plain(text)
    }
}

/// The marks of a line whose marks are not parsed.
fn plain(text: &str) -> LineMarks {
    LineMarks {
        kind: if text.is_empty() {
            LineKind::Blank
        } else {
            LineKind::Body
        },
        heading_marks: 0,
        wiki_links: Vec::new(),
        citations: Vec::new(),
        urls: Vec::new(),
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static FENCE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The line ranges of the code fences, with their fence lines, and of the front matter.
/// A fence runs to the end when it does not close; a front matter that does not close
/// is not one.
pub fn verbatim_lines(buf: &Buffer) -> Vec<Range<usize>> {
    #[cfg(test)]
    FENCE_SCANS.set(FENCE_SCANS.get() + 1);
    let rope = buf.rope();
    let chars = |ix: usize| rope.line(ix).chars().peekable();
    let mut out = Vec::new();
    let mut line0 = chars(0);
    if line0.peek() == Some(&'\u{feff}') {
        line0.next();
    }
    if rule_of(&mut line0) {
        each_line_led_by(buf, '-', |ix| {
            let end = ix > 0 && rule_of(&mut chars(ix));
            if end {
                out.push(0..ix + 1);
            }
            !end
        });
    }
    let after = out.first().map_or(0, |r| r.end);
    let mut lines = Vec::new();
    for c in ['`', '~'] {
        each_line_led_by(buf, c, |ix| {
            if ix >= after {
                lines.push(ix);
            }
            true
        });
    }
    lines.sort_unstable();
    // The first line, how far to the right the last one may start, the char and its count.
    let mut open: Option<(usize, usize, char, usize)> = None;
    let mut done = 0;
    for ix in lines {
        if ix < done {
            continue;
        }
        let Some((lead, c, n, bare)) = fence_of(chars(ix)) else {
            if open.is_none()
                && let Some(block) = fence_in_item(buf, ix)
            {
                done = block.end;
                out.push(block);
            }
            continue;
        };
        let column = || Outline::column(&rope.line(ix).to_string());
        match open {
            None => {
                let far = item_column(buf, ix) + FENCE_LEAD;
                if lead <= FENCE_LEAD || column() <= far {
                    open = Some((ix, far, c, n));
                }
            }
            Some((start, far, oc, on)) if c == oc && n >= on && bare => {
                if lead <= FENCE_LEAD || column() <= far {
                    out.push(start..ix + 1);
                    open = None;
                }
            }
            Some(_) => {}
        }
    }
    if let Some((start, ..)) = open {
        out.push(start..usize::MAX);
    }
    out
}

/// The lines of the code whose fence opens on the line `ix` of an item, such as `- ```js`. The
/// line itself is not one of them, because it stays an item. The code ends with the item.
fn fence_in_item(buf: &Buffer, ix: usize) -> Option<Range<usize>> {
    let rope = buf.rope();
    let line = rope.line(ix).to_string();
    let item = outline::item_text(&line)?;
    let (0, c, n, _) = fence_of(item.text.chars().peekable())? else {
        return None;
    };
    let far = Outline::column(&item.lead) + FENCE_LEAD;
    let mut end = ix + 1;
    for under in ix + 1..buf.line_count() {
        let text = rope.line(under).to_string();
        if text.trim().is_empty() {
            continue;
        }
        let column = Outline::column(&text);
        if column < item.least {
            return (end > ix + 1).then_some(ix + 1..end);
        }
        end = under + 1;
        let closes = |(_, oc, on, bare)| oc == c && on >= n && bare && column <= far;
        if fence_of(text.chars().peekable()).is_some_and(closes) {
            return Some(ix + 1..end);
        }
    }
    (ix + 1 < buf.line_count()).then_some(ix + 1..usize::MAX)
}

/// As [`fence_in_item`] for `- $$`, which starts no block when it does not close in the item.
fn math_in_item(
    buf: &Buffer,
    ix: usize,
    is_verbatim: impl Fn(usize) -> bool,
) -> Option<Range<usize>> {
    let rope = buf.rope();
    let line = rope.line(ix).to_string();
    let item = outline::item_text(&line).filter(|item| item.text.trim() == "$$")?;
    for under in ix + 1..buf.line_count() {
        let text = rope.line(under).to_string();
        if text.trim().is_empty() {
            continue;
        }
        if Outline::column(&text) < item.least || is_verbatim(under) {
            return None;
        }
        if text.trim() == "$$" {
            return Some(ix + 1..under + 1);
        }
    }
    None
}

/// The line above the block of code or math that starts at `start`, when it is an item that
/// opens the block. `line` gives the text of a line.
fn opener_above(start: usize, line: &impl Fn(usize) -> String) -> Option<String> {
    let above = line(start.checked_sub(1)?);
    let item = outline::item_text(&above)?;
    let first = line(start);
    // Math holds no code, so a fence under `$$` is one of its own.
    let opens_math = item.text.trim() == "$$" && !is_fence_line(&first);
    if !opens_math && !is_fence_line(item.text) {
        return None;
    }
    let is_under = first.trim().is_empty() || Outline::column(&first) >= item.least;
    is_under.then_some(above)
}

/// The fence or `$$` of the block that starts at `start`, when it is on the line of an item.
pub fn item_fence(start: usize, line: impl Fn(usize) -> String) -> Option<String> {
    let above = opener_above(start, &line)?;
    outline::item_text(&above).map(|item| item.text.to_string())
}

/// The white space in front of the block of code or math that starts at `start`.
pub fn block_lead(start: usize, line: impl Fn(usize) -> String) -> String {
    if let Some(above) = opener_above(start, &line) {
        return outline::item_text(&above).map_or_else(String::new, |item| item.lead);
    }
    let mut first = line(start);
    first.truncate(first.len() - first.trim_start().len());
    first
}

/// The column of the text of the list item that holds line `ix`, or 0.
fn item_column(buf: &Buffer, ix: usize) -> usize {
    let rope = buf.rope();
    let column = Outline::column(&rope.line(ix).to_string());
    for above in (0..ix).rev().take_while(|_| column > 0) {
        let line = rope.line(above).to_string();
        match outline::content_column(&line) {
            Some(content) if content <= column => return content,
            None if !line.starts_with(char::is_whitespace) => return 0,
            _ => {}
        }
    }
    0
}

/// True when `text` is a code fence line, as `verbatim_lines` finds them.
pub fn is_fence_line(text: &str) -> bool {
    fence_of(text.chars().peekable()).is_some()
}

/// The line ranges of the `$$` blocks, delimiter lines included, outside `verbatim`. A
/// `$$` line that never closes starts no block.
pub fn math_lines(buf: &Buffer, verbatim: &[Range<usize>]) -> Vec<Range<usize>> {
    let rope = buf.rope();
    if !rope.chunks().any(|c| c.contains('$')) {
        return Vec::new();
    }
    let verbatim_at = |ix: usize| {
        let i = verbatim.partition_point(|r| r.end <= ix);
        verbatim.get(i).is_some_and(|r| r.start <= ix)
    };
    let mut out = Vec::new();
    let (mut open, mut done) = (None, 0);
    for ix in 0..buf.line_count() {
        let line = rope.line(ix);
        if ix < done || line.len_bytes() > 16 || verbatim_at(ix) {
            continue;
        }
        let line = line.to_string();
        if line.trim() != "$$" {
            if open.is_none()
                && line.trim_end().ends_with("$$")
                && let Some(block) = math_in_item(buf, ix, verbatim_at)
            {
                done = block.end;
                out.push(block);
            }
            continue;
        }
        match open.take() {
            Some(start) => out.push(start..ix + 1),
            None => open = Some(ix),
        }
    }
    out
}

/// The line ranges in which no line is an item: code, front matter and `$$` blocks.
pub fn code_and_math(buf: &Buffer) -> Vec<Range<usize>> {
    let mut blocks = verbatim_lines(buf);
    blocks.extend(math_lines(buf, &blocks));
    blocks
}

/// Calls `f` with each line whose first char after spaces or tabs, or after what can be the mark
/// of an item, is `c`, in order, until `f` gives false. It finds `c` and the line ends with `str::find` per rope chunk and
/// looks up a line only for a hit, so the cost is about two fast passes over the text.
fn each_line_led_by(buf: &Buffer, c: char, mut f: impl FnMut(usize) -> bool) {
    let rope = buf.rope();
    let mut at = 0;
    for chunk in rope.chunks() {
        let b = chunk.as_bytes();
        let mut from = 0;
        while let Some(i) = chunk[from..].find(c) {
            let p = from + i;
            let mut k = p;
            while k > 0 && matches!(b[k - 1], b' ' | b'\t') {
                k -= 1;
            }
            let (before, spaces) = match k {
                0 => {
                    let mut j = at;
                    while j > 0 && matches!(rope.byte(j - 1), b' ' | b'\t') {
                        j -= 1;
                    }
                    (j.checked_sub(1).map(|j| rope.byte(j)), at + p - j)
                }
                _ => (Some(b[k - 1]), p - k),
            };
            let led = match before {
                None | Some(b'\n') => true,
                // Prose such as `**a** `b`` gets here on many lines, so a lookup is only for a
                // fence, or at the end of a chunk.
                Some(b'-' | b'*' | b'+' | b'.') => {
                    let is_same = |x: &u8| *x == b[p];
                    spaces > 0 && b[p..].iter().take(3).all(is_same)
                }
                _ => false,
            };
            if led && !f(buf.byte_to_line(at + p)) {
                return;
            }
            from = chunk[p..].find('\n').map_or(chunk.len(), |n| p + n + 1);
        }
        at += chunk.len();
    }
}

/// True when the line is `---`, with only a line break or spaces after it.
fn rule_of(chars: &mut std::iter::Peekable<impl Iterator<Item = char>>) -> bool {
    let dashes = (0..3).all(|_| chars.next_if_eq(&'-').is_some());
    dashes && chars.all(char::is_whitespace)
}

/// How many spaces or tabs a fence has in front of it at most, from the text of its item.
const FENCE_LEAD: usize = 3;

/// The spaces and tabs in front, the fence char, its run length and whether only spaces follow,
/// for a fence line: 3 or more backticks or tildes. After backticks, the info
/// string holds no backtick, so a one-line code span is no fence.
fn fence_of(
    mut chars: std::iter::Peekable<impl Iterator<Item = char>>,
) -> Option<(usize, char, usize, bool)> {
    let mut lead = 0;
    while chars.next_if(|&c| c == ' ' || c == '\t').is_some() {
        lead += 1;
    }
    let c = *chars.peek().filter(|&&c| c == '`' || c == '~')?;
    let mut n = 0;
    while chars.next_if_eq(&c).is_some() {
        n += 1;
    }
    let (mut bare, mut tick) = (true, false);
    for x in chars {
        bare &= x.is_whitespace();
        tick |= x == '`';
    }
    (n >= 3 && !(c == '`' && tick)).then_some((lead, c, n, bare))
}

fn set(attr: &mut [Attr], r: Range<usize>, f: &dyn Fn(&mut Attr)) {
    let n = attr.len();
    for a in &mut attr[r.start.min(n)..r.end.min(n)] {
        f(a);
    }
}

fn hidden(a: &mut Attr) {
    a.muted = true;
    a.hide = true;
}

/// Marks the links and the citations that `m` found in `text`.
fn link_attrs(text: &str, m: &LineMarks, attr: &mut [Attr]) {
    for l in &m.wiki_links {
        let r = l.range.clone();
        let open = r.start + if l.embed { 3 } else { 2 };
        set(attr, r.clone(), &|a| a.shut = true);
        set(attr, r.start..open, &hidden);
        set(attr, r.end.saturating_sub(2)..r.end, &hidden);
        let inner = open..r.end.saturating_sub(2);
        set(attr, inner.clone(), &|a| a.link = true);
        if let Some(bar) = text.get(inner.clone()).and_then(|s| s.find('|')) {
            let at = inner.start + bar;
            set(attr, at..at + 1, &|a| {
                a.muted = true;
                a.link = false;
            });
            set(attr, open..at + 1, &|a| a.hide = true);
        }
    }
    // The brackets stay, or the keys would read as words of the sentence. A group comes
    // once per citation in it, so all groups go before the citations.
    for c in &m.citations {
        set(attr, c.group.clone(), &|a| {
            a.shut = true;
            a.apart = true;
            a.muted = true;
        });
    }
    for c in &m.citations {
        let key = c.key_range.clone();
        set(attr, c.range.clone(), &|a| {
            a.muted = false;
            a.link = true;
        });
        let braced = text[..key.start].ends_with('{');
        let open = key.start - if braced { 2 } else { 1 };
        set(attr, open..key.start, &hidden);
        if braced {
            set(attr, key.end..key.end + 1, &hidden);
        }
    }
    for u in &m.urls {
        set(attr, u.range.clone(), &|a| a.shut = true);
        set(attr, u.range.start..u.label.start, &hidden);
        set(attr, u.label.end..u.range.end, &hidden);
        let is_bare = text.get(u.label.clone()) == Some(&u.url);
        set(attr, u.label.clone(), &|a| {
            a.link = true;
            a.apart = is_bare;
        });
    }
}

/// Styles one line. In `Show::Preview` its marks hide and a list or quote mark turns
/// into a sign; the runs then cover the text that `shown` gives. The first bytes always hide,
/// as `place` says.
pub fn runs(
    text: &str,
    first: bool,
    m: &LineMarks,
    marked: Option<Range<usize>>,
    show: &Show,
    place: Place,
    style: &EditorStyle,
) -> Styled {
    let reveal = !show.previews();
    let parsed = show.parses();
    let (size, row_h, base, ink) = match m.kind {
        LineKind::Heading(1) if is_title(text, first, m, style) => {
            let (f, ink) = head_font(&style.heads[0]);
            let size = style.title_size;
            (size, size * style.title_line_height, f, ink)
        }
        LineKind::Heading(l @ 1..=3) => {
            let i = usize::from(l - 1);
            let (f, ink) = head_font(&style.heads[i + 1]);
            let size = style.heading_sizes[i];
            (size, size * style.heading_line_heights[i], f, ink)
        }
        _ if place.is_title => {
            let (f, ink) = head_font(&style.heads[0]);
            let size = style.title_size;
            (size, size * style.title_line_height, f, ink)
        }
        _ if matches!(show, Show::Code(_)) => {
            let size = style.code_size();
            (
                size,
                size * style.line_height,
                font(style.mono_family.clone()),
                style.text,
            )
        }
        LineKind::Heading(_) => {
            let (f, ink) = head_font(&style.heads[3]);
            (style.body_size, style.body_line_height(), f, ink)
        }
        LineKind::Blank | LineKind::Body => {
            let is_quote = parsed && matches!(lead(text), Some((_, Lead::Quote)));
            let (f, ink) = if is_quote {
                head_font(&style.quote)
            } else {
                let mut f = font(style.text_family.clone());
                f.weight = style.body_weight;
                (f, style.text)
            };
            (style.body_size, style.body_line_height(), f, ink)
        }
    };

    let mut attr = vec![Attr::default(); text.len()];
    set(&mut attr, 0..m.heading_marks, &hidden);
    link_attrs(text, m, &mut attr);
    let rule = parsed && m.kind == LineKind::Body && is_break(text);
    if rule {
        set(&mut attr, 0..text.len(), &|a| a.muted = true);
    }
    match show {
        Show::Opener { drawn } => {
            let len = outline::item_text(text).map_or(0, |item| item.text.len());
            set(&mut attr, text.len() - len..text.len(), &|a| {
                a.mono = true;
                a.muted = true;
                a.shut = true;
                a.hide = *drawn;
            });
        }
        Show::Code(lang) => {
            set(&mut attr, 0..text.len(), &|a| a.mono = true);
            if is_fence_line(text) {
                set(&mut attr, 0..text.len(), &|a| a.muted = true);
            } else if let Some(lang) = lang {
                for sp in blocks::highlight_code_line(lang, text) {
                    let kind = sp.kind;
                    set(&mut attr, sp.range, &|a| a.tok = Some(kind));
                }
            }
        }
        Show::Math { raw } => {
            let em = !raw;
            set(&mut attr, 0..text.len(), &|a| {
                a.mono = true;
                a.em = em;
            });
            if text.trim() == "$$" {
                set(&mut attr, 0..text.len(), &|a| a.muted = true);
            }
        }
        _ => {}
    }
    if parsed && !rule && m.kind == LineKind::Body && blocks::is_table_row(text) {
        let rule_row = blocks::is_table_separator(text);
        set(&mut attr, 0..text.len(), &|a| {
            a.mono = true;
            a.muted |= rule_row;
        });
        for (i, b) in text.bytes().enumerate() {
            if b == b'|' {
                attr[i].muted = true;
                attr[i].apart = true;
            }
        }
    }
    let callout = (show.previews() && !rule && m.kind == LineKind::Body)
        .then(|| {
            let head = blocks::parse_callout_head(text)?;
            let (marker, titled) = callout_marker(text)?;
            Some((marker, titled, head))
        })
        .flatten();
    // On the caret line a task mark shows muted; a bullet or quote mark shows as typed.
    let lead = (!rule && parsed && m.kind == LineKind::Body)
        .then(|| lead(text))
        .flatten()
        .filter(|_| !place.is_title)
        .filter(|(_, k)| !reveal || matches!(k, Lead::Task | Lead::Ordered));
    if let Some((r, k)) = &lead {
        let quote = !reveal && *k == Lead::Quote;
        set(&mut attr, r.clone(), &|a| {
            a.muted = true;
            a.shut = true;
            a.hide = quote;
        });
    }
    if let Some((marker, true, head)) = &callout {
        set(&mut attr, marker.clone(), &hidden);
        let kind = head.kind;
        set(&mut attr, marker.end..text.len(), &|a| {
            a.strong = true;
            a.accent = Some(kind);
        });
    }
    let mut boxes = Vec::new();
    if parsed && !rule {
        inline_marks(text, &mut attr);
        if !style.words.rules.is_empty() {
            for r in lead_marks(text, m) {
                set(&mut attr, r, &|a| a.apart = true);
            }
            boxes = give_words(text, &mut attr, style);
        }
    }
    let task = lead
        .as_ref()
        .filter(|(_, k)| !reveal && *k == Lead::Task)
        .map(|(r, _)| {
            (
                r.clone(),
                matches!(text.as_bytes()[r.start + 3], b'x' | b'X'),
            )
        });
    if let Some((r, true)) = &task {
        set(&mut attr, r.end..text.len(), &|a| a.done = true);
    }
    if let Some(r) = marked {
        set(&mut attr, r, &|a| a.marked = true);
    }

    let muted_sign = Attr {
        muted: true,
        ..Attr::default()
    };
    let sign: Option<(Range<usize>, String, Attr)> = match &callout {
        Some((marker, false, head)) => Some((
            marker.clone(),
            head.label.clone(),
            Attr {
                strong: true,
                accent: Some(head.kind),
                ..Attr::default()
            },
        )),
        _ => lead
            .as_ref()
            .filter(|_| !reveal)
            .and_then(|(r, k)| k.sign().map(|s| (r.clone(), s.to_string(), muted_sign))),
    };
    let lead_len = place.lead;
    if lead_len > 0 {
        if reveal {
            set(&mut attr, 0..text.len(), &|a| a.hide = false);
        }
        set(&mut attr, 0..lead_len, &|a| a.hide = true);
    }
    let hides = !reveal && (sign.is_some() || attr.iter().any(|a| a.hide));
    let shown = (hides || lead_len > 0).then(|| {
        let sign = sign.as_ref().map(|(r, s, a)| (r.clone(), s.as_str(), *a));
        shown(text, &attr, sign)
    });
    let runs = runs_of(
        shown.as_ref().map_or(&attr, |s| &s.attr),
        (&base, ink),
        style,
    );
    Styled {
        size,
        row_h,
        runs,
        shown,
        quote: !reveal && matches!(lead, Some((_, Lead::Quote))),
        task,
        callout: callout.map(|(.., head)| head.kind),
        boxes,
    }
}

/// The marks at the start of a line, which some lines hide and others show, and the words of a
/// done task.
fn lead_marks(text: &str, m: &LineMarks) -> impl Iterator<Item = Range<usize>> {
    let is_body = m.kind == LineKind::Body;
    let callout = || {
        blocks::parse_callout_head(text)?;
        Some(callout_marker(text)?.0)
    };
    let lead = is_body.then(|| lead(text)).flatten().map(|(r, k)| {
        let is_done = k == Lead::Task && !text[r.clone()].contains("[ ]");
        r.start..if is_done { text.len() } else { r.end }
    });
    let callout = is_body.then(callout).flatten();
    lead.into_iter().chain(callout)
}

/// The range of a callout header's `> [!kind]`, its fold mark and the spaces after it, and
/// whether a title follows.
fn callout_marker(text: &str) -> Option<(Range<usize>, bool)> {
    let skip = |at: usize| text.len() - text[at..].trim_start().len();
    let start = skip(0);
    if !text[start..].starts_with('>') {
        return None;
    }
    let tag = skip(start + 1);
    let mut at = tag + 2 + text[tag..].strip_prefix("[!")?.find(']')? + 1;
    if matches!(text.as_bytes().get(at), Some(b'+' | b'-'))
        && text[at + 1..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        at += 1;
    }
    let end = skip(at);
    Some((start..end, end < text.trim_end().len()))
}

/// The LaTeX inside a line that is only `$$...$$`.
pub fn display_math(text: &str) -> Option<Range<usize>> {
    let t = text.trim();
    let inner = t.strip_prefix("$$")?.strip_suffix("$$")?;
    if inner.trim().is_empty() || inner.contains("$$") {
        return None;
    }
    let start = text.len() - text.trim_start().len() + 2;
    Some(start..start + inner.len())
}

fn head_font(face: &Face) -> (Font, Hsla) {
    let mut f = font(face.family.clone());
    f.weight = face.weight;
    if face.is_italic {
        f.style = FontStyle::Italic;
    }
    (f, face.color)
}

fn runs_of(attr: &[Attr], base: (&Font, Hsla), style: &EditorStyle) -> Vec<TextRun> {
    let look = |a: Attr| Attr { hide: false, ..a };
    let mut out: Vec<TextRun> = Vec::new();
    let mut i = 0;
    while i < attr.len() {
        let a = look(attr[i]);
        let mut j = i + 1;
        while j < attr.len() && look(attr[j]) == a {
            j += 1;
        }
        out.push(run(j - i, a, base, style));
        i = j;
    }
    out
}

fn run(len: usize, a: Attr, (base, ink): (&Font, Hsla), style: &EditorStyle) -> TextRun {
    let mut f = base.clone();
    if a.bold.unwrap_or(a.strong) && !a.muted && style.strong_weight.0 > base.weight.0 {
        f.weight = style.strong_weight;
    } else if a.bold == Some(false) {
        f.weight = FontWeight::NORMAL;
    }
    if a.em && !a.muted {
        f.style = FontStyle::Italic;
    }
    if let Some(italic) = a.italic {
        f.style = if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
    }
    let own = a.ink.checked_sub(1);
    let own = own.and_then(|rule| style.words.looks[usize::from(rule)].color);
    if a.mono || (a.code && !a.muted) {
        f.family = style.mono_family.clone();
    }
    let underline = if a.marked {
        Some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(style.text),
            wavy: false,
        })
    } else if a.link {
        Some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(style.link),
            wavy: false,
        })
    } else {
        None
    };
    TextRun {
        len,
        font: f,
        color: if a.muted {
            style.muted
        } else if a.done {
            style.done
        } else if let Some(own) = own {
            own
        } else {
            match a.tok {
                Some(TokenKind::Keyword) => style.code_keyword,
                Some(TokenKind::String) => style.code_string,
                Some(TokenKind::Comment) => style.code_comment,
                Some(TokenKind::Number) => style.code_number,
                Some(TokenKind::Type) => style.code_type,
                None => a.accent.map_or(ink, |k| style.callout_color(k)),
            }
        },
        background_color: a.highlight.then_some(style.highlight),
        underline,
        strikethrough: a.strike.then(|| StrikethroughStyle {
            thickness: px(1.0),
            color: None,
        }),
    }
}

/// True when the line is only a thematic break: up to 3 spaces, then 3 or more of one of
/// `*`, `-` and `_`, with spaces or tabs between.
pub fn is_break(text: &str) -> bool {
    let t = text.trim_start_matches(' ');
    let Some(c) = t.chars().next().filter(|c| matches!(c, '*' | '-' | '_')) else {
        return false;
    };
    let only = t.chars().all(|x| x == c || x == ' ' || x == '\t');
    text.len() - t.len() <= 3 && only && t.matches(c).count() >= 3
}

/// Marks code spans, `**strong**`, `__strong__`, `~~strike~~`, `==highlight==`, `*em*` and
/// `_em_`. The note parser gives
/// no inline ranges, so this pairs the marks itself, with the flanking rule: an opener has
/// no space after it and a closer has no space before it. A `_` mark also has no letter or
/// digit on its outer side, so `snake_case` stays as typed.
fn inline_marks(text: &str, attr: &mut [Attr]) {
    let spans = code_spans(text.as_bytes(), |x| attr[x].shut);
    let code: Vec<Range<usize>> = spans.iter().map(|&(i, n, j)| i..j + n).collect();
    for (i, n, j) in spans {
        for (x, a) in attr.iter_mut().enumerate().take(j + n).skip(i) {
            let mark = x < i + n || x >= j;
            a.shut = true;
            a.muted |= mark;
            a.hide |= mark;
            a.code |= !mark;
        }
    }
    for r in blocks::inline_math_spans(text, &code) {
        if attr[r.clone()].iter().any(|a| a.shut) {
            continue;
        }
        for (x, a) in attr.iter_mut().enumerate().take(r.end).skip(r.start) {
            let delim = x == r.start || x + 1 == r.end;
            a.shut = true;
            a.apart = true;
            a.muted |= delim;
            a.hide |= delim;
            a.mono |= !delim;
            a.em |= !delim;
        }
    }
    pair(text, attr, "**", |a| a.strong = true);
    pair(text, attr, "__", |a| a.strong = true);
    pair(text, attr, "~~", |a| a.strike = true);
    pair(text, attr, "==", |a| a.highlight = true);
    pair(text, attr, "*", |a| a.em = true);
    pair(text, attr, "_", |a| a.em = true);
}

/// Pairs each closer of `mark` with the nearest open opener before it, left to right, as
/// CommonMark does; an opener that never closes stays as typed.
fn pair(text: &str, attr: &mut [Attr], mark: &str, inner: fn(&mut Attr)) {
    let b = text.as_bytes();
    let n = mark.len();
    let free = |attr: &[Attr], at: usize| {
        b[at..].starts_with(mark.as_bytes()) && attr[at..at + n].iter().all(|a| !a.shut && !a.muted)
    };
    let blank = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let word = |c: Option<char>| mark.starts_with('_') && c.is_some_and(char::is_alphanumeric);
    let mut open: Vec<usize> = Vec::new();
    let mut i = 0;
    while i + n <= b.len() {
        if !free(attr, i) {
            i += 1;
            continue;
        }
        let (before, after) = (text[..i].chars().next_back(), text[i + n..].chars().next());
        let closes = !blank(before) && !word(after);
        match open.last() {
            Some(&o) if closes && i > o + n => {
                open.pop();
                for x in (o..o + n).chain(i..i + n) {
                    attr[x].muted = true;
                    attr[x].hide = true;
                }
                for a in &mut attr[o + n..i] {
                    inner(a);
                }
            }
            _ if !blank(after) && !word(before) => open.push(i),
            _ => {}
        }
        i += n;
    }
}

/// A task mark that a line draws as a box.
pub struct TaskBox {
    /// From the top left of the line.
    pub bounds: Bounds<Pixels>,
    pub checked: bool,
    /// The source byte between the brackets.
    pub at: usize,
}

/// One line, shaped and wrapped. Every offset in and out is a source byte of the line,
/// also when the line hides its marks.
pub struct LaidLine {
    pub wrapped: WrappedLine,
    /// The source byte where each row starts; the first is 0.
    pub starts: Vec<usize>,
    pub row_h: Pixels,
    /// Empty space above the first row, such as above a heading.
    pub pad_top: Pixels,
    /// The caret height: from the text size, not the row, so a blank line and a typed one match.
    pub caret_h: Pixels,
    /// A quote line that hides its `> `: a bar at the left, the text indented.
    pub quote: bool,
    /// A quote line, also while it shows its `> `.
    pub is_quoted: bool,
    /// The line under a heading, in the room below its rows.
    pub line: Option<Hsla>,
    /// A line of a code block.
    pub is_code: bool,
    /// Where the text starts, right of a quote bar or a wide task box.
    pub indent: Pixels,
    /// The left edge of the line, further in for a list under an item.
    pub left: Pixels,
    /// The width of the mark of a list item. The rows after the first one start past it.
    pub hang: Pixels,
    /// A task mark drawn as a box.
    pub task: Option<TaskBox>,
    /// The line heads a callout: its bar takes the callout's color.
    pub callout: Option<CalloutKind>,
    /// Empty space under the rows, where an embedded image or note goes.
    pub extra: Pixels,
    len: usize,
    /// The byte of `wrapped` where each row starts.
    shown_starts: Vec<usize>,
    /// Empty when the line shows its source as typed.
    to_disp: Vec<u32>,
    to_src: Vec<u32>,
    /// The cells of a row of a drawn table, which hold its text.
    pub cells: Vec<CellBox>,
    /// The boxes that `highlight` puts behind words, and where, from the top left of the line.
    boxes: Vec<(Bounds<Pixels>, WordBox)>,
    /// The side that the rows keep to, and the width that they have.
    side: Side,
    room: Pixels,
}

impl LaidLine {
    /// A line with no text: one empty body row.
    fn blank(style: &EditorStyle) -> LaidLine {
        LaidLine {
            wrapped: WrappedLine::default(),
            starts: vec![0],
            row_h: style.blank_height.unwrap_or(style.body_line_height()),
            pad_top: px(0.0),
            caret_h: style.caret_height(style.body_size),
            quote: false,
            is_quoted: false,
            line: None,
            is_code: false,
            indent: px(0.0),
            left: px(0.0),
            hang: px(0.0),
            task: None,
            callout: None,
            extra: px(0.0),
            len: 0,
            shown_starts: vec![0],
            to_disp: Vec::new(),
            to_src: Vec::new(),
            cells: Vec::new(),
            boxes: Vec::new(),
            side: Side::Left,
            room: px(0.0),
        }
    }

    /// Styles and wraps `text` at `width`; `first` when it is the note's first line.
    /// `show` says how the marks draw and `place` where a line of a list goes. An empty line is
    /// not shaped.
    #[allow(clippy::too_many_arguments)]
    pub fn shape(
        text: &str,
        first: bool,
        marked: Option<Range<usize>>,
        show: &Show,
        place: Place,
        width: Pixels,
        style: &EditorStyle,
        window: &Window,
    ) -> LaidLine {
        if let Show::Row(look) = show {
            return LaidLine::row(text, look, marked, show.extra(), style, window);
        }
        if let Show::MathBlock(_) | Show::CustomBlock(_) | Show::Separator = show {
            return LaidLine {
                row_h: px(0.0),
                extra: show.extra(),
                len: text.len(),
                ..LaidLine::blank(style)
            };
        }
        let m = line_marks(text, show);
        let is_code = matches!(show, Show::Code(_));
        let left = px(place.left as f32);
        if m.kind == LineKind::Blank {
            let mut blank = LaidLine::blank(style);
            if is_code {
                blank.row_h = style.code_size() * style.line_height;
                blank.caret_h = style.caret_height(style.code_size());
                (blank.is_code, blank.left) = (true, left);
                blank.indent = left + style.code.indent;
            }
            return blank;
        }
        let st = runs(text, first, &m, marked, show, place, style);
        let pad_top = if show.parses() && !place.is_title {
            space_above(text, first, &m, style)
        } else {
            px(0.0)
        };
        let parses = show.parses();
        let is_quoted = parses && matches!(lead(text), Some((_, Lead::Quote)));
        let has_box = is_quoted && style.quote_box.is_some();
        let line = head_of(text, first, &m, style).and_then(|face| face.line);
        let indent = match (st.quote || has_box, &st.task) {
            _ if is_code => style.code.indent,
            (true, _) => style.quote_indent,
            (_, Some(_)) => {
                let slot = slot_width(&st, window);
                let room = match style.task_indent {
                    None if slot >= st.size * THIN_SLOT => slot,
                    room => room.unwrap_or(st.size),
                };
                (room - slot).max(px(0.0))
            }
            _ => px(0.0),
        };
        let sides = if is_code || has_box {
            indent * 2.0
        } else {
            indent
        };
        let (shown, to_disp, to_src) = match st.shown {
            Some(s) => (s.text, s.to_disp, s.to_src),
            None => (text.to_string(), Vec::new(), Vec::new()),
        };
        let shown = SharedString::from(shown);
        let width = width - left - sides;
        let (mut wrapped, mut shown_starts) = wrap(shown.clone(), st.size, &st.runs, width, window);
        let mark = lead(text).filter(|(_, k)| parses && *k != Lead::Quote && !place.is_title);
        let hang = mark.map_or(px(0.0), |(mark, _)| {
            let end = to_disp.get(mark.end).map_or(mark.end, |&d| d as usize);
            wrapped.unwrapped_layout.x_for_index(end)
        });
        if hang > px(0.0) && shown_starts.len() > 1 {
            (wrapped, shown_starts) = wrap(shown, st.size, &st.runs, width - hang, window);
        }
        let mut l = LaidLine {
            wrapped,
            starts: Vec::new(),
            row_h: st.row_h,
            pad_top,
            caret_h: style.caret_height(st.size),
            quote: st.quote,
            is_quoted,
            line: line.filter(|_| parses),
            is_code,
            indent: left + indent,
            left,
            hang,
            task: None,
            callout: st.callout,
            extra: show.extra() + if place.is_title { TITLE_ROOM } else { px(0.0) },
            len: text.len(),
            shown_starts,
            to_disp,
            to_src,
            ..LaidLine::blank(style)
        };
        l.starts = l.shown_starts.iter().map(|&d| l.source(d)).collect();
        l.place_boxes(text, st.boxes);
        l.task = st.task.map(|(r, checked)| {
            let ul = &l.wrapped.unwrapped_layout;
            let cap = (st.size * TASK_BOX).round();
            let side = style.task_side.unwrap_or(cap);
            let baseline = pad_top + (st.row_h - ul.ascent - ul.descent) / 2.0 + ul.ascent;
            TaskBox {
                bounds: Bounds::new(
                    point(
                        l.x_in_row(r.start, 0) - indent,
                        baseline - cap - (side - cap) / 2.0,
                    ),
                    size(side, side),
                ),
                checked,
                at: r.start + 3,
            }
        });
        l
    }

    /// A row of a drawn table: each cell wraps in its column.
    fn row(
        text: &str,
        look: &RowLook,
        marked: Option<Range<usize>>,
        extra: Pixels,
        style: &EditorStyle,
        window: &Window,
    ) -> LaidLine {
        let mut m = marks(text);
        let mut cells = grid::cells(text);
        if let Some((column, caret)) = look.open
            && let Some(cell) = cells.get_mut(column)
        {
            // The spaces that were typed last show too.
            cell.text.end = cell.text.end.max(caret.min(cell.zone.end));
        }
        keep_inside(&mut m, &cells);
        let mut attr = vec![Attr::default(); text.len()];
        link_attrs(text, &m, &mut attr);
        if let Some(marked) = marked {
            set(&mut attr, marked, &|a| a.marked = true);
        }
        let mut x = px(0.0);
        let mut boxes = Vec::with_capacity(cells.len());
        for (i, cell) in cells.iter().enumerate() {
            let w = px(look.widths.get(i).copied().unwrap_or_default() as f32);
            let room = (w - grid::PAD_X * 2.0).max(px(1.0));
            let is_open = look.open.is_some_and(|(column, _)| column == i);
            let words = &text[cell.text.clone()];
            let attr = &mut attr[cell.text.clone()];
            let st = cell_runs(words, attr, look.is_head, is_open, style);
            let (shown, to_disp, to_src) = match st.shown {
                Some(s) => (s.text, s.to_disp, s.to_src),
                None => (words.to_string(), Vec::new(), Vec::new()),
            };
            let (wrapped, shown_starts) = wrap(shown.into(), st.size, &st.runs, room, window);
            let mut laid = LaidLine {
                wrapped,
                row_h: st.row_h,
                len: words.len(),
                shown_starts,
                to_disp,
                to_src,
                side: look.sides.get(i).copied().unwrap_or(Side::Left),
                room,
                ..LaidLine::blank(style)
            };
            laid.starts = laid.shown_starts.iter().map(|&d| laid.source(d)).collect();
            laid.place_boxes(words, st.boxes);
            boxes.push(CellBox {
                start: cell.text.start,
                end: cell.zone.end,
                x,
                w,
                laid,
            });
            x += w;
        }
        let tallest = boxes.iter().map(|cell| cell.laid.height());
        let words = tallest.fold(style.body_line_height(), Pixels::max);
        LaidLine {
            row_h: words + grid::PAD_Y * 2.0,
            extra,
            len: text.len(),
            cells: boxes,
            ..LaidLine::blank(style)
        }
    }

    /// The source byte of byte `d` of `wrapped`.
    fn source(&self, d: usize) -> usize {
        match self.to_src.len() {
            0 => d,
            n => self.to_src[d.min(n - 1)] as usize,
        }
    }

    /// The byte of `wrapped` that shows source byte `i`.
    fn display(&self, i: usize) -> usize {
        self.to_disp.get(i.min(self.len)).map_or(i, |&d| d as usize)
    }

    /// The number of screen rows.
    pub fn rows(&self) -> usize {
        self.starts.len()
    }

    /// The bottom of the last row, and of the room for a line under it.
    fn rows_end(&self) -> Pixels {
        let below = match self.line {
            Some(_) => HEAD_LINE_ROOM,
            None => px(0.0),
        };
        self.pad_top + self.row_h * self.rows() as f32 + below
    }

    /// The top of the line under a heading.
    pub fn line_y(&self) -> Pixels {
        self.rows_end() - HEAD_LINE_ROOM / 2.0
    }

    /// The height of all rows and the space above and below them.
    pub fn height(&self) -> Pixels {
        self.rows_end() + self.extra
    }

    /// The length of the source text in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// The row of byte `i`; a byte at a wrap goes to the start of the next row.
    pub fn row_of(&self, i: usize) -> usize {
        self.starts.partition_point(|&s| s <= i).saturating_sub(1)
    }

    /// The top left of the caret before byte `i`, from the top left of the line.
    #[cfg(test)]
    pub fn position(&self, i: usize) -> Point<Pixels> {
        self.position_at(i, false)
    }

    /// As `position`, but with `upstream` a byte at a wrap is at the end of the row above.
    pub fn position_at(&self, i: usize, upstream: bool) -> Point<Pixels> {
        if let Some(cell) = self.cell_at(i) {
            return cell.words() + cell.laid.position_at(cell.inner(i), upstream);
        }
        let mut row = self.row_of(i);
        if upstream && row > 0 && self.starts[row] == i {
            row -= 1;
        }
        point(
            self.x_in_row(i, row),
            self.pad_top + self.row_h * row as f32,
        )
    }

    /// The x of byte `i` in row `row`, so the end of a row stays on that row.
    pub fn x_in_row(&self, i: usize, row: usize) -> Pixels {
        let ul = &self.wrapped.unwrapped_layout;
        self.row_x(row) + ul.x_for_index(self.display(i)) - ul.x_for_index(self.shown_starts[row])
    }

    /// Where the words of row `row` start.
    fn row_x(&self, row: usize) -> Pixels {
        if self.side == Side::Left {
            return match row {
                0 => self.indent,
                _ => self.indent + self.hang,
            };
        }
        let ul = &self.wrapped.unwrapped_layout;
        let start = self.shown_starts[row];
        let end = match self.shown_starts.get(row + 1) {
            // The space that a row wraps at is not a part of what it aligns.
            Some(&next) => start + self.wrapped.text[start..next].trim_end().len(),
            None => self.wrapped.len(),
        };
        let free = self.room - (ul.x_for_index(end) - ul.x_for_index(start));
        match self.side {
            Side::Center => self.indent + free / 2.0,
            _ => self.indent + free,
        }
    }

    /// The cell whose text holds byte `i`, or is next to it.
    fn cell_at(&self, i: usize) -> Option<&CellBox> {
        let at = self.cells.partition_point(|cell| cell.end < i);
        self.cells.get(at).or(self.cells.last())
    }

    /// The column of byte `i` in a row of a table.
    pub fn column_of(&self, i: usize) -> usize {
        let at = self.cells.partition_point(|cell| cell.end < i);
        at.min(self.cells.len().saturating_sub(1))
    }

    /// The height of the text row that holds byte `i`, and of the caret there.
    pub fn row_at(&self, i: usize) -> (Pixels, Pixels) {
        let line = self.cell_at(i).map_or(self, |cell| &cell.laid);
        (line.row_h, line.caret_h)
    }

    /// The boxes of the bytes `a` to `b`, one per row, from the top left of the line. The
    /// last one goes `past` its end.
    pub fn spans(&self, a: usize, b: usize, past: Pixels) -> Vec<Bounds<Pixels>> {
        if !self.cells.is_empty() {
            return self.cell_spans(a, b);
        }
        let mut out = Vec::new();
        for row in self.row_of(a)..=self.row_of(b) {
            let row_end = self.starts.get(row + 1).copied().unwrap_or(self.len);
            let x0 = self.x_in_row(a.max(self.starts[row]), row);
            let mut x1 = self.x_in_row(b.min(row_end), row);
            if row + 1 == self.rows() {
                x1 += past;
            }
            if x1 > x0 {
                let y = self.pad_top + self.row_h * row as f32;
                out.push(Bounds::from_corners(
                    point(x0, y),
                    point(x1, y + self.row_h),
                ));
            }
        }
        out
    }

    /// Puts each box behind its words, one per row.
    fn place_boxes(&mut self, text: &str, boxes: Vec<WordBox>) {
        let high = self.caret_h.min(self.row_h);
        for word in boxes {
            let rows = self.row_of(word.at.start)..=self.row_of(word.at.end);
            let in_row = |row: usize| {
                let start = word.at.start.max(self.starts[row]);
                let next = self.starts.get(row + 1).copied();
                let end = next.unwrap_or(self.len);
                let words = text.get(start..end.min(word.at.end)).unwrap_or_default();
                // The space where a row wraps has no box.
                let words = match next.is_some_and(|next| next <= word.at.end) {
                    true => words.trim_end(),
                    false => words,
                };
                self.spans(start, start + words.len(), px(0.0))
            };
            for span in rows.flat_map(in_row).collect::<Vec<_>>() {
                let top = span.origin.y + (self.row_h - high) / 2.0;
                let at = Bounds::new(
                    point(span.origin.x - WORD_ROOM, top),
                    size(span.size.width + WORD_ROOM * 2.0, high),
                );
                self.boxes.push((at, word.clone()));
            }
        }
    }

    #[cfg(test)]
    pub fn word_boxes(&self) -> Vec<Bounds<Pixels>> {
        self.boxes.iter().map(|(bounds, _)| *bounds).collect()
    }

    fn paint_boxes(&self, at: Point<Pixels>, window: &mut Window) {
        for (bounds, word) in &self.boxes {
            window.paint_quad(quad(
                *bounds + at,
                word.round.min(bounds.size.height / 2.0),
                word.fill.unwrap_or_default(),
                px(if word.border.is_some() { 1.0 } else { 0.0 }),
                word.border.unwrap_or_default(),
                BorderStyle::default(),
            ));
        }
    }

    /// A cell that the range holds and goes past is a whole box.
    fn cell_spans(&self, a: usize, b: usize) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        for cell in &self.cells {
            let (start, end) = (cell.start, cell.start + cell.laid.len);
            if a <= start && end <= b && (a < start || end < b) {
                out.push(Bounds::new(
                    point(cell.x, px(0.0)),
                    size(cell.w, self.row_h),
                ));
            } else if a.max(start) < b.min(end) {
                let (a, b) = (a.max(start) - start, b.min(end) - start);
                let spans = cell.laid.spans(a, b, px(0.0)).into_iter();
                out.extend(spans.map(|span| span + cell.words()));
            }
        }
        out
    }

    /// Paints the words at `at`, the top left of the line, or what is behind them.
    pub fn paint(&self, at: Point<Pixels>, is_behind: bool, window: &mut Window, cx: &mut App) {
        for cell in &self.cells {
            cell.laid.paint(at + cell.words(), is_behind, window, cx);
        }
        if is_behind {
            self.paint_boxes(at, window);
        }
        let at = at + point(px(0.0), self.pad_top);
        let line = &self.wrapped;
        let left = TextAlign::Left;
        // A glyph that fails to raster leaves a gap; the rest still paints.
        let mut draw = |x, window: &mut Window| {
            let at = at + point(x, px(0.0));
            let _ = match is_behind {
                true => line.paint_background(at, self.row_h, left, None, window, cx),
                false => line.paint(at, self.row_h, left, None, window, cx),
            };
        };
        let is_hung = self.hang > px(0.0) && self.rows() > 1;
        if self.side == Side::Left && !is_hung {
            return draw(self.indent, window);
        }
        // Each row has a place of its own, so each paints alone.
        for row in 0..self.rows() {
            let top = at + point(px(0.0), self.row_h * row as f32);
            let room = match is_hung {
                true => self.wrapped.width() + self.indent + self.hang,
                false => self.room,
            };
            let bounds = Bounds::new(top, size(room, self.row_h));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                draw(self.row_x(row), window);
            });
        }
    }

    /// The byte at a point from the top left of the line: the nearest char boundary,
    /// or with `floor` the start of the char under the point. True when the byte is the
    /// end of a row that wraps, so the caret there draws at the end of that row. A point
    /// on hidden marks or a bullet gives the byte after them.
    pub fn hit(&self, p: Point<Pixels>, floor: bool) -> (usize, bool) {
        let cell = self.cells.iter().find(|cell| p.x < cell.x + cell.w);
        if let Some(cell) = cell.or(self.cells.last()) {
            let (at, is_end) = cell.laid.hit(p - cell.words(), floor);
            return (cell.start + at, is_end);
        }
        let rows = self.rows();
        let y = p.y - self.pad_top;
        let row = if y <= px(0.0) {
            0
        } else {
            ((y / self.row_h) as usize).min(rows - 1)
        };
        let start = self.shown_starts[row];
        let last = row + 1 == rows;
        let len = self.wrapped.len();
        let end = self.shown_starts.get(row + 1).copied().unwrap_or(len);
        let ul = &self.wrapped.unwrapped_layout;
        let x = p.x - self.row_x(row) + ul.x_for_index(start);
        let mut stops: Vec<(usize, Pixels)> = ul
            .runs
            .iter()
            .flat_map(|r| r.glyphs.iter())
            .filter(|g| g.index >= start && g.index < end)
            .map(|g| (g.index, g.position.x))
            .collect();
        if last {
            stops.push((len, ul.width));
        }
        if floor {
            let at = stops
                .iter()
                .rev()
                .find(|(_, gx)| *gx <= x)
                .map_or(start, |s| s.0);
            return (self.source(at), false);
        }
        // The end of a row that wraps is a stop too; with `floor` it is not, as the
        // char there starts the next row.
        if !last && end > start {
            stops.push((end, ul.x_for_index(end)));
        }
        let at = stops
            .iter()
            .min_by(|a, b| f32::from((a.1 - x).abs()).total_cmp(&f32::from((b.1 - x).abs())))
            .map_or(start, |s| s.0);
        (self.source(at), !last && at == end)
    }
}

/// Shapes `text` in `width`, and gives the byte where each row starts.
fn wrap(
    text: SharedString,
    font_size: Pixels,
    runs: &[TextRun],
    width: Pixels,
    window: &Window,
) -> (WrappedLine, Vec<usize>) {
    // shape_text fails only on a text system error; an empty line keeps the
    // editor usable and the next frame shapes again.
    let lines =
        window
            .text_system()
            .shape_text(text, font_size, runs, Some(width.max(px(1.0))), None);
    let line = lines.ok().and_then(|v| v.into_iter().next());
    let line = line.unwrap_or_default();
    let glyph = |b: &gpui_kit::WrapBoundary| line.runs().get(b.run_ix)?.glyphs.get(b.glyph_ix);
    let breaks = line.wrap_boundaries().iter();
    let starts = breaks.filter_map(|b| Some(glyph(b)?.index));
    let starts = std::iter::once(0).chain(starts).collect();
    (line, starts)
}

/// Drops the links and citations that go over the side of a cell.
fn keep_inside(m: &mut LineMarks, cells: &[grid::Cell]) {
    let is_inside = |r: &Range<usize>| {
        let mut texts = cells.iter().map(|cell| &cell.text);
        texts.any(|text| text.start <= r.start && r.end <= text.end)
    };
    m.wiki_links.retain(|l| is_inside(&l.range));
    m.citations.retain(|c| is_inside(&c.group));
    m.urls.retain(|u| is_inside(&u.range));
}

/// Styles the words of one cell, whose links `attr` has already. Its marks show while it is
/// `is_open`.
fn cell_runs(
    words: &str,
    attr: &mut [Attr],
    is_head: bool,
    is_open: bool,
    style: &EditorStyle,
) -> Styled {
    inline_marks(words, attr);
    for (at, _) in words.match_indices('|') {
        if grid::is_escaped(words, at) {
            hidden(&mut attr[at - 1]);
        }
    }
    let boxes = give_words(words, attr, style);
    let shown = (!is_open && attr.iter().any(|a| a.hide)).then(|| shown(words, attr, None));
    let mut base = font(style.text_family.clone());
    base.weight = if is_head {
        style.strong_weight
    } else {
        style.body_weight
    };
    let attr = shown.as_ref().map_or(&*attr, |s| &s.attr);
    Styled {
        size: style.body_size,
        row_h: style.body_line_height(),
        runs: runs_of(attr, (&base, style.text), style),
        shown,
        quote: false,
        task: None,
        callout: None,
        boxes,
    }
}

/// What the words of a cell need on one line, and what the longest word needs.
pub fn cell_needs(
    words: &str,
    is_head: bool,
    style: &EditorStyle,
    window: &Window,
) -> (Pixels, Pixels) {
    let mut attr = vec![Attr::default(); words.len()];
    // A bar in front keeps a mark such as `#` from being one of a line.
    let row = format!("|{words}|");
    let mut m = marks(&row);
    let cell = 1..1 + words.len();
    keep_inside(
        &mut m,
        &[grid::Cell {
            zone: cell.clone(),
            text: cell.clone(),
        }],
    );
    let mut all = vec![Attr::default(); row.len()];
    link_attrs(&row, &m, &mut all);
    attr.copy_from_slice(&all[cell]);
    let st = cell_runs(words, &mut attr, is_head, false, style);
    let text = st.shown.map_or_else(|| words.to_string(), |s| s.text);
    let line = window
        .text_system()
        .layout_line(&text, st.size, &st.runs, None);
    let mut longest = px(0.0);
    let mut at = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let end = at + word.trim_end().len();
        longest = longest.max(line.x_for_index(end) - line.x_for_index(at));
        at += word.len();
    }
    (line.width, longest)
}

/// The text, the marked range, whether it is the note's first line and how its
/// marks show, and its place in a list.
type Key = (String, Option<Range<usize>>, bool, Show, Place);

/// Shaped lines by their text. An entry lives while a frame uses it, plus one frame.
#[derive(Default)]
pub struct LineCache {
    now: HashMap<Key, Rc<LaidLine>>,
    last: HashMap<Key, Rc<LaidLine>>,
    /// Lines shaped since the editor opened.
    pub misses: usize,
}

impl LineCache {
    /// Starts a frame; entries the last frame did not use are dropped.
    pub fn begin_frame(&mut self) {
        self.last = std::mem::take(&mut self.now);
    }

    /// Drops every entry, for a new style or width.
    pub fn clear(&mut self) {
        self.now.clear();
        self.last.clear();
    }

    /// The shaped line for `text`; `shape` runs only on a miss.
    pub fn get(
        &mut self,
        text: String,
        marked: Option<Range<usize>>,
        first: bool,
        show: Show,
        place: Place,
        shape: impl FnOnce(&str, Option<Range<usize>>) -> LaidLine,
    ) -> Rc<LaidLine> {
        let key = (text, marked, first, show, place);
        if let Some(l) = self.now.get(&key) {
            return l.clone();
        }
        let l = match self.last.remove(&key) {
            Some(l) => l,
            None => {
                self.misses += 1;
                Rc::new(shape(&key.0, key.1.clone()))
            }
        };
        self.now.insert(key, l.clone());
        l
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Look;
    use rnote_client::script::theme::{HighlightCall, WordRules};
    use serde_json::json;
    use std::sync::Arc;

    fn lay(text: &str, show: Show) -> (String, Vec<TextRun>) {
        let style = EditorStyle::sample();
        let m = line_marks(text, &show);
        let st = runs(text, false, &m, None, &show, Place::default(), &style);
        (
            st.shown.map_or_else(|| text.to_string(), |s| s.text),
            st.runs,
        )
    }

    /// The style with a rule for each of `rules`: a text or, with a `/` first, a pattern.
    fn worded(rules: &[(&str, serde_json::Value)]) -> EditorStyle {
        let calls: Vec<HighlightCall> = rules
            .iter()
            .map(|(what, look)| {
                let pattern = what.strip_prefix('/').map(String::from);
                HighlightCall {
                    text: pattern.is_none().then(|| what.to_string()),
                    pattern,
                    look: look.clone(),
                    ..HighlightCall::default()
                }
            })
            .collect();
        let (words, problems) = WordRules::read(&calls);
        assert_eq!(problems, [""; 0]);
        EditorStyle::sample().with_words(&Arc::new(words), Look::default().skin())
    }

    /// The words of `text` that have a color of a rule, and those with a box behind them.
    fn worn(text: &str, show: &Show, style: &EditorStyle) -> (Vec<String>, Vec<String>) {
        let m = line_marks(text, show);
        let st = runs(text, false, &m, None, show, Place::default(), style);
        let colors: Vec<Hsla> = style.words.looks.iter().filter_map(|l| l.color).collect();
        let shown = st.shown.map_or_else(|| text.to_string(), |s| s.text);
        let (mut at, mut words) = (0, Vec::new());
        for run in &st.runs {
            if colors.contains(&run.color) {
                words.push(shown[at..at + run.len].to_string());
            }
            at += run.len;
        }
        let boxes = st.boxes.iter().map(|b| text[b.at.clone()].to_string());
        (words, boxes.collect())
    }

    #[test]
    fn a_rule_looks_the_same_on_and_off_the_caret_line() {
        let look = json!({ "color": "#ff0000", "fill": "#00ff00" });
        let rules = ["TODO", "#later", "tip"].map(|what| (what, look.clone()));
        let style = worded(&rules);
        for (text, count) in [
            ("a TODO b", 1),
            ("# TODO", 1),
            ("- [ ] TODO #later", 2),
            ("> TODO", 1),
            ("> [!note] TODO", 1),
            ("> [!tip] x", 0),
            ("- [x] TODO", 0),
            ("**TODO**: x", 1),
            ("==TODO== x", 1),
            ("[[a|TODO]]", 1),
            ("[[TODO|a]]", 0),
            ("[TODO](https://a.b/TODO)", 1),
            ("https://a.b/TODO", 0),
            ("`TODO` and $TODO$", 0),
            ("[@TODO] x", 0),
            ("![a](https://a.b/TODO.png)", 0),
            ("[a](notes/TODO.md) TODO", 1),
            ("[a](dir(1)/TODO.md) TODO", 1),
            ("[a](notes\\)/TODO.md) TODO", 1),
            ("[b] `](` TODO) TODO", 2),
            ("see a](the TODO) TODO", 2),
            ("a\u{e9}TODO TODO", 1),
        ] {
            for show in [Show::Preview, Show::Marks] {
                let (words, boxes) = worn(text, &show, &style);
                assert_eq!(words.len(), count, "{text} {show:?}: {words:?}");
                assert_eq!(boxes.len(), count, "{text} {show:?}: {boxes:?}");
            }
        }
        for show in [Show::Verbatim, Show::Code(None), Show::Math { raw: true }] {
            assert_eq!(worn("TODO", &show, &style), (vec![], vec![]), "{show:?}");
        }
    }

    #[test]
    fn a_match_over_marks_and_code_leaves_them_alone() {
        let look = json!({ "color": "#ff0000", "fill": "#00ff00" });
        let cases = [
            ("/^\\s*TODO", "- TODO a", vec!["TODO"], vec!["TODO"]),
            ("/^\\s*TODO", "# TODO a", vec!["TODO"], vec!["TODO"]),
            ("/^\\s*TODO", "> TODO a", vec!["TODO"], vec!["TODO"]),
            (
                "/TODO.*",
                "TODO a `b` c",
                vec!["TODO a ", " c"],
                vec!["TODO a", "c"],
            ),
            ("/ {2}", "- [x] a b", vec![], vec![]),
            ("/ {2}$", "a  ", vec!["  "], vec!["  "]),
        ];
        for (what, text, words, boxes) in cases {
            let style = worded(&[(what, look.clone())]);
            for show in [Show::Preview, Show::Marks] {
                let (some, behind) = worn(text, &show, &style);
                assert_eq!(some, words, "{text} {show:?}");
                assert_eq!(behind, boxes, "{text} {show:?}");
            }
        }
    }

    #[test]
    fn a_rule_never_cuts_a_letter() {
        let style = worded(&[("/ {2}$", json!({ "color": "#ff0000" }))]);
        let text = "x `\u{e9}`";
        for show in [Show::Preview, Show::Marks] {
            let m = line_marks(text, &show);
            let st = runs(text, false, &m, None, &show, Place::default(), &style);
            let shown = st.shown.map_or_else(|| text.to_string(), |s| s.text);
            let mut at = 0;
            for run in &st.runs {
                at += run.len;
                assert!(shown.is_char_boundary(at), "{show:?} at {at}");
            }
        }
    }

    #[test]
    fn a_later_box_goes_on_top() {
        let style = worded(&[
            ("TODO", json!({ "fill": "#ff0000", "round": 7 })),
            ("/TODO a", json!({ "fill": "#0000ff" })),
            ("TODO", json!({ "fill": "#00ff00" })),
        ]);
        let m = line_marks("TODO a", &Show::Preview);
        let st = runs(
            "TODO a",
            false,
            &m,
            None,
            &Show::Preview,
            Place::default(),
            &style,
        );
        let boxes: Vec<_> = st.boxes.iter().map(|b| (b.at.clone(), b.fill)).collect();
        let looks = &style.words.looks;
        assert_eq!(boxes, [(0..6, looks[1].fill), (0..4, looks[2].fill)]);
        assert_eq!(st.boxes[1].round, px(7.0));
    }

    #[test]
    fn a_later_rule_wins_name_by_name() {
        let style = worded(&[
            (
                "TODO",
                json!({ "color": "#ff0000", "fill": "#00ff00", "bold": true }),
            ),
            (
                "/TODO|x",
                json!({ "color": "#0000ff", "border": "#ff00ff", "italic": true }),
            ),
        ]);
        let text = "a TODO";
        let m = line_marks(text, &Show::Preview);
        let st = runs(
            text,
            false,
            &m,
            None,
            &Show::Preview,
            Place::default(),
            &style,
        );
        let run = &st.runs[1];
        assert_eq!(Some(run.color), style.words.looks[1].color);
        assert_eq!(run.font.weight, style.strong_weight);
        assert_eq!(run.font.style, FontStyle::Italic);
        assert_eq!(st.boxes.len(), 1);
        assert_eq!(st.boxes[0].fill, style.words.looks[0].fill);
        assert_eq!(st.boxes[0].border, style.words.looks[1].border);
    }

    #[test]
    fn a_rule_can_take_bold_away() {
        let style = worded(&[("TODO", json!({ "color": "#ff0000", "bold": false }))]);
        let m = line_marks("**TODO a**", &Show::Preview);
        let st = runs(
            "**TODO a**",
            false,
            &m,
            None,
            &Show::Preview,
            Place::default(),
            &style,
        );
        assert_eq!(st.runs[0].font.weight, FontWeight::NORMAL);
        assert_eq!(st.runs[1].font.weight, style.strong_weight);
    }

    #[test]
    fn a_cell_of_a_table_has_the_rules_too() {
        let style = worded(&[("TODO", json!({ "fill": "#ff0000", "color": "#00ff00" }))]);
        for is_open in [true, false] {
            let words = "a **TODO** b";
            let mut attr = vec![Attr::default(); words.len()];
            let st = cell_runs(words, &mut attr, false, is_open, &style);
            assert_eq!(st.boxes.len(), 1);
            assert_eq!(&words[st.boxes[0].at.clone()], "TODO");
        }
    }

    fn run_at(runs: &[TextRun], byte: usize) -> &TextRun {
        let mut end = 0;
        for r in runs {
            end += r.len;
            if byte < end {
                return r;
            }
        }
        panic!("byte {byte} is past the runs");
    }

    fn of<'a>(shown: &str, runs: &'a [TextRun], needle: &str) -> &'a TextRun {
        let at = shown.find(needle).expect("needle in shown text");
        let (a, b) = (run_at(runs, at), run_at(runs, at + needle.len() - 1));
        assert_eq!(a.len, b.len, "{needle:?} is one run");
        a
    }

    #[test]
    fn strikethrough_hides_marks_and_strikes_the_inner_text() {
        let s = EditorStyle::sample();
        let (shown, runs) = lay("a ~~gone~~ b", Show::Preview);
        assert_eq!(shown, "a gone b");
        assert!(of(&shown, &runs, "gone").strikethrough.is_some());
        assert!(of(&shown, &runs, "a ").strikethrough.is_none());

        let (shown, runs) = lay("a ~~gone~~ b", Show::Marks);
        assert_eq!(shown, "a ~~gone~~ b");
        assert_eq!(run_at(&runs, 2).color, s.muted);
        assert!(run_at(&runs, 2).strikethrough.is_none());
        assert!(run_at(&runs, 4).strikethrough.is_some());
    }

    #[test]
    fn highlight_hides_marks_and_tints_the_inner_text() {
        let s = EditorStyle::sample();
        let (shown, runs) = lay("a ==key== b", Show::Preview);
        assert_eq!(shown, "a key b");
        assert_eq!(of(&shown, &runs, "key").background_color, Some(s.highlight));
        assert_eq!(of(&shown, &runs, "a ").background_color, None);

        let (shown, runs) = lay("a ==key== b", Show::Marks);
        assert_eq!(shown, "a ==key== b");
        assert_eq!(run_at(&runs, 2).background_color, None);
        assert_eq!(run_at(&runs, 2).color, s.muted);
        assert_eq!(run_at(&runs, 4).background_color, Some(s.highlight));
    }

    #[test]
    fn a_lone_pair_mark_stays_as_typed() {
        let (shown, _) = lay("a == b and ~~ c", Show::Preview);
        assert_eq!(shown, "a == b and ~~ c");
    }

    #[test]
    fn each_heading_has_the_heading_font() {
        let s = EditorStyle {
            heads: EditorStyle::sample().heads.map(|head| Face {
                family: "Georgia".into(),
                ..head
            }),
            ..EditorStyle::sample()
        };
        for level in 1..=6 {
            let text = format!("{} Plan", "#".repeat(level));
            let m = line_marks(&text, &Show::Preview);
            let styled = runs(&text, false, &m, None, &Show::Preview, Place::default(), &s);
            assert_eq!(styled.runs[0].font.family, "Georgia", "H{level}");
        }
    }

    #[test]
    fn inline_code_uses_the_mono_family_and_hides_its_ticks() {
        let s = EditorStyle::sample();
        let (shown, runs) = lay("run `go test` now", Show::Preview);
        assert_eq!(shown, "run go test now");
        assert_eq!(of(&shown, &runs, "go test").font.family, s.mono_family);
        assert_eq!(of(&shown, &runs, "run ").font.family, s.text_family);

        let (shown, runs) = lay("run `go test` now", Show::Marks);
        assert_eq!(run_at(&runs, 4).color, s.muted);
        assert_eq!(run_at(&runs, 4).font.family, s.text_family);
        assert_eq!(run_at(&runs, 5).font.family, s.mono_family);
        assert_eq!(shown, "run `go test` now");
    }

    #[test]
    fn markdown_link_parses_label_and_url() {
        let text = "see [docs](https://example.com/a_(b)) ok";
        let m = marks(text);
        assert_eq!(m.urls.len(), 1);
        let u = &m.urls[0];
        assert_eq!(&text[u.range.clone()], "[docs](https://example.com/a_(b))");
        assert_eq!(&text[u.label.clone()], "docs");
        assert_eq!(u.url, "https://example.com/a_(b)");
    }

    #[test]
    fn markdown_link_shows_only_the_underlined_label_off_the_caret_line() {
        let s = EditorStyle::sample();
        let text = "see [docs](https://example.com) ok";
        let (shown, runs) = lay(text, Show::Preview);
        assert_eq!(shown, "see docs ok");
        let label = of(&shown, &runs, "docs");
        assert_eq!(label.underline.and_then(|u| u.color), Some(s.link));
        assert_eq!(label.color, s.text);

        let (shown, runs) = lay(text, Show::Marks);
        assert_eq!(shown, text);
        assert_eq!(run_at(&runs, 4).color, s.muted);
        assert!(run_at(&runs, 4).underline.is_none());
        assert_eq!(run_at(&runs, 5).color, s.text);
        assert!(run_at(&runs, 5).underline.is_some());
        let url = of(&shown, &runs, "](https://example.com)");
        assert_eq!(url.color, s.muted);
        assert!(url.underline.is_none());
    }

    #[test]
    fn emphasis_does_not_reach_into_a_link_url() {
        let (shown, _) = lay("[a](https://x.com/a_b_c)", Show::Preview);
        assert_eq!(shown, "a");
    }

    #[test]
    fn images_wiki_links_and_code_are_not_markdown_links() {
        assert!(marks("![alt](https://example.com/a.png)").urls.is_empty());
        let m = marks("[[Note]](https://example.com)");
        assert_eq!(m.wiki_links.len(), 1);
        assert!(
            m.urls
                .iter()
                .all(|u| u.label == u.range && u.range.start >= 8)
        );
        assert!(marks("`[a](https://example.com)`").urls.is_empty());
        assert!(marks("[a] (x)").urls.is_empty());
        assert!(marks("[](x)").urls.is_empty());
        assert!(marks("[a]()").urls.is_empty());
    }

    #[test]
    fn bare_urls_are_underlined_and_never_hidden() {
        let s = EditorStyle::sample();
        let text = "go https://example.com/a, then (http://b.org/x_(y)).";
        let m = marks(text);
        let urls: Vec<&str> = m.urls.iter().map(|u| u.url.as_str()).collect();
        assert_eq!(urls, ["https://example.com/a", "http://b.org/x_(y)"]);
        for u in &m.urls {
            assert_eq!(u.label, u.range);
        }
        let (shown, runs) = lay(text, Show::Preview);
        assert_eq!(shown, text);
        let first = of(&shown, &runs, "https://example.com/a");
        assert_eq!(first.underline.and_then(|u| u.color), Some(s.link));
        assert_eq!(first.color, s.text);
    }

    #[test]
    fn bare_urls_skip_code_images_and_markdown_links() {
        assert!(marks("`https://example.com`").urls.is_empty());
        assert!(marks("![a](https://example.com/a.png)").urls.is_empty());
        assert_eq!(marks("[a](https://example.com)").urls.len(), 1);
        assert!(marks("nothttps://example.com").urls.is_empty());
        assert!(marks("see https:// alone").urls.is_empty());
    }

    #[test]
    fn ordered_list_prefix_is_muted_and_stays_visible() {
        let s = EditorStyle::sample();
        for (text, mark) in [("1. item", 3), ("  12. item", 6)] {
            for show in [Show::Preview, Show::Marks] {
                let (shown, runs) = lay(text, show.clone());
                assert_eq!(shown, text);
                assert_eq!(
                    run_at(&runs, text.len() - 5).color,
                    s.muted,
                    "{text:?} {show:?}"
                );
                assert_eq!(run_at(&runs, mark).color, s.text, "{text:?} {show:?}");
            }
        }
        let (_, runs) = lay("1.item", Show::Preview);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].color, s.text);
    }

    #[test]
    fn link_at_byte_finds_wiki_markdown_and_bare_links() {
        let text = "[[Note]] [a](https://a.com) https://b.com end";
        let m = marks(text);
        let at = |needle: &str| text.find(needle).expect("needle in text");
        assert_eq!(
            link_at_byte(text, &m, at("Note")),
            Some(LinkTarget::Wiki("Note".into()))
        );
        assert_eq!(
            link_at_byte(text, &m, at("a]")),
            Some(LinkTarget::External("https://a.com".into()))
        );
        assert_eq!(
            link_at_byte(text, &m, at("https://a.com)")),
            Some(LinkTarget::External("https://a.com".into()))
        );
        assert_eq!(
            link_at_byte(text, &m, at("b.com")),
            Some(LinkTarget::External("https://b.com".into()))
        );
        assert_eq!(link_at_byte(text, &m, at("end")), None);
        assert_eq!(link_at_byte(text, &m, text.len() + 3), None);
    }

    #[test]
    fn link_at_byte_keeps_the_subpath_and_drops_the_alias() {
        let text = "[[Note#Head|Al]] [[Note#^id]] [[#Local]] [[^blk]]";
        let m = marks(text);
        let at = |needle: &str| text.find(needle).expect("needle in text");
        let wiki = |s: &str| Some(LinkTarget::Wiki(s.into()));
        assert_eq!(link_at_byte(text, &m, at("Note#H")), wiki("Note#Head"));
        assert_eq!(link_at_byte(text, &m, at("Note#^")), wiki("Note#^id"));
        assert_eq!(link_at_byte(text, &m, at("#Local")), wiki("#Local"));
        assert_eq!(link_at_byte(text, &m, at("^blk")), wiki("^blk"));
    }

    #[test]
    fn live_preview_hides_the_at_of_a_citation_and_keeps_its_brackets() {
        let s = EditorStyle::sample();
        let text = "As [see @smith2024, p. 3; -@{a--b}] says.";
        let m = marks(text);
        let shown = runs(text, false, &m, None, &Show::Preview, Place::default(), &s);
        assert_eq!(
            shown.shown.expect("marks hide").text,
            "As [see smith2024, p. 3; -a--b] says."
        );
        let linked: usize = shown
            .runs
            .iter()
            .filter(|r| r.underline.and_then(|u| u.color) == Some(s.link))
            .map(|r| r.len)
            .sum();
        assert_eq!(linked, "see smith2024, p. 3".len() + "-a--b".len());
        let muted: usize = shown
            .runs
            .iter()
            .filter(|r| r.color == s.muted)
            .map(|r| r.len)
            .sum();
        assert_eq!(
            muted,
            "[; ]".len(),
            "only the brackets and what splits the keys"
        );
        let raw = runs(text, false, &m, None, &Show::Marks, Place::default(), &s);
        assert!(raw.shown.is_none(), "the caret line shows the source");
    }

    #[test]
    fn an_emphasis_mark_inside_a_key_stays_part_of_the_key() {
        let s = EditorStyle::sample();
        let text = "[@_a_] *b*";
        let shown = runs(
            text,
            false,
            &marks(text),
            None,
            &Show::Preview,
            Place::default(),
            &s,
        );
        assert_eq!(shown.shown.expect("marks hide").text, "[_a_] b");
    }

    #[test]
    fn link_at_byte_finds_the_citation_under_it() {
        let text = "[@a, p. 1; @b] [[c]]";
        let m = marks(text);
        let at = |needle: &str| text.find(needle).expect("needle in text");
        let cite = |k: &str| Some(LinkTarget::Cite(k.into()));
        assert_eq!(link_at_byte(text, &m, at("a,")), cite("a"));
        assert_eq!(link_at_byte(text, &m, at("p. 1")), cite("a"));
        assert_eq!(link_at_byte(text, &m, at("b]")), cite("b"));
        assert_eq!(
            link_at_byte(text, &m, at("c]")),
            Some(LinkTarget::Wiki("c".into()))
        );
        assert_eq!(link_at_byte(text, &m, at(" [[")), None);
    }
}
