//! Bases-style `query` / `base` block parser and note table evaluator.

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::HashMap;

use crate::parse::{Note, parse_front_matter};
use crate::props::{
    PropNode, PropScalar, PropStep, parse_front_matter_tree, scalar_from_input, set_prop_at,
};
use crate::task::{TaskPriority, TaskStatus};

const MIN_LIMIT: usize = 1;
const MAX_LIMIT: usize = 500;
const DEFAULT_LIMIT: usize = 50;
const DEFAULT_COLUMNS: [&str; 4] = ["title", "status", "priority", "deadline"];

/// Parsed configuration for a note query block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuerySpec {
    pub filters: Vec<QueryFilter>,
    pub columns: Vec<String>,
    /// `(column, ascending)`: `true` for ascending, `false` for descending.
    pub sort_by: Option<(String, bool)>,
    /// The rows of a page, or all that a `view` gets.
    pub limit: Option<usize>,
    /// The file of `.rnote/lib` that draws the rows in place of the table.
    pub view: Option<String>,
    /// Shows the rows as cards in lanes in place of the table.
    pub board: Option<LaneSpec>,
}

/// The `board:` line of a query, such as `board: stage = idea, draft`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSpec {
    /// The property that says in which lane a note is.
    pub key: String,
    /// The lanes that always show, in their order. Without any, `status` has three.
    pub named: Vec<String>,
}

impl LaneSpec {
    /// True when the two values go in one lane, such as `doing` and `in-progress` of `status`.
    pub fn same_lane(&self, a: &str, b: &str) -> bool {
        self.lane_of(a) == self.lane_of(b)
    }

    /// The same text for each value of one lane.
    fn lane_of(&self, value: &str) -> String {
        let status = self.key.eq_ignore_ascii_case("status");
        match TaskStatus::parse(value).filter(|_| status) {
            Some(status) => status.as_str().to_string(),
            None => value.trim().to_lowercase(),
        }
    }
}

/// One value of the property of a [`LaneSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// The value as the first note of the lane or the query spells it, empty for none.
    pub value: String,
    /// The notes, as places in the values that [`lanes`] got.
    pub rows: Vec<usize>,
}

/// A single filter predicate with an optional negation flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryFilter {
    PropEq(String, String, bool),
    PropExists(String, bool),
    Tag(String, bool),
    PathPrefix(String, bool),
    Text(String, bool),
    /// Files of any of these kinds. Without such a filter a query lists only notes.
    Kind(Vec<FileKind>, bool),
}

/// What a vault file is, by its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Note,
    Sealed,
    Pdf,
    Image,
    Board,
    Other,
}

impl FileKind {
    const ALL: [FileKind; 6] = [
        FileKind::Note,
        FileKind::Sealed,
        FileKind::Pdf,
        FileKind::Image,
        FileKind::Board,
        FileKind::Other,
    ];

    pub fn of(path: &str) -> FileKind {
        if crate::is_sealed_path(path) {
            return FileKind::Sealed;
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
        match ext.to_ascii_lowercase().as_str() {
            "md" => FileKind::Note,
            "pdf" => FileKind::Pdf,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tiff" => FileKind::Image,
            "rboard" => FileKind::Board,
            _ => FileKind::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Note => "note",
            FileKind::Sealed => "sealed",
            FileKind::Pdf => "pdf",
            FileKind::Image => "image",
            FileKind::Board => "board",
            FileKind::Other => "file",
        }
    }

    /// The kinds that a word of `type:` names; `file` is every kind but a note.
    fn named(word: &str) -> Vec<FileKind> {
        let all = Self::ALL.into_iter();
        match word.trim().to_ascii_lowercase().as_str() {
            "any" => all.collect(),
            "file" => all.filter(|k| *k != FileKind::Note).collect(),
            word => all.filter(|k| k.as_str() == word).collect(),
        }
    }
}

/// What a query knows of a file that is not a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryFile {
    pub kind: FileKind,
    pub size: u64,
    /// Such as `2026-12-23 14:05`; empty when unknown.
    pub modified: String,
    /// The same moment in ns since 1970, to tell two changes in one minute apart.
    pub modified_ns: u128,
}

/// Note metadata evaluated against a [`QuerySpec`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryNote {
    pub path: String,
    pub title: String,
    pub props: Vec<(String, String)>,
    pub tags: Vec<String>,
    /// `None` for a note. For another file, `props` and `tags` come from its file note.
    pub file: Option<QueryFile>,
    /// The link targets of a file note: the first that names a file says whose properties
    /// this note holds. See [`file_note_targets`].
    pub holds: Vec<String>,
}

impl QueryNote {
    /// The note at `path` with the text `text`.
    pub fn read(path: &str, text: &str) -> QueryNote {
        let note = crate::parse(text);
        QueryNote {
            holds: file_note_targets(&note),
            tags: note.tags,
            props: note
                .properties
                .into_iter()
                .map(|p| (p.key, p.value.to_text()))
                .collect(),
            ..QueryNote::named(path)
        }
    }

    /// What the column `col` shows of this note.
    pub fn cell(&self, col: &str) -> String {
        if col.eq_ignore_ascii_case("title") {
            return self.title.clone();
        }
        if col.eq_ignore_ascii_case("path") {
            return self.path.clone();
        }
        if col.eq_ignore_ascii_case("tags") {
            return self.tags.join(", ");
        }
        if let Some(file) = &self.file {
            match col.to_ascii_lowercase().as_str() {
                "type" => return file.kind.as_str().to_string(),
                "size" => return size_text(file.size),
                "modified" => return file.modified.clone(),
                _ => {}
            }
        }
        self.props
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(col))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    /// Only what the path tells.
    pub fn named(path: &str) -> QueryNote {
        let name = path.rsplit('/').next().unwrap_or(path);
        let kind = FileKind::of(path);
        QueryNote {
            path: path.to_string(),
            title: match crate::strip_md(name) {
                "" => name.into(),
                title => title.into(),
            },
            file: (kind != FileKind::Note).then(|| QueryFile {
                kind,
                size: 0,
                modified: String::new(),
                modified_ns: 0,
            }),
            ..Default::default()
        }
    }
}

impl QuerySpec {
    pub fn names_kind(&self) -> bool {
        let is_kind = |f: &QueryFilter| matches!(f, QueryFilter::Kind(..));
        self.filters.iter().any(is_kind)
    }

