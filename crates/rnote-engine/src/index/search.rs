//! Obsidian search syntax over the index: words, quoted phrases, `-` to exclude,
//! and the `tag:`, `path:`, `file:` and `line:` operators.
//!
//! A word or phrase matches where a word starts, with case ignored, so `cat`
//! finds `Catalog` but not `concat`. FTS5 prefix queries give that rule for the
//! whole note, and the line check below uses the same rule, so every line match
//! is also an FTS candidate.

use std::collections::HashMap;
use std::io::{Read, Seek};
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
    /// Front matter property filters: `(key, optional value, negated)`.
    pub props: Vec<(String, Option<String>, bool)>,
    pub paths: Vec<(String, bool)>,
    pub files: Vec<(String, bool)>,
    /// Groups of words and phrases that must share one line, or with `true` must not.
    pub lines: Vec<(Vec<String>, bool)>,
}

impl Query {
    fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.tags.is_empty()
            && self.props.is_empty()
            && self.paths.is_empty()
            && self.files.is_empty()
            && self.lines.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hit {
    pub path: String,
    /// 1-based line of the first word match or, if none, the first positive line group.
    pub line: Option<usize>,
    /// 1-based page of the match for a PDF hit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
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
            Some(("prop", v)) => {
                let raw = unquote(v);
                if let Some((k, val)) = raw.split_once('=') {
                    let k = k.trim().to_lowercase();
                    if !k.is_empty() {
                        out.props.push((k, Some(val.trim().to_lowercase()), neg));
                    }
                } else {
                    let k = raw.trim().to_lowercase();
                    if !k.is_empty() {
                        out.props.push((k, None, neg));
                    }
                }
            }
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

/// The most matches a query ranks by relevance; a query with more comes back in path order.
const RANK_MAX: i64 = 5000;
/// Maximum matching pages returned for one PDF file.
const MAX_PDF_HITS_PER_FILE: usize = 3;

/// An FTS5 phrase for one word or phrase that matches where a word starts.
fn fts_term(t: &str) -> String {
    format!("\"{}\"*", t.replace('"', "\"\""))
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Runs `q`. `keep`, when given, drops paths before the limit counts them.
pub(crate) fn run(
    c: &Connection,
    root: &Path,
    q: &Query,
    limit: usize,
    keep: Option<&dyn Fn(&str) -> bool>,
) -> Result<Vec<Hit>> {
    if q.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let words: Vec<String> = q
        .terms
        .iter()
        .filter(|(_, n)| !n)
        .map(|(t, _)| fold(t))
        .collect();
    let groups: Vec<(Vec<String>, bool)> = q
        .lines
        .iter()
        .map(|(g, n)| (g.iter().map(|w| fold(w)).collect(), *n))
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

    // The filters on `f`, the same in each form of the query below.
    let mut filters = String::new();
    let mut fargs: Vec<Value> = Vec::new();
    for (tag, neg) in &q.tags {
        let not = if *neg { "NOT " } else { "" };
        filters += &format!(
            " AND f.id {not}IN (SELECT file FROM tags WHERE tag = ? OR tag LIKE ? ESCAPE '\\')"
        );
        fargs.push(Value::Text(tag.clone()));
        fargs.push(Value::Text(format!("{}/%", like_escape(tag))));
    }
    for (key, val, neg) in &q.props {
        let not = if *neg { "NOT " } else { "" };
        if let Some(val) = val {
            filters += &format!(
                " AND f.id {not}IN (SELECT file FROM properties WHERE key = ? AND val = ?)"
            );
            fargs.push(Value::Text(key.clone()));
            fargs.push(Value::Text(val.clone()));
        } else {
            filters += &format!(" AND f.id {not}IN (SELECT file FROM properties WHERE key = ?)");
            fargs.push(Value::Text(key.clone()));
        }
    }
    for (col, list) in [("f.path_fold", &q.paths), ("f.name_fold", &q.files)] {
        for (v, neg) in list {
            let cmp = if *neg { "=" } else { ">" };
            filters += &format!(" AND instr({col}, ?) {cmp} 0");
            fargs.push(Value::Text(v.clone()));
        }
    }
    let negative: Vec<String> = q
        .terms
        .iter()
        .filter(|(_, n)| *n)
        .map(|(t, _)| fts_term(t))
        .collect();
    if !negative.is_empty() {
        let neg = negative.join(" OR ");
        filters += " AND f.id NOT IN (SELECT rowid FROM fts WHERE fts MATCH ?)";
        fargs.push(Value::Text(neg.clone()));
        filters += " AND f.id NOT IN (SELECT p.file FROM pdf_pages p WHERE p.id IN (SELECT rowid FROM pdf_fts WHERE pdf_fts MATCH ?))";
        fargs.push(Value::Text(neg));
    }

    let mut args: Vec<Value> = Vec::new();
    let mut sql;
    if fts_words.is_empty() {
        sql = format!("SELECT f.path FROM files f WHERE 1{filters} ORDER BY f.path");
    } else {
        let m = fts_words
            .iter()
            .map(|t| fts_term(t))
            .collect::<Vec<_>>()
            .join(" AND ");
        // Ranking scores every word match before the filters run, so when the
        // words match too many notes the query takes them in index order,
        // which streams and stops at the limit. Only the words decide: a count
        // after the filters scans every word match, 170 ms at 100k notes.
        let n: i64 = c.query_row(
            "SELECT count(*) FROM (SELECT 1 FROM fts WHERE fts MATCH ?1 LIMIT ?2)",
            rusqlite::params![m, RANK_MAX + 1],
            |r| r.get(0),
        )?;
        sql = if n <= RANK_MAX {
            format!(
                "SELECT f.path FROM files f JOIN (SELECT rowid AS rid, rank FROM fts WHERE fts MATCH ?) m ON m.rid = f.id WHERE 1{filters} ORDER BY m.rank"
            )
        } else {
            format!(
                "SELECT f.path FROM fts CROSS JOIN files f ON f.id = fts.rowid WHERE fts MATCH ?{filters} ORDER BY fts.rowid"
            )
        };
        args.push(Value::Text(m));
    }
    args.extend(fargs);
    if !fts_words.is_empty() && groups.is_empty() && keep.is_none() {
        sql += " LIMIT ?";
        args.push(Value::Integer(limit as i64));
    }

    let mut st = c.prepare(&sql)?;
    let mut rows = st.query(rusqlite::params_from_iter(args))?;
    let mut hits = Vec::with_capacity(limit.min(64));
    let mut scratch = Scratch::default();
    while hits.len() < limit
        && let Some(r) = rows.next()?
    {
        let path = r.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
        if crate::vault::is_sealed(path) || keep.is_some_and(|k| !k(path)) {
            continue;
        }
        if words.is_empty() && groups.is_empty() {
            hits.push(Hit {
                path: path.to_string(),
                line: None,
                page: None,
                snippet: None,
            });
            continue;
        }
        if let Some((line, snippet)) = check_lines(root, path, &words, &groups, &mut scratch) {
            hits.push(Hit {
                path: path.to_string(),
                line,
                page: None,
                snippet,
            });
        }
    }
    let note_only_filters = q.tags.iter().any(|(_, neg)| !neg)
        || q.props.iter().any(|(_, _, neg)| !neg)
        || q.lines.iter().any(|(_, neg)| !neg);
    if hits.len() < limit && !words.is_empty() && !note_only_filters {
        run_pdf(c, q, &words, &negative, limit, keep, &mut hits)?;
    }
    Ok(hits)
}

fn run_pdf(
    c: &Connection,
    q: &Query,
    words: &[String],
    negative: &[String],
    limit: usize,
    keep: Option<&dyn Fn(&str) -> bool>,
    hits: &mut Vec<Hit>,
) -> Result<()> {
    let neg_lines: Vec<Vec<String>> = q
        .lines
        .iter()
        .filter(|(_, neg)| *neg)
        .map(|(g, _)| g.iter().map(|w| fold(w)).collect())
        .collect();
    let mut filters = String::new();
    let mut args = vec![Value::Text(
        words
            .iter()
            .map(|t| fts_term(t))
            .collect::<Vec<_>>()
            .join(" AND "),
    )];
    for (col, list) in [("f.path_fold", &q.paths), ("f.name_fold", &q.files)] {
        for (v, neg) in list {
            let cmp = if *neg { "=" } else { ">" };
            filters += &format!(" AND instr({col}, ?) {cmp} 0");
            args.push(Value::Text(v.clone()));
        }
    }
    let neg_terms: Vec<String> = q
        .terms
        .iter()
        .filter(|(_, neg)| *neg)
        .map(|(t, _)| fold(t))
        .collect();
    if !negative.is_empty() {
        filters += " AND f.id NOT IN (SELECT p.file FROM pdf_pages p WHERE p.id IN (SELECT rowid FROM pdf_fts WHERE pdf_fts MATCH ?))";
        args.push(Value::Text(negative.join(" OR ")));
    }
    let sql = format!(
        "SELECT f.id, f.path, p.page, p.text
         FROM (SELECT rowid AS rid, rank FROM pdf_fts WHERE pdf_fts MATCH ?) m
         JOIN pdf_pages p ON p.id = m.rid
         JOIN files f ON f.id = p.file
         WHERE 1{filters}
         ORDER BY m.rank, f.path, p.page"
    );
    let mut st = c.prepare(&sql)?;
    let mut rows = st.query(rusqlite::params_from_iter(args))?;
    let mut per_file: HashMap<String, usize> = HashMap::new();
    let mut excluded_files: HashMap<i64, bool> = HashMap::new();
    let mut pages_st = if neg_lines.is_empty() {
        None
    } else {
        Some(c.prepare_cached("SELECT text FROM pdf_pages WHERE file = ?1")?)
    };
    while hits.len() < limit
        && let Some(r) = rows.next()?
    {
        let file_id = r.get::<_, i64>(0)?;
        let path = r.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        if keep.is_some_and(|k| !k(path)) {
            continue;
        }
        if !neg_terms.is_empty() {
            let name = path.rsplit('/').next().unwrap_or(path);
            let stem = name
                .strip_suffix(".pdf")
                .or_else(|| name.strip_suffix(".PDF"))
                .unwrap_or(name);
            let folded_stem = fold(stem);
            if neg_terms.iter().any(|t| word_start_match(&folded_stem, t)) {
                continue;
            }
        }
        let count = per_file.get(path).copied().unwrap_or(0);
        if count >= MAX_PDF_HITS_PER_FILE {
            continue;
        }
        if let Some(pst) = pages_st.as_mut() {
            let excluded = if let Some(&cached) = excluded_files.get(&file_id) {
                cached
            } else {
                let mut prows = pst.query([file_id])?;
                let mut hit_neg = false;
                while let Some(pr) = prows.next()? {
                    let pt = pr.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                    if pt.lines().any(|line| {
                        let folded = fold(line);
                        neg_lines
                            .iter()
                            .any(|g| g.iter().all(|w| word_start_match(&folded, w)))
                    }) {
                        hit_neg = true;
                        break;
                    }
                }
                excluded_files.insert(file_id, hit_neg);
                hit_neg
            };
            if excluded {
                continue;
            }
        }
        let page = r.get::<_, i64>(2)? as usize;
        let text = r.get_ref(3)?.as_str().map_err(rusqlite::Error::from)?;
        let Some(snippet) = pdf_snippet(text, words) else {
            continue;
        };
        per_file.insert(path.to_string(), count + 1);
        hits.push(Hit {
            path: path.to_string(),
            line: None,
            page: Some(page),
            snippet: Some(snippet),
        });
    }
    Ok(())
}

fn pdf_snippet(text: &str, words: &[String]) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let folded = fold(trimmed);
        if words.iter().all(|w| word_start_match(&folded, w)) {
            if trimmed.len() <= 160 {
                return Some(trimmed.to_string());
            }
            let target = words
                .iter()
                .filter_map(|w| first_word_start_char(&folded, w))
                .min()
                .unwrap_or(0);
            let start_char = target.saturating_sub(40);
            let start_byte = trimmed
                .char_indices()
                .nth(start_char)
                .map_or(0, |(idx, _)| idx);
            let rest = &trimmed[start_byte..];
            return Some(rest[..rest.floor_char_boundary(160)].to_string());
        }
    }
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let folded = fold(&flat);
    if !words.iter().all(|w| word_start_match(&folded, w)) {
        return None;
    }
    let target = words
        .iter()
        .filter_map(|w| first_word_start_char(&folded, w))
        .min()
        .unwrap_or(0);
    let start_char = target.saturating_sub(40);
    let mut byte_start = flat
        .char_indices()
        .nth(start_char)
        .map_or(0, |(idx, _)| idx);
    if start_char > 0
        && let Some(space) = flat[byte_start..].find(' ')
    {
        let next = byte_start + space + 1;
        let target_byte = flat
            .char_indices()
            .nth(target)
            .map_or(byte_start, |(i, _)| i);
        if next <= target_byte {
            byte_start = next;
        }
    }
    let slice = &flat[byte_start..];
    Some(slice[..slice.floor_char_boundary(160)].trim().to_string())
}

fn first_word_start_char(hay: &str, needle: &str) -> Option<usize> {
    hay.match_indices(needle)
        .find(|(i, _)| {
            hay[..*i]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric())
        })
        .map(|(i, _)| hay[..i].chars().count())
}

