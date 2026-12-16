//! One source line, styled and wrapped, and the cache of those lines.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    Bounds, Font, FontStyle, Pixels, Point, SharedString, TextRun, UnderlineStyle, Window,
    WrappedLine, font, point, px, size,
};
use rnote_core::Link;
use rnote_editor::Buffer;

use super::style::EditorStyle;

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
    let wiki_links = note
        .links
        .into_iter()
        .filter(|l| {
            l.range.end <= text.len()
                && text
                    .get(l.range.clone())
                    .is_some_and(|s| s.starts_with("[[") || s.starts_with("![["))
        })
        .collect();
    LineMarks {
        kind: level.map_or(LineKind::Body, LineKind::Heading),
        heading_marks,
        wiki_links,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Attr {
    muted: bool,
    /// A mark that hides off the caret line.
    hide: bool,
    strong: bool,
    em: bool,
    link: bool,
    /// Code spans and links: emphasis does not reach in.
    shut: bool,
    marked: bool,
    /// The text of a done task: muted in color only.
    done: bool,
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
        _ => px(0.0),
    }
}

/// The width of the bar left of a quote line that hides its `>`.
pub const QUOTE_BAR: Pixels = px(2.0);
/// The indent of the text of that line.
pub const QUOTE_INDENT: Pixels = px(12.0);

/// A mark at the start of a line, after the indent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lead {
    /// `- `, `* ` or `+ `: drawn as a bullet.
    Bullet,
    /// `- [ ] ` or `- [x] `: drawn as a box.
    Task,
    /// `>` and a space after it, if any: hidden, with a bar left of the text.
    Quote,
}

impl Lead {
    /// The text that stands for the mark when the line hides its marks.
    fn sign(self) -> Option<&'static str> {
        match self {
            Lead::Bullet => Some(BULLET),
            Lead::Task => Some(TASK_SLOT),
            Lead::Quote => None,
        }
    }
}

const BULLET: &str = "\u{2022} ";
/// An em space, the slot the task box is drawn in: a box of the cap height (about 0.7 em)
/// leaves about one space after it.
const TASK_SLOT: &str = "\u{2003}";
/// The task box side as a part of the text size: about the cap height.
const TASK_BOX: f32 = 0.7;