    /// True when a `type:` filter keeps out every file of `kind`.
    pub fn never_takes(&self, kind: FileKind) -> bool {
        self.filters.iter().any(|f| match f {
            QueryFilter::Kind(kinds, negated) => kinds.contains(&kind) == *negated,
            _ => false,
        })
    }

    /// The rows or cards of a page.
    pub fn page_size(&self) -> usize {
        self.limit.unwrap_or(DEFAULT_LIMIT)
    }

    /// The row of `note`, with a cell for each column.
    pub fn row(&self, note: &QueryNote) -> QueryRow {
        QueryRow {
            path: note.path.clone(),
            cells: self.columns.iter().map(|col| note.cell(col)).collect(),
            file: note.file.clone(),
        }
    }

    /// True when `note` passes each filter. Without a `type:` filter only a note does, or any
    /// file with `any_kind`.
    pub fn matches(&self, note: &QueryNote, any_kind: bool) -> bool {
        (any_kind || note.file.is_none() || self.names_kind())
            && self.filters.iter().all(|f| matches_filter(note, f))
    }
}

/// A note as [`QuerySpec::row`] shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryRow {
    pub path: String,
    pub cells: Vec<String>,
    /// `None` for a note.
    pub file: Option<QueryFile>,
}

/// Parses a `query` or `base` block into a [`QuerySpec`].
pub fn parse_query_spec(src: &str) -> QuerySpec {
    let mut spec = QuerySpec {
        filters: Vec::new(),
        columns: DEFAULT_COLUMNS.iter().map(|s| (*s).to_string()).collect(),
        sort_by: None,
        limit: None,
        view: None,
        board: None,
    };

    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }

        if let Some(rest) =
            strip_directive(line, "filter:").or_else(|| strip_directive(line, "where:"))
        {
            for token in tokenize_preserving_quotes(rest) {
                if let Some(filter) = parse_filter_token(&token) {
                    spec.filters.push(filter);
                }
            }
        } else if let Some(rest) = strip_directive(line, "columns:") {
            let cols = parse_columns(rest);
            if !cols.is_empty() {
                spec.columns = cols;
            }
        } else if let Some(rest) = strip_directive(line, "sort:") {
            if let Some(sort) = parse_sort(rest) {
                spec.sort_by = Some(sort);
            }
        } else if let Some(rest) = strip_directive(line, "view:") {
            spec.view = Some(unquote(rest)).filter(|v| !v.is_empty());
        } else if let Some(rest) = strip_directive(line, "board:") {
            let key = split_unquoted(rest, '=').next().unwrap_or_default();
            let named = rest.get(key.len() + 1..).unwrap_or_default();
            let named = split_unquoted(named, ',').map(unquote);
            spec.board = Some(LaneSpec {
                key: unquote(key),
                named: named.filter(|v| !v.is_empty()).collect(),
            })
            .filter(|b| !b.key.is_empty());
        } else if let Some(rest) = strip_directive(line, "limit:") {
            if let Ok(n) = rest.trim().parse::<usize>() {
                spec.limit = Some(n.clamp(MIN_LIMIT, MAX_LIMIT));
            }
        } else {
            for token in tokenize_preserving_quotes(line) {
                if let Some(filter) = parse_filter_token(&token) {
                    spec.filters.push(filter);
                }
            }
        }
    }

    spec
}

/// The first rows of `spec`, up to its limit.
pub fn evaluate_query<N: Borrow<QueryNote>>(spec: &QuerySpec, notes: &[N]) -> Vec<QueryRow> {
    let found = query_matches(spec, notes).into_iter();
    let limit = spec.limit.unwrap_or(MAX_LIMIT);
    found.take(limit).map(|note| spec.row(note)).collect()
}

/// Puts each of `values` in its lane: the named lanes first, then the other values in the
/// order of a sort, then the lane of the empty ones. No value is left out, and there is
/// always a lane.
pub fn lanes(spec: &LaneSpec, values: &[&str]) -> Vec<Lane> {
    let mut out: Vec<Lane> = Vec::new();
    let mut place: HashMap<String, usize> = HashMap::new();
    let mut lane_at = |out: &mut Vec<Lane>, value: &str| {
        *place.entry(spec.lane_of(value)).or_insert_with(|| {
            out.push(Lane {
                value: value.trim().to_string(),
                rows: Vec::new(),
            });
            out.len() - 1
        })
    };
    for name in &spec.named {
        lane_at(&mut out, name);
    }
    let named = out.len();
    for (row, value) in values.iter().enumerate() {
        let at = lane_at(&mut out, value);
        out[at].rows.push(row);
    }
    if named == 0 && spec.key.eq_ignore_ascii_case("status") {
        for status in [TaskStatus::Todo, TaskStatus::InProgress, TaskStatus::Done] {
            lane_at(&mut out, status.as_str());
        }
    }
    if out.is_empty() {
        out.push(Lane {
            value: String::new(),
            rows: Vec::new(),
        });
    }
    let key = |lane: &Lane| SortKey::new(&spec.key, &lane.value);
    out[named..].sort_by(|a, b| match (key(a), key(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    });
    out
}

/// Every note that `spec` lists, in its order.
pub fn query_matches<'a, N: Borrow<QueryNote>>(
    spec: &QuerySpec,
    notes: &'a [N],
) -> Vec<&'a QueryNote> {
    let (sort_col, ascending) = spec
        .sort_by
        .as_ref()
        .map_or(("title", true), |(col, asc)| (col.as_str(), *asc));
    let mut matched: Vec<(Option<SortKey>, &QueryNote)> = notes
        .iter()
        .map(N::borrow)
        .filter(|note| spec.matches(note, false))
        .map(|note| {
            let key = match &note.file {
                Some(f) if sort_col.eq_ignore_ascii_case("size") => {
                    Some(SortKey::Number(f.size as f64))
                }
                _ => SortKey::new(sort_col, &note.cell(sort_col)),
            };
            (key, note)
        })
        .collect();

    matched.sort_by(|(ak, a), (bk, b)| {
        let ord = match (ak, bk) {
            (Some(ak), Some(bk)) if ascending => ak.cmp(bk),
            (Some(ak), Some(bk)) => bk.cmp(ak),
            // Notes without a value go last in both directions.
            _ => bk.is_some().cmp(&ak.is_some()),
        };
        ord.then_with(|| a.path.cmp(&b.path))
    });

    matched.into_iter().map(|(_, note)| note).collect()
}

