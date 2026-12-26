use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use comrak::nodes::{AstNode, NodeValue, Sourcepos};
use comrak::{Arena, Options, parse_document};
use saphyr::{LoadableYamlNode, Yaml};

use crate::scan;

/// What a note holds, from one parse of its text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Note {
    /// Tags from the text and the front matter, without `#`, each once, in first-seen order.
    pub tags: Vec<String>,
    pub aliases: Vec<String>,
    /// YAML front matter properties, in source order.
    pub properties: Vec<Property>,
    /// Inline `- [ ]` / `- [x]` checkbox lines that carry a scheduled or deadline date.
    pub task_items: Vec<crate::task::TaskItem>,
    pub links: Vec<Link>,
    pub citations: Vec<crate::cite::Citation>,
    pub headings: Vec<Heading>,
    /// Block IDs (`^id`) and the index in `blocks` of the block each one names.
    pub block_ids: Vec<(String, usize)>,
    pub blocks: Vec<Block>,
}

/// One key-value property from a note's YAML front matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub key: String,
    pub value: PropValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropValue {
    Text(String),
    Number(String),
    Bool(bool),
    List(Vec<String>),
    Null,
}

impl PropValue {
    /// The value as one string: a list joined with `, ` and nothing for `Null`.
    pub fn to_text(&self) -> String {
        match self {
            PropValue::Text(s) | PropValue::Number(s) => s.clone(),
            PropValue::Bool(b) => b.to_string(),
            PropValue::List(items) => items.join(", "),
            PropValue::Null => String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The note part as written, such as `Folder/Note` or `paper.pdf`; empty for `[[#heading]]`.
    pub target: String,
    pub subpath: Option<Subpath>,
    pub alias: Option<String>,
    pub embed: bool,
    /// The whole link in the source, brackets and `!` included.
    pub range: Range<usize>,
    /// The bytes of `target` in the source, which a rename rewrites.
    pub target_range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subpath {
    Heading(String),
    Block(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    pub range: Range<usize>,
}

/// One Markdown block, the unit for edits and block links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    Heading,
    ListItem,
    Table,
    Code,
    Quote,
    Callout,
    Html,
    Math,
    Rule,
    Footnote,
    Other,
}

fn options() -> Options<'static> {
    let mut o = Options::default();
    let e = &mut o.extension;
    e.front_matter_delimiter = Some("---".into());
    e.table = true;
    e.tasklist = true;
    e.strikethrough = true;
    e.footnotes = true;
    o.parse.leave_footnote_definitions = true;
    e.highlight = true;
    e.ofm_callouts = true;
    e.ofm_comments = true;
    e.ofm_block_ids = true;
    e.wikilinks_title_after_pipe = true;
    e.math_dollars = true;
    o
}

pub fn parse(text: &str) -> Note {
    let arena = Arena::new();
    let root = parse_document(&arena, text, &options());
    let lines = LineStarts::new(text);
    let mut note = Note::default();
    let mut tags = HashSet::new();

    for child in root.children() {
        let ast = child.data.borrow();
        match &ast.value {
            NodeValue::FrontMatter(fm) => front_matter(fm, &mut note, &mut tags),
            NodeValue::List(_) => {
                for item in child.children() {
                    let range = lines.range(item.data.borrow().sourcepos, text);
                    note.blocks.push(Block {
                        kind: BlockKind::ListItem,
                        range,
                    });
                }
            }
            value => {
                let kind = block_kind(value);
                note.blocks.push(Block {
                    kind,
                    range: lines.range(ast.sourcepos, text),
                });
            }
        }
    }

    let mut skip = Vec::new();
    let mut prev_space = true;
    for node in root.descendants() {
        let ast = node.data.borrow();
        match &ast.value {
            NodeValue::Heading(h) => {
                prev_space = true;
                note.headings.push(Heading {
                    level: h.level,
                    text: inline_text(node),
                    range: lines.range(ast.sourcepos, text),
                });
            }
            NodeValue::BlockId(id) => {
                let at = lines.offset(ast.sourcepos.start, text);
                if let Some(i) = block_for_id(&note.blocks, at) {
                    note.block_ids.push((id.name.clone(), i));
                }
            }
            NodeValue::FrontMatter(fm) => skip.push(0..fm.len().min(text.len())),
            NodeValue::CodeBlock(_)
            | NodeValue::HtmlBlock(_)
            | NodeValue::MathBlock(_)
            | NodeValue::Math(_)
            | NodeValue::Code(_) => {
                prev_space = false;
                skip.push(lines.range(ast.sourcepos, text));
            }
            NodeValue::Text(t) if inside_link(node) => {
                prev_space = t.ends_with(char::is_whitespace);
            }
            NodeValue::Text(t) => inline_tags(t, &mut prev_space, &mut note.tags, &mut tags),
            NodeValue::SoftBreak | NodeValue::LineBreak => prev_space = true,
            v if v.block() => prev_space = true,
            _ => {}
        }
    }
    skip.sort_by_key(|r| r.start);

    for i in 1..note.blocks.len() {
        let b = &note.blocks[i];
        if b.kind == BlockKind::Paragraph
            && let Some(id) = lone_block_id(&text[b.range.clone()])
        {
            note.block_ids.push((id.to_string(), i - 1));
        }
    }

    let (links, citations) = scan::inline_links(text, &skip);
    note.citations = citations;
    note.links = links
        .into_iter()
        .map(|l| Link {
            target: text[l.target_range.clone()].to_string(),
            subpath: l.subpath.map(|s| match s.strip_prefix('^') {
                Some(id) => Subpath::Block(id.to_string()),
                None => Subpath::Heading(s),
            }),
            alias: l.alias,
            embed: l.embed,
            range: l.range,
            target_range: l.target_range,
        })
        .collect();
    note.task_items = crate::task::parse_task_items(text);
    note
}

fn block_kind(v: &NodeValue) -> BlockKind {
    match v {
        NodeValue::Paragraph => BlockKind::Paragraph,
        NodeValue::Heading(_) => BlockKind::Heading,
        NodeValue::Table(_) => BlockKind::Table,
        NodeValue::CodeBlock(_) => BlockKind::Code,
        NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => BlockKind::Quote,
        NodeValue::Callout(_) | NodeValue::Alert(_) => BlockKind::Callout,
        NodeValue::HtmlBlock(_) => BlockKind::Html,
        NodeValue::MathBlock(_) => BlockKind::Math,
        NodeValue::ThematicBreak(_) => BlockKind::Rule,
        NodeValue::FootnoteDefinition(_) => BlockKind::Footnote,
        _ => BlockKind::Other,
    }
}

#[cfg(test)]
thread_local! {
    static BLOCK_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn block_for_id(blocks: &[Block], at: usize) -> Option<usize> {
    let i = blocks
        .partition_point(|b| {
            #[cfg(test)]
            BLOCK_PROBES.set(BLOCK_PROBES.get() + 1);
            b.range.start <= at
        })
        .checked_sub(1)?;
    blocks[i].range.contains(&at).then_some(i)
}

/// A paragraph that is only `^id` names the block before it, as Obsidian does after tables and lists.
fn lone_block_id(para: &str) -> Option<&str> {
    let id = para.trim().strip_prefix('^')?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).then_some(id)
}

fn inline_text<'a>(node: &'a AstNode<'a>) -> String {
    let mut s = String::new();
    for d in node.descendants() {
        match &d.data.borrow().value {
            NodeValue::Text(t) => s.push_str(t),
            NodeValue::Code(c) => s.push_str(&c.literal),
            NodeValue::WikiLink(w) if d.children().next().is_none() => s.push_str(&w.url),
            _ => {}
        }
    }
    s
}

fn inside_link<'a>(node: &'a AstNode<'a>) -> bool {
    node.ancestors().skip(1).any(|a| {
        matches!(
            a.data.borrow().value,
            NodeValue::Link(_) | NodeValue::Image(_) | NodeValue::WikiLink(_)
        )
    })
}

