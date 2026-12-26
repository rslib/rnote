//! The papers of the vault's `.bib` files. rnote only reads these files.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use biblatex::{
    Bibliography, ChunksExt, Entry, Field, Person, RawBibliography, RawChunk, RawEntry, Spanned,
};
use rnote_client::proto::{BibProblem, PaperRow, PapersReply};
use rnote_core::Paper;

use crate::fsutil::open_in_vault;
use crate::index::FileRow;
use crate::{Result, Vault};

/// The most bytes read of one `.bib` file.
const BIB_MAX: u64 = 64 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
struct BibEntry {
    paper: Paper,
    /// The `file` field as written; empty when absent.
    file: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct BibFile {
    entries: Vec<BibEntry>,
    /// The line of each entry that was left out and why.
    problems: Vec<(usize, String)>,
}

/// The last read of each `.bib` file, by vault path.
#[derive(Default)]
pub struct BibCache(Mutex<HashMap<String, Cached>>);

struct Cached {
    size: u64,
    mtime_ns: i64,
    bib: Arc<BibFile>,
}

const MAX_EXPANSION: usize = 1 << 20;
const MAX_LINKS: usize = 32;
// biblatex shifts the rest of the field on every merge of two adjacent chunks.
const MAX_PARTS: usize = 4096;

fn parse(text: &str) -> BibFile {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = BibFile::default();
    let mut raw = RawBibliography::parse(text).unwrap_or_else(|_| parse_each(text, &mut out));
    let strings: HashMap<_, _> = raw
        .abbreviations
        .drain(..)
        .map(|p| (p.key.v, p.value.v))
        .collect();
    let mut keys = HashMap::new();
    let mut refs = Vec::new();
    let mut standalone = Vec::new();
    let mut remaining = MAX_EXPANSION;
    let (mut line, mut at) = (1, 0);
    raw.entries.retain_mut(|entry| {
        line += text[at..entry.span.start].matches('\n').count();
        at = entry.span.start;
        let key = entry.v.key.v;
        let mut budget = remaining;
        let checked = check_entry(entry, &strings, &mut budget);
        let paper = match checked {
            Ok(paper) => paper,
            Err(why) => {
                out.problems.push((line, format!("{key}: {why}")));
                return false;
            }
        };
        let ids = paper.get_as::<Vec<String>>("ids").unwrap_or_default();
        let mut links = paper.get_as::<Vec<String>>("\0xdata").unwrap_or_default();
        if let Ok(key) = paper.get_as::<String>("\0crossref") {
            links.push(key);
        }
        if keys.contains_key(key) || ids.iter().any(|id| keys.contains_key(id)) {
            out.problems
                .push((line, format!("{key} is in the file twice")));
            return false;
        }
        let bytes = entry.span.len() + (remaining - budget);
        remaining = budget;
        keys.insert(key.to_string(), refs.len());
        for id in ids {
            keys.insert(id, refs.len());
        }
        standalone.push((line, entry_of(&paper)));
        refs.push((bytes, links));
        true
    });
    let mut costs = vec![None; refs.len()];
    let mut papers = standalone.into_iter().enumerate();
    let mut has_links = false;
    let mut inherited = BIB_MAX as usize;
    raw.entries.retain(|entry| {
        let (i, (line, paper)) = papers.next().unwrap();
        if let Some((bytes, _)) = link_cost(i, &keys, &refs, &mut costs, 0)
            && let Some(left) = inherited.checked_sub(bytes)
        {
            inherited = left;
            has_links |= bytes > 0;
            out.entries.push(paper);
        } else {
            let key = entry.v.key.v;
            out.problems.push((
                line,
                format!("{key}: crossref or xdata loop, depth over 32 or too much shared text"),
            ));
            return false;
        }
        true
    });
    if has_links {
        match Bibliography::from_raw(raw) {
            Ok(bib) => out.entries = bib.iter().map(entry_of).collect(),
            Err(err) => out
                .problems
                .push((0, format!("Cannot inherit shared fields. {}", err.kind))),
        }
    }
    out.problems.sort_by_key(|p| p.0);
    out
}

fn parse_each<'a>(text: &'a str, out: &mut BibFile) -> RawBibliography<'a> {
    let mut raw = RawBibliography {
        entries: vec![],
        abbreviations: vec![],
        preamble: String::new(),
    };
    let (mut line, mut at) = (1, 0);
    for c in split(text) {
        line += text[at..c.start].matches('\n').count();
        at = c.start;
        match RawBibliography::parse(c.text) {
            Ok(mut part) => {
                for e in &mut part.entries {
                    e.span.start += c.start;
                    e.span.end += c.start;
                }
                raw.entries.extend(part.entries);
                raw.abbreviations.extend(part.abbreviations);
            }
            Err(e) => out.problems.push((line, e.kind.to_string())),
        }
    }
    raw
}