/// `source` with its table sorted by `column`: the last `sort:` line changes, or a new one goes
/// at the end, with a line break after it when `source` ends with one. `None` when no `sort:` line can name the column.
pub fn set_query_sort(source: &str, column: &str, ascending: bool) -> Option<String> {
    let quote = if column.contains('"') { '\'' } else { '"' };
    let plain = !column.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
    let name = if plain {
        column.to_string()
    } else {
        format!("{quote}{column}{quote}")
    };
    let line = format!("sort: {name}{}", if ascending { "" } else { " desc" });
    let nl = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut at = 0;
    let mut old = None;
    for raw in source.split_inclusive('\n') {
        let text = raw.trim();
        if let Some(rest) = strip_directive(text, "sort:") {
            let start = at + raw.len() - raw.trim_start().len();
            // What follows a `#` is a note of the user and stays.
            let (_, tail) = crate::task::split_yaml_comment(rest);
            let note = tail.find(" #").map_or(0, |i| tail.len() - i);
            old = Some(start..start + text.len() - note);
        }
        at += raw.len();
    }
    let mut out = source.to_string();
    match old {
        Some(range) => out.replace_range(range, &line),
        None => {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(nl);
            }
            out.push_str(&line);
            if source.ends_with('\n') {
                out.push_str(nl);
            }
        }
    }
    (parse_query_spec(&out).sort_by == Some((column.to_string(), ascending))).then_some(out)
}

/// A note to make from the table of a query, all but its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRow {
    /// Empty for the root of the vault.
    pub folder: String,
    pub text: String,
    /// The filters that a name can still break.
    pub keeps_out: Vec<QueryFilter>,
}

impl NewRow {
    /// True when the table lists the note once it is at `path`.
    pub fn fits(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        let note = QueryNote {
            path: path.into(),
            title: crate::strip_md(name).into(),
            ..Default::default()
        };
        self.keeps_out.iter().all(|f| matches_filter(&note, f))
    }
}

/// The note that the table of `spec` lists once it has a name: in the folder of `path:` and
/// with the tags and properties that the query asks for. `None` when no name is sure to do,
/// such as for `type:pdf` or a word. `notes` tell which folders there are.
pub fn new_row<N: Borrow<QueryNote>>(spec: &QuerySpec, notes: &[N]) -> Option<NewRow> {
    let (mut folder, mut text, mut tags) = (String::new(), String::new(), Vec::new());
    let set = |text: &str, key: &str, node| set_prop_at(text, &[PropStep::Key(key.into())], node);
    let mut keys: Vec<&String> = Vec::new();
    for filter in &spec.filters {
        match filter {
            QueryFilter::PathPrefix(prefix, false) if prefix.len() > folder.len() => {
                folder = folder_of(prefix, notes)?;
            }
            QueryFilter::PropEq(key, value, false) => {
                let typed = PropNode::Scalar(scalar_from_input(value));
                // YAML reads `1.0` back as 1, so such a value stays text.
                let read = parse_front_matter(&set("", "v", typed.clone()));
                let same = read.first().is_some_and(|p| p.value.to_text() == *value);
                let node = match same {
                    true => typed,
                    false => PropNode::Scalar(PropScalar::Text(value.clone())),
                };
                let key = match keys.iter().find(|k| k.eq_ignore_ascii_case(key)) {
                    Some(same) => same,
                    None => {
                        keys.push(key);
                        key
                    }
                };
                text = set(&text, key, node);
            }
            QueryFilter::Tag(tag, false) => {
                tags.push(PropNode::Scalar(PropScalar::Text(tag.clone())));
            }
            _ => {}
        }
    }
    if !tags.is_empty() {
        let same = keys.iter().find(|k| k.eq_ignore_ascii_case("tags"));
        let key = same.map_or("tags", |k| k.as_str());
        text = set(&text, key, PropNode::List(tags));
    }
    let made = crate::parse(&text);
    let props = made.properties.into_iter();
    let note = QueryNote {
        path: match folder.as_str() {
            "" => ".md".into(),
            folder => format!("{folder}/.md"),
        },
        props: props.map(|p| (p.key, p.value.to_text())).collect(),
        tags: made.tags,
        ..Default::default()
    };
    if !spec.filters.iter().all(|f| matches_filter(&note, f)) {
        return None;
    }
    let by_name = |f: &&QueryFilter| {
        matches!(
            f,
            QueryFilter::Text(_, true) | QueryFilter::PathPrefix(_, true)
        )
    };
    Some(NewRow {
        folder,
        text,
        keeps_out: spec.filters.iter().filter(by_name).cloned().collect(),
    })
}

/// The folder that `prefix` names, as the vault spells it. One with no `/` at its end can
/// also be the start of a name, so it counts only when the vault has it.
fn folder_of<N: Borrow<QueryNote>>(prefix: &str, notes: &[N]) -> Option<String> {
    let name = prefix.trim_end_matches('/');
    let ok = |part: &str| !part.is_empty() && !part.starts_with('.') && !part.contains('\\');
    if !name.split('/').all(ok) {
        return None;
    }
    let depth = name.split('/').count();
    let known = notes.iter().map(N::borrow).find_map(|n| {
        let (end, _) = n.path.match_indices('/').nth(depth - 1)?;
        let folder = &n.path[..end];
        (folder.to_lowercase() == name.to_lowercase()).then(|| folder.to_string())
    });
    known.or_else(|| prefix.ends_with('/').then(|| name.to_string()))
}

/// The column that draws a small picture of an image or a PDF.
pub const PREVIEW_COLUMN: &str = "preview";

/// True when a cell of `column` shows a property, which [`cell_edit`] can change. `file`
/// says that the row is not a note, so its type, size and date come from the disk.
pub fn is_property_column(column: &str, file: bool) -> bool {
    let of_file = ["type", "size", "modified", ABOUT];
    let is = |names: &[&str]| names.iter().any(|c| column.eq_ignore_ascii_case(c));
    !is(&["title", "path", "tags", PREVIEW_COLUMN]) && !(file && is(&of_file))
}

/// The property that marks a file note, a note that holds the properties of another file.
const ABOUT: &str = "about";

