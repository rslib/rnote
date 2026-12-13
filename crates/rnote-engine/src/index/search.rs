//! Obsidian search syntax over the index: words, quoted phrases, `-` to exclude,
//! and the `tag:`, `path:`, `file:` and `line:` operators.
//!
//! A word or phrase matches where a word starts, with case ignored, so `cat`
//! finds `Catalog` but not `concat`. FTS5 prefix queries give that rule for the
//! whole note, and the line check below uses the same rule, so every line match
//! is also an FTS candidate.

use std::io::{BufRead, BufReader};
use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::Value;

use crate::Result;
use crate::fsutil::open_in_vault;
use crate::vault::LARGE_FILE;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Words and phrases, each with `true` when it is excluded.
    pub terms: Vec<(String, bool)>,
    pub tags: Vec<(String, bool)>,
    pub paths: Vec<(String, bool)>,
    pub files: Vec<(String, bool)>,
    /// Groups of words and phrases that must share one line, or with `true` must not.
    pub lines: Vec<(Vec<String>, bool)>,
}

impl Query {
    fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.tags.is_empty()
            && self.paths.is_empty()
            && self.files.is_empty()
            && self.lines.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hit {
    pub path: String,
    /// 1-based line of the first match, when the query has words.
    pub line: Option<usize>,
    pub snippet: Option<String>,
}

/// Splits a query into tokens. Quotes and parentheses keep spaces inside one
/// token, and `\` keeps the next char literal; both stay in the token for `unquote`.
fn tokens(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quote, mut depth, mut escaped) = (false, 0usize, false);
    for c in q.chars() {
        if escaped {
            escaped = false;
            cur.push(c);
            continue;
        }
        match c {
            '\\' => {
                escaped = true;
                cur.push(c);
            }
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

/// Drops unescaped quotes and resolves `\` escapes.
fn unquote(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            '"' => {}
            c => out.push(c),
        }
    }
    out
}

fn line_group(v: &str) -> Vec<String> {
    let v = v.trim();
    match v.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        Some(inner) => tokens(inner)
            .iter()
            .map(|w| unquote(w))
            .filter(|w| !w.is_empty())
            .collect(),
        None => vec![unquote(v)],
    }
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
            Some(("path", v)) => out.paths.push((unquote(v).to_lowercase(), neg)),
            Some(("file", v)) => out.files.push((unquote(v).to_lowercase(), neg)),
            Some(("line", v)) => {
                let g = line_group(v);
                if !g.is_empty() {
                    out.lines.push((g, neg));
                }
            }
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

/// An FTS5 phrase for one word or phrase that matches where a word starts.
fn fts_term(t: &str) -> String {
    format!("\"{}\"*", t.replace('"', "\"\""))
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub(crate) fn run(c: &Connection, root: &Path, q: &Query, limit: usize) -> Result<Vec<Hit>> {
    if q.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let words: Vec<String> = q
        .terms
        .iter()
        .filter(|(_, n)| !n)
        .map(|(t, _)| t.to_lowercase())
        .collect();
    let groups: Vec<(Vec<String>, bool)> = q
        .lines
        .iter()
        .map(|(g, n)| (g.iter().map(|w| w.to_lowercase()).collect(), *n))
        .collect();
    let fts_words: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .chain(
            groups
                .iter()
                .filter(|(_, n)| !n)
                .flat_map(|(g, _)| g.iter().map(String::as_str)),
        )
        .collect();

    let mut sql = String::from("SELECT f.path FROM files f");
    let mut args: Vec<Value> = Vec::new();
    if !fts_words.is_empty() {
        let m = fts_words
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
    for (col, list) in [("f.path_fold", &q.paths), ("f.name_fold", &q.files)] {
        for (v, neg) in list {
            let cmp = if *neg { "=" } else { ">" };
            sql += &format!(" AND instr({col}, ?) {cmp} 0");
            args.push(Value::Text(v.clone()));
        }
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
    sql += if fts_words.is_empty() {
        " ORDER BY f.path"
    } else {
        " ORDER BY m.rank"
    };
    if groups.is_empty() {
        sql += " LIMIT ?";
        args.push(Value::Integer(limit as i64));
    }

    let mut st = c.prepare(&sql)?;
    let mut rows = st.query(rusqlite::params_from_iter(args))?;
    let mut hits = Vec::new();
    while hits.len() < limit
        && let Some(r) = rows.next()?
    {
        let path: String = r.get(0)?;
        if words.is_empty() && groups.is_empty() {
            hits.push(Hit {
                path,
                line: None,
                snippet: None,
            });
            continue;
        }
        if let Some((line, snippet)) = check_lines(root, &path, &words, &groups) {
            hits.push(Hit {
                path,
                line,
                snippet,
            });
        }
    }
    Ok(hits)
}

/// True when `needle` occurs in `hay` where a word starts. Both are lowercase.
fn word_start_match(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, _)| {
        hay[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

/// Reads `path` line by line and checks the line groups. `None` when the note
/// fails a group; else the first line holding a word, with a snippet.
fn check_lines(
    root: &Path,
    path: &str,
    words: &[String],
    groups: &[(Vec<String>, bool)],
) -> Option<(Option<usize>, Option<String>)> {
    let file = open_in_vault(root, path).ok();
    let file = file.filter(|f| f.metadata().is_ok_and(|m| m.len() <= LARGE_FILE));
    let Some(file) = file else {
        // A large or unreadable note still matched in FTS; it has no line to show.
        return groups.is_empty().then_some((None, None));
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut need: Vec<bool> = groups.iter().map(|(_, neg)| !neg).collect();
    let mut first = None;
    let mut n = 0;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        n += 1;
        let line = String::from_utf8_lossy(&buf);
        let lower = line.to_lowercase();
        for (i, (g, neg)) in groups.iter().enumerate() {
            if g.iter().all(|w| word_start_match(&lower, w)) {
                if *neg {
                    return None;
                }
                need[i] = false;
            }
        }
        if first.is_none() && words.iter().any(|w| word_start_match(&lower, w)) {
            let t = line.trim();
            first = Some((n, t[..t.floor_char_boundary(160)].to_string()));
        }
        let negs = groups.iter().any(|(_, neg)| *neg);
        if !negs && !need.contains(&true) && (first.is_some() || words.is_empty()) {
            break;
        }
    }
    if need.contains(&true) {
        return None;
    }
    let (line, snippet) = first.unzip();
    Some((line, snippet))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_operators_phrases_and_exclusions() {
        let q = parse_query(
            r#"aggregation "burst buffer" -draft tag:#hpc -path:Daily file:Mohan line:(open stall) -line:"red fox""#,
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
        assert_eq!(q.paths, [("daily".to_string(), true)]);
        assert_eq!(q.files, [("mohan".to_string(), false)]);
        assert_eq!(
            q.lines,
            [
                (vec!["open".to_string(), "stall".into()], false),
                (vec!["red fox".to_string()], true)
            ]
        );
    }

    #[test]
    fn escaped_quote_stays_in_the_phrase() {
        let q = parse_query(r#""say \"hi\" now" next"#);
        assert_eq!(
            q.terms,
            [
                ("say \"hi\" now".to_string(), false),
                ("next".into(), false)
            ]
        );
    }

    #[test]
    fn fts_terms_are_quoted() {
        assert_eq!(fts_term("io"), "\"io\"*");
        assert_eq!(fts_term("a \"b\""), "\"a \"\"b\"\"\"*");
    }

    #[test]
    fn word_start_rule() {
        assert!(word_start_match("the catalog", "cat"));
        assert!(word_start_match("(cat)", "cat"));
        assert!(!word_start_match("concat", "cat"));
        assert!(word_start_match("concat cat", "cat"));
        assert!(word_start_match("é cat", "cat"));
        assert!(!word_start_match("écat", "cat"));
    }
}
