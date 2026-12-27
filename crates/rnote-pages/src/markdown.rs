//! Markdown as Typst source. All text of a note goes in as string literals, so only a
//! `typst` block of the note runs as code.

use std::collections::HashMap;
use std::fmt::Write;
use std::ops::Range;
use std::sync::Arc;

use comrak::nodes::{ListType, NodeValue, TableAlignment};
use comrak::{Arena, Node, parse_document};
use rnote_core::{fold, markdown_options};
use serde::{Deserialize, Serialize};

use crate::math::math;
use crate::wire::{File, Item, Job};

mod sheet;
pub use sheet::{Card, CardPart, Sheet, board_to_typst};

const PRELUDE: &str = include_str!("prelude.typ");
/// Notes in notes.
const MAX_EMBEDS: usize = 3;
/// What one job takes: links to notes in notes, bytes of source, and bytes of pictures. Past them,
/// a part that comes from another file does not show.
const MAX_ALL_EMBEDS: usize = 200;
const MAX_SOURCE: usize = 16 << 20;
pub const MAX_PICTURES: usize = 256 << 20;
/// The layout stops at a longer link.
const MAX_LINK: usize = 8000;
/// Blocks in blocks and styles in styles. The layout stops the job when they nest too deep.
const MAX_BLOCKS: usize = 12;
const MAX_STYLES: usize = 12;
/// A table of more rows than this one goes on over the end of a page.
const WHOLE_ROWS: usize = 12;
const WHOLE_CALLOUT: usize = 900;
/// A last heading with one of these names is the one of the list of papers.
const LIST_HEADINGS: [&str; 5] = [
    "references",
    "reference list",
    "bibliography",
    "works cited",
    "literature",
];

/// The look of the pages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// A serif font and wide margins.
    #[default]
    Book,
    /// The font of the user.
    Clean,
    /// Two columns of small text.
    Columns,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Paper {
    #[default]
    A4,
    Letter,
    Legal,
    A5,
}

impl Paper {
    fn name(self) -> &'static str {
        match self {
            Paper::A4 => "a4",
            Paper::Letter => "us-letter",
            Paper::Legal => "us-legal",
            Paper::A5 => "a5",
        }
    }

    /// Its width and height in mm.
    fn size(self) -> (f32, f32) {
        match self {
            Paper::A4 => (210.0, 297.0),
            Paper::Letter => (215.9, 279.4),
            Paper::Legal => (215.9, 355.6),
            Paper::A5 => (148.0, 210.0),
        }
    }
}

/// How a citation and the list of papers look.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Citations {
    #[default]
    Ieee,
    Acm,
    Apa,
    Chicago,
    Nature,
    /// The path of a CSL file in the vault.
    File(String),
}

impl Citations {
    /// The name that Typst has for it.
    fn name(&self) -> &'static str {
        match self {
            Citations::Ieee | Citations::File(_) => "ieee",
            Citations::Acm => "association-for-computing-machinery",
            Citations::Apa => "apa",
            Citations::Chicago => "chicago-author-date",
            Citations::Nature => "nature",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub look: Look,
    pub paper: Paper,
    pub page_numbers: bool,
    pub citations: Citations,
    /// A board has a page for each of its groups too.
    pub board_groups: bool,
    /// The fonts of [`Look::Clean`] and of boards, the first one that the computer has.
    #[serde(skip)]
    pub fonts: Vec<String>,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            look: Look::default(),
            paper: Paper::default(),
            page_numbers: true,
            citations: Citations::default(),
            board_groups: false,
            fonts: Vec::new(),
        }
    }
}

const MM: f32 = 72.0 / 25.4;
const GUTTER: f32 = 7.0;

impl Setup {
    pub fn columns(&self) -> usize {
        if self.look == Look::Columns { 2 } else { 1 }
    }

    /// The margins at the side and at the top in mm.
    fn margins(&self) -> (f32, f32) {
        match (self.look, self.paper) {
            (Look::Columns, _) | (_, Paper::A5) => (16.0, 15.0),
            _ => (25.0, 22.0),
        }
    }

    /// The families of the text, as in [`Setup::fonts`].
    pub fn families(&self) -> &[String] {
        static BOOK: std::sync::LazyLock<[String; 1]> =
            std::sync::LazyLock::new(|| ["Libertinus Serif".into()]);
        match self.look {
            Look::Clean => &self.fonts,
            _ => &*BOOK,
        }
    }

    /// The width of a column of text in pt.
    pub fn text_width(&self) -> f32 {
        let (side, _) = self.margins();
        let columns = self.columns() as f32;
        let all = self.paper.size().0 - 2.0 * side - (columns - 1.0) * GUTTER;
        all / columns * MM
    }

    fn write(&self, out: &mut String) {
        let (side, top) = self.margins();
        let tall = (self.paper.size().1 - 2.0 * top) * 0.8 * MM;
        let size = match self.look {
            Look::Book => 11.0,
            Look::Clean => 10.5,
            Look::Columns => 9.5,
        };
        let list = |names: &[String]| {
            let names: Vec<String> = names.iter().map(|name| quoted(name)).collect();
            match names.is_empty() {
                true => "none".into(),
                false => format!("({},)", names.join(", ")),
            }
        };
        let _ = writeln!(
            out,
            "#let look = (paper: \"{}\", columns: {}, side: {side}mm, top: {top}mm, size: {size}pt, \
             font: {}, board-font: {}, numbers: {}, tall: {tall}pt, wide: {}pt)",
            self.paper.name(),
            self.columns(),
            list(self.families()),
            list(&self.fonts),
            self.page_numbers,
            self.text_width(),
        );
        out.push_str(PRELUDE);
    }
}

/// What a fenced block shows on paper.
#[derive(Debug, Clone, PartialEq)]
pub enum Drawn {
    /// Its code.
    Code,
    /// Its code, since the app cannot draw it.
    Source,
    /// The bytes of a picture.
    Picture(Vec<u8>),
    Table {
        head: Vec<String>,
        rows: Vec<Vec<String>>,
        /// A muted line under it.
        foot: Option<String>,
    },
    /// Plain text.
    Text(String),
    /// Each one is an item of a list.
    Lines(Vec<String>),
    /// One muted line.
    Quiet(String),
}