/// The link targets of `note` when it is a file note: one with `about: file` or a paper
/// note, which stands for the first PDF it links.
pub fn file_note_targets(note: &Note) -> Vec<String> {
    let has = |key: &str, test: fn(&str) -> bool| {
        note.properties
            .iter()
            .any(|p| p.key.eq_ignore_ascii_case(key) && test(&p.value.to_text()))
    };
    let about = has(ABOUT, |v| v.trim().eq_ignore_ascii_case("file"));
    if !about && !has("citekey", |v| !v.is_empty()) {
        return Vec::new();
    }
    let targets = note.links.iter().map(|l| l.target.as_str());
    targets
        .filter(|t| match FileKind::of(t) {
            FileKind::Pdf => true,
            FileKind::Note => false,
            _ => about,
        })
        .map(str::to_string)
        .collect()
}

/// The text of a new file note for the vault file `path`. `None` when no link can carry
/// the path.
pub fn file_note(path: &str) -> Option<String> {
    if path.contains(['#', '|', '[', ']', '^']) {
        return None;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    Some(format!(
        "---\n{ABOUT}: file\n---\n\n# {name}\n\n[[{path}]]\n"
    ))
}

/// `size` in bytes as a short text, such as `1.4 MB`.
fn size_text(size: u64) -> String {
    let mut value = size as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1000.0 {
            break;
        }
        (value, unit) = (value / 1000.0, next);
    }
    if unit == "B" || value >= 100.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// Why a cell edit writes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellRefusal {
    /// The property no longer reads what the cell showed.
    Changed,
    /// The value does not fit in one line of text, such as a map or a list of lists.
    Complex,
}

/// The property to set, or to remove when the node is `None`.
pub type CellEdit = (String, Option<PropNode>);

/// What typing `typed` over a cell of `column` that showed `was` does to the note `text`.
/// Empty text removes the property. A list takes its items with commas between them, and
/// text that only looks like a number stays text. `Ok(None)` when nothing changes.
pub fn cell_edit(
    text: &str,
    column: &str,
    was: &str,
    typed: &str,
) -> Result<Option<CellEdit>, CellRefusal> {
    let typed = typed.trim();
    if typed == was.trim() {
        return Ok(None);
    }
    let shown = parse_front_matter(text)
        .into_iter()
        .find(|p| p.key.eq_ignore_ascii_case(column))
        .map(|p| p.value.to_text());
    if shown.as_deref().unwrap_or_default() != was {
        return Err(CellRefusal::Changed);
    }
    let old = parse_front_matter_tree(text)
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(column));
    let Some((key, old)) = old else {
        return Ok(Some((
            column.to_string(),
            Some(PropNode::Scalar(scalar_from_input(typed))),
        )));
    };
    let new = match &old {
        PropNode::Map(_) => return Err(CellRefusal::Complex),
        PropNode::Scalar(PropScalar::Text(t)) if t.trim_end().contains(['\n', '\r']) => {
            return Err(CellRefusal::Complex);
        }
        PropNode::Scalar(old) => PropNode::Scalar(scalar_like(typed, Some(old))),
        PropNode::List(items) => {
            if key.eq_ignore_ascii_case("status") && TaskStatus::parse(typed).is_some() {
                return Err(CellRefusal::Complex);
            }
            let mut kept = Vec::with_capacity(items.len());
            for item in items {
                let PropNode::Scalar(scalar) = item else {
                    return Err(CellRefusal::Complex);
                };
                let shown = scalar.to_text();
                if shown.trim().is_empty() || shown.contains([',', '\n', '\r']) {
                    return Err(CellRefusal::Complex);
                }
                kept.push((shown.trim().to_string(), scalar));
            }
            let parts = typed.split(',').map(str::trim).filter(|s| !s.is_empty());
            let like = kept.first().map(|(_, s)| *s);
            // Each old item is used once, so `1` and `"1"` both keep their type.
            let new = parts.map(|part| {
                let same = kept.iter().position(|(shown, _)| shown == part);
                PropNode::Scalar(match same {
                    Some(i) => kept.remove(i).1.clone(),
                    None => scalar_like(part, like),
                })
            });
            PropNode::List(new.collect())
        }
    };
    let empty = typed.is_empty() || matches!(&new, PropNode::List(items) if items.is_empty());
    Ok(Some((key, (!empty).then_some(new))))
}

/// `typed` as a scalar, kept as text when the value it replaces was quoted text such as `"01"`.
fn scalar_like(typed: &str, old: Option<&PropScalar>) -> PropScalar {
    match old {
        Some(PropScalar::Text(t)) if !matches!(scalar_from_input(t), PropScalar::Text(_)) => {
            PropScalar::Text(typed.to_string())
        }
        _ => scalar_from_input(typed),
    }
}

/// What a value sorts by: a task word by its rank, then a number by its size, then text.
#[derive(Debug, PartialEq)]
enum SortKey {
    Rank(u8),
    Number(f64),
    Text(String),
}

impl SortKey {
    /// `None` for an empty value.
    fn new(column: &str, value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let rank = if column.eq_ignore_ascii_case("priority") {
            TaskPriority::parse(value).map(|p| p as u8)
        } else if column.eq_ignore_ascii_case("status") {
            TaskStatus::parse(value).map(|s| s as u8)
        } else {
            None
        };
        let number = || value.parse::<f64>().ok().filter(|n| n.is_finite());
        Some(match rank {
            Some(rank) => Self::Rank(rank),
            None => number().map_or_else(|| Self::Text(value.to_lowercase()), Self::Number),
        })
    }

    fn cmp(&self, other: &Self) -> Ordering {
        let kind = |k: &Self| match k {
            Self::Rank(_) => 0,
            Self::Number(_) => 1,
            Self::Text(_) => 2,
        };
        match (self, other) {
            (Self::Rank(a), Self::Rank(b)) => a.cmp(b),
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            _ => kind(self).cmp(&kind(other)),
        }
    }
}

fn strip_directive<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    if line.len() >= prefix.len()
        && line.is_char_boundary(prefix.len())
        && line[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(line[prefix.len()..].trim())
    } else {
        None
    }
}

/// Splits at each `at` that is not in an item in quotes. The quote of `'99` opens none.
fn split_unquoted(input: &str, at: char) -> impl Iterator<Item = &str> {
    let mut quote = None;
    let mut blank = true;
    let mut next = 0;
    let closes = move |from: usize, q: char| {
        let after = input[from..].split_once(q).map(|(_, after)| after);
        after.is_some_and(|s| {
            s.is_empty() || s.starts_with(|c: char| c.is_whitespace() || ",=".contains(c))
        })
    };
    input.split(move |ch: char| {
        next += ch.len_utf8();
        let ends = quote.is_none() && (ch == at || (at == ' ' && ch.is_whitespace()));
        if quote == Some(ch) {
            quote = None;
        } else if blank && (ch == '"' || ch == '\'') && closes(next, ch) {
            quote = Some(ch);
        }
        blank = ends || blank && ch.is_whitespace();
        ends
    })
}

