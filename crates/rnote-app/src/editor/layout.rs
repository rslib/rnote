//! One source line, styled and wrapped, and the cache of those lines.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    Font, FontStyle, Pixels, Point, SharedString, TextRun, UnderlineStyle, Window, WrappedLine,
    font, point, px,
};
use rnote_core::Link;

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
        return LineMarks {
            kind: LineKind::Blank,
            heading_marks: 0,
            wiki_links: Vec::new(),
        };
    }
    let note = rnote_core::parse(text);
    let level = note.headings.first().map(|h| h.level);
    let heading_marks = match level {
        Some(_) => {
            let hashes = text.len() - text.trim_start_matches('#').len();
            hashes + text[hashes..].len() - text[hashes..].trim_start_matches([' ', '\t']).len()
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
    strong: bool,
    em: bool,
    link: bool,
    /// Code spans and links: emphasis does not reach in.
    shut: bool,
    marked: bool,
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

/// The size, row height and text runs for one line.
pub fn runs(
    text: &str,
    first: bool,
    m: &LineMarks,
    marked: Option<Range<usize>>,
    style: &EditorStyle,
) -> (Pixels, Pixels, Vec<TextRun>) {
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

    let bytes = text.as_bytes();
    let mut attr = vec![Attr::default(); bytes.len()];
    let set = |attr: &mut [Attr], r: Range<usize>, f: &dyn Fn(&mut Attr)| {
        let n = attr.len();
        for a in &mut attr[r.start.min(n)..r.end.min(n)] {
            f(a);
        }
    };
    set(&mut attr, 0..m.heading_marks, &|a| a.muted = true);
    for l in &m.wiki_links {
        let r = l.range.clone();
        let open = r.start + if l.embed { 3 } else { 2 };
        set(&mut attr, r.clone(), &|a| a.shut = true);
        set(&mut attr, r.start..open, &|a| a.muted = true);
        set(&mut attr, r.end.saturating_sub(2)..r.end, &|a| {
            a.muted = true
        });
        let inner = open..r.end.saturating_sub(2);
        set(&mut attr, inner.clone(), &|a| a.link = true);
        if let Some(bar) = text.get(inner.clone()).and_then(|s| s.find('|')) {
            let at = inner.start + bar;
            set(&mut attr, at..at + 1, &|a| {
                a.muted = true;
                a.link = false;
            });
        }
    }
    inline_marks(bytes, &mut attr);
    if let Some(r) = marked {
        set(&mut attr, r, &|a| a.marked = true);
    }

    let mut out: Vec<TextRun> = Vec::new();
    let mut i = 0;
    while i < attr.len() {
        let a = attr[i];
        let mut j = i + 1;
        while j < attr.len() && attr[j] == a {
            j += 1;
        }
        out.push(run(j - i, a, &base, style));
        i = j;
    }
    (size, row_h, out)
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
        color: if a.muted { style.muted } else { style.ink },
        background_color: None,
        underline,
        strikethrough: None,
    }
}

/// Marks code spans, `**strong**` and `*em*`. The note parser gives no inline ranges,
/// so this pairs the marks itself, with the flanking rule: an opener has no space
/// after it and a closer has no space before it.
fn inline_marks(b: &[u8], attr: &mut [Attr]) {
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
                    a.shut = true;
                    a.muted |= x < i + n || x >= j;
                }
                i = j + n;
            }
            None => i += n,
        }
    }
    pair(b, attr, b"**", |a| a.strong = true);
    pair(b, attr, b"*", |a| a.em = true);
}

fn pair(b: &[u8], attr: &mut [Attr], mark: &[u8], inner: fn(&mut Attr)) {
    let n = mark.len();
    let free = |attr: &[Attr], at: usize| {
        b[at..].starts_with(mark) && attr[at..at + n].iter().all(|a| !a.shut && !a.muted)
    };
    let space = |at: usize| b.get(at).is_none_or(|c| c.is_ascii_whitespace());
    let mut i = 0;
    while i + n <= b.len() {
        if !free(attr, i) || space(i + n) {
            i += 1;
            continue;
        }
        let mut j = i + n + 1;
        let mut close = None;
        while j + n <= b.len() {
            if free(attr, j) && !space(j - 1) {
                close = Some(j);
                break;
            }
            j += 1;
        }
        let Some(j) = close else { break };
        for a in &mut attr[i..i + n] {
            a.muted = true;
        }
        for a in &mut attr[j..j + n] {
            a.muted = true;
        }
        for a in &mut attr[i + n..j] {
            inner(a);
        }
        i = j + n;
    }
}