/// What `![[target]]` shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Embed {
    Picture(Vec<u8>),
    /// A note or a part of one. The place says which one it is, so it is not put in itself.
    Note {
        title: String,
        place: String,
        text: String,
    },
    Board(Box<Sheet>),
    /// The text of a highlight and where it is from.
    Quote {
        text: String,
        from: String,
    },
    /// Nothing that goes on paper.
    Missing,
}

/// What a `.bib` file of the vault has for a key.
#[derive(Debug, Clone, PartialEq)]
pub enum Cited {
    /// It is not read yet.
    Loading,
    /// The key as its file writes it, and the entry in BibLaTeX.
    Found {
        key: Arc<str>,
        entry: Arc<str>,
    },
    Missing,
}

/// What the text of a note names and does not hold. `place` is the one of the [`Embed::Note`]
/// around the name, or nothing in the first note.
pub trait Parts {
    /// A fenced block with a language.
    fn fence(&mut self, place: &str, lang: &str, source: &str) -> Drawn;
    fn embed(&mut self, place: &str, target: &str) -> Embed;
    /// The picture at `path` of `![](path)`.
    fn picture(&mut self, place: &str, path: &str) -> Option<Vec<u8>>;
    fn paper(&mut self, key: &str) -> Cited;
    /// The CSL file at `path` of the vault.
    fn style(&mut self, path: &str) -> Option<Vec<u8>>;
}

/// `text` as a Typst string.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\0' => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The pages of the note `text` with the title `title`, unless its first line is one.
pub fn to_typst(title: &str, text: &str, setup: &Setup, parts: &mut dyn Parts) -> Job {
    let mut writer = Writer::start(title, setup, parts);
    writer.note(text, None, Some(title));
    writer.references();
    writer.job()
}

struct Writer<'p> {
    out: String,
    items: Vec<Item>,
    files: Vec<Vec<u8>>,
    /// The number of the picture that a place and a link name.
    found: HashMap<(String, String), usize>,
    parts: &'p mut dyn Parts,
    setup: &'p Setup,
    blocks: usize,
    styles: usize,
    footnotes: usize,
    /// Around this place. The lines of a footnote are not in the order of the pages.
    in_footnote: bool,
    /// On a board.
    in_card: bool,
    /// The height in pt that a picture of a block can take, when it is not that of a page.
    tall: Option<f32>,
    /// The number of the boards that are not in the text.
    sheets: usize,
    /// Those of them that have no place yet.
    later: Vec<Piece>,
    embeds: usize,
    last_mark: Option<usize>,
    /// The notes around this place.
    places: Vec<String>,
    failed: Vec<usize>,
    cites: Cites,
}

/// The papers of all citations and how these look.
#[derive(Default)]
struct Cites {
    /// By the key in the note, in small letters.
    papers: HashMap<String, CitedAs>,
    /// By the key of its file.
    listed: HashMap<Arc<str>, Listed>,
    /// In the order of the note.
    list: Vec<Listed>,
    style: Option<Style>,
    unknown: Vec<usize>,
    no_style: bool,
    /// The note has a heading for the list.
    has_heading: bool,
    /// The level of the heading that the list gets else.
    level: u8,
}

/// A paper of the list, as the numbers of its item and its file.
#[derive(Clone, Copy)]
struct Listed {
    item: usize,
    file: usize,
}

#[derive(Clone)]
enum CitedAs {
    Loading,
    Unknown,
    Listed { key: Arc<str>, item: usize },
}

struct Style {
    /// As Typst source.
    source: String,
    /// It names a paper by its author and year.
    by_author: bool,
    /// It writes a page with no `p.` before it.
    has_bare_pages: bool,
    /// Its citations are small raised numbers, which have no space before them.
    is_raised: bool,
}

/// One citation of a group.
struct Cite {
    prefix: String,
    key: String,
    /// `-@key`, for a text that says the author.
    year_only: bool,
    /// The page or another place in the paper.
    place: String,
}

/// Around the number of a citation group in the text that is parsed. They are no characters, so
/// the Markdown around them stays as it is.
const GROUP: char = '\u{fdd0}';
const GROUP_END: char = '\u{fdd1}';

/// One bracket of citations.
struct Group {
    source: String,
    cites: Vec<Cite>,
}

/// `text` with a number in place of each citation group, and the groups.
fn take_groups(text: &str) -> (String, Vec<Group>) {
    let mut groups: Vec<Group> = Vec::new();
    let mut out = String::new();
    let citations = match text.contains('@') {
        true => rnote_core::parse(text).citations,
        false => Vec::new(),
    };
    let mut at = 0;
    for same in citations.chunk_by(|a, b| a.group == b.group) {
        let range = same[0].group.clone();
        let source = &text[range.clone()];
        // A `|` can be the end of a cell.
        if range.start < at || source.contains('|') {
            continue;
        }
        out.push_str(&text[at..range.start]);
        let _ = write!(out, "{GROUP}{}{GROUP_END}", groups.len());
        at = range.end;
        groups.push(Group {
            source: source.into(),
            cites: same.iter().map(|cite| Cite::read(text, cite)).collect(),
        });
    }
    out.push_str(&text[at..]);
    (out, groups)
}

impl Cite {
    fn read(text: &str, cite: &rnote_core::Citation) -> Cite {
        let before = &text[cite.range.start..cite.key_range.start];
        let before = before.trim_end_matches('{').trim_end_matches('@');
        let after = &text[cite.key_range.end..cite.range.end];
        let after = after.strip_prefix('}').unwrap_or(after);
        Cite {
            prefix: words_of(before.trim_end_matches('-').trim()),
            key: cite.key.clone(),
            year_only: before.ends_with('-'),
            place: words_of(after.trim_start_matches([',', ' ']).trim_end()),
        }
    }

    /// The Typst call for a paper that is not in the list.
    fn lost(&self) -> String {
        let gap = if self.place.is_empty() { "" } else { ", " };
        let place = quoted(&format!("{gap}{}", self.place));
        format!("lost({}, {place})", quoted(&self.key))
    }
}

/// Some files only name another style, or have no list of papers.
fn is_whole_style(csl: &[u8]) -> bool {
    let has = |tag: &str| csl.windows(tag.len()).any(|w| w == tag.as_bytes());
    has("<citation") && has("<bibliography")
}