fn tokenize_preserving_quotes(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;

    for ch in input.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' && quote.is_some() {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            current.push(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }

    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn unquote(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_filter_token(token: &str) -> Option<QueryFilter> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (negated, rest) = if let Some(tail) = trimmed.strip_prefix('-')
        && !tail.is_empty()
    {
        (true, tail)
    } else {
        (false, trimmed)
    };

    if let Some(prop_expr) = strip_directive(rest, "prop:") {
        if let Some((k, v)) = prop_expr.split_once('=') {
            let key = unquote(k);
            if !key.is_empty() {
                return Some(QueryFilter::PropEq(key, unquote(v), negated));
            }
        }
        let key = unquote(prop_expr);
        if !key.is_empty() {
            return Some(QueryFilter::PropExists(key, negated));
        }
        return None;
    }

    if let Some(words) = strip_directive(rest, "type:") {
        let kinds: Vec<FileKind> = unquote(words)
            .split(',')
            .flat_map(FileKind::named)
            .collect();
        if !kinds.is_empty() {
            return Some(QueryFilter::Kind(kinds, negated));
        }
    }

    if let Some(tag) = strip_directive(rest, "tag:") {
        let cleaned = unquote(tag).trim_start_matches('#').to_string();
        if !cleaned.is_empty() {
            return Some(QueryFilter::Tag(cleaned, negated));
        }
        return None;
    }

    if let Some(prefix) = strip_directive(rest, "path:") {
        let cleaned = unquote(prefix);
        if !cleaned.is_empty() {
            return Some(QueryFilter::PathPrefix(cleaned, negated));
        }
        return None;
    }

    let text = unquote(rest);
    if text.is_empty() {
        None
    } else {
        Some(QueryFilter::Text(text, negated))
    }
}

fn parse_columns(rest: &str) -> Vec<String> {
    let has_comma = |word| split_unquoted(word, ',').nth(1).is_some();
    let at = if split_unquoted(rest, ' ').any(has_comma) {
        ','
    } else {
        ' '
    };
    split_unquoted(rest, at)
        .map(unquote)
        .filter(|col| !col.is_empty())
        .collect()
}

fn parse_sort(rest: &str) -> Option<(String, bool)> {
    let tokens = tokenize_preserving_quotes(rest);
    let col = tokens
        .first()
        .map(|s| unquote(s))
        .filter(|s| !s.is_empty())?;
    let ascending = !matches!(
        tokens.get(1).map(|s| s.to_ascii_lowercase()).as_deref(),
        Some("desc" | "descending")
    );
    Some((col, ascending))
}

fn matches_filter(note: &QueryNote, filter: &QueryFilter) -> bool {
    let raw = match filter {
        QueryFilter::PropEq(key, val, _) => {
            let want_val = val.to_lowercase();
            note.props
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case(key) && v.to_lowercase() == want_val)
        }
        QueryFilter::PropExists(key, _) => {
            note.props.iter().any(|(k, _)| k.eq_ignore_ascii_case(key))
        }
        QueryFilter::Tag(tag, _) => {
            let want = tag.trim_start_matches('#').to_lowercase();
            note.tags.iter().any(|t| {
                let candidate = t.trim_start_matches('#').to_lowercase();
                candidate == want
                    || (candidate.starts_with(&want)
                        && candidate.as_bytes().get(want.len()) == Some(&b'/'))
            })
        }
        QueryFilter::PathPrefix(prefix, _) => {
            crate::fold(&note.path).starts_with(&*crate::fold(prefix))
        }
        QueryFilter::Kind(kinds, _) => {
            let kind = note.file.as_ref().map_or(FileKind::Note, |f| f.kind);
            kinds.contains(&kind)
        }
        QueryFilter::Text(needle, _) => {
            let q = needle.to_lowercase();
            note.title.to_lowercase().contains(&q)
                || note.path.to_lowercase().contains(&q)
                || note.tags.iter().any(|t| t.to_lowercase().contains(&q))
                || note
                    .props
                    .iter()
                    .any(|(k, v)| k.to_lowercase().contains(&q) || v.to_lowercase().contains(&q))
        }
    };

    let negated = match filter {
        QueryFilter::PropEq(_, _, n)
        | QueryFilter::PropExists(_, n)
        | QueryFilter::Tag(_, n)
        | QueryFilter::PathPrefix(_, n)
        | QueryFilter::Text(_, n)
        | QueryFilter::Kind(_, n) => *n,
    };
    if negated { !raw } else { raw }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_notes() -> Vec<QueryNote> {
        vec![
            QueryNote {
                path: "Projects/Alpha.md".into(),
                title: "Alpha".into(),
                props: vec![
                    ("status".into(), "open".into()),
                    ("priority".into(), "1".into()),
                    ("deadline".into(), "2026-12-30".into()),
                ],
                tags: vec!["work".into(), "rust".into()],
                ..Default::default()
            },
            QueryNote {
                path: "Projects/Beta.md".into(),
                title: "Beta".into(),
                props: vec![
                    ("status".into(), "done".into()),
                    ("priority".into(), "2".into()),
                ],
                tags: vec!["work".into(), "archive".into()],
                ..Default::default()
            },
            QueryNote {
                path: "Inbox/Gamma.md".into(),
                title: "Gamma".into(),
                props: vec![
                    ("status".into(), "open".into()),
                    ("priority".into(), "3".into()),
                ],
                tags: vec!["personal".into()],
                ..Default::default()
            },
        ]
    }

    #[test]
    fn a_view_names_what_draws_the_rows() {
        let spec = parse_query_spec("tag:bench\nview: charts/radar\ncolumns: title, score");
        assert_eq!(spec.view.as_deref(), Some("charts/radar"));
        assert_eq!(spec.filters.len(), 1);
        assert_eq!(parse_query_spec("view:\ntag:bench").view, None);
    }

    #[test]
    fn parses_defaults_and_shorthand_filters() {
        let spec = parse_query_spec(
            "tag:work -tag:archive prop:status=open prop:deadline path:Projects/ rust",
        );
        assert_eq!(
            spec.columns,
            vec!["title", "status", "priority", "deadline"]
        );
        assert_eq!(spec.limit, None);
        assert_eq!(spec.sort_by, None);
        assert_eq!(
            spec.filters,
            vec![
                QueryFilter::Tag("work".into(), false),
                QueryFilter::Tag("archive".into(), true),
                QueryFilter::PropEq("status".into(), "open".into(), false),
                QueryFilter::PropExists("deadline".into(), false),
                QueryFilter::PathPrefix("Projects/".into(), false),
                QueryFilter::Text("rust".into(), false),
            ]
        );
    }

    #[test]
    fn parses_directives_and_clamps_limit() {
        for columns in [
            r#"title "due date" "city, state""#,
            r#"title, "due date", "city, state""#,
        ] {
            let spec = parse_query_spec(&format!("columns: {columns}"));
            assert_eq!(spec.columns, ["title", "due date", "city, state"]);
        }
        let spec = parse_query_spec(
            "columns: The '90s, the '80s, status\nboard: when=class of '99, doing",
        );
        assert_eq!(spec.columns, ["The '90s", "the '80s", "status"]);
        assert_eq!(spec.board.unwrap().named, ["class of '99", "doing"]);
        let spec = parse_query_spec(r#"columns: "a b",c"#);
        assert_eq!(spec.columns, ["a b", "c"]);
        let src = r#"
filter: tag:Work -prop:archived
where: path:projects/ prop:status="in progress"
columns: title, status, tags, path
sort: priority desc
limit: 9999
"#;
        let spec = parse_query_spec(src);
        assert_eq!(spec.columns, vec!["title", "status", "tags", "path"]);
        assert_eq!(spec.sort_by, Some(("priority".into(), false)));
        assert_eq!(spec.limit, Some(500));
        assert_eq!(
            spec.filters,
            vec![
                QueryFilter::Tag("Work".into(), false),
                QueryFilter::PropExists("archived".into(), true),
                QueryFilter::PathPrefix("projects/".into(), false),
                QueryFilter::PropEq("status".into(), "in progress".into(), false),
            ]
        );

        assert_eq!(parse_query_spec("limit: 0").limit, Some(1));
    }

    #[test]
    fn evaluates_filters_case_insensitively_and_supports_negation() {
        let notes = sample_notes();

        let spec = parse_query_spec("tag:WORK -tag:archive prop:STATUS=OPEN");
        let rows = evaluate_query(&spec, &notes);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "Projects/Alpha.md");
        assert_eq!(rows[0].cells, vec!["Alpha", "open", "1", "2026-12-30"]);

        let no_deadline = parse_query_spec("-prop:deadline");
        let rows = evaluate_query(&no_deadline, &notes);
        assert_eq!(
            rows.iter().map(|r| r.title_or_path()).collect::<Vec<_>>(),
            vec!["Beta", "Gamma"]
        );

        let by_path = parse_query_spec("path:inbox/");
        assert_eq!(evaluate_query(&by_path, &notes).len(), 1);

        let by_text = parse_query_spec("gamma");
        assert_eq!(evaluate_query(&by_text, &notes).len(), 1);

        let utf8_text = parse_query_spec("über café");
        assert_eq!(utf8_text.filters.len(), 2);
        assert!(evaluate_query(&utf8_text, &notes).is_empty());
    }

    #[test]
    fn sorts_and_truncates_rows() {
        let notes = sample_notes();

        let default_sort = parse_query_spec("");
        let rows = evaluate_query(&default_sort, &notes);
        assert_eq!(
            rows.iter().map(|r| r.title_or_path()).collect::<Vec<_>>(),
            vec!["Alpha", "Beta", "Gamma"]
        );

        let asc = parse_query_spec("columns: title, priority\nsort: priority asc\nlimit: 2");
        let rows = evaluate_query(&asc, &notes);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].cells, vec!["Alpha", "1"]);
        assert_eq!(rows[1].cells, vec!["Beta", "2"]);

        let desc = parse_query_spec("columns: title, priority\nsort: priority desc\nlimit: 2");
        let rows = evaluate_query(&desc, &notes);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].cells, vec!["Gamma", "3"]);
        assert_eq!(rows[1].cells, vec!["Beta", "2"]);
    }

    #[test]
    fn a_limit_cuts_a_view_and_sets_the_pages_of_a_table() {
        let notes = sample_notes();
        let spec = parse_query_spec("limit: 2");
        assert_eq!(evaluate_query(&spec, &notes).len(), 2);
        assert_eq!(query_matches(&spec, &notes).len(), 3);
        assert_eq!(spec.page_size(), 2);
        assert_eq!(parse_query_spec("").page_size(), 50);
        let none = parse_query_spec("tag:nothing");
        assert!(query_matches(&none, &notes).is_empty());
    }

    fn order(column: &str, values: &[&str], src: &str) -> Vec<String> {
        let notes: Vec<_> = values
            .iter()
            .map(|v| QueryNote {
                path: format!("{v}.md"),
                title: (*v).into(),
                props: vec![(column.into(), v.trim_end_matches('_').into())],
                tags: vec![],
                ..Default::default()
            })
            .collect();
        let rows = evaluate_query(&parse_query_spec(src), &notes);
        rows.into_iter().map(|r| r.cells[0].clone()).collect()
    }

    #[test]
    fn sorts_numbers_by_size_task_words_by_rank_and_empty_values_last() {
        let years = ["10", "9", "_", "-1.5", "n/a"];
        assert_eq!(
            order("n", &years, "sort: n"),
            ["-1.5", "9", "10", "n/a", "_"]
        );
        assert_eq!(
            order("n", &years, "sort: n desc"),
            ["n/a", "10", "9", "-1.5", "_"]
        );
        let words = ["low", "urgent", "medium", "_", "high"];
        assert_eq!(
            order("priority", &words, "sort: priority"),
            ["urgent", "high", "medium", "low", "_"]
        );
        let words = ["done", "todo", "open", "in-progress", "backlog"];
        assert_eq!(
            order("status", &words, "sort: status"),
            ["backlog", "todo", "in-progress", "done", "open"]
        );
    }

    #[test]
    fn a_new_sort_replaces_the_last_sort_line_or_goes_at_the_end() {
        let set = |src, col, asc| set_query_sort(src, col, asc).unwrap();
        assert_eq!(set("", "year", true), "sort: year");
        assert_eq!(set("tag:a", "year", false), "tag:a\nsort: year desc");
        assert_eq!(set("tag:a\n", "year", true), "tag:a\nsort: year\n");
        assert_eq!(
            set(
                "sort: x\r\n  SORT: title desc\r\nlimit: 5",
                "due date",
                true
            ),
            "sort: x\r\n  sort: \"due date\"\r\nlimit: 5"
        );
        assert_eq!(set("a\r\nb\r\n", "x", true), "a\r\nb\r\nsort: x\r\n");
        assert_eq!(set("a\r\nb", "x", true), "a\r\nb\r\nsort: x");
        assert_eq!(
            set("sort: title desc # mine", "year", true),
            "sort: year # mine"
        );
        assert_eq!(
            set("sort: \"a # b\" # mine", "year", false),
            "sort: year desc # mine"
        );
        assert_eq!(
            set("sort: title # don't \"lose\" it", "year", true),
            "sort: year # don't \"lose\" it"
        );
        assert_eq!(set("sort: 'a'' # b' # c", "x", true), "sort: x # c");
        assert_eq!(set("sort: 'café'' # b' # c", "x", true), "sort: x # c");
        assert_eq!(set("", "a\"b c", true), "sort: 'a\"b c'");
        assert_eq!(set_query_sort("", "a\"b' c", true), None);
        assert_eq!(set_query_sort("", "a \\b", true), None);
    }

    #[test]
    fn a_cell_edit_keeps_the_type_and_the_key_of_the_property() {
        let text =
            "---\nStatus: open\ncode: \"01\"\nyear: 2024\nnote:\nlabels: [ui, \"7\", 8]\n---\nx\n";
        let edit = |col: &str, was: &str, typed: &str| cell_edit(text, col, was, typed);
        let one = |s| Some(PropNode::Scalar(s));
        let t = |s: &str| PropScalar::Text(s.into());
        let n = |s: &str| PropScalar::Number(s.into());
        assert_eq!(edit("status", "open", " open "), Ok(None));
        assert_eq!(
            edit("status", "open", "done"),
            Ok(Some(("Status".into(), one(t("done")))))
        );
        assert_eq!(
            edit("code", "01", "02"),
            Ok(Some(("code".into(), one(t("02")))))
        );
        assert_eq!(
            edit("year", "2024", "2025"),
            Ok(Some(("year".into(), one(n("2025")))))
        );
        assert_eq!(edit("year", "2024", ""), Ok(Some(("year".into(), None))));
        assert_eq!(
            edit("note", "", "a, b"),
            Ok(Some(("note".into(), one(t("a, b")))))
        );
        assert_eq!(
            edit("effort", "", "2h"),
            Ok(Some(("effort".into(), one(t("2h")))))
        );
        let list = [t("ui"), t("7"), n("8"), t("new")].map(PropNode::Scalar);
        assert_eq!(
            edit("labels", "ui, 7, 8", "ui, 7,, 8, new"),
            Ok(Some(("labels".into(), Some(PropNode::List(list.into())))))
        );
        assert_eq!(
            edit("labels", "ui, 7, 8", " , "),
            Ok(Some(("labels".into(), None)))
        );
        let twins = "---\nx: [1, \"1\", old]\n---\n";
        let list = [n("1"), t("1"), t("new")].map(PropNode::Scalar);
        assert_eq!(
            cell_edit(twins, "x", "1, 1, old", "1, 1, new"),
            Ok(Some(("x".into(), Some(PropNode::List(list.into())))))
        );
        assert_eq!(edit("year", "2023", "2025"), Err(CellRefusal::Changed));
        assert_eq!(edit("effort", "1h", "2h"), Err(CellRefusal::Changed));
    }

    #[test]
    fn a_cell_edit_refuses_what_one_line_of_text_would_damage() {
        assert_eq!(
            cell_edit(
                "---\nStatus: [todo, draft]\n---\n",
                "status",
                "todo, draft",
                "done"
            ),
            Err(CellRefusal::Complex)
        );
        let text = "---\nauthors:\n  - \"Smith, Ann\"\n  - Bo\nmeta:\n  k: v\ndeep: [[a], b]\nlong: |\n  one\n  two\n---\n";
        for (col, _) in parse_front_matter_tree(text) {
            let was = parse_front_matter(text)
                .into_iter()
                .find(|p| p.key == col)
                .map(|p| p.value.to_text())
                .unwrap();
            assert_eq!(
                cell_edit(text, &col, &was, "x"),
                Err(CellRefusal::Complex),
                "{col}"
            );
        }
        assert!(is_property_column("status", false) && !is_property_column("Tags", false));
    }

    trait RowExt {
        fn title_or_path(&self) -> &str;
    }

    impl RowExt for QueryRow {
        fn title_or_path(&self) -> &str {
            self.cells.first().map(String::as_str).unwrap_or(&self.path)
        }
    }

    fn file(path: &str, size: u64) -> QueryNote {
        QueryNote {
            path: path.into(),
            title: path.into(),
            file: Some(QueryFile {
                kind: FileKind::of(path),
                size,
                modified: "2026-12-23 09:00".into(),
                modified_ns: 0,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn type_lists_other_files_and_a_query_without_it_only_notes() {
        let mut all = sample_notes();
        let notes = all.len();
        all.extend([
            file("a.pdf", 1_400_000),
            file("b.PNG", 999),
            file("c.rboard", 20_000),
            file("d.bib", 250_000_000),
        ]);
        let paths = |src: &str| -> Vec<String> {
            let rows = evaluate_query(&parse_query_spec(src), &all);
            rows.into_iter().map(|r| r.path).collect()
        };
        assert_eq!(paths("").len(), notes);
        assert_eq!(paths("type:note").len(), notes);
        assert_eq!(paths("type:any").len(), notes + 4);
        assert_eq!(paths("type:pdf,Image"), ["a.pdf", "b.PNG"]);
        assert_eq!(paths("type:file -type:board"), ["a.pdf", "b.PNG", "d.bib"]);
        assert_eq!(
            paths("type:file\nsort: size desc"),
            ["d.bib", "a.pdf", "c.rboard", "b.PNG"]
        );
        assert_eq!(
            parse_query_spec("type:odd").filters,
            [QueryFilter::Text("type:odd".into(), false)]
        );
        let spec = parse_query_spec("type:file\ncolumns: type, size, modified, status");
        let cells: Vec<_> = evaluate_query(&spec, &all)
            .into_iter()
            .map(|r| r.cells.join("|"))
            .collect();
        assert_eq!(
            cells,
            [
                "pdf|1.4 MB|2026-12-23 09:00|",
                "image|999 B|2026-12-23 09:00|",
                "board|20.0 KB|2026-12-23 09:00|",
                "file|250 MB|2026-12-23 09:00|",
            ]
        );
    }

    #[test]
    fn type_size_and_date_are_read_only_on_files_and_properties_on_notes() {
        for column in ["type", "Size", "modified", "about"] {
            assert!(is_property_column(column, false));
            assert!(!is_property_column(column, true));
        }
        assert!(is_property_column("status", true));
        assert!(!is_property_column("preview", false));
    }

    #[test]
    fn a_file_note_names_its_file_and_other_notes_name_none() {
        let targets = |text: &str| file_note_targets(&crate::parse(text));
        let made = file_note("Papers/a b.pdf").unwrap();
        assert_eq!(targets(&made), ["Papers/a b.pdf"]);
        assert_eq!(file_note("a[1].pdf"), None);
        assert_eq!(
            targets("---\nabout: file\n---\n[[Other note.md]] ![[pic.png]]"),
            ["pic.png"]
        );
        assert_eq!(
            targets("---\ncitekey: x\n---\n![[fig.png]]\n\nPDF: [[x.pdf]] [[y.pdf]]"),
            ["x.pdf", "y.pdf"]
        );
        assert!(targets("---\nabout: me\n---\n[[x.pdf]]").is_empty());
        assert!(targets("[[x.pdf]]").is_empty());
    }

    #[test]
    fn a_board_line_names_the_property_and_its_lanes() {
        let board = |src: &str| parse_query_spec(src).board.map(|b| (b.key, b.named));
        let some = |key: &str, named: &[&str]| {
            let named = named.iter().map(|s| s.to_string()).collect();
            Some((key.to_string(), named))
        };
        assert_eq!(board("tag:work\nboard: status"), some("status", &[]));
        assert_eq!(
            board("board: \"my stage\" = first idea, \"Draft\",, final"),
            some("my stage", &["first idea", "Draft", "final"])
        );
        assert_eq!(
            board("board: \"a = b\" = \"x, y\", don't, 'p, q' , z"),
            some("a = b", &["x, y", "don't", "p, q", "z"])
        );
        assert_eq!(board("board:"), None);
        assert_eq!(board("board: = a"), None);
        assert_eq!(parse_query_spec("board: status").filters, []);
    }

    #[test]
    fn lanes_hold_each_row_once_and_show_the_ones_that_are_named() {
        let lay = |key: &str, named: &[&str], values: &[&str]| {
            let spec = LaneSpec {
                key: key.into(),
                named: named.iter().map(|s| s.to_string()).collect(),
            };
            let lanes = lanes(&spec, values).into_iter();
            lanes.map(|l| (l.value, l.rows)).collect::<Vec<_>>()
        };
        let lane = |value: &str, rows: &[usize]| (value.to_string(), rows.to_vec());
        assert_eq!(
            lay("Status", &[], &["", "doing", "in-progress", "waiting"]),
            [
                lane("todo", &[]),
                lane("doing", &[1, 2]),
                lane("done", &[]),
                lane("waiting", &[3]),
                lane("", &[0]),
            ]
        );
        assert_eq!(
            lay("stage", &["final", "idea", "Final"], &["Idea", "b", "a"]),
            [
                lane("final", &[]),
                lane("idea", &[0]),
                lane("a", &[2]),
                lane("b", &[1]),
            ]
        );
        assert_eq!(
            lay("score", &[], &["10", "9"]),
            [lane("9", &[1]), lane("10", &[0])]
        );
        assert_eq!(lay("stage", &[], &[]), [lane("", &[])]);
    }

    #[test]
    fn a_new_row_has_what_the_query_asks_for() {
        let row = |src: &str| {
            let row = new_row(&parse_query_spec(src), &sample_notes())?;
            Some((row.folder, row.text))
        };
        let made = |folder: &str, text: &str| Some((folder.to_string(), text.to_string()));
        assert_eq!(row(""), made("", ""));
        assert_eq!(
            row(
                "path:projects/ -prop:status=done prop:status=open prop:year=2024 tag:work tag:#rust\nsort: year"
            ),
            made(
                "Projects",
                "---\nstatus: open\nyear: 2024\ntags: [work, rust]\n---\n"
            )
        );
        assert_eq!(row("path:Projects"), made("Projects", ""));
        assert_eq!(row("path:New/Sub/"), made("New/Sub", ""));
        assert_eq!(
            row("path:Projects/ path:Projects/Old/ -draft"),
            made("Projects/Old", "")
        );
        assert_eq!(row("type:any -type:pdf"), made("", ""));
        assert_eq!(
            row("prop:Status=open prop:status=open"),
            made("", "---\nStatus: open\n---\n")
        );
        let quoted = row("prop:v=1.0 prop:\"due by\"=\"a: b\"").unwrap().1;
        assert_eq!(crate::parse(&quoted).properties.len(), 2);
    }

    #[test]
    fn a_new_row_knows_which_names_its_query_keeps_out() {
        let row = new_row(
            &parse_query_spec("path:Projects/ -draft -path:Projects/Old"),
            &sample_notes(),
        )
        .unwrap();
        assert!(row.fits("Projects/Plan.md"));
        assert!(!row.fits("Projects/My Draft.md"));
        assert!(!row.fits("Projects/Older.md"));
    }

    #[test]
    fn a_query_that_no_new_note_can_fit_has_no_new_row() {
        for src in [
            "type:pdf",
            "type:file",
            "-type:note",
            "kernel",
            "prop:rating",
            "path:Proj",
            "path:Projects/Al",
            "path:Projects/Alpha.md",
            "path:../",
            "path:a//b/",
            "path:.rnote/",
            "path:Projects/ path:Inbox/",
            "path:Projects/ -path:projects/",
            "prop:status=open prop:status=done",
            "prop:status=open -prop:status",
            "tag:work -tag:work",
            "tag:work -work",
            "prop:Tags=work tag:work",
            "prop:status=open prop:STATUS=done",
            "path:a\\b/",
        ] {
            let spec = parse_query_spec(src);
            assert_eq!(new_row(&spec, &sample_notes()), None, "{src}");
        }
    }
}