fn lead(text: &str) -> Option<(Range<usize>, Lead)> {
    let b = text.as_bytes();
    let at = b.iter().take_while(|c| matches!(c, b' ' | b'\t')).count();
    let rest = &b[at..];
    if rest.first() == Some(&b'>') {
        let n = if rest.get(1) == Some(&b' ') { 2 } else { 1 };
        return Some((at..at + n, Lead::Quote));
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
    text: String,
    attr: Vec<Attr>,
    /// For each source byte and the end, its display byte.
    to_disp: Vec<u32>,
    /// For each display byte and the end, its source byte. Where marks hide, that is the
    /// byte after them; in a sign, the byte after its mark.
    to_src: Vec<u32>,
}

/// The text shown when the marks hide; `sign` replaces the mark over its range.
fn shown(text: &str, attr: &[Attr], sign: Option<(Range<usize>, &str)>) -> Shown {
    let mut out = Shown {
        text: String::with_capacity(text.len()),
        attr: Vec::with_capacity(text.len()),
        to_disp: vec![0; text.len() + 1],
        to_src: Vec::with_capacity(text.len() + 1),
    };
    let mut chars = text.char_indices().peekable();
    while let Some(&(i, c)) = chars.peek() {
        let d = out.text.len() as u32;
        if let Some((r, s)) = sign.as_ref().filter(|(r, _)| r.start == i) {
            out.text.push_str(s);
            let a = Attr {
                muted: true,
                ..Attr::default()
            };
            out.attr.extend(std::iter::repeat_n(a, s.len()));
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
}

/// How a line treats its Markdown marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Show {
    /// The marks hide, and a list or quote mark turns into a sign.
    Preview,
    /// The marks show, muted: the line holds the caret, a selection or IME text.
    Marks,
    /// The line is in a code fence or the front matter: no mark is styled.
    Verbatim,
}

/// The marks of a line drawn as `show` gives: a verbatim line is not parsed.
pub fn line_marks(text: &str, show: Show) -> LineMarks {
    match show {
        Show::Verbatim => plain(text),
        Show::Preview | Show::Marks => marks(text),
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
    }
}

/// The line ranges of the code fences, with their fence lines, and of the front matter.
/// A fence runs to the end when it does not close; a front matter that does not close
/// is not one.
pub fn verbatim_lines(buf: &Buffer) -> Vec<Range<usize>> {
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
    let mut open: Option<(usize, char, usize)> = None;
    for ix in lines {
        let Some((c, n, bare)) = fence_of(chars(ix)) else {
            continue;
        };
        match open {
            None => open = Some((ix, c, n)),
            Some((start, oc, on)) if c == oc && n >= on && bare => {
                out.push(start..ix + 1);
                open = None;
            }
            Some(_) => {}
        }
    }
    if let Some((start, ..)) = open {
        out.push(start..usize::MAX);
    }
    out
}

/// Calls `f` with each line whose first char after up to 3 spaces or tabs is `c`, in order,
/// until `f` gives false. It finds `c` and the line ends with `str::find` per rope chunk and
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
            while k > 0 && p - k < 4 && matches!(b[k - 1], b' ' | b'\t') {
                k -= 1;
            }
            let led = p - k <= 3
                && match k {
                    0 => {
                        let mut j = at;
                        while j > 0 && at - j + p < 4 && matches!(rope.byte(j - 1), b' ' | b'\t') {
                            j -= 1;
                        }
                        at - j + p <= 3 && (j == 0 || rope.byte(j - 1) == b'\n')
                    }
                    _ => b[k - 1] == b'\n',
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

/// The fence char, its run length and whether only spaces follow, for a fence line:
/// up to 3 spaces or tabs, then 3 or more backticks or tildes. After backticks, the info
/// string holds no backtick, so a one-line code span is no fence.
fn fence_of(
    mut chars: std::iter::Peekable<impl Iterator<Item = char>>,
) -> Option<(char, usize, bool)> {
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
    (lead <= 3 && n >= 3 && !(c == '`' && tick)).then_some((c, n, bare))
}

/// Styles one line. In `Show::Preview` its marks hide and a list or quote mark turns
/// into a sign; the runs then cover the text that `shown` gives.
pub fn runs(
    text: &str,
    first: bool,
    m: &LineMarks,
    marked: Option<Range<usize>>,
    show: Show,
    style: &EditorStyle,
) -> Styled {
    let reveal = show != Show::Preview;
    let (size, row_h, mut base) = match m.kind {
        LineKind::Heading(1) if is_title(text, first, m, style) => {
            let mut f = font(style.display_family.clone());
            f.weight = style.heading_weight;
            let size = style.title_size;
            (size, size * style.title_line_height, f)
        }
        LineKind::Heading(l @ 1..=3) => {
            let i = usize::from(l - 1);
            let family = if l <= 2 {
                &style.display_family
            } else {
                &style.text_family
            };
            let mut f = font(family.clone());
            f.weight = style.heading_weight;
            let size = style.heading_sizes[i];
            (size, size * style.heading_line_heights[i], f)
        }
        LineKind::Heading(_) => {
            let mut f = font(style.text_family.clone());
            f.weight = style.heading_weight;
            (style.body_size, style.body_line_height(), f)
        }
        LineKind::Blank | LineKind::Body => {
            let mut f = font(style.text_family.clone());
            f.weight = style.body_weight;
            (style.body_size, style.body_line_height(), f)
        }
    };
    base.style = FontStyle::Normal;

    let mut attr = vec![Attr::default(); text.len()];
    let set = |attr: &mut [Attr], r: Range<usize>, f: &dyn Fn(&mut Attr)| {
        let n = attr.len();
        for a in &mut attr[r.start.min(n)..r.end.min(n)] {
            f(a);
        }
    };
    let hidden = |a: &mut Attr| {
        a.muted = true;
        a.hide = true;
    };
    set(&mut attr, 0..m.heading_marks, &hidden);
    for l in &m.wiki_links {
        let r = l.range.clone();
        let open = r.start + if l.embed { 3 } else { 2 };
        set(&mut attr, r.clone(), &|a| a.shut = true);
        set(&mut attr, r.start..open, &hidden);
        set(&mut attr, r.end.saturating_sub(2)..r.end, &hidden);
        let inner = open..r.end.saturating_sub(2);
        set(&mut attr, inner.clone(), &|a| a.link = true);
        if let Some(bar) = text.get(inner.clone()).and_then(|s| s.find('|')) {
            let at = inner.start + bar;
            set(&mut attr, at..at + 1, &|a| {
                a.muted = true;
                a.link = false;
            });
            set(&mut attr, open..at + 1, &|a| a.hide = true);
        }
    }
    let rule = show != Show::Verbatim && m.kind == LineKind::Body && is_break(text);
    if rule {
        set(&mut attr, 0..text.len(), &|a| a.muted = true);
    }
    // On the caret line a task mark shows muted; a bullet or quote mark shows as typed.
    let lead = (!rule && show != Show::Verbatim && m.kind == LineKind::Body)
        .then(|| lead(text))
        .flatten()
        .filter(|(_, k)| !reveal || *k == Lead::Task);
    if let Some((r, k)) = &lead {
        let quote = !reveal && *k == Lead::Quote;
        set(&mut attr, r.clone(), &|a| {
            a.muted = true;
            a.shut = true;
            a.hide = quote;
        });
    }
    if show != Show::Verbatim && !rule {
        inline_marks(text, &mut attr);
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

    let sign = lead
        .as_ref()
        .filter(|_| !reveal)
        .and_then(|(r, k)| k.sign().map(|s| (r.clone(), s)));
    let shown = (!reveal && (sign.is_some() || attr.iter().any(|a| a.hide)))
        .then(|| shown(text, &attr, sign));
    let runs = runs_of(shown.as_ref().map_or(&attr, |s| &s.attr), &base, style);
    Styled {
        size,
        row_h,
        runs,
        shown,
        quote: !reveal && matches!(lead, Some((_, Lead::Quote))),
        task,
    }
}

fn runs_of(attr: &[Attr], base: &Font, style: &EditorStyle) -> Vec<TextRun> {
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

fn run(len: usize, a: Attr, base: &Font, style: &EditorStyle) -> TextRun {
    let mut f = base.clone();
    if a.strong && !a.muted && style.strong_weight.0 > base.weight.0 {
        f.weight = style.strong_weight;
    }
    if a.em && !a.muted {
        f.style = FontStyle::Italic;
    }
    let underline = if a.marked {
        Some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(style.ink),
            wavy: false,
        })
    } else if a.link {
        Some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(style.link_line),
            wavy: false,
        })
    } else {
        None
    };
    TextRun {
        len,
        font: f,
        color: if a.muted || a.done {
            style.muted
        } else {
            style.ink
        },
        background_color: None,
        underline,
        strikethrough: None,
    }
}

/// True when the line is only a thematic break: up to 3 spaces, then 3 or more of one of
/// `*`, `-` and `_`, with spaces or tabs between.
fn is_break(text: &str) -> bool {
    let t = text.trim_start_matches(' ');
    let Some(c) = t.chars().next().filter(|c| matches!(c, '*' | '-' | '_')) else {
        return false;
    };
    let only = t.chars().all(|x| x == c || x == ' ' || x == '\t');
    text.len() - t.len() <= 3 && only && t.matches(c).count() >= 3
}

/// Marks code spans, `**strong**`, `__strong__`, `*em*` and `_em_`. The note parser gives
/// no inline ranges, so this pairs the marks itself, with the flanking rule: an opener has
/// no space after it and a closer has no space before it. A `_` mark also has no letter or
/// digit on its outer side, so `snake_case` stays as typed.
fn inline_marks(text: &str, attr: &mut [Attr]) {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'`' || attr[i].shut {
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
                for (x, a) in attr.iter_mut().enumerate().take(j + n).skip(i) {
                    let mark = x < i + n || x >= j;
                    a.shut = true;
                    a.muted |= mark;
                    a.hide |= mark;
                }
                i = j + n;
            }
            None => i += n,
        }
    }
    pair(text, attr, "**", |a| a.strong = true);
    pair(text, attr, "__", |a| a.strong = true);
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
    /// A task mark drawn as a box.
    pub task: Option<TaskBox>,
    len: usize,
    /// The byte of `wrapped` where each row starts.
    shown_starts: Vec<usize>,
    /// Empty when the line shows its source as typed.
    to_disp: Vec<u32>,
    to_src: Vec<u32>,
}