/// Obsidian tags: `#` at the start of a block or after whitespace, then letters, digits, `_`, `-` or `/`, not only digits.
fn inline_tags(t: &str, prev_space: &mut bool, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    let mut chars = t.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '#' && *prev_space {
            let start = i + 1;
            let mut end = start;
            while let Some(&(j, n)) = chars.peek() {
                if n.is_alphanumeric() || matches!(n, '_' | '-' | '/') {
                    end = j + n.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let tag = &t[start..end];
            if !tag.is_empty() && !tag.chars().all(|c| c.is_ascii_digit()) {
                push_unique(out, seen, tag);
            }
            *prev_space = false;
            continue;
        }
        *prev_space = c.is_whitespace();
    }
}

fn push_unique(out: &mut Vec<String>, seen: &mut HashSet<String>, s: &str) {
    let s = s.trim().trim_start_matches('#');
    if !s.is_empty() && !seen.contains(s) {
        seen.insert(s.to_string());
        out.push(s.to_string());
    }
}

/// Returns the note text after any leading YAML front matter (`---` ... `---`),
/// or `text` unchanged when there is none.
pub fn strip_front_matter(text: &str) -> &str {
    extract_front_matter(text).map_or(text, |(_, rest)| rest)
}

pub(crate) const INVALID_YAML: &str =
    "Cannot read properties. Fix the YAML in the front matter first.";

pub(crate) fn load_yaml(body: &str) -> Result<Vec<Yaml<'_>>, &'static str> {
    const DEPTH: &str = "Cannot read properties. YAML nesting exceeds 64 levels.";
    if body.len() > 256 * 1024 {
        return Err("Cannot read properties. Front matter exceeds 256 KB.");
    }
    // Saphyr's public loader descends into collections before it returns any nodes.
    let mut columns: Vec<(usize, bool)> = Vec::new();
    let mut flow = 0usize;
    let mut quoted = None;
    let mut block = None;
    let mut anchors = HashMap::new();
    struct Anchor<'a> {
        name: &'a str,
        base: usize,
        flow: usize,
        start: usize,
        before: usize,
        depth: usize,
        peak: usize,
    }
    impl<'a> Anchor<'a> {
        fn finish(
            open: &mut Vec<Self>,
            anchors: &mut HashMap<&'a str, (usize, usize)>,
            at: usize,
            copied: usize,
        ) {
            let a = open.pop().unwrap();
            anchors.insert(a.name, (at - a.start + copied - a.before, a.peak - a.depth));
            if let Some(parent) = open.last_mut() {
                parent.peak = parent.peak.max(a.peak);
            }
        }
    }
    let mut open: Vec<Anchor> = Vec::new();
    let mut count = 0;
    let mut copied = 0;
    let mut offset = 0;
    for line in body.split(['\r', '\n']) {
        let start = offset;
        offset += line.len() + 1;
        let rest = line.trim_start_matches([' ', '\t', '\u{feff}']);
        let indent = line.len() - rest.len();
        if rest.is_empty() || block.is_some_and(|base| indent > base) {
            continue;
        }
        block = None;
        if quoted.is_none() && rest.starts_with('#') {
            continue;
        }
        let mut key = indent;
        let mut token = true;
        if quoted.is_none() && flow == 0 {
            let dash = rest
                .strip_prefix('-')
                .is_some_and(|s| s.is_empty() || s.starts_with([' ', '\t']));
            while let Some(&(col, seq)) = columns.last() {
                if col < indent || (col == indent && !seq && dash) {
                    break;
                }
                columns.pop();
            }
            while let Some(a) = open.last() {
                if indent > a.base
                    || (indent == a.base
                        && dash
                        && a.depth == columns.len()
                        && columns.last() == Some(&(a.base, false)))
                {
                    break;
                }
                Anchor::finish(&mut open, &mut anchors, start, copied);
            }
        }
        let mut chars = line
            .char_indices()
            .skip_while(|(i, _)| *i < indent)
            .peekable();
        while let Some((i, c)) = chars.next() {
            if let Some(q) = quoted {
                if c == q {
                    if q == '\'' && chars.next_if(|&(_, next)| next == q).is_some() {
                        continue;
                    }
                    quoted = None;
                    token = false;
                } else if q == '"' && c == '\\' {
                    chars.next();
                }
                continue;
            }
            let after = &line[i + c.len_utf8()..];
            let separated = after.is_empty() || after.starts_with([' ', '\t']);
            match c {
                ' ' | '\t' => continue,
                '#' if i == 0 || line[..i].ends_with([' ', '\t']) => break,
                '"' | '\'' if token => quoted = Some(c),
                '|' | '>' if token && flow == 0 => {
                    block = Some(columns.last().map_or(indent, |&(col, _)| col));
                    break;
                }
                '-' if i == indent && (rest == "---" || rest.starts_with("--- ")) => {
                    chars.next();
                    chars.next();
                }
                '-' | '?' | ':' if token && separated && flow == 0 => {
                    columns.push((i, c == '-'));
                    key = i + 1 + after.len() - after.trim_start_matches([' ', '\t']).len();
                }
                ':' if separated || flow > 0 && after.starts_with(['[', '{', '"', '\'']) => {
                    if flow == 0 && columns.last().is_none_or(|&(col, _)| col < key) {
                        columns.push((key, false));
                    }
                    token = true;
                }
                '[' | '{' if token || flow > 0 => {
                    flow += 1;
                    token = true;
                }
                ',' | ']' | '}' if flow > 0 => {
                    while let Some(a) = open.last() {
                        if a.flow < flow {
                            break;
                        }
                        Anchor::finish(&mut open, &mut anchors, start + i, copied);
                    }
                    if c != ',' {
                        flow -= 1;
                    }
                    token = c == ',';
                }
                '!' | '&' | '*' if token => {
                    let end = after
                        .find([' ', '\t', ',', '[', ']', '{', '}'])
                        .unwrap_or(after.len());
                    let name = &after[..end];
                    while chars.next_if(|&(j, _)| j < i + 1 + end).is_some() {}
                    if c == '&' && !name.is_empty() {
                        count += 1;
                        if count * body.len() > 16 * 1024 * 1024 {
                            return Err("Cannot read properties. Use fewer YAML anchors.");
                        }
                        let base = columns.last().map_or(indent, |&(col, _)| col);
                        let depth = columns.len() + flow;
                        open.push(Anchor {
                            name,
                            base,
                            flow,
                            start: start + i,
                            before: copied,
                            depth,
                            peak: depth,
                        });
                    } else if c == '*' {
                        if let Some(&(size, height)) = anchors.get(name) {
                            let depth = columns.len() + flow + height;
                            if depth > 64 {
                                return Err(DEPTH);
                            }
                            if let Some(a) = open.last_mut() {
                                a.peak = a.peak.max(depth);
                            }
                            copied += size;
                            if copied > 1024 * 1024 {
                                return Err(
                                    "Cannot read properties. A YAML alias copies too much text. Use fewer repeated values.",
                                );
                            }
                        }
                        token = false;
                    }
                }
                _ => token = false,
            }
            let depth = columns.len() + flow;
            if depth > 64 {
                return Err(DEPTH);
            }
            if let Some(a) = open.last_mut() {
                a.peak = a.peak.max(depth);
            }
        }
    }
    let docs = Yaml::load_from_str(body).map_err(|_| INVALID_YAML)?;
    fn within_limit(node: &Yaml, depth: usize) -> bool {
        match node {
            Yaml::Sequence(items) => depth < 64 && items.iter().all(|v| within_limit(v, depth + 1)),
            Yaml::Mapping(map) => {
                depth < 64
                    && map
                        .iter()
                        .all(|(k, v)| within_limit(k, depth + 1) && within_limit(v, depth + 1))
            }
            Yaml::Tagged(_, v) => within_limit(v, depth),
            _ => true,
        }
    }
    if !docs.iter().all(|doc| within_limit(doc, 0)) {
        return Err(DEPTH);
    }
    Ok(docs)
}

