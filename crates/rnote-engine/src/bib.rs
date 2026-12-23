//! The papers of the vault's `.bib` files. rnote only reads these files.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use biblatex::{Bibliography, ChunksExt, Entry, Person, RawBibliography};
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

/// Reads a whole file at once, and entry by entry only when that fails, because the
/// parser gives nothing for a file with one bad entry.
fn parse(text: &str) -> BibFile {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match Bibliography::parse(text) {
        Ok(bib) => BibFile {
            entries: bib.iter().map(entry_of).collect(),
            problems: Vec::new(),
        },
        Err(_) => parse_each(text),
    }
}

fn parse_each(text: &str) -> BibFile {
    let mut out = BibFile::default();
    let chunks = split(text);
    // A broken `@string` is left out, or it would break each entry with its name in it.
    let strings: Vec<StringDef> = chunks
        .iter()
        .filter(|c| c.kind.eq_ignore_ascii_case("string"))
        .filter_map(|c| {
            let raw = RawBibliography::parse(c.text).ok()?;
            let names = raw.abbreviations.iter().map(|a| a.key.v.to_lowercase());
            Some((names.collect(), c.text))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut good = String::new();
    let mut line = 1;
    let mut counted = 0;
    for c in &chunks {
        line += text[counted..c.start].matches('\n').count();
        counted = c.start;
        if ["string", "comment", "preamble"]
            .iter()
            .any(|k| c.kind.eq_ignore_ascii_case(k))
        {
            if let Err(e) = RawBibliography::parse(c.text) {
                out.problems.push((line, e.kind.to_string()));
            }
            continue;
        }
        let source = with_strings(c.text, &strings);
        match Bibliography::parse(&source) {
            Ok(bib) if bib.is_empty() => out.problems.push((line, "not a complete entry".into())),
            Ok(bib) => {
                if bib.iter().all(|e| !seen.contains(&e.key)) {
                    good.push_str(c.text);
                }
                for e in bib.iter() {
                    if seen.insert(e.key.clone()) {
                        out.entries.push(entry_of(e));
                    } else {
                        let msg = format!("{} is in the file twice", e.key);
                        out.problems.push((line, msg));
                    }
                }
            }
            Err(e) => out.problems.push((line, e.kind.to_string())),
        }
    }
    // An entry can take fields from another one, which only a parse of both can see.
    let folded = good.to_ascii_lowercase();
    if folded.contains("crossref") || folded.contains("xdata") {
        let defs: String = strings.iter().map(|s| s.1).collect();
        if let Ok(bib) = Bibliography::parse(&(defs + &good)) {
            out.entries = bib.iter().map(entry_of).collect();
        }
    }
    out
}

/// The names that one `@string` defines, in lowercase, and its text.
type StringDef<'a> = (Vec<String>, &'a str);

/// `entry` after the `@string` definitions that it names, directly or through another one.
fn with_strings(entry: &str, strings: &[StringDef]) -> String {
    let words = |s: &str| -> HashSet<String> {
        s.split(|c: char| c.is_whitespace() || "{}(),=#\"".contains(c))
            .map(str::to_lowercase)
            .collect()
    };
    let mut need = words(entry);
    let mut used = vec![false; strings.len()];
    loop {
        let mut grew = false;
        for (i, (names, def)) in strings.iter().enumerate() {
            if !used[i] && names.iter().any(|n| need.contains(n)) {
                used[i] = true;
                grew = true;
                need.extend(words(def));
            }
        }
        if !grew {
            break;
        }
    }
    let mut out = String::new();
    for (i, (_, def)) in strings.iter().enumerate() {
        if used[i] {
            out.push_str(def);
            out.push('\n');
        }
    }
    out + entry
}

struct Chunk<'a> {
    kind: &'a str,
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
            heads.push((at, &rest[..word]));
        }
    }
    heads
        .iter()
        .enumerate()
        .map(|(i, &(start, kind))| Chunk {
            kind,
            start,
            text: &text[start..heads.get(i + 1).map_or(text.len(), |h| h.0)],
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
