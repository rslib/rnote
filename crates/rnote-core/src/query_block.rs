//! Bases-style `query` / `base` block parser and note table evaluator.

use std::cmp::Ordering;

const DEFAULT_LIMIT: usize = 50;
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
        limit: DEFAULT_LIMIT,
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
    let mut matched: Vec<&QueryNote> = notes
        .iter()
        .filter(|note| spec.filters.iter().all(|f| matches_filter(note, f)))
        .collect();

    let (sort_col, ascending) = spec
        .sort_by
        .as_ref()
        .map_or(("title", true), |(col, asc)| (col.as_str(), *asc));

    matched.sort_by(|a, b| {
        let av = note_column_value(a, sort_col).to_lowercase();
        let bv = note_column_value(b, sort_col).to_lowercase();
        let ord = if ascending { av.cmp(&bv) } else { bv.cmp(&av) };
        if ord == Ordering::Equal {
            a.path.cmp(&b.path)
        } else {
            ord
        }
    });

    let total = matched.len();
    matched.truncate(spec.limit);

    let rows = matched
        .into_iter()
        .map(|note| QueryRow {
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
        assert_eq!(spec.limit, 50);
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

    trait RowExt {
        fn title_or_path(&self) -> &str;
    }

    impl RowExt for QueryRow {
        fn title_or_path(&self) -> &str {
            self.cells.first().map(String::as_str).unwrap_or(&self.path)
        }
    }
}