/// Lowercase for matching. Final sigma becomes sigma, since a query word may end
/// where the note's word goes on ("ΟΣ" lowercases to "ος", "ΟΣΜΗ" to "οσμη").
fn fold(s: &str) -> String {
    let l = s.to_lowercase();
    if l.contains('ς') {
        l.replace('ς', "σ")
    } else {
        l
    }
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

/// Buffers one search reuses for every file it reads, so a query costs a fixed
/// number of allocations however many lines it scans.
#[derive(Default)]
struct Scratch {
    chunk: Vec<u8>,
    lower: String,
    need: Vec<bool>,
}

/// The read size of the line scanner; a longer line grows the buffer to fit it.
const CHUNK: usize = 64 * 1024;

/// A line as the matcher sees it: ASCII bytes compared without case, or other
/// text folded to lowercase in the reused buffer.
enum Line<'a> {
    Ascii(&'a [u8]),
    Folded(&'a str),
}

impl Line<'_> {
    fn has(&self, word: &str) -> bool {
        match self {
            Line::Ascii(b) => word.is_ascii() && ascii_word_start(b, word.as_bytes()),
            Line::Folded(s) => word_start_match(s, word),
        }
    }
}

/// `word_start_match` for an ASCII line and a lowercase ASCII needle, with no copy.
fn ascii_word_start(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > hay.len() {
        return needle.is_empty();
    }
    (0..=hay.len() - needle.len()).any(|i| {
        (i == 0 || !hay[i - 1].is_ascii_alphanumeric())
            && hay[i..i + needle.len()].eq_ignore_ascii_case(needle)
    })
}

/// Calls `f` with each line of `file` (no `\n`) and its 1-based number until `f`
/// returns false. Lines come from one reused buffer.
fn each_line(
    mut file: std::fs::File,
    chunk: &mut Vec<u8>,
    mut f: impl FnMut(usize, &[u8]) -> bool,
) -> std::io::Result<()> {
    chunk.clear();
    chunk.resize(CHUNK, 0);
    let (mut start, mut end, mut n) = (0, 0, 0);
    loop {
        if let Some(i) = chunk[start..end].iter().position(|&b| b == b'\n') {
            let line = &chunk[start..start + i];
            if line.trim_ascii_start().starts_with(b"```secret") {
                break;
            }
            n += 1;
            if !f(n, line) {
                return Ok(());
            }
            start += i + 1;
            continue;
        }
        if start > 0 {
            chunk.copy_within(start..end, 0);
            end -= start;
            start = 0;
        }
        if end == chunk.len() {
            chunk.resize(chunk.len() * 2, 0);
        }
        let got = file.read(&mut chunk[end..])?;
        if got == 0 {
            if end > 0 {
                f(n + 1, &chunk[..end]);
            }
            return Ok(());
        }
        end += got;
    }
    // Only the whole note tells whether that fence is a secret part.
    file.rewind()?;
    chunk.clear();
    file.take(LARGE_FILE + 1).read_to_end(chunk)?;
    if chunk.len() as u64 > LARGE_FILE {
        return Err(std::io::Error::other("Note grew during search."));
    }
    let text = String::from_utf8_lossy(chunk);
    let clean = rnote_core::without_secret_parts(&text);
    for (i, line) in clean.split_terminator('\n').enumerate().skip(n) {
        if !f(i + 1, line.as_bytes()) {
            break;
        }
    }
    Ok(())
}

/// Returns the first word or line group match only if all line filters pass.
fn check_lines(
    root: &Path,
    path: &str,
    words: &[String],
    groups: &[(Vec<String>, bool)],
    s: &mut Scratch,
) -> Option<(Option<usize>, Option<String>)> {
    let file = open_in_vault(root, path).ok();
    let file = file.filter(|f| f.metadata().is_ok_and(|m| m.len() <= LARGE_FILE));
    let Some(file) = file else {
        // A large or unreadable note still matched in FTS; it has no line to show.
        return groups.is_empty().then_some((None, None));
    };
    let Scratch { chunk, lower, need } = s;
    need.clear();
    need.extend(groups.iter().map(|(_, neg)| !neg));
    let negs = groups.iter().any(|(_, neg)| *neg);
    let mut first = None;
    let mut first_group = None;
    let mut failed = false;
    let read = each_line(file, chunk, |n, raw| {
        let line = if raw.is_ascii() {
            Line::Ascii(raw)
        } else {
            *lower = fold(&String::from_utf8_lossy(raw));
            Line::Folded(lower)
        };
        let mut group_match = false;
        for (i, (g, neg)) in groups.iter().enumerate() {
            if g.iter().all(|w| line.has(w)) {
                if *neg {
                    failed = true;
                    return false;
                }
                group_match = true;
                need[i] = false;
            }
        }
        let hit = || {
            let text = String::from_utf8_lossy(raw);
            let t = text.trim();
            (n, t[..t.floor_char_boundary(160)].to_string())
        };
        if first.is_none() {
            if words.iter().any(|w| line.has(w)) {
                first = Some(hit());
            } else if group_match && first_group.is_none() {
                first_group = Some(hit());
            }
        }
        negs || need.contains(&true) || (first.is_none() && !words.is_empty())
    });
    if read.is_err() || failed || need.contains(&true) {
        return None;
    }
    let (line, snippet) = first.or(first_group).unzip();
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
    fn ascii_rule_matches_the_folded_rule() {
        for (hay, w) in [
            ("The Catalog", "cat"),
            ("concat", "cat"),
            ("(cat)", "cat"),
            ("x", "xy"),
            ("a cat", "a c"),
        ] {
            assert_eq!(
                ascii_word_start(hay.as_bytes(), w.as_bytes()),
                word_start_match(&hay.to_lowercase(), w),
                "{hay} {w}"
            );
        }
    }

    #[test]
    fn lines_cross_chunk_edges() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        let long = "y".repeat(CHUNK * 2 + 7);
        std::fs::write(&p, format!("a\n{long}\nlast")).unwrap();
        let mut got = Vec::new();
        let mut chunk = Vec::new();
        each_line(std::fs::File::open(&p).unwrap(), &mut chunk, |n, l| {
            got.push((n, l.len()));
            true
        })
        .unwrap();
        assert_eq!(got, [(1, 1), (2, long.len()), (3, 4)]);
    }

    #[test]
    fn a_greek_final_sigma_matches() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        std::fs::write(root.join("g.md"), "Η ΟΔΟΣ εδώ\n").unwrap();
        let groups = [(vec![fold("ΟΔΟΣ")], false)];
        let hit = check_lines(&root, "g.md", &[], &groups, &mut Scratch::default());
        assert!(hit.is_some());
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

#[cfg(test)]
mod vault_tests {
    #[test]
    fn line_search_uses_the_first_group_when_no_word_matches_a_line() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap().join("v");
        std::fs::create_dir(&root).unwrap();
        let text = format!(
            "{}  red fox  \r\nfox red\njump high\nlast\n",
            "red\n".repeat(29)
        );
        std::fs::write(root.join("Fox hunt.md"), text).unwrap();
        let v = crate::Vault::open(&root, &d.path().join("data")).unwrap();
        v.pass_quick().unwrap();
        let search = |q| v.index.search(&root, q, 5).unwrap();
        for q in [
            "line:(red fox)",
            "hunt line:(red fox)",
            "line:(jump high) line:(red fox) -line:(cat)",
        ] {
            let hits = search(q);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].line, Some(30));
            assert_eq!(hits[0].snippet.as_deref(), Some("red fox"));
        }
        assert_eq!(search("last line:(red fox)")[0].line, Some(33));
        assert!(search("line:(red fox) -line:(jump high)").is_empty());
    }

    #[test]
    fn a_sigma_prefix_matches_through_search() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap().join("v");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("g.md"), "ΟΣΜΗ εδώ\n").unwrap();
        let v = crate::Vault::open(&root, &d.path().join("data")).unwrap();
        v.pass_quick().unwrap();
        for q in ["ΟΣ", "line:(ΟΣ)", "οσμη", "ΟΣΜΗ"] {
            assert_eq!(v.index.search(&root, q, 5).unwrap().len(), 1, "{q}");
        }
    }

    #[test]
    fn a_broad_query_streams_matches_with_its_filters() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap().join("v");
        std::fs::create_dir(&root).unwrap();
        let n = super::RANK_MAX as usize + 10;
        for i in 0..n {
            let extra = if i % 2 == 0 { " odd" } else { "" };
            std::fs::write(root.join(format!("n{i}.md")), format!("common{extra}\n")).unwrap();
        }
        std::fs::write(
            root.join("n5.md"),
            "common #rare and five filler words here\n",
        )
        .unwrap();
        std::fs::write(root.join("n7.md"), "common common common #rare\n").unwrap();
        let v = crate::Vault::open(&root, &d.path().join("data")).unwrap();
        v.pass_quick().unwrap();
        let hits = v.index.search(&root, "common", 20).unwrap();
        assert_eq!(hits.len(), 20);
        assert!(hits.iter().all(|h| h.line == Some(1)));
        let hits = v.index.search(&root, "common -odd", 50).unwrap();
        assert_eq!(hits.len(), 50);
        for h in &hits {
            let i: usize = h.path[1..h.path.len() - 3].parse().unwrap();
            assert_eq!(i % 2, 1, "{}", h.path);
        }
        let hits = v.index.search(&root, "common tag:#rare", 10).unwrap();
        let mut paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, ["n5.md", "n7.md"]);
        let hits = v.index.search(&root, "common path:n4999", 20).unwrap();
        let paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(paths, ["n4999.md"]);
    }
}

#[test]
fn search_omits_armor_and_hints_without_moving_lines() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap().join("v");
    std::fs::create_dir(&root).unwrap();
    let armor = include_str!("../../../rnote-seal/tests/armor_scrypt.txt");
    let text = format!("before\n```secret hint=\"rarehint\"\n{armor}```\nafterword\n");
    std::fs::write(root.join("a.md"), &text).unwrap();
    let v = crate::Vault::open(&root, &d.path().join("data")).unwrap();
    v.pass_quick().unwrap();
    for q in [
        "rarehint",
        "line:(rarehint)",
        "YWdlLWVu",
        "line:(encrypted)",
        "encrypted",
    ] {
        assert!(v.index.search(&root, q, 5).unwrap().is_empty());
    }
    assert_eq!(
        v.index.search(&root, "afterword", 5).unwrap()[0].line,
        Some(text.lines().count())
    );
}