/// Markdown with no style.
fn words_of(markdown: &str) -> String {
    if !markdown.contains(['&', '\\', '*', '_', '~', '=', '$', '<', '`']) {
        return markdown.into();
    }
    // After a word nothing starts a list or a quote.
    let line = format!("a {markdown}");
    let arena = Arena::new();
    let words = plain(parse_document(&arena, &line, &markdown_options()));
    words.strip_prefix("a ").unwrap_or(markdown).into()
}

/// Source that is not in its place yet.
struct Piece {
    source: String,
    /// Its parts, with ranges that count from `at`.
    items: Range<usize>,
    at: usize,
}

struct Cell {
    piece: Piece,
    letters: usize,
}

/// The note that a node is from.
struct Doc<'a> {
    text: &'a str,
    /// Where each line starts.
    lines: Vec<usize>,
    /// The line of the first note, for all of a note in it.
    line: Option<usize>,
    /// The words of each heading and its line, from 1.
    headings: Vec<(String, usize)>,
    footnotes: HashMap<String, Node<'a>>,
    /// The number of each footnote that has a place.
    placed: std::cell::RefCell<HashMap<String, usize>>,
    groups: Vec<Group>,
}

impl Doc<'_> {
    /// The first citation group of `words`, with the text before and after it.
    fn next_group<'w>(&self, words: &'w str) -> Option<(&'w str, &Group, &'w str)> {
        words.match_indices(GROUP).find_map(|(start, _)| {
            let rest = &words[start + GROUP.len_utf8()..];
            let (number, after) = rest.split_once(GROUP_END)?;
            let group = self.groups.get(number.parse::<usize>().ok()?)?;
            Some((&words[..start], group, after))
        })
    }

    /// `text` with the Markdown of its citation groups.
    fn restore(&self, text: &mut String) {
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some((before, group, after)) = self.next_group(rest) {
            out.push_str(before);
            out.push_str(&group.source);
            rest = after;
        }
        if !out.is_empty() {
            out.push_str(rest);
            *text = out;
        }
    }

    /// The words of a node with no style.
    fn plain(&self, node: Node) -> String {
        let mut words = plain(node);
        self.restore(&mut words);
        words
    }

    /// Puts the Markdown of citations back where it is no text, such as in a formula.
    fn restore_code(&self, node: Node) {
        if self.groups.is_empty() {
            return;
        }
        match &mut node.data_mut().value {
            NodeValue::Code(code) => self.restore(&mut code.literal),
            NodeValue::CodeBlock(code) => {
                self.restore(&mut code.info);
                self.restore(&mut code.literal);
            }
            NodeValue::Math(math) => self.restore(&mut math.literal),
            NodeValue::MathBlock(math) => self.restore(&mut math.literal),
            NodeValue::HtmlBlock(html) => self.restore(&mut html.literal),
            NodeValue::HtmlInline(html) => self.restore(html),
            NodeValue::Link(link) | NodeValue::Image(link) => self.restore(&mut link.url),
            NodeValue::WikiLink(link) => self.restore(&mut link.url),
            _ => {}
        }
    }

    fn line(&self, node: Node) -> usize {
        let line = node.data().sourcepos.start.line;
        self.line.unwrap_or(line.saturating_sub(1))
    }

    /// The Markdown of a node.
    fn source(&self, node: Node) -> String {
        let at = node.data().sourcepos;
        let start = |line: usize| self.lines.get(line).copied().unwrap_or(self.text.len());
        let from = at.start.line.saturating_sub(1);
        let source = &self.text[start(from)..start(at.end.line.max(from + 1))];
        let mut source = source.trim_end_matches(['\n', '\r']).to_string();
        for n in node.descendants() {
            match &n.data().value {
                NodeValue::CommentInline(c) => {
                    source = source.replacen(&format!("%%{}%%", c.literal), "", 1);
                }
                NodeValue::MultilineComment(c) => {
                    source = source.replacen(c.literal.trim_end(), "", 1);
                }
                _ => {}
            }
        }
        source
    }
}

/// The words of a node, with a number in place of each citation group.
fn plain(node: Node) -> String {
    let mut out = String::new();
    for n in node.descendants() {
        match &n.data().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => out.push_str(&c.literal),
            NodeValue::Math(m) => out.push_str(&rnote_core::format_inline_math(&m.literal)),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

/// The px that `300` or `300x200` after the `|` of a picture asks for.
fn picture_width(text: &str) -> Option<u32> {
    let text = text.rsplit('|').next()?.trim();
    let width = text.split_once('x').map_or(text, |(w, _)| w);
    width.parse().ok().filter(|w| (1..=10_000).contains(w))
}

fn is_outside_link(url: &str) -> bool {
    let scheme = url.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    let is_known =
        scheme.is_some_and(|s| matches!(s.as_str(), "http" | "https" | "mailto" | "tel" | "doi"));
    is_known && url.len() <= MAX_LINK
}

/// The tag that this inline HTML opens or closes, such as `u` and `/u`.
fn tag(html: &str) -> Option<String> {
    let name = html.strip_prefix('<')?.strip_suffix('>')?;
    let name = name.trim_end_matches('/').split_whitespace().next()?;
    Some(name.to_ascii_lowercase())
}

/// The place of the tag that closes each open one of `nodes`.
fn tag_ends(nodes: &[Node]) -> HashMap<usize, usize> {
    let mut open: HashMap<String, Vec<usize>> = HashMap::new();
    let mut ends = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        let NodeValue::HtmlInline(html) = &node.data().value else {
            continue;
        };
        let name = tag(html).unwrap_or_default();
        if let Some(name) = name.strip_prefix('/') {
            let start = open.get_mut(name).and_then(Vec::pop);
            ends.extend(start.map(|start| (start, i)));
        } else {
            open.entry(name).or_default().push(i);
        }
    }
    ends
}

fn html_style(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "u" | "ins" => "underline",
        "sub" => "sub",
        "sup" => "super",
        "mark" => "highlight",
        "b" | "strong" => "strong",
        "i" | "em" => "emph",
        "s" | "del" => "strike",
        _ => return None,
    })
}