/// One line, shaped and wrapped.
pub struct LaidLine {
    pub wrapped: WrappedLine,
    /// The byte where each row starts; the first is 0.
    pub starts: Vec<usize>,
    pub row_h: Pixels,
    /// Empty space above the first row, such as above a heading.
    pub pad_top: Pixels,
    /// The caret height: from the text size, not the row, so a blank line and a typed one match.
    pub caret_h: Pixels,
}

impl LaidLine {
    /// Styles and wraps `text` at `width`; `first` when it is the note's first line.
    /// An empty line is not shaped.
    pub fn shape(
        text: &str,
        first: bool,
        marked: Option<Range<usize>>,
        width: Pixels,
        style: &EditorStyle,
        window: &Window,
    ) -> LaidLine {
        let m = marks(text);
        if m.kind == LineKind::Blank {
            return LaidLine {
                wrapped: WrappedLine::default(),
                starts: vec![0],
                row_h: style.body_line_height(),
                pad_top: px(0.0),
                caret_h: style.caret_height(style.body_size),
            };
        }
        let (size, row_h, runs) = runs(text, first, &m, marked, style);
        let pad_top = space_above(text, first, &m, style);
        let shared = SharedString::from(text.to_string());
        // shape_text fails only on a text system error; an empty line keeps the
        // editor usable and the next frame shapes again.
        let wrapped = window
            .text_system()
            .shape_text(shared, size, &runs, Some(width), None)
            .ok()
            .and_then(|v| v.into_iter().next())
            .unwrap_or_default();
        let mut starts = vec![0];
        for b in wrapped.wrap_boundaries() {
            if let Some(g) = wrapped
                .runs()
                .get(b.run_ix)
                .and_then(|r| r.glyphs.get(b.glyph_ix))
            {
                starts.push(g.index);
            }
        }
        LaidLine {
            wrapped,
            starts,
            row_h,
            pad_top,
            caret_h: style.caret_height(size),
        }
    }

    /// The number of screen rows.
    pub fn rows(&self) -> usize {
        self.starts.len()
    }

    /// The height of all rows and the space above them.
    pub fn height(&self) -> Pixels {
        self.pad_top + self.row_h * self.rows() as f32
    }

    /// The length of the text in bytes.
    pub fn len(&self) -> usize {
        self.wrapped.len()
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
        ul.x_for_index(i) - ul.x_for_index(self.starts[row])
    }

    /// The byte at a point from the top left of the line: the nearest char boundary,
    /// or with `floor` the start of the char under the point. True when the byte is the
    /// end of a row that wraps, so the caret there draws at the end of that row.
    pub fn hit(&self, p: Point<Pixels>, floor: bool) -> (usize, bool) {
        let rows = self.rows();
        let y = p.y - self.pad_top;
        let row = if y <= px(0.0) {
            0
        } else {
            ((y / self.row_h) as usize).min(rows - 1)
        };
        let start = self.starts[row];
        let last = row + 1 == rows;
        let end = self.starts.get(row + 1).copied().unwrap_or(self.len());
        let ul = &self.wrapped.unwrapped_layout;
        let x = p.x + ul.x_for_index(start);
        let mut stops: Vec<(usize, Pixels)> = ul
            .runs
            .iter()
            .flat_map(|r| r.glyphs.iter())
            .filter(|g| g.index >= start && g.index < end)
            .map(|g| (g.index, g.position.x))
            .collect();
        if last {
            stops.push((self.len(), ul.width));
        }
        if floor {
            let at = stops
                .iter()
                .rev()
                .find(|(_, gx)| *gx <= x)
                .map_or(start, |s| s.0);
            return (at, false);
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
        (at, !last && at == end)
    }
}

/// The text, the marked range and whether it is the note's first line.
type Key = (String, Option<Range<usize>>, bool);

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
        shape: impl FnOnce(&str, Option<Range<usize>>) -> LaidLine,
    ) -> Rc<LaidLine> {
        let key = (text, marked, first);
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