fn expand<'a>(
    field: &Field<'a>,
    strings: &HashMap<&str, Field<'a>>,
    depth: usize,
    budget: &mut usize,
    out: &mut Field<'a>,
) -> bool {
    if depth > MAX_LINKS {
        return false;
    }
    for chunk in field {
        if let RawChunk::Abbreviation(name) = chunk.v
            && let Some(value) = strings.get(name)
        {
            if !expand(value, strings, depth + 1, budget, out) {
                return false;
            }
        } else {
            if depth > 0 {
                let bytes = match chunk.v {
                    RawChunk::Normal(s) | RawChunk::Abbreviation(s) => s.len().max(1),
                };
                let Some(left) = budget.checked_sub(bytes) else {
                    return false;
                };
                *budget = left;
            }
            if out.len() == MAX_PARTS {
                return false;
            }
            out.push(chunk.clone());
        }
    }
    true
}

fn check_entry<'a>(
    entry: &mut Spanned<RawEntry<'a>>,
    strings: &HashMap<&str, Field<'a>>,
    budget: &mut usize,
) -> std::result::Result<Entry, String> {
    for pair in &mut entry.v.fields {
        if pair.value.v.len() > MAX_PARTS {
            return Err("more than 4096 parts in one field".into());
        }
        if pair
            .value
            .v
            .iter()
            .any(|c| matches!(c.v, RawChunk::Abbreviation(_)))
        {
            let mut chunks = Vec::new();
            if !expand(&pair.value.v, strings, 0, budget, &mut chunks) {
                return Err(
                    "@string loop or expansion beyond 32 levels, 4096 parts or 1 MB".into(),
                );
            }
            pair.value.v = chunks;
        }
    }
    // Decode the exact keys as biblatex does, without following them yet.
    let mut probe = entry.clone();
    for pair in &mut probe.v.fields {
        if pair.key.v.eq_ignore_ascii_case("crossref") {
            pair.key.v = "\0crossref";
        } else if pair.key.v.eq_ignore_ascii_case("xdata") {
            pair.key.v = "\0xdata";
        }
    }
    let bib = Bibliography::from_raw(RawBibliography {
        entries: vec![probe],
        abbreviations: vec![],
        preamble: String::new(),
    })
    .map_err(|e| e.kind.to_string())?;
    bib.into_iter()
        .next()
        .ok_or_else(|| "not a complete entry".into())
}

fn link_cost(
    i: usize,
    keys: &HashMap<String, usize>,
    refs: &[(usize, Vec<String>)],
    costs: &mut [Option<(usize, usize)>],
    depth: usize,
) -> Option<(usize, usize)> {
    if depth > MAX_LINKS {
        return None;
    }
    if let Some((bytes, height)) = costs[i] {
        return (height + depth <= MAX_LINKS).then_some((bytes, height));
    }
    let mut bytes = 0;
    let mut height = 0;
    for name in &refs[i].1 {
        if let Some(&j) = keys.get(name) {
            let (size, levels) = link_cost(j, keys, refs, costs, depth + 1)?;
            bytes += size + refs[j].0;
            if bytes > MAX_EXPANSION {
                return None;
            }
            height = height.max(levels + 1);
        }
    }
    costs[i] = Some((bytes, height));
    costs[i]
}