impl LaidLine {
    /// Styles and wraps `text` at `width`; `first` when it is the note's first line.
    /// `show` says how the marks draw. An empty line is not shaped.
    pub fn shape(
        text: &str,
        first: bool,
        marked: Option<Range<usize>>,
        show: Show,
        width: Pixels,
        style: &EditorStyle,
        window: &Window,
    ) -> LaidLine {
        let m = line_marks(text, show);
        if m.kind == LineKind::Blank {
            return LaidLine {
                wrapped: WrappedLine::default(),
                starts: vec![0],
                row_h: style.body_line_height(),
                pad_top: px(0.0),
                caret_h: style.caret_height(style.body_size),
                quote: false,
                task: None,
                len: 0,
                shown_starts: vec![0],
                to_disp: Vec::new(),
                to_src: Vec::new(),
            };
        }
        let st = runs(text, first, &m, marked, show, style);
        let pad_top = space_above(text, first, &m, style);
        let indent = if st.quote { QUOTE_INDENT } else { px(0.0) };
        let (shown, to_disp, to_src) = match st.shown {
            Some(s) => (s.text, s.to_disp, s.to_src),
            None => (text.to_string(), Vec::new(), Vec::new()),
        };
        // shape_text fails only on a text system error; an empty line keeps the
        // editor usable and the next frame shapes again.
        let wrapped = window
            .text_system()
            .shape_text(
                SharedString::from(shown),
                st.size,
                &st.runs,
                Some((width - indent).max(px(1.0))),
                None,
            )
            .ok()
            .and_then(|v| v.into_iter().next())
            .unwrap_or_default();
        let mut shown_starts = vec![0];
        for b in wrapped.wrap_boundaries() {
            if let Some(g) = wrapped
                .runs()
                .get(b.run_ix)
                .and_then(|r| r.glyphs.get(b.glyph_ix))
            {
                shown_starts.push(g.index);
            }
        }
        let mut l = LaidLine {
            wrapped,
            starts: Vec::new(),
            row_h: st.row_h,
            pad_top,
            caret_h: style.caret_height(st.size),
            quote: st.quote,
            task: None,
            len: text.len(),
            shown_starts,
            to_disp,
            to_src,
        };
        l.starts = l.shown_starts.iter().map(|&d| l.source(d)).collect();
        l.task = st.task.map(|(r, checked)| {
            let ul = &l.wrapped.unwrapped_layout;
            let side = (st.size * TASK_BOX).round();
            let baseline = pad_top + (st.row_h - ul.ascent - ul.descent) / 2.0 + ul.ascent;
            TaskBox {
                bounds: Bounds::new(
                    point(l.x_in_row(r.start, 0), baseline - side),
                    size(side, side),
                ),
                checked,
                at: r.start + 3,
            }
        });
        l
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

    /// Where the text starts, right of a quote bar.
    pub fn indent(&self) -> Pixels {
        if self.quote { QUOTE_INDENT } else { px(0.0) }
    }

    /// The number of screen rows.
    pub fn rows(&self) -> usize {
        self.starts.len()
    }

    /// The height of all rows and the space above them.
    pub fn height(&self) -> Pixels {
        self.pad_top + self.row_h * self.rows() as f32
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
        self.indent() + ul.x_for_index(self.display(i)) - ul.x_for_index(self.shown_starts[row])
    }

    /// The byte at a point from the top left of the line: the nearest char boundary,
    /// or with `floor` the start of the char under the point. True when the byte is the
    /// end of a row that wraps, so the caret there draws at the end of that row. A point
    /// on hidden marks or a bullet gives the byte after them.
    pub fn hit(&self, p: Point<Pixels>, floor: bool) -> (usize, bool) {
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
        let x = p.x - self.indent() + ul.x_for_index(start);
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

/// The text, the marked range, whether it is the note's first line and how its
/// marks show.
type Key = (String, Option<Range<usize>>, bool, Show);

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
        shape: impl FnOnce(&str, Option<Range<usize>>) -> LaidLine,
    ) -> Rc<LaidLine> {
        let key = (text, marked, first, show);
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