/// Parses only the leading YAML front matter (`---` ... `---`) without parsing
/// the Markdown body. Returns an empty vec when there is no valid front matter.
pub fn parse_front_matter(text: &str) -> Vec<Property> {
    let Some((body, _)) = extract_front_matter(text) else {
        return Vec::new();
    };
    let Ok(docs) = load_yaml(body) else {
        return Vec::new();
    };
    let Some(doc) = docs.first() else {
        return Vec::new();
    };
    extract_properties(doc)
}

pub(crate) fn extract_front_matter(text: &str) -> Option<(&str, &str)> {
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first_end = s.find('\n')?;
    let first_line = s[..first_end].trim_end_matches(['\r', ' ', '\t']);
    if first_line != "---" {
        return None;
    }
    let rest = &s[first_end + 1..];
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n', ' ', '\t']);
        if trimmed == "---" {
            return Some((&rest[..pos], &rest[pos + line.len()..]));
        }
        pos += line.len();
    }
    let tail = rest[pos..].trim_end_matches(['\r', ' ', '\t']);
    if tail == "---" {
        return Some((&rest[..pos], ""));
    }
    None
}

fn extract_properties(doc: &Yaml) -> Vec<Property> {
    let Some(map) = doc.as_mapping() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(map.len());
    for (k, v) in map {
        let Some(key) = yaml_scalar_string(k) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        out.push(Property {
            key,
            value: yaml_prop_value(v),
        });
    }
    out
}