struct Chunk<'a> {
    start: usize,
    text: &'a str,
}

/// Cuts the text at each `@word{` or `@word(` that starts a line, and at each `@word{key,`
/// after a `}`, as where an entry follows another on one line. An entry with a missing brace then ends at the next one, so it takes no
/// other entry with it.
fn split(text: &str) -> Vec<Chunk<'_>> {
    let mut heads = Vec::new();
    for (at, _) in text.match_indices('@') {
        let line = text[..at].trim_end_matches([' ', '\t', '\r']);
        let starts_line = line.is_empty() || line.ends_with('\n');
        if !starts_line && !line.ends_with('}') {
            continue;
        }
        let rest = &text[at + 1..];
        let word = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let Some(body) = rest[word..].trim_start().strip_prefix(['{', '(']) else {
            continue;
        };
        // Text in a field, such as `{A} @cite{x}`, has no comma after the key.
        let end = body.find([',', '{', '}', '=', '\n']);
        if word > 0 && (starts_line || end.is_some_and(|i| body[i..].starts_with(','))) {
            heads.push(at);
        }
    }
    heads
        .iter()
        .enumerate()
        .map(|(i, &start)| Chunk {
            start,
            text: &text[start..heads.get(i + 1).copied().unwrap_or(text.len())],
        })
        .collect()
}

