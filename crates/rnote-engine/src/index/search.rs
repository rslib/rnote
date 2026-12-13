//! Obsidian search syntax over the index: words, quoted phrases, `-` to exclude,
//! and the `tag:`, `path:`, `file:` and `line:` operators.

use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::Value;

use crate::Result;
use crate::vault::{LARGE_FILE, join};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Words and phrases, each with `true` when it is excluded.
    pub terms: Vec<(String, bool)>,
    pub tags: Vec<(String, bool)>,
    pub paths: Vec<(String, bool)>,
    pub files: Vec<(String, bool)>,
    /// Groups of words that must share one line.
    pub lines: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hit {
    pub path: String,
    /// 1-based line of the first match, when the query has words.
    pub line: Option<usize>,
    pub snippet: Option<String>,
}

/// Splits a query into tokens; quotes and parentheses keep spaces inside one token.
fn tokens(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quote, mut depth) = (false, 0usize);
    for c in q.chars() {
        match c {
            '"' => {
                quote = !quote;
                cur.push(c);
            }
            '(' if !quote => {
                depth += 1;
                cur.push(c);
            }
            ')' if !quote && depth > 0 => {
                depth -= 1;
                cur.push(c);
            }
            c if c.is_whitespace() && !quote && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(s);
    s.trim_matches('"').to_string()
}

pub fn parse_query(q: &str) -> Query {
    let mut out = Query::default();
    for t in tokens(q) {
        let (neg, t) = match t.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest.to_string()),
            _ => (false, t),
        };
        match t.split_once(':') {
            Some(("tag", v)) => out
                .tags
                .push((unquote(v).trim_start_matches('#').to_lowercase(), neg)),
            Some(("path", v)) => out.paths.push((unquote(v), neg)),
            Some(("file", v)) => out.files.push((unquote(v), neg)),
            Some(("line", v)) => out
                .lines
                .push(tokens(&unquote(v)).iter().map(|w| unquote(w)).collect()),
            _ => {
                let v = unquote(&t);
                if !v.is_empty() {
                    out.terms.push((v, neg));
                }
            }
        }
    }
    out
}