fn yaml_scalar_string(v: &Yaml) -> Option<String> {
    if let Some(s) = v.as_str() {
        Some(s.to_string())
    } else if let Some(i) = v.as_integer() {
        Some(i.to_string())
    } else if let Some(f) = v.as_floating_point() {
        Some(f.to_string())
    } else {
        v.as_bool()
            .map(|b| if b { "true" } else { "false" }.to_string())
    }
}

fn yaml_value_string(v: &Yaml) -> String {
    yaml_prop_value(v).to_text()
}

fn yaml_prop_value(v: &Yaml) -> PropValue {
    if v.is_null() {
        PropValue::Null
    } else if let Some(b) = v.as_bool() {
        PropValue::Bool(b)
    } else if let Some(i) = v.as_integer() {
        PropValue::Number(i.to_string())
    } else if let Some(f) = v.as_floating_point() {
        PropValue::Number(f.to_string())
    } else if let Some(s) = v.as_str() {
        PropValue::Text(s.to_string())
    } else if let Some(seq) = v.as_vec() {
        let items = seq.iter().map(yaml_value_string).collect();
        PropValue::List(items)
    } else if let Some(map) = v.as_mapping() {
        let pairs: Vec<String> = map
            .iter()
            .filter_map(|(k, val)| {
                let key = yaml_scalar_string(k)?;
                Some(format!("{key}: {}", yaml_value_string(val)))
            })
            .collect();
        PropValue::Text(pairs.join(", "))
    } else {
        PropValue::Null
    }
}