fn entry_of(e: &Entry) -> BibEntry {
    let field = |names: &[&str]| -> String {
        names
            .iter()
            .filter_map(|n| e.get(n))
            .map(|c| one_line(&c.format_verbatim()))
            .find(|s| !s.is_empty())
            .unwrap_or_default()
    };
    let people = match e.author() {
        Ok(list) if !list.is_empty() => list,
        _ => e
            .editors()
            .map(|l| l.into_iter().flat_map(|(p, _)| p).collect())
            .unwrap_or_default(),
    };
    BibEntry {
        paper: Paper {
            key: e.key.clone(),
            title: field(&["title"]),
            authors: people
                .iter()
                .map(full_name)
                .filter(|n| !n.is_empty())
                .collect(),
            year: year_of(&field(&["date", "year"])),
            venue: field(&[
                "journaltitle",
                "journal",
                "booktitle",
                "eventtitle",
                "publisher",
                "institution",
                "school",
            ]),
            doi: field(&["doi"]),
        },
        file: e.file().unwrap_or_default(),
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn full_name(p: &Person) -> String {
    one_line(&[&*p.given_name, &p.prefix, &p.name, &p.suffix].join(" "))
}

/// The first four digits in a row of a date, or the whole text when it has none.
fn year_of(date: &str) -> String {
    date.as_bytes()
        .windows(4)
        .position(|w| w.iter().all(u8::is_ascii_digit))
        .map_or_else(|| date.to_string(), |i| date[i..i + 4].to_string())
}

/// The paths a `file` field can mean. Better BibTeX writes a plain path; other tools write
/// `name:path:type` and put `;` between files.
fn file_candidates(field: &str) -> Vec<String> {
    let mut out = vec![field.to_string(), unescape(field)];
    for one in split_unescaped(field, ';') {
        out.push(unescape(&one));
        let parts = split_unescaped(&one, ':');
        if parts.len() >= 3 {
            out.push(unescape(&parts[1..parts.len() - 1].join(":")));
        }
    }
    out.retain(|p| {
        Path::new(p)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    });
    out
}

fn split_unescaped(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut escaped = false;
    for c in s.chars() {
        if c == sep && !escaped {
            out.push(String::new());
            continue;
        }
        escaped = c == '\\' && !escaped;
        out.last_mut().expect("never empty").push(c);
    }
    out
}

/// Drops the backslash before punctuation, as in `\_` or `\:`.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(char::is_ascii_punctuation) {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

/// The first PDF of a `file` field that exists. A relative path starts at `dir`.
fn find_pdf(field: &str, dir: &Path, home: Option<&Path>) -> Option<PathBuf> {
    file_candidates(field).into_iter().find_map(|p| {
        let path = match (p.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => dir.join(&p),
        };
        path.is_file().then_some(path)
    })
}

impl Vault {
    /// The papers of every `.bib` file that `keep` accepts. Each paper names its note only
    /// when `keep_note` accepts that note.
    pub fn papers(
        &self,
        keep: &dyn Fn(&str) -> bool,
        keep_note: &dyn Fn(&str) -> bool,
    ) -> Result<PapersReply> {
        let mut out = PapersReply::default();
        let mut first: HashMap<String, String> = HashMap::new();
        let mut notes: HashMap<String, String> = HashMap::new();
        for (key, path) in self.index.citekey_notes()? {
            if keep_note(&path) {
                notes.entry(key).or_insert(path);
            }
        }
        for (row, bib, failed) in self.bib_files()? {
            if !keep(&row.path) {
                continue;
            }
            let problem = |line, message| BibProblem {
                bib: row.path.clone(),
                line,
                message,
            };
            out.problems.extend(failed.map(|m| problem(0, m)));
            for (line, message) in &bib.problems {
                out.problems.push(problem(*line, message.clone()));
            }
            for e in &bib.entries {
                // Citations and notes match a key without case, so two such keys are one paper.
                let folded = e.paper.key.to_lowercase();
                if let Some(other) = first.get(&folded) {
                    let msg = if *other == row.path {
                        format!("{} is in the file twice", e.paper.key)
                    } else {
                        format!("{} is also in {other}", e.paper.key)
                    };
                    out.problems.push(problem(0, msg));
                    continue;
                }
                out.papers.push(PaperRow {
                    note: notes.get(&folded).cloned(),
                    paper: e.paper.clone(),
                    bib: row.path.clone(),
                });
                first.insert(folded, row.path.clone());
            }
        }
        out.papers.sort_by(|a, b| a.paper.key.cmp(&b.paper.key));
        Ok(out)
    }

    /// The PDF that the entry of `key` names, for a copy that the user asked for.
    pub fn paper_pdf(&self, key: &str) -> Result<Option<PathBuf>> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        for (row, bib, _) in self.bib_files()? {
            let Some(e) = bib.entries.iter().find(|e| e.paper.key == key) else {
                continue;
            };
            let file = self.root.join(&row.path);
            let dir = file.parent().unwrap_or(&self.root);
            return Ok(find_pdf(&e.file, dir, home.as_deref()));
        }
        Err(crate::Error::NotFound(format!("paper {key}")))
    }

    /// Each `.bib` file with its entries, read again only after it changed. A file that
    /// cannot be read keeps its last entries and says why.
    fn bib_files(&self) -> Result<Vec<Loaded>> {
        let rows = self.index.bib_files()?;
        let mut cache = self.bibs.0.lock().unwrap();
        cache.retain(|path, _| rows.iter().any(|r| r.path == *path));
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let failed = match read_bib(&self.root, &row.path, cache.get(&row.path)) {
                Ok(Some(fresh)) => {
                    cache.insert(row.path.clone(), fresh);
                    None
                }
                Ok(None) => None,
                Err(why) => Some(why),
            };
            let bib = cache
                .get(&row.path)
                .map(|c| c.bib.clone())
                .unwrap_or_default();
            out.push((row, bib, failed));
        }
        Ok(out)
    }
}

/// A `.bib` file, its entries and why its last read failed.
type Loaded = (FileRow, Arc<BibFile>, Option<String>);