/// An FTS5 string for one word or phrase; a single word also matches as a prefix.
fn fts_term(t: &str) -> String {
    let q = format!("\"{}\"", t.replace('"', "\"\""));
    if t.contains(char::is_whitespace) {
        q
    } else {
        q + "*"
    }
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub(crate) fn run(c: &Connection, root: &Path, q: &Query, limit: usize) -> Result<Vec<Hit>> {
    let positive: Vec<&str> = q
        .terms
        .iter()
        .filter(|(_, n)| !n)
        .map(|(t, _)| t.as_str())
        .chain(q.lines.iter().flatten().map(String::as_str))
        .collect();
    let has_filter = !q.tags.is_empty() || !q.paths.is_empty() || !q.files.is_empty();
    if positive.is_empty() && !has_filter {
        return Ok(Vec::new());
    }

    let mut sql = String::from("SELECT f.path FROM files f");
    let mut args: Vec<Value> = Vec::new();
    if !positive.is_empty() {
        let m = positive
            .iter()
            .map(|t| fts_term(t))
            .collect::<Vec<_>>()
            .join(" AND ");
        sql += " JOIN (SELECT rowid AS rid, rank FROM fts WHERE fts MATCH ?) m ON m.rid = f.id";
        args.push(Value::Text(m));
    }
    sql += " WHERE 1";
    for (tag, neg) in &q.tags {
        let not = if *neg { "NOT " } else { "" };
        sql += &format!(
            " AND f.id {not}IN (SELECT file FROM tags WHERE tag = ? OR tag LIKE ? ESCAPE '\\')"
        );
        args.push(Value::Text(tag.clone()));
        args.push(Value::Text(format!("{}/%", like_escape(tag))));
    }
    for (p, neg) in &q.paths {
        let not = if *neg { "NOT " } else { "" };
        sql += &format!(" AND f.path {not}LIKE ? ESCAPE '\\'");
        args.push(Value::Text(format!("%{}%", like_escape(p))));
    }
    let negative: Vec<String> = q
        .terms
        .iter()
        .filter(|(_, n)| *n)
        .map(|(t, _)| fts_term(t))
        .collect();
    if !negative.is_empty() {
        sql += " AND f.id NOT IN (SELECT rowid FROM fts WHERE fts MATCH ?)";
        args.push(Value::Text(negative.join(" OR ")));
    }
    sql += if positive.is_empty() {
        " ORDER BY f.path"
    } else {
        " ORDER BY m.rank"
    };
    let post_filter = !q.files.is_empty() || !q.lines.is_empty();
    sql += " LIMIT ?";
    args.push(Value::Integer(if post_filter {
        limit.saturating_mul(8).max(200)
    } else {
        limit
    } as i64));

    let mut st = c.prepare(&sql)?;
    let paths: Vec<String> = st
        .query_map(rusqlite::params_from_iter(args), |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;

    let mut hits = Vec::new();
    for path in paths {
        if hits.len() >= limit {
            break;
        }
        let name = path.rsplit('/').next().unwrap_or(&path).to_lowercase();
        if !q
            .files
            .iter()
            .all(|(f, neg)| name.contains(&f.to_lowercase()) != *neg)
        {
            continue;
        }
        let text = read_small(root, &path);
        if !q.lines.is_empty() {
            let Some(text) = &text else { continue };
            let ok = q.lines.iter().all(|group| {
                text.lines().any(|l| {
                    let l = l.to_lowercase();
                    group.iter().all(|w| l.contains(&w.to_lowercase()))
                })
            });
            if !ok {
                continue;
            }
        }
        let (line, snippet) = text
            .as_deref()
            .and_then(|t| first_match(t, &positive))
            .unzip();
        hits.push(Hit {
            path,
            line,
            snippet,
        });
    }
    Ok(hits)
}

fn read_small(root: &Path, path: &str) -> Option<String> {
    let full = join(root, path)?;
    let meta = std::fs::metadata(&full).ok()?;
    if meta.len() > LARGE_FILE {
        return None;
    }
    std::fs::read_to_string(full).ok()
}

/// The first line holding any of `words`, cut to about 160 bytes on a char boundary.
fn first_match(text: &str, words: &[&str]) -> Option<(usize, String)> {
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    text.lines().enumerate().find_map(|(i, l)| {
        let ll = l.to_lowercase();
        lower.iter().any(|w| ll.contains(w.as_str())).then(|| {
            let t = l.trim();
            let mut end = t.len().min(160);
            while !t.is_char_boundary(end) {
                end -= 1;
            }
            (i + 1, t[..end].to_string())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_operators_phrases_and_exclusions() {
        let q = parse_query(
            r#"aggregation "burst buffer" -draft tag:#hpc -path:Daily file:mohan line:(open stall)"#,
        );
        assert_eq!(
            q.terms,
            [
                ("aggregation".to_string(), false),
                ("burst buffer".into(), false),
                ("draft".into(), true)
            ]
        );
        assert_eq!(q.tags, [("hpc".to_string(), false)]);
        assert_eq!(q.paths, [("Daily".to_string(), true)]);
        assert_eq!(q.files, [("mohan".to_string(), false)]);
        assert_eq!(q.lines, [vec!["open".to_string(), "stall".into()]]);
    }

    #[test]
    fn fts_terms_are_quoted() {
        assert_eq!(fts_term("io"), "\"io\"*");
        assert_eq!(fts_term("a \"b\""), "\"a \"\"b\"\"\"");
    }

    #[test]
    fn snippet_cut_keeps_char_boundary() {
        let line = "é".repeat(200);
        let (n, s) = first_match(&format!("x\n{line}"), &["é"]).unwrap();
        assert_eq!(n, 2);
        assert!(s.len() <= 160);
    }
}