fn front_matter(raw: &str, note: &mut Note, tags: &mut HashSet<String>) {
    let Some((body, _)) = extract_front_matter(raw) else {
        return;
    };
    let Ok(docs) = load_yaml(body) else {
        return;
    };
    let Some(doc) = docs.first() else { return };
    note.properties = extract_properties(doc);
    for (keys, out, seen) in [
        (["tags", "tag"], &mut note.tags, tags),
        (["aliases", "alias"], &mut note.aliases, &mut HashSet::new()),
    ] {
        for key in keys {
            if let Some(v) = doc.as_mapping_get(key) {
                yaml_strings(v, out, seen);
            }
        }
    }
}

fn yaml_strings(v: &Yaml, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    if let Some(seq) = v.as_vec() {
        for item in seq {
            yaml_strings(item, out, seen);
        }
    } else if let Some(s) = v.as_str() {
        for part in s.split(',') {
            push_unique(out, seen, part);
        }
    } else if let Some(i) = v.as_integer() {
        push_unique(out, seen, &i.to_string());
    }
}

/// Byte offsets of line starts, to turn comrak's 1-based line and byte column into
/// offsets. Like comrak, a line ends at `\n`, `\r\n` or a lone `\r`.
struct LineStarts(Vec<usize>);

impl LineStarts {
    fn new(text: &str) -> Self {
        let b = text.as_bytes();
        let mut v = vec![0];
        for (i, &c) in b.iter().enumerate() {
            if c == b'\n' || (c == b'\r' && b.get(i + 1) != Some(&b'\n')) {
                v.push(i + 1);
            }
        }
        LineStarts(v)
    }

    fn offset(&self, lc: comrak::nodes::LineColumn, text: &str) -> usize {
        let line = self
            .0
            .get(lc.line.saturating_sub(1))
            .copied()
            .unwrap_or(text.len());
        let mut at = (line + lc.column.saturating_sub(1)).min(text.len());
        // Callers slice `text` with it, so a bad column must not land inside a char.
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    fn range(&self, sp: Sourcepos, text: &str) -> Range<usize> {
        let start = self.offset(sp.start, text);
        let mut end = (self.offset(sp.end, text) + 1).min(text.len()).max(start);
        while !text.is_char_boundary(end) {
            end += 1;
        }
        start..end
    }
}

pub struct SecretPart<'a> {
    pub range: Range<usize>,
    pub hint: Option<String>,
    pub armor: &'a str,
}

