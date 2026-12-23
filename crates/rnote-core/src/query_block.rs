//! Bases-style `query` / `base` block parser and note table evaluator.

use std::cmp::Ordering;

use crate::parse::parse_front_matter;
use crate::props::{PropNode, PropScalar, parse_front_matter_tree, scalar_from_input};
use crate::task::{TaskPriority, TaskStatus};

const MIN_LIMIT: usize = 1;
const MAX_LIMIT: usize = 500;
const DEFAULT_COLUMNS: [&str; 4] = ["title", "status", "priority", "deadline"];

/// Parsed configuration for a note query block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuerySpec {
    pub filters: Vec<QueryFilter>,
    pub columns: Vec<String>,
    /// `(column, ascending)`: `true` for ascending, `false` for descending.
    pub sort_by: Option<(String, bool)>,
    pub limit: usize,
}

/// A single filter predicate with an optional negation flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryFilter {
    PropEq(String, String, bool),
    PropExists(String, bool),
    Tag(String, bool),
    PathPrefix(String, bool),
    Text(String, bool),
}

/// Note metadata evaluated against a [`QuerySpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryNote {
    pub path: String,
    pub title: String,
    pub props: Vec<(String, String)>,
    pub tags: Vec<String>,
}

/// One projected result row produced by [`evaluate_query`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryRow {
    pub path: String,
    pub cells: Vec<String>,
}

/// Parses a `query` or `base` block into a [`QuerySpec`].
pub fn parse_query_spec(src: &str) -> QuerySpec {
    let mut spec = QuerySpec {
        filters: Vec::new(),
        columns: DEFAULT_COLUMNS.iter().map(|s| (*s).to_string()).collect(),
        sort_by: None,
        limit: MAX_LIMIT,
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
        } else if let Some(rest) = strip_directive(line, "limit:") {
            if let Ok(n) = rest.trim().parse::<usize>() {
                spec.limit = n.clamp(MIN_LIMIT, MAX_LIMIT);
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

/// Filters, sorts, truncates, and projects notes according to `spec`.
pub fn evaluate_query(spec: &QuerySpec, notes: &[QueryNote]) -> Vec<QueryRow> {
    evaluate_query_counted(spec, notes).0
}

/// Like [`evaluate_query`], with the count of notes that matched before `spec.limit` cut them.
pub fn evaluate_query_counted(spec: &QuerySpec, notes: &[QueryNote]) -> (Vec<QueryRow>, usize) {
    let (sort_col, ascending) = spec
        .sort_by
        .as_ref()
        .map_or(("title", true), |(col, asc)| (col.as_str(), *asc));
    let mut matched: Vec<(Option<SortKey>, &QueryNote)> = notes
        .iter()
        .filter(|note| spec.filters.iter().all(|f| matches_filter(note, f)))
        .map(|note| {
            (
                SortKey::new(sort_col, &note_column_value(note, sort_col)),
                note,
            )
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

    let total = matched.len();
    matched.truncate(spec.limit);

    let rows = matched
        .into_iter()
        .map(|(_, note)| QueryRow {
            path: note.path.clone(),
            cells: spec
                .columns
                .iter()
                .map(|col| note_column_value(note, col))
                .collect(),
        })
        .collect();
    (rows, total)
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

/// True when a cell of `column` shows a property, which [`cell_edit`] can change.
pub fn is_property_column(column: &str) -> bool {
    !["title", "path", "tags"]
        .iter()
        .any(|c| column.eq_ignore_ascii_case(c))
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
    let iter: Vec<&str> = if rest.contains(',') {
        rest.split(',').collect()
    } else {
        rest.split_whitespace().collect()
    };
    iter.into_iter()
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
            note.path.to_lowercase().starts_with(&prefix.to_lowercase())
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
        | QueryFilter::Text(_, n) => *n,
    };
    if negated { !raw } else { raw }
}

fn note_column_value(note: &QueryNote, col: &str) -> String {
    if col.eq_ignore_ascii_case("title") {
        return note.title.clone();
    }
    if col.eq_ignore_ascii_case("path") {
        return note.path.clone();
    }
    if col.eq_ignore_ascii_case("tags") {
        return note.tags.join(", ");
    }
    note.props
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(col))
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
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
            },
            QueryNote {
                path: "Projects/Beta.md".into(),
                title: "Beta".into(),
                props: vec![
                    ("status".into(), "done".into()),
                    ("priority".into(), "2".into()),
                ],
                tags: vec!["work".into(), "archive".into()],
            },
            QueryNote {
                path: "Inbox/Gamma.md".into(),
                title: "Gamma".into(),
                props: vec![
                    ("status".into(), "open".into()),
                    ("priority".into(), "3".into()),
                ],
                tags: vec!["personal".into()],
            },
        ]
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
        assert_eq!(spec.limit, 500);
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
        assert_eq!(spec.limit, 500);
        assert_eq!(
            spec.filters,
            vec![
                QueryFilter::Tag("Work".into(), false),
                QueryFilter::PropExists("archived".into(), true),
                QueryFilter::PathPrefix("projects/".into(), false),
                QueryFilter::PropEq("status".into(), "in progress".into(), false),
            ]
        );

        assert_eq!(parse_query_spec("limit: 0").limit, 1);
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
    fn the_counted_form_reports_the_matches_before_the_limit_cut_them() {
        let notes = sample_notes();
        let spec = parse_query_spec("limit: 2");
        let (rows, total) = evaluate_query_counted(&spec, &notes);
        assert_eq!((rows.len(), total), (2, 3));
        assert_eq!(rows, evaluate_query(&spec, &notes));
        let none = parse_query_spec("tag:nothing");
        assert_eq!(evaluate_query_counted(&none, &notes), (vec![], 0));
    }

    fn order(column: &str, values: &[&str], src: &str) -> Vec<String> {
        let notes: Vec<_> = values
            .iter()
            .map(|v| QueryNote {
                path: format!("{v}.md"),
                title: (*v).into(),
                props: vec![(column.into(), v.trim_end_matches('_').into())],
                tags: vec![],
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
        assert!(is_property_column("status") && !is_property_column("Tags"));
    }

    trait RowExt {
        fn title_or_path(&self) -> &str;
    }

    impl RowExt for QueryRow {
        fn title_or_path(&self) -> &str {
            self.cells.first().map(String::as_str).unwrap_or(&self.path)
        }
    }
}