/// `None` when `old` is still the file's content.
fn read_bib(
    root: &Path,
    rel: &str,
    old: Option<&Cached>,
) -> std::result::Result<Option<Cached>, String> {
    let why = |e: std::io::Error| format!("cannot read the file: {}", e.kind());
    let file = open_in_vault(root, rel).map_err(why)?;
    let meta = crate::vault::FileMeta::of(&file.metadata().map_err(why)?);
    if old.is_some_and(|c| c.size == meta.size && c.mtime_ns == meta.mtime_ns) {
        return Ok(None);
    }
    let large = || Err("the file is larger than 64 MB".into());
    if meta.size > BIB_MAX {
        return large();
    }
    let mut bytes = Vec::with_capacity(meta.size as usize);
    file.take(BIB_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(why)?;
    if bytes.len() as u64 > BIB_MAX {
        return large();
    }
    Ok(Some(Cached {
        size: meta.size,
        mtime_ns: meta.mtime_ns,
        bib: Arc::new(parse(&String::from_utf8_lossy(&bytes))),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(b: &BibFile) -> Vec<&str> {
        b.entries.iter().map(|e| e.paper.key.as_str()).collect()
    }

    #[test]
    fn a_bad_inherited_date_keeps_the_other_papers() {
        let b = parse(
            "@book{parent, year={invalid}}\n@book{child, crossref={parent}}\n@book{ok, title={Good}}",
        );
        assert!(keys(&b).contains(&"ok"));
        assert!(!b.problems.is_empty());
    }

    #[test]
    fn shared_fields_count_the_bytes_of_each_copy() {
        let text = format!(
            "@xdata{{big, year={{2024}}, note={{{}}}}}\n@book{{lost, xdata={{big,big,big}}}}\n@book{{ok, xdata={{big}}}}",
            "x".repeat(400000)
        );
        let b = parse(&text);
        assert_eq!(keys(&b), ["big", "ok"]);
        assert_eq!(b.problems[0].0, 2);
        assert_eq!(b.entries[1].paper.year, "2024");
    }

    #[test]
    fn unsafe_references_name_the_skipped_papers_and_keep_the_others() {
        let mut strings = String::from("@string{s0 = {0123456789}}\n");
        for i in 1..=17 {
            let prev = i - 1;
            strings.push_str(&format!("@string{{s{i} = s{prev} # s{prev}}}\n"));
        }
        for bad in [
            format!("{strings}@book{{lost, title=s17}}"),
            "@string{a = b, b = a}\n@book{lost, title=a}".into(),
            "@book{lost, crossref={lost}}".into(),
            "@book{lost, xdata={other}}\n@xdata{other, crossref={lost}}".into(),
            "@string{k = {lo} # {st}}\n@book{lost, CrossRef=k}".into(),
            "@book{lost, ids={alt}, xdata={ok,alt}}".into(),
        ] {
            for extra in ["", "@book{cut, title = }\n"] {
                let b = parse(&format!("{extra}{bad}\n@book{{ok, title={{Book}}}}"));
                assert_eq!(keys(&b), ["ok"], "{bad}");
                assert!(
                    b.problems.iter().any(|(_, why)| why.contains("lost")),
                    "{bad}"
                );
            }
        }
    }

    #[test]
    fn reads_the_fields_of_a_better_bibtex_export() {
        let b = parse(
            "@inproceedings{smithBursts2024,\n  title = {{{Bursts}} of {I/O}:\n    a study},\n  author = {Smith, Ada and van der Berg, Jan},\n  date = {2024-11-17},\n  booktitle = {Proc. {SC}},\n  doi = {10.1/x_y},\n  file = {~/Zotero/storage/AB12/Smith - 2024 - Bursts.pdf}\n}\n",
        );
        assert!(b.problems.is_empty());
        let e = &b.entries[0];
        assert_eq!(
            e.paper,
            Paper {
                key: "smithBursts2024".into(),
                title: "Bursts of I/O: a study".into(),
                authors: vec!["Ada Smith".into(), "Jan van der Berg".into()],
                year: "2024".into(),
                venue: "Proc. SC".into(),
                doi: "10.1/x_y".into(),
            }
        );
        assert_eq!(e.file, "~/Zotero/storage/AB12/Smith - 2024 - Bursts.pdf");
    }

    #[test]
    fn a_bad_entry_takes_no_good_one_with_it() {
        let b = parse(
            "@string{sc = {Supercomputing}}\n@article{a, title={x}, journal=sc}\n@article{b, title={y, year=2020}\n@article{c, title={z}, journal=foo}\n@article{d, title={mail me\n@home}, year={2020}}\n@article{a, title={dup}}\n@comment{x}\n  @article{e, title={ok}}\n",
        );
        assert_eq!(keys(&b), ["a", "d", "e"]);
        assert_eq!(b.entries[0].paper.venue, "Supercomputing");
        assert_eq!(
            b.problems.iter().map(|p| p.0).collect::<Vec<_>>(),
            [3, 4, 7]
        );
        assert!(b.problems[2].1.contains("twice"), "{:?}", b.problems);
    }

    #[test]
    fn a_string_that_names_another_one_still_resolves() {
        let b = parse(
            "@string{ieee = {IEEE}}\n@string{tc = ieee # { Trans.}}\n@article{a, title={x}, journal=tc}\n@article{b, title={y}, journal=nope}\n",
        );
        assert_eq!(keys(&b), ["a"]);
        assert_eq!(b.entries[0].paper.venue, "IEEE Trans.");
    }

    #[test]
    fn text_with_no_entries_gives_none() {
        assert_eq!(parse(""), BibFile::default());
        assert!(parse("just words\n").entries.is_empty());
        assert!(parse("@article{cut, title = {no end").entries.is_empty());
    }

    #[test]
    fn a_file_field_finds_the_pdf_in_each_form() {
        let d = tempfile::tempdir().unwrap();
        for name in ["a_b.pdf", "x; y.pdf"] {
            std::fs::write(d.path().join(name), "%PDF-").unwrap();
        }
        let find = |f: &str| {
            find_pdf(f, d.path(), Some(d.path()))
                .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
        };
        for field in [
            "a_b.pdf",
            "~/a_b.pdf",
            "a\\_b.pdf",
            "Full Text:a_b.pdf:application/pdf",
            ":a_b.pdf:PDF",
            "page.html;Full Text:a_b.pdf:application/pdf",
        ] {
            assert_eq!(find(field).as_deref(), Some("a_b.pdf"), "{field}");
        }
        assert_eq!(find("x; y.pdf").as_deref(), Some("x; y.pdf"));
        assert_eq!(find("gone.pdf"), None);
        assert_eq!(find(""), None);
        let abs = d.path().join("a_b.pdf");
        assert_eq!(find(abs.to_str().unwrap()).as_deref(), Some("a_b.pdf"));
    }

    #[test]
    fn a_bad_entry_hides_no_neighbor_on_its_line_and_no_shared_field() {
        let b = parse(
            "\u{feff}@book{a, title = {{A} @cite{x} (v) @book{y}}} @book{bad, title = } @book{c, title = {C}}\n\
             @proceedings{p, title = {Proc}, year = 2020}\n\
             @inproceedings{q, title = {Q}, crossref = {p}}\n",
        );
        assert_eq!(keys(&b), ["a", "c", "p", "q"]);
        assert_eq!(b.problems.len(), 1);
        let q = &b.entries[3].paper;
        assert_eq!((q.year.as_str(), q.venue.as_str()), ("2020", "Proc"));
    }

    #[test]
    fn one_string_can_define_two_names_and_a_broken_one_is_left_out() {
        let b = parse(
            "@string{x = {X}, y = {Y}}\n@string{disks = {no end\n\
             @book{bad\n@book{a, title = {disks}, publisher = y}\n",
        );
        assert_eq!(keys(&b), ["a"]);
        assert_eq!(b.entries[0].paper.venue, "Y");
        let lines: Vec<usize> = b.problems.iter().map(|p| p.0).collect();
        assert_eq!(lines, [2, 3]);
    }
}