fn part_hint(info: &str) -> Option<String> {
    let mut chars = info
        .trim()
        .strip_prefix("hint=\"")?
        .strip_suffix('"')?
        .chars();
    let mut hint = String::new();
    while let Some(c) = chars.next() {
        hint.push(match c {
            '\\' => match chars.next()? {
                escaped @ ('"' | '\\') => escaped,
                _ => return None,
            },
            '"' | '\r' | '\n' => return None,
            _ => c,
        });
    }
    (hint.chars().count() <= 100).then_some(hint)
}

/// Puts each secret part that only `side` changed into `base` and `other` too, so that a
/// merge never sees it as a change on both sides.
pub fn carry_parts<'a>(
    mut base: Cow<'a, str>,
    mut other: Cow<'a, str>,
    side: &str,
) -> (Cow<'a, str>, Cow<'a, str>) {
    let fences = |text: &str| -> Vec<Range<usize>> {
        let parts = secret_parts(text);
        parts.into_iter().map(|p| p.range).collect()
    };
    let (from, to) = (fences(&base), fences(side));
    if from.is_empty() || from.len() != to.len() {
        return (base, other);
    }
    for i in (0..from.len()).rev() {
        let (old, new) = (base[from[i].clone()].to_owned(), &side[to[i].clone()]);
        if old == new
            || side.contains(&old)
            || base.contains(new)
            || base.matches(&old).count() != 1
        {
            continue;
        }
        let held = fences(&other);
        if let [at] = &held
            .into_iter()
            .filter(|r| other[r.clone()] == old)
            .collect::<Vec<_>>()[..]
        {
            other.to_mut().replace_range(at.clone(), new);
            base.to_mut().replace_range(from[i].clone(), new);
        }
    }
    (base, other)
}

pub fn secret_parts(text: &str) -> Vec<SecretPart<'_>> {
    if !text.contains("```secret") {
        return vec![];
    }
    let arena = Arena::new();
    let root = parse_document(&arena, text, &options());
    let lines = LineStarts::new(text);
    root.children()
        .filter_map(|child| {
            let ast = child.data.borrow();
            if !matches!(ast.value, NodeValue::CodeBlock(_)) {
                return None;
            }
            let range = lines.range(ast.sourcepos, text);
            let (head, rest) = text[range.clone()].split_once('\n')?;
            let info = head.strip_prefix("```secret")?;
            if !info.is_empty() && !info.starts_with(char::is_whitespace) {
                return None;
            }
            let armor = rest.trim_end().strip_suffix("```")?;
            if !armor.ends_with('\n') {
                return None;
            }
            let mut rows = armor.lines();
            if rows.next()? != "-----BEGIN AGE ENCRYPTED FILE-----"
                || rows.next_back()? != "-----END AGE ENCRYPTED FILE-----"
                || rows.clone().next().is_none()
                || !rows.all(|row| {
                    !row.is_empty()
                        && row.len() <= 64
                        && row
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
                })
            {
                return None;
            }
            Some(SecretPart {
                range,
                hint: part_hint(info),
                armor,
            })
        })
        .collect()
}