impl<'p> Writer<'p> {
    fn start(title: &str, setup: &'p Setup, parts: &'p mut dyn Parts) -> Self {
        let mut out = String::new();
        setup.write(&mut out);
        let _ = writeln!(out, "#set document(title: {})", quoted(title));
        Writer {
            out,
            items: Vec::new(),
            files: Vec::new(),
            found: HashMap::new(),
            parts,
            setup,
            blocks: 0,
            styles: 0,
            footnotes: 0,
            in_footnote: false,
            in_card: false,
            tall: None,
            sheets: 0,
            later: Vec::new(),
            embeds: 0,
            last_mark: None,
            places: Vec::new(),
            failed: Vec::new(),
            cites: Cites::default(),
        }
    }

    fn job(self) -> Job {
        Job {
            source: self.out,
            items: self.items,
            files: self.files,
            failed: self.failed,
            unknown_papers: self.cites.unknown,
            no_style: self.cites.no_style,
        }
    }
}

impl Writer<'_> {
    fn note(&mut self, text: &str, line: Option<usize>, title: Option<&str>) {
        let arena = Arena::new();
        let (marked, groups) = take_groups(text);
        let root = parse_document(&arena, &marked, &markdown_options());
        let mut doc = Doc {
            text,
            lines: std::iter::once(0)
                .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
            line,
            headings: Vec::new(),
            footnotes: HashMap::new(),
            placed: Default::default(),
            groups,
        };
        for node in root.descendants() {
            doc.restore_code(node);
            match &node.data().value {
                NodeValue::Heading(_) => {
                    let name = fold(doc.plain(node).trim()).into_owned();
                    doc.headings.push((name, node.data().sourcepos.start.line));
                }
                NodeValue::FootnoteDefinition(def) => {
                    doc.footnotes.insert(def.name.clone(), node);
                }
                _ => {}
            }
        }
        let is_hidden = |n: &Node| {
            matches!(
                n.data().value,
                NodeValue::FrontMatter(_) | NodeValue::MultilineComment(_)
            )
        };
        let mut blocks = root.children().filter(|n| !is_hidden(n)).peekable();
        if let Some(title) = title {
            let is_title =
                |n: &Node| matches!(&n.data().value, NodeValue::Heading(h) if h.level == 1);
            let first = blocks.next_if(is_title);
            let mut heads = Vec::new();
            for node in root.children() {
                if let NodeValue::Heading(head) = &node.data().value {
                    heads.push((head.level, node));
                }
            }
            let is_list = |(_, node): &(u8, Node)| {
                let name = doc.plain(node);
                LIST_HEADINGS.contains(&&*fold(name.trim()))
            };
            self.cites.has_heading = heads.last().is_some_and(is_list);
            let own = heads.iter().skip(usize::from(first.is_some()));
            self.cites.level = own.map(|head| head.0).min().unwrap_or(2);
            if let Some(first) = first {
                let line = doc.line(first);
                self.item(line, None, &doc.source(first), |w| {
                    w.out.push_str("#title[");
                    w.mark(&doc, first);
                    w.inlines(&doc, first);
                    w.out.push_str("];");
                });
            } else {
                let _ = write!(self.out, "#title({});", quoted(title));
            }
            self.out.push_str("\n\n");
        }
        for block in blocks {
            let line = doc.line(block);
            self.item(line, None, &doc.source(block), |w| w.block(&doc, block));
            self.out.push_str("\n\n");
            if title.is_some() {
                self.put_sheets();
            }
        }
    }

    /// Writes a part that shows `source` when the program says that `write` gave a bad one.
    fn item(
        &mut self,
        line: usize,
        file: Option<File>,
        source: &str,
        write: impl FnOnce(&mut Self),
    ) {
        let number = self.items.len();
        self.items.push(Item {
            range: 0..0,
            line,
            file,
        });
        let _ = write!(
            self.out,
            "#if {number} in bad {{ source({}) }} else [",
            quoted(source)
        );
        let start = self.out.len();
        write(self);
        self.items[number].range = Range {
            start,
            end: self.out.len(),
        };
        self.out.push_str("];");
    }

    fn mark(&mut self, doc: &Doc, node: Node) {
        if doc.line.is_some() || self.in_footnote {
            return;
        }
        let line = doc.line(node);
        if self.last_mark.replace(line) != Some(line) {
            let _ = write!(self.out, "#mark({line});");
        }
        if let NodeValue::Heading(_) = node.data().value {
            let line = node.data().sourcepos.start.line;
            let _ = write!(self.out, "#[#metadata(none)#label(\"head,{line}\")];");
        }
    }

    fn text(&mut self, text: &str) {
        if !text.is_empty() {
            let _ = write!(self.out, "#{};", quoted(text));
        }
    }

    /// Text with its citations.
    fn words(&mut self, doc: &Doc, line: usize, words: &str) {
        let mut rest = words;
        while let Some((before, group, after)) = doc.next_group(rest) {
            let cites = &group.cites;
            let is_listed = |cite: &Cite| {
                let paper = self.paper(&cite.key, line);
                cite.prefix.is_empty() && matches!(paper, CitedAs::Listed { .. })
            };
            let is_listed = cites.first().is_some_and(is_listed);
            let is_raised = self.cites.style.as_ref().is_some_and(|s| s.is_raised);
            let is_tight = is_listed && is_raised;
            self.text(if is_tight { before.trim_end() } else { before });
            self.cite(cites, line);
            rest = after;
        }
        self.text(rest);
    }

    fn cite(&mut self, cites: &[Cite], line: usize) {
        // Typst joins citations with nothing between them.
        let mut was_cite = true;
        for (i, cite) in cites.iter().enumerate() {
            let paper = self.paper(&cite.key, line);
            let style = self.cites.style.as_ref();
            let (by_author, has_bare_pages) =
                style.map_or((false, false), |s| (s.by_author, s.has_bare_pages));
            let is_year = cite.year_only && by_author;
            let is_cite = matches!(paper, CitedAs::Listed { .. }) && !is_year;
            if !cite.prefix.is_empty() {
                let gap = if i > 0 { "; " } else { "" };
                self.text(&format!("{gap}{} ", cite.prefix));
            } else if i > 0 && !(is_cite && was_cite) {
                self.text(" ");
            }
            was_cite = is_cite;
            let (key, item) = match paper {
                CitedAs::Listed { key, item } => (key, item),
                CitedAs::Loading => {
                    self.text(&format!("[@{}]", cite.key));
                    continue;
                }
                CitedAs::Unknown => {
                    let _ = write!(self.out, "#{};", cite.lost());
                    continue;
                }
            };
            let label = format!("label({})", quoted(&key));
            let mut place = cite.place.as_str();
            if has_bare_pages {
                let page = place.strip_prefix("pp.").or(place.strip_prefix("p."));
                place = page.map_or(place, str::trim_start);
            }
            let _ = write!(self.out, "#if {item} in bad {{ {} }} else ", cite.lost());
            let _ = if is_year {
                let gap = if place.is_empty() { "" } else { ", " };
                write!(
                    self.out,
                    "{{ \"(\"; cite({label}, form: \"year\"); {} }};",
                    quoted(&format!("{gap}{place})"))
                )
            } else if place.is_empty() {
                write!(self.out, "{{ cite({label}) }};")
            } else {
                write!(
                    self.out,
                    "{{ cite({label}, supplement: {}) }};",
                    quoted(place)
                )
            };
        }
    }

    /// Finds the paper of `key` and puts it in the list.
    fn paper(&mut self, key: &str, line: usize) -> CitedAs {
        let folded = key.to_lowercase();
        if let Some(paper) = self.cites.papers.get(&folded) {
            return paper.clone();
        }
        let paper = match self.parts.paper(key) {
            Cited::Loading => CitedAs::Loading,
            Cited::Missing => {
                self.cites.unknown.push(line);
                CitedAs::Unknown
            }
            Cited::Found { key, entry } => {
                self.read_style();
                let listed = self.cites.listed.get(&key).copied();
                let listed = listed.unwrap_or_else(|| {
                    let file = self.file(entry.as_bytes().to_vec());
                    let listed = Listed {
                        item: self.items.len(),
                        file,
                    };
                    self.items.push(Item {
                        range: 0..0,
                        line,
                        file: Some(File::Paper(file)),
                    });
                    self.cites.listed.insert(key.clone(), listed);
                    self.cites.list.push(listed);
                    listed
                });
                CitedAs::Listed {
                    key,
                    item: listed.item,
                }
            }
        };
        self.cites.papers.insert(folded, paper.clone());
        paper
    }

    fn read_style(&mut self) {
        if self.cites.style.is_some() {
            return;
        }
        let citations = &self.setup.citations;
        let mut style = Style {
            source: quoted(citations.name()),
            by_author: matches!(citations, Citations::Apa | Citations::Chicago),
            has_bare_pages: matches!(citations, Citations::Acm | Citations::Chicago),
            is_raised: *citations == Citations::Nature,
        };
        if let Citations::File(path) = citations {
            let bytes = self.parts.style(path);
            match bytes.filter(|bytes| is_whole_style(bytes)) {
                Some(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    style.by_author = text.contains("citation-format=\"author-date\"");
                    let cite = text.split("<citation").nth(1);
                    let cite = cite.and_then(|rest| rest.split("</citation>").next());
                    style.is_raised = cite.is_some_and(|c| c.contains("vertical-align=\"sup\""));
                    let mut labels = text.split("<label").skip(1);
                    let is_locator = |label: &str| {
                        let tag = label.split('>').next().unwrap_or_default();
                        tag.contains("\"locator\"")
                    };
                    style.has_bare_pages = !labels.any(is_locator);
                    let (item, file) = (self.items.len(), self.file(bytes));
                    self.items.push(Item {
                        range: 0..0,
                        line: 0,
                        file: Some(File::Style(file)),
                    });
                    style.source = format!(
                        "if {item} in bad {{ {} }} else {{ read(\"/{file}\", encoding: none) }}",
                        style.source
                    );
                }
                None => self.cites.no_style = true,
            }
        }
        self.cites.style = Some(style);
    }

    /// The list of the cited papers.
    fn references(&mut self) {
        let Some(style) = &self.cites.style else {
            return;
        };
        self.out.push_str("#references((");
        for paper in &self.cites.list {
            let _ = write!(self.out, "({}, {}), ", paper.item, paper.file);
        }
        self.out.push_str("), ");
        let _ = match self.cites.has_heading {
            true => write!(self.out, "none"),
            false => write!(
                self.out,
                "heading(level: {}, \"References\")",
                self.cites.level
            ),
        };
        let _ = writeln!(self.out, ", {});", style.source);
    }

    fn source(&mut self, text: &str) {
        let _ = write!(self.out, "#source({});", quoted(text));
    }

    fn children<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>) {
        if self.blocks >= MAX_BLOCKS {
            return self.source(&doc.source(node));
        }
        self.blocks += 1;
        for (i, child) in node.children().enumerate() {
            if i > 0 {
                self.out.push_str("\n\n");
            }
            self.block(doc, child);
        }
        self.blocks -= 1;
    }

    /// Writes `#name[...]` around the blocks in `node`.
    fn around<'a>(&mut self, call: &str, doc: &Doc<'a>, node: Node<'a>) {
        let _ = write!(self.out, "#{call}[");
        self.children(doc, node);
        self.out.push_str("];");
    }

    fn block<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>) {
        let value = &node.data().value;
        match value {
            NodeValue::Paragraph => {
                self.mark(doc, node);
                self.paragraph(doc, node);
            }
            NodeValue::Heading(h) => {
                let _ = write!(self.out, "#heading(level: {})[", h.level);
                self.mark(doc, node);
                self.inlines(doc, node);
                self.out.push_str("];");
            }
            NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => {
                self.mark(doc, node);
                self.around("quoted", doc, node);
            }
            NodeValue::Callout(c) => {
                self.mark(doc, node);
                self.callout(doc, node, &c.callout_type);
            }
            NodeValue::List(_) => self.list(doc, node),
            NodeValue::CodeBlock(code) => {
                self.mark(doc, node);
                let lang = code.info.split_whitespace().next().unwrap_or_default();
                self.fence(doc.line(node), lang, &code.literal, &doc.source(node));
            }
            NodeValue::MathBlock(m) => self.display_math(doc.line(node), &m.literal),
            NodeValue::Table(table) => {
                self.mark(doc, node);
                self.table(doc, node, &table.alignments);
            }
            NodeValue::ThematicBreak(_) => {
                self.out.push_str(
                    "#block(above: 1.6em, below: 1.6em, line(length: 100%, stroke: 0.5pt + rule));",
                );
            }
            NodeValue::HtmlBlock(html) => self.html(doc.line(node), &html.literal),
            // They go where the text names them.
            NodeValue::FootnoteDefinition(_)
            | NodeValue::BlockId(_)
            | NodeValue::LinkReferenceDefinition(_)
            | NodeValue::MultilineComment(_)
            | NodeValue::FrontMatter(_) => {}
            _ => self.source(&doc.source(node)),
        }
    }

    fn html(&mut self, line: usize, html: &str) {
        let html = html.trim();
        let is_comment = html.starts_with("<!--") && html.ends_with("-->");
        let folded: String = html.to_lowercase().split_whitespace().collect();
        if [
            "page-break-after:always",
            "page-break-before:always",
            "break-after:page",
        ]
        .iter()
        .any(|rule| folded.contains(rule))
        {
            // Typst has none in a block.
            if self.places.is_empty() && self.blocks == 0 {
                self.out.push_str("#colbreak(weak: true);");
            }
        } else if !is_comment {
            self.failed.push(line);
            self.source(html);
        }
    }

    fn callout<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>, kind: &str) {
        let (color, name) = match kind.to_ascii_lowercase().as_str() {
            "tip" | "hint" | "success" | "check" | "done" => ("#2e7d4f", "Tip"),
            "warning" | "warn" | "attention" => ("#97650a", "Warning"),
            "important" => ("#6b4fc0", "Important"),
            "caution" | "danger" | "bug" | "error" | "failure" => ("#b3372f", "Caution"),
            _ => ("#2c68a8", "Note"),
        };
        let mut blocks = node.children().peekable();
        let head = blocks.next_if(|n| matches!(n.data().value, NodeValue::CalloutTitle));
        let whole = doc.source(node).len() <= WHOLE_CALLOUT;
        let _ = write!(self.out, "#callout(rgb(\"{color}\"), [");
        match head.filter(|n| !doc.plain(n).trim().is_empty()) {
            Some(head) => self.inlines(doc, head),
            None => self.text(name),
        }
        let _ = write!(self.out, "], {whole})[");
        self.blocks += 1;
        for block in blocks {
            if self.blocks > MAX_BLOCKS {
                self.source(&doc.source(block));
            } else {
                self.block(doc, block);
            }
            self.out.push_str("\n\n");
        }
        self.blocks -= 1;
        self.out.push_str("];");
    }

    fn list<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>) {
        let NodeValue::List(list) = &node.data().value else {
            return;
        };
        let has_tasks = node
            .children()
            .any(|n| matches!(n.data().value, NodeValue::TaskItem(_)));
        if has_tasks {
            self.out.push_str("#tasks[");
        } else {
            let tight = list.tight;
            let _ = match list.list_type {
                ListType::Bullet => write!(self.out, "#list(tight: {tight}, "),
                ListType::Ordered => {
                    write!(self.out, "#enum(tight: {tight}, start: {}, ", list.start)
                }
            };
        }
        for item in node.children() {
            let is_done = match &item.data().value {
                NodeValue::TaskItem(task) => Some(task.symbol.is_some_and(|c| c != ' ')),
                _ => None,
            };
            match is_done {
                Some(done) => {
                    let _ = write!(self.out, "#task({done})[");
                }
                None if has_tasks => self.out.push_str("#list["),
                None => self.out.push('['),
            }
            self.mark(doc, item);
            self.children(doc, item);
            self.out.push_str(if has_tasks { "];" } else { "], " });
        }
        self.out.push_str(if has_tasks { "];" } else { ");" });
    }

    fn table<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>, sides: &[TableAlignment]) {
        let mut rows = node.children();
        let cells = |w: &mut Self, row: Node<'a>| -> Vec<Cell> {
            row.children()
                .map(|cell| Cell {
                    piece: w.apart(|w| w.inlines(doc, cell)),
                    letters: doc.plain(cell).chars().count(),
                })
                .collect()
        };
        let head = rows.next().map(|row| cells(self, row)).unwrap_or_default();
        let rows: Vec<_> = rows.map(|row| cells(self, row)).collect();
        self.write_table(&head, &rows, sides);
    }

    fn cell(&mut self, cell: &Cell) {
        self.out.push('[');
        self.put(&cell.piece);
        self.out.push_str("], ");
    }

    fn write_table(&mut self, head: &[Cell], rows: &[Vec<Cell>], sides: &[TableAlignment]) {
        if head.is_empty() {
            return;
        }
        let room = if self.setup.columns() > 1 { 44 } else { 84 };
        let longest = |col: usize| {
            let cells = rows.iter().filter_map(|row| row.get(col));
            cells
                .chain(head.get(col))
                .map(|c| c.letters)
                .max()
                .unwrap_or(0)
        };
        let sizes: Vec<usize> = (0..head.len()).map(longest).collect();
        let is_short = |size: usize| size <= room / 6;
        let short: usize = sizes.iter().filter(|s| is_short(**s)).map(|s| s + 3).sum();
        let all_fit = short < room * 2 / 3;
        let small = head.len() > room / 12;
        self.out.push_str("#grid-table((");
        for (i, &size) in sizes.iter().enumerate() {
            let takes_rest = i == 0 && sizes.iter().all(|s| is_short(*s));
            let _ = if all_fit && is_short(size) && !takes_rest {
                write!(self.out, "auto, ")
            } else {
                write!(self.out, "{}fr, ", size.clamp(4, 60))
            };
        }
        self.out.push_str("), (");
        for i in 0..head.len() {
            self.out.push_str(match sides.get(i) {
                Some(TableAlignment::Center) => "center, ",
                Some(TableAlignment::Right) => "right, ",
                _ => "left, ",
            });
        }
        let whole = rows.len() <= WHOLE_ROWS;
        let _ = write!(self.out, "), {whole}, {small}, (");
        for cell in head {
            self.cell(cell);
        }
        self.out.push_str("), ");
        for row in rows {
            for col in 0..head.len() {
                match row.get(col) {
                    Some(cell) => self.cell(cell),
                    None => self.out.push_str("[], "),
                }
            }
        }
        self.out.push_str(");");
    }

    fn fence(&mut self, line: usize, lang: &str, code: &str, source: &str) {
        let code = code.strip_suffix('\n').unwrap_or(code);
        if lang.eq_ignore_ascii_case("math") {
            return self.display_math(line, code);
        }
        if lang.eq_ignore_ascii_case("typst") {
            return self.item(line, None, source, |w| {
                let _ = write!(w.out, "#block(eval({}, mode: \"markup\"));", quoted(code));
            });
        }
        let place = self.places.last().map_or("", String::as_str);
        let drawn = if lang.is_empty() {
            Drawn::Code
        } else if self.out.len() >= MAX_SOURCE {
            self.failed.push(line);
            Drawn::Quiet("Not shown".into())
        } else {
            self.parts.fence(place, lang, code)
        };
        if drawn == Drawn::Source {
            self.failed.push(line);
        }
        match drawn {
            Drawn::Code | Drawn::Source => {
                let _ = write!(self.out, "#raw(block: true, ");
                if !lang.is_empty() {
                    let _ = write!(self.out, "lang: {}, ", quoted(lang));
                }
                let _ = write!(self.out, "{});", quoted(code));
            }
            Drawn::Picture(bytes) => {
                let file = self.file(bytes);
                self.picture(line, file, source, None, "", false);
            }
            Drawn::Table { head, rows, foot } => {
                let cell = |text: &String| Cell {
                    piece: Piece {
                        source: format!("#{};", quoted(text)),
                        items: 0..0,
                        at: 0,
                    },
                    letters: text.chars().count(),
                };
                let head: Vec<_> = head.iter().map(cell).collect();
                let rows: Vec<Vec<_>> = rows.iter().map(|r| r.iter().map(cell).collect()).collect();
                self.write_table(&head, &rows, &[]);
                if let Some(foot) = foot {
                    let _ = write!(self.out, "\n\n#quiet({});", quoted(&foot));
                }
            }
            Drawn::Text(text) => {
                self.out.push_str("#block[");
                for (i, line) in text.lines().enumerate() {
                    if i > 0 {
                        self.out.push_str("#linebreak();");
                    }
                    self.text(line);
                }
                self.out.push_str("];");
            }
            Drawn::Lines(lines) => {
                self.out.push_str("#list(");
                for line in &lines {
                    let _ = write!(self.out, "{}, ", quoted(line));
                }
                self.out.push_str(");");
            }
            Drawn::Quiet(text) => {
                let _ = write!(self.out, "#quiet({});", quoted(&text));
            }
        }
    }

    fn display_math(&mut self, line: usize, latex: &str) {
        let latex = latex.trim();
        let mark = match self.in_footnote || self.in_card {
            true => String::new(),
            false => format!("#mark({line}); "),
        };
        self.item(line, None, latex, |w| {
            // The mark is in the equation, which can go to the next page.
            let _ = write!(w.out, "$ {mark}{} $", math(latex));
        });
    }

    fn file(&mut self, bytes: Vec<u8>) -> usize {
        let file = self.files.iter().position(|f| *f == bytes);
        file.unwrap_or_else(|| {
            self.files.push(bytes);
            self.files.len() - 1
        })
    }

    fn picture(
        &mut self,
        line: usize,
        file: usize,
        source: &str,
        width: Option<u32>,
        alt: &str,
        inline: bool,
    ) {
        // Typst counts 96 pixels in an inch of an SVG and 72 in one of other pictures.
        let is_svg = self.files[file].trim_ascii_start().starts_with(b"<");
        let dot = if is_svg { 1.0 } else { 0.75 };
        // A px of a board is a pt until the board gets its scale.
        let px = if self.in_card { 4.0 / 3.0 } else { 1.0 };
        let dot = dot * px;
        let width = width.map(|w| w as f32 * px);
        self.item(line, Some(File::Picture(file)), source, |w| {
            let name = if inline { "inline-picture" } else { "picture" };
            let width = width.map_or("none".into(), |w| w.to_string());
            let tall = w.tall.map_or("look.tall".into(), |h| format!("{h}pt"));
            let _ = write!(
                w.out,
                "#{name}(\"/{file}\", {dot}, {width}, {}, tall: {tall});",
                quoted(alt)
            );
        });
    }

    fn paragraph<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>) {
        let is_gap = |n: &Node| match &n.data().value {
            NodeValue::SoftBreak | NodeValue::LineBreak | NodeValue::BlockId(_) => true,
            NodeValue::Text(t) => t.trim().is_empty(),
            _ => false,
        };
        let is_embed = |n: &Node| match &n.data().value {
            NodeValue::Image(_) => true,
            NodeValue::WikiLink(link) => link.embed,
            _ => false,
        };
        // Pictures and notes with no text beside them are blocks of their own.
        if node.first_child().is_some() && node.children().all(|n| is_gap(&n) || is_embed(&n)) {
            for n in node.children().filter(is_embed) {
                self.embed(doc, n, false);
                self.out.push_str("\n\n");
            }
        } else {
            self.inlines(doc, node);
        }
    }

    fn embed<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>, inline: bool) {
        let line = doc.line(node);
        let words = doc.plain(node);
        let value = &node.data().value;
        let place = self.places.last().cloned().unwrap_or_default();
        let (target, is_image) = match value {
            NodeValue::Image(link) => (link.url.clone(), true),
            NodeValue::WikiLink(link) => (link.url.clone(), false),
            _ => return,
        };
        let key = (place, target.clone());
        let known = self.found.get(&key).copied();
        let embed = match known {
            Some(_) => Embed::Picture(Vec::new()),
            None if self.is_full() => Embed::Missing,
            None if is_image => match self.parts.picture(&key.0, &target) {
                Some(bytes) => Embed::Picture(bytes),
                None => Embed::Missing,
            },
            None => {
                let found = self.parts.embed(&key.0, &target);
                self.embeds += usize::from(matches!(found, Embed::Note { .. } | Embed::Board(_)));
                found
            }
        };
        let width = picture_width(&words);
        match embed {
            Embed::Picture(bytes) => {
                let file = known.unwrap_or_else(|| self.file(bytes));
                self.found.insert(key, file);
                let source = match is_image {
                    true => format!("![{words}]({target})"),
                    false if words == target => format!("![[{target}]]"),
                    false => format!("![[{target}|{words}]]"),
                };
                let alt = if width.is_some() || words == target {
                    words.rsplit_once('|').map_or("", |(alt, _)| alt)
                } else {
                    &words
                };
                self.picture(line, file, &source, width, alt, inline);
            }
            Embed::Note { title, place, text } if !inline => {
                if self.places.len() >= MAX_EMBEDS || self.places.contains(&place) {
                    return self.missing(line, &target);
                }
                self.places.push(place);
                let styles = std::mem::take(&mut self.styles);
                let _ = write!(self.out, "#embedded({})[", quoted(&title));
                self.note(&text, Some(line), None);
                self.out.push_str("];");
                self.styles = styles;
                self.places.pop();
            }
            Embed::Quote { text, from } if !inline => {
                let _ = write!(
                    self.out,
                    "#embedded({})[#{};];",
                    quoted(&from),
                    quoted(&text)
                );
            }
            Embed::Board(sheet) if !inline => self.board(line, &sheet),
            Embed::Note { .. } | Embed::Board(_) | Embed::Quote { .. } => self.text(&words),
            Embed::Missing if inline => {
                self.failed.push(line);
                self.text(&words);
            }
            Embed::Missing => self.missing(line, &target),
        }
    }

    /// The pages take no more notes and pictures.
    fn is_full(&self) -> bool {
        let pictures: usize = self.files.iter().map(Vec::len).sum();
        self.embeds >= MAX_ALL_EMBEDS || self.out.len() >= MAX_SOURCE || pictures >= MAX_PICTURES
    }

    fn missing(&mut self, line: usize, target: &str) {
        self.failed.push(line);
        let _ = write!(
            self.out,
            "#quiet({});",
            quoted(&format!("Not shown: {target}"))
        );
    }

    fn inlines<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>) {
        let nodes: Vec<Node<'a>> = node.children().collect();
        self.run(doc, &nodes);
    }

    fn run<'a>(&mut self, doc: &Doc<'a>, nodes: &[Node<'a>]) {
        let mut words = String::new();
        let mut line = 0;
        let mut at = 0;
        let ends = tag_ends(nodes);
        while let Some(&node) = nodes.get(at) {
            at += 1;
            let value = &node.data().value;
            match value {
                NodeValue::Text(text) => {
                    line = doc.line(node);
                    words.push_str(text);
                }
                NodeValue::SoftBreak => {
                    if !doc.groups.is_empty() {
                        self.words(doc, line, &std::mem::take(&mut words));
                    }
                    words.push(' ');
                }
                _ => {
                    self.words(doc, line, &std::mem::take(&mut words));
                    let NodeValue::HtmlInline(html) = value else {
                        self.inline(doc, node);
                        continue;
                    };
                    let name = tag(html).unwrap_or_default();
                    if name == "br" {
                        self.out.push_str("#linebreak();");
                    }
                    let Some(style) = html_style(&name) else {
                        continue;
                    };
                    if let Some(&end) = ends.get(&(at - 1)) {
                        let inner = &nodes[at..end];
                        let words = || inner.iter().map(|n| doc.plain(n)).collect();
                        self.styled(style, |w| w.run(doc, inner), words);
                        at = end + 1;
                    }
                }
            }
        }
        self.words(doc, line, &words);
    }

    /// Writes `#call[...]`, or only the words when too many styles are around them.
    fn styled(&mut self, call: &str, body: impl FnOnce(&mut Self), words: impl Fn() -> String) {
        if self.styles >= MAX_STYLES {
            return self.text(&words());
        }
        self.styles += 1;
        let _ = write!(self.out, "#{call}[");
        body(self);
        self.out.push_str("];");
        self.styles -= 1;
    }

    fn inline<'a>(&mut self, doc: &Doc<'a>, node: Node<'a>) {
        let value = &node.data().value;
        let call = match value {
            NodeValue::Emph(_) => "emph",
            NodeValue::Strong(_) => "strong",
            NodeValue::Strikethrough(_) => "strike",
            NodeValue::Highlight => "highlight(fill: rgb(\"#fff0a3\"))",
            NodeValue::Link(link) if is_outside_link(&link.url) => {
                &format!("link({})", quoted(&link.url))
            }
            NodeValue::WikiLink(link) if link.embed => return self.embed(doc, node, true),
            NodeValue::WikiLink(link) => {
                let name = link
                    .url
                    .strip_prefix('#')
                    .and_then(|h| h.rsplit('#').next());
                let name = name.map(|h| fold(h.trim()));
                let at = name.and_then(|name| doc.headings.iter().find(|h| h.0 == name));
                let words = doc.plain(node);
                let words = if words == link.url {
                    words.trim_start_matches('#').replace('#', " > ")
                } else {
                    words
                };
                match at.filter(|_| doc.line.is_none()) {
                    Some((_, line)) => {
                        let call = format!("go-to(\"head,{line}\")");
                        self.styled(&call, |w| w.text(&words), || words.clone());
                    }
                    None => self.text(&words),
                }
                return;
            }
            NodeValue::Image(_) => return self.embed(doc, node, true),
            NodeValue::Code(code) => {
                let _ = write!(self.out, "#raw({});", quoted(&code.literal));
                return;
            }
            NodeValue::Math(m) if m.display_math => {
                return self.display_math(doc.line(node), &m.literal);
            }
            NodeValue::Math(m) => {
                let latex = m.literal.trim();
                let line = doc.line(node);
                return self.item(line, None, latex, |w| {
                    let _ = write!(w.out, "${}$", math(latex));
                });
            }
            NodeValue::LineBreak => {
                self.out.push_str("#linebreak();");
                return;
            }
            NodeValue::FootnoteReference(note) => return self.footnote(doc, &note.name),
            NodeValue::CommentInline(_) | NodeValue::BlockId(_) => return,
            _ => return self.inlines(doc, node),
        };
        self.styled(call, |w| w.inlines(doc, node), || doc.plain(node));
    }

    fn footnote(&mut self, doc: &Doc, name: &str) {
        if self.in_card {
            // A card has no foot, and a board can show twice.
            return self.text(&format!("[^{name}]"));
        }
        let placed = doc.placed.borrow().get(name).copied();
        if let Some(number) = placed {
            let _ = write!(self.out, "#footnote(label(\"foot,{number}\"));");
        } else if let Some(&note) = doc.footnotes.get(name) {
            let number = self.footnotes;
            self.footnotes += 1;
            doc.placed.borrow_mut().insert(name.into(), number);
            self.out.push_str("#footnote[");
            let outer = std::mem::replace(&mut self.in_footnote, true);
            self.children(doc, note);
            self.in_footnote = outer;
            let _ = write!(self.out, "]#label(\"foot,{number}\");");
        }
    }
}