pub fn without_secret_parts(text: &str) -> std::borrow::Cow<'_, str> {
    let parts = secret_parts(text);
    if parts.is_empty() {
        return text.into();
    }
    let mut clean = String::with_capacity(text.len());
    let mut from = 0;
    for part in parts {
        clean.push_str(&text[from..part.range.start]);
        from = part.range.end;
        clean.extend(text[part.range].chars().filter(|c| *c == '\n'));
    }
    clean.push_str(&text[from..]);
    clean.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "---\ntags: [project, hpc]\naliases:\n  - Ckpt\n---\n# Checkpoint I/O\n\nTraces show #io/metadata and not #123 or a#b.\n\n## Cost model\n\n- one [[Mohan 2021#Figure 4|figure 4]]\n- two ![[plot.png]]\n\nA claim. ^claim1\n\n> [!question] Why\n> Ask about [[Weekly sync]].\n\n```\n#notatag [[notalink]]\n```\n";

    #[test]
    fn a_lone_carriage_return_ends_a_line() {
        for text in ["\r\u{e9}\n\n ^\n\u{1f642}", "a\rb\r\r# H\r\u{1f642} x\r"] {
            let n = parse(text);
            for b in &n.blocks {
                assert!(text.is_char_boundary(b.range.start) && text.is_char_boundary(b.range.end));
            }
        }
        let n = parse("a\r\r# Head\r");
        let heading = n
            .blocks
            .iter()
            .find(|b| b.kind == BlockKind::Heading)
            .unwrap();
        assert_eq!(&"a\r\r# Head\r"[heading.range.clone()], "# Head");
    }

    #[test]
    fn reads_tags_aliases_and_headings() {
        let n = parse(NOTE);
        assert_eq!(n.tags, ["project", "hpc", "io/metadata"]);
        assert_eq!(n.aliases, ["Ckpt"]);
        let h: Vec<_> = n
            .headings
            .iter()
            .map(|h| (h.level, h.text.as_str()))
            .collect();
        assert_eq!(h, [(1, "Checkpoint I/O"), (2, "Cost model")]);
        assert_eq!(&NOTE[n.headings[1].range.clone()], "## Cost model");
    }

    #[test]
    fn reads_links_and_embeds() {
        let n = parse(NOTE);
        let l: Vec<_> = n
            .links
            .iter()
            .map(|l| (l.target.as_str(), l.embed))
            .collect();
        assert_eq!(
            l,
            [
                ("Mohan 2021", false),
                ("plot.png", true),
                ("Weekly sync", false)
            ]
        );
        assert_eq!(
            n.links[0].subpath,
            Some(Subpath::Heading("Figure 4".into()))
        );
        assert_eq!(n.links[0].alias.as_deref(), Some("figure 4"));
    }

    #[test]
    fn a_nested_footnote_keeps_the_id_on_its_quote_or_list_item() {
        for (kind, block) in [
            (
                BlockKind::Quote,
                "> First[^f].\n>\n> [^f]: Footnote.\n>\n> Last.",
            ),
            (
                BlockKind::ListItem,
                "- First[^f].\n\n  [^f]: Footnote.\n\n  Last.",
            ),
        ] {
            for suffix in [" ^q\n", "\n\n^q\n"] {
                let text = format!("{block}{suffix}");
                let note = parse(&text);
                assert_eq!(note.block_ids, [("q".into(), 0)], "{text}");
                assert_eq!(note.blocks[0].kind, kind);
                assert!(text[note.blocks[0].range.clone()].contains("Last."));
            }
        }
    }

    #[test]
    fn block_id_lookup_checks_at_most_logarithmically_many_ranges() {
        let mut text = String::from("First[^f].\n\n[^f]: Footnote.\n\n");
        for i in 0..5000 {
            text.push_str(&format!("An entry. ^item{i}\n\n"));
        }
        BLOCK_PROBES.set(0);
        let note = parse(&text);
        assert_eq!(note.block_ids.len(), 5000);
        assert!(note.blocks.is_sorted_by_key(|b| b.range.start));
        for (i, (id, block)) in note.block_ids.iter().enumerate() {
            assert_eq!(id, &format!("item{i}"));
            assert!(text[note.blocks[*block].range.clone()].contains(id));
        }
        let probes = BLOCK_PROBES.get();
        assert!(probes <= 5000 * 15, "{probes} range checks");
        assert_eq!(block_for_id(&note.blocks, text.len()), None);
    }

    #[test]
    fn reads_blocks_and_block_ids() {
        let n = parse(NOTE);
        let kinds: Vec<_> = n.blocks.iter().map(|b| b.kind).collect();
        use BlockKind::*;
        assert_eq!(
            kinds,
            [
                Heading, Paragraph, Heading, ListItem, ListItem, Paragraph, Callout, Code
            ]
        );
        let (id, i) = &n.block_ids[0];
        assert_eq!(id, "claim1");
        assert!(NOTE[n.blocks[*i].range.clone()].starts_with("A claim."));
        assert!(NOTE[n.blocks[3].range.clone()].starts_with("- one"));
    }

    #[test]
    fn block_id_alone_names_the_block_before() {
        let text = "| a | b |\n|---|---|\n| 1 | 2 |\n\n^tbl\n";
        let n = parse(text);
        let (id, i) = &n.block_ids[0];
        assert_eq!(id, "tbl");
        assert_eq!(n.blocks[*i].kind, BlockKind::Table);
    }

    fn link_targets(text: &str) -> Vec<String> {
        parse(text).links.into_iter().map(|l| l.target).collect()
    }

    #[test]
    fn no_links_in_front_matter_code_html_or_math() {
        assert_eq!(
            link_targets("---\naliases: [[foo]]\n---\n[[real]]\n"),
            ["real"]
        );
        assert_eq!(
            link_targets("> ```\n> [[q]]\n> ```\n\n[[real]]\n"),
            ["real"]
        );
        assert_eq!(
            link_targets("- item\n\n      [[ind]]\n\n[[real]]\n"),
            ["real"]
        );
        assert_eq!(
            link_targets("text\n\n    [[code]]\n\nafter [[real]]\n"),
            ["real"]
        );
        assert_eq!(
            link_targets("<pre>\n[[h]]\n</pre>\n\nmath $[[m]]$ and [[real]]\n"),
            ["real"]
        );
        assert_eq!(
            link_targets("`start\n[[inspan]]\nend` [[real]]\n"),
            ["real"]
        );
    }

    #[test]
    fn tag_needs_whitespace_before_it() {
        assert_eq!(parse("[[a]]#t1 **b**#t2 `c`#t3 x #ok\n").tags, ["ok"]);
    }

    #[test]
    fn front_matter_tags_as_comma_string() {
        let n = parse("---\ntags: a, b\n---\nbody #c\n");
        assert_eq!(n.tags, ["a", "b", "c"]);
    }

    #[test]
    fn front_matter_properties_preserve_order_and_types() {
        let text = "---\nstatus: in-progress\npriority: 2\nratio: 1.5\ndone: false\nlabels: [ui, perf]\nempty:\n---\n# Title\nBody\n";
        let n = parse(text);
        let fast = parse_front_matter(text);
        assert_eq!(n.properties, fast);
        assert_eq!(
            n.properties,
            vec![
                Property {
                    key: "status".into(),
                    value: PropValue::Text("in-progress".into()),
                },
                Property {
                    key: "priority".into(),
                    value: PropValue::Number("2".into()),
                },
                Property {
                    key: "ratio".into(),
                    value: PropValue::Number("1.5".into()),
                },
                Property {
                    key: "done".into(),
                    value: PropValue::Bool(false),
                },
                Property {
                    key: "labels".into(),
                    value: PropValue::List(vec!["ui".into(), "perf".into()]),
                },
                Property {
                    key: "empty".into(),
                    value: PropValue::Null,
                },
            ]
        );
        assert!(parse_front_matter("# No front matter\n---\nk: v\n---\n").is_empty());
        assert!(parse_front_matter("---\n: bad yaml [\n---\n").is_empty());
    }
}

#[test]
fn secret_fences_are_complete_top_level_units() {
    let armor = "-----BEGIN AGE ENCRYPTED FILE-----\nYWJj\n-----END AGE ENCRYPTED FILE-----\n";
    let fence = format!("{}\n{armor}```", r#"```secret hint="a \"b\" \\ c""#);
    let text = format!("above\n{fence}\nbelow");
    let parts = secret_parts(&text);
    assert_eq!(parts.len(), 1);
    assert_eq!(&text[parts[0].range.clone()], fence);
    assert_eq!(parts[0].armor, armor);
    assert_eq!(parts[0].hint.as_deref(), Some(r#"a "b" \ c"#));
    assert_eq!(without_secret_parts(&text), "above\n\n\n\n\n\nbelow");
    let bad_hint = fence.replace("hint=", "nohint=");
    assert!(matches!(
        secret_parts(&bad_hint).as_slice(),
        [SecretPart { hint: None, .. }]
    ));
    for bad in [
        fence.replace("YWJj", "<<<<<<< HEAD"),
        fence.trim_end_matches('`').to_string(),
        format!("> {}", fence.replace('\n', "\n> ")),
        format!("- {}", fence.replace('\n', "\n  ")),
        format!("````md\n{fence}\n````"),
    ] {
        assert!(secret_parts(&bad).is_empty());
        assert_eq!(without_secret_parts(&bad), bad);
    }
}
