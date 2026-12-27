//! The papers of the vault's `.bib` files. rnote only reads these files.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use biblatex::{
    Bibliography, ChunksExt, Entry, Field, Person, RawBibliography, RawChunk, RawEntry, Spanned,
};
use rnote_client::proto::{BibProblem, PaperEntry, PaperRow, PapersReply};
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
    /// Zero marks a warning that does not skip an entry.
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
    let (entries, problems) = parse_as(text, entry_of);
    BibFile { entries, problems }
}

/// What `make` takes from each entry, and the problems of [`BibFile`].
fn parse_as<T>(text: &str, make: impl Fn(&Entry) -> T) -> (Vec<T>, Vec<(usize, String)>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (mut entries, mut problems) = (Vec::new(), Vec::new());
    let mut raw = RawBibliography::parse(text).unwrap_or_else(|_| parse_each(text, &mut problems));
    let strings: HashMap<_, _> = raw
        .abbreviations
        .drain(..)
        .map(|p| (p.key.v, p.value.v))
        .collect();
    let mut keys = HashMap::new();
    let mut refs = Vec::new();
    let mut standalone = Vec::new();
    let mut remaining = BIB_MAX as usize;
    let mut aliases = Vec::new();
    let (mut line, mut at) = (1, 0);
    raw.entries.retain_mut(|entry| {
        line += text[at..entry.span.start].matches('\n').count();
        at = entry.span.start;
        let key = entry.v.key.v;
        let limit = remaining.min(MAX_EXPANSION);
        let mut budget = limit;
        let mut omitted = Vec::new();
        let checked = check_entry(entry, &strings, &mut budget, &mut omitted);
        remaining -= limit - budget;
        let paper = match checked {
            Ok(paper) => paper,
            Err(why) => {
                problems.push((line, format!("{key}: {why}")));
                return false;
            }
        };
        let ids = paper.get_as::<Vec<String>>("ids").unwrap_or_default();
        let mut links = paper.get_as::<Vec<String>>("\0xdata").unwrap_or_default();
        if let Ok(key) = paper.get_as::<String>("\0crossref") {
            links.push(key);
        }
        if keys.contains_key(key) {
            problems
                .push((line, format!("{key} is in the file twice")));
            return false;
        }
        let bytes = entry.span.len() + (limit - budget);
        for field in omitted {
            problems.push((0, format!("Line {line}: {key} is shown without the field {field}. Check the length and references in that field.")));
        }
        keys.insert(key.to_string(), refs.len());
        aliases.push(ids);
        standalone.push((line, make(&paper)));
        refs.push((bytes, links));
        true
    });
    // Never let an alternate name replace a key in biblatex's lookup table.
    let mut replacements = HashMap::new();
    for (i, mut ids) in aliases.into_iter().enumerate() {
        if ids.iter().any(|id| keys.contains_key(id)) {
            ids.retain(|id| !keys.contains_key(id) && !id.contains(',') && id.trim() == id);
            // Biblatex treats escaped tildes and carets as accent commands.
            let text = biblatex::Chunk::Normal(ids.join(","))
                .to_biblatex_string(false)
                .replace("\\~", "~")
                .replace("\\^", "^");
            replacements.insert(i, text);
        }
        for id in ids {
            keys.insert(id, i);
        }
    }
    for (i, text) in &replacements {
        raw.entries[*i].v.fields.retain_mut(|pair| {
            if pair.key.v.eq_ignore_ascii_case("ids") {
                if text.is_empty() {
                    return false;
                }
                pair.value.v = vec![Spanned::new(
                    RawChunk::Normal(text),
                    pair.value.span.clone(),
                )];
            }
            true
        });
    }
    let mut has_links = false;
    let mut inherited = BIB_MAX as usize;
    let mut file_visits = 2 * 1024 * 1024;
    for (i, (entry, (line, paper))) in raw.entries.iter_mut().zip(standalone).enumerate() {
        let limit = file_visits.min(4096);
        let mut visits = limit;
        let cost = link_cost(i, &keys, &refs, &mut visits, 0);
        file_visits -= limit - visits;
        if let Some(bytes) = cost
            && let Some(left) = inherited.checked_sub(bytes)
        {
            inherited = left;
            has_links |= bytes > 0;
        } else {
            entry.v.fields.retain(|pair| {
                !pair.key.v.eq_ignore_ascii_case("crossref")
                    && !pair.key.v.eq_ignore_ascii_case("xdata")
            });
            let key = entry.v.key.v;
            problems.push((
                0,
                format!("Line {line}: {key} is shown without shared fields. Check for circular links or shorten the list of shared fields."),
            ));
        }
        entries.push(paper);
    }
    if has_links {
        match Bibliography::from_raw(raw) {
            Ok(bib) => entries = bib.iter().map(make).collect(),
            Err(_) => problems.push((
                0,
                "Papers loaded without shared fields. Check the dates and links between entries."
                    .into(),
            )),
        }
    }
    problems.sort_by_key(|p| p.0);
    (entries, problems)
}

fn parse_each<'a>(text: &'a str, problems: &mut Vec<(usize, String)>) -> RawBibliography<'a> {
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
            Err(e) => problems.push((line, e.kind.to_string())),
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

fn check_field<'a>(
    field: &mut Field<'a>,
    strings: &HashMap<&str, Field<'a>>,
    budget: &mut usize,
    max_parts: usize,
) -> std::result::Result<(), &'static str> {
    if field.len() > MAX_PARTS {
        return Err("Use fewer pieces of text");
    }
    if field
        .iter()
        .any(|c| matches!(c.v, RawChunk::Abbreviation(_)))
    {
        let mut chunks = Vec::new();
        if !expand(field, strings, 0, budget, &mut chunks) {
            return Err("Check for circular @string references or shorten the repeated text");
        }
        *field = chunks;
    }
    let mut parts = field.len();
    for chunk in field.iter() {
        let RawChunk::Normal(text) = chunk.v else {
            continue;
        };
        let mut depth = 0usize;
        let mut bytes = text.bytes();
        while let Some(byte) = bytes.next() {
            match byte {
                b'\\' => {
                    bytes.next();
                    continue;
                }
                b'{' => {
                    depth += 1;
                    if depth > 64 {
                        return Err("Use at most 64 levels of braces");
                    }
                }
                b'}' => depth = depth.saturating_sub(1),
                b'$' => (),
                _ => continue,
            }
            parts += 1;
            if parts > max_parts {
                return Err("Use fewer braces or math symbols");
            }
        }
    }
    Ok(())
}

fn check_entry<'a>(
    entry: &mut Spanned<RawEntry<'a>>,
    strings: &HashMap<&str, Field<'a>>,
    budget: &mut usize,
    omitted: &mut Vec<String>,
) -> std::result::Result<Entry, String> {
    let mut failure = None;
    entry.v.fields.retain_mut(|pair| {
        let name = pair.key.v.to_ascii_lowercase();
        let people = matches!(
            name.as_str(),
            "author" | "editor" | "editora" | "editorb" | "editorc"
        );
        let max_parts = if people || name == "annote" {
            8192
        } else {
            MAX_PARTS
        };
        match check_field(&mut pair.value.v, strings, budget, max_parts) {
            Ok(()) => true,
            Err(why) => {
                if people
                    || matches!(
                        name.as_str(),
                        "title"
                            | "year"
                            | "date"
                            | "journaltitle"
                            | "journal"
                            | "booktitle"
                            | "eventtitle"
                            | "publisher"
                            | "institution"
                            | "school"
                            | "doi"
                            | "file"
                            | "editortype"
                            | "editoratype"
                            | "editorbtype"
                            | "editorctype"
                    )
                {
                    failure = Some(format!("{why} in `{name}`."));
                } else if matches!(name.as_str(), "crossref" | "xdata" | "ids") {
                    omitted.push(name);
                }
                false
            }
        }
    });
    if let Some(why) = failure {
        return Err(why);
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
    visits: &mut usize,
    depth: usize,
) -> Option<usize> {
    if depth > MAX_LINKS {
        return None;
    }
    let mut bytes = 0;
    for name in &refs[i].1 {
        *visits = visits.checked_sub(1)?;
        if let Some(&j) = keys.get(name) {
            bytes += link_cost(j, keys, refs, visits, depth + 1)? + refs[j].0;
            if bytes > MAX_EXPANSION {
                return None;
            }
        }
    }
    Some(bytes)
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

/// Not for a list of references. The links to other entries did their work already.
const UNLISTED: [&str; 9] = [
    "abstract",
    "annotation",
    "annote",
    "crossref",
    "file",
    "ids",
    "keywords",
    "xdata",
    "xref",
];

fn whole_entry(e: &Entry) -> PaperEntry {
    let mut e = e.clone();
    // `check_entry` puts a zero byte before the names of the links.
    let is_listed = |name: &str| !UNLISTED.contains(&name) && !name.starts_with('\0');
    e.fields.retain(|name, _| is_listed(name));
    PaperEntry {
        text: e.to_biblatex_string(),
        key: e.key,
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

    /// The entries of `keys` as BibLaTeX that needs no other entry. A key with no entry is
    /// left out.
    pub fn paper_entries(&self, keys: &[String]) -> Result<Vec<PaperEntry>> {
        let mut left: HashSet<&str> = keys.iter().map(String::as_str).collect();
        let mut out = Vec::with_capacity(left.len());
        for (row, bib, _) in self.bib_files()? {
            let found = bib.entries.iter().map(|e| e.paper.key.as_str());
            let here: HashSet<&str> = found.filter_map(|key| left.take(key)).collect();
            if here.is_empty() {
                continue;
            }
            let Ok(Some(bytes)) = read_bytes(&self.root, &row.path, None) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes.0);
            let (found, _) = parse_as(&text, |e| {
                here.contains(e.key.as_str()).then(|| whole_entry(e))
            });
            out.extend(found.into_iter().flatten());
        }
        Ok(out)
    }

    /// Each `.bib` file with its entries, read again only after it changed. A file that
    /// cannot be read keeps its last entries and says why.
    fn bib_files(&self) -> Result<Vec<Loaded>> {
        let rows = self.index.bib_files()?;
        let mut cache = self.bibs.0.lock().unwrap();
        cache.retain(|path, _| rows.iter().any(|r| r.path == *path));
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let failed = match read_bytes(&self.root, &row.path, cache.get(&row.path)) {
                Ok(Some((bytes, meta))) => {
                    let fresh = Cached {
                        size: meta.size,
                        mtime_ns: meta.mtime_ns,
                        bib: Arc::new(parse(&String::from_utf8_lossy(&bytes))),
                    };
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

/// The bytes of a `.bib` file; `None` when `old` is still its content.
fn read_bytes(
    root: &Path,
    rel: &str,
    old: Option<&Cached>,
) -> std::result::Result<Option<(Vec<u8>, crate::vault::FileMeta)>, String> {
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
    Ok(Some((bytes, meta)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(b: &BibFile) -> Vec<&str> {
        b.entries.iter().map(|e| e.paper.key.as_str()).collect()
    }

    #[test]
    fn adjacent_cites_stay_in_the_field_when_another_entry_is_broken() {
        let b = parse(
            "@book{broken,title=}\n@book{a,title={T},note={see {A} @cite{x} @cite{y}},year={2020}}",
        );
        assert_eq!(keys(&b), ["a"]);
        assert_eq!(b.entries[0].paper.year, "2020");
        assert_eq!(b.problems.len(), 1);
    }

    #[test]
    fn a_key_without_a_comma_is_reported() {
        assert!(Bibliography::parse("@book{b}").is_err());
        let b = parse("@book{b}\n@book{good,title={Good}}");
        assert_eq!(keys(&b), ["good"]);
        assert_eq!(b.problems.len(), 1);
    }

    #[test]
    fn shared_text_limit_keeps_the_papers_without_the_shared_fields() {
        let mut file = format!(
            "@proceedings{{p,year=2024,abstract={{{}}}}}\n",
            "x".repeat(2048)
        );
        for i in 0..40000 {
            file.push_str(&format!(
                "@inproceedings{{paper{i},title={{Local}},crossref={{p}}}}\n"
            ));
        }
        let b = parse(&file);
        assert_eq!(b.entries.len(), 40001);
        assert_eq!(b.entries[1].paper.year, "2024");
        let last = &b.entries.last().unwrap().paper;
        assert_eq!(last.title, "Local");
        assert!(last.year.is_empty());
        assert!(b.problems.iter().any(|(line, why)| *line == 0
            && why.contains("paper39999")
            && why.contains("without shared fields")));
    }

    #[test]
    fn oversized_links_and_ids_warn_without_discarding_the_paper() {
        for field in ["CrossRef", "XData", "ids"] {
            let b = parse(&format!(
                "@book{{a,title={{Good}},{field}={{{}}}}}",
                "{x}".repeat(3000)
            ));
            assert_eq!(keys(&b), ["a"]);
            assert_eq!(b.problems.len(), 1);
            assert_eq!(b.problems[0].0, 0);
            assert!(b.problems[0].1.contains(&field.to_ascii_lowercase()));
        }
    }

    #[test]
    fn failed_expansions_use_the_entry_and_file_allowances() {
        let prefix = format!("@string{{big={{{}}}}}\n", "x".repeat(900000));
        let b = parse(&format!("{prefix}@book{{a,annote=big # big, title=big}}"));
        assert!(b.entries.is_empty());
        let b = parse(&format!(
            "{prefix}{}@book{{last,title=big}}\n@book{{good,title={{Local}}}}",
            "@book{a,title=big # big}\n".repeat(75)
        ));
        assert_eq!(keys(&b), ["good"]);
    }

    #[test]
    fn fifty_thousand_papers_can_share_one_parent() {
        let mut file = String::from("@proceedings{p,year=2024}\n");
        for i in 0..50000 {
            file.push_str(&format!("@inproceedings{{paper{i},crossref={{p}}}}\n"));
        }
        let b = parse(&file);
        assert!(b.problems.is_empty());
        assert_eq!(b.entries.len(), 50001);
        assert_eq!(b.entries.last().unwrap().paper.year, "2024");
    }

    #[test]
    fn missing_references_count_towards_both_limits() {
        let file = format!(
            "@book{{bad,xdata={{{}last}}}}\n@book{{good,title={{Hi}}}}",
            "missing,".repeat(4096)
        );
        let b = parse(&file);
        assert_eq!(keys(&b), ["bad", "good"]);
        assert!(
            b.problems[0]
                .1
                .contains("bad is shown without shared fields")
        );
        let mut file = String::from("@xdata{x,xdata={");
        file.push_str(&"n,".repeat(2047));
        file.push_str("z}}\n");
        for i in 0..1100 {
            file.push_str(&format!("@book{{p{i},crossref={{x}}}}\n"));
        }
        file.push_str("@book{last,title={Good}}");
        let b = parse(&file);
        assert!(keys(&b).contains(&"p100"));
        assert!(keys(&b).contains(&"p1099"));
        assert!(
            b.problems
                .iter()
                .any(|(_, why)| why.contains("p1099 is shown without shared fields"))
        );
        assert!(
            !b.problems
                .iter()
                .any(|(_, why)| why.contains("p100 is shown"))
        );
        assert!(keys(&b).contains(&"last"));
    }

    #[test]
    fn keeping_other_ids_preserves_punctuation() {
        let b = parse(
            "@book{a, ids={b, smith~2020, x--y, a^b},year=1998}\n@book{b,title={B}}\n@book{c,crossref={smith~2020}}\n@book{d,crossref={x--y}}\n@book{e,crossref={a^b}}",
        );
        assert_eq!(keys(&b), ["a", "b", "c", "d", "e"]);
        for entry in &b.entries[2..] {
            assert_eq!(entry.paper.year, "1998", "{}", entry.paper.key);
        }
    }

    #[test]
    fn long_notes_do_not_hide_a_paper_and_errors_name_the_field() {
        let b = parse(&format!(
            "@book{{kept,title={{Good}},annote={{{}}}}}\n@book{{lost,title={{{}}}}}",
            "{x}".repeat(20000),
            "{x}".repeat(20000)
        ));
        assert_eq!(keys(&b), ["kept"]);
        assert_eq!(b.entries[0].paper.title, "Good");
        assert!(b.problems.iter().any(|(_, m)| m.contains("in `title`")));
    }

    #[test]
    fn a_long_author_list_keeps_its_accents() {
        let authors = vec!["Garc{\\'i}a, Ana"; 3000].join(" and ");
        let file = format!("@article{{large,author={{{authors}}}}}");
        let b = parse(&file);
        assert_eq!(b.entries[0].paper.authors.len(), 3000);
        assert_eq!(b.entries[0].paper.authors[0], "Ana García");
    }

    #[test]
    fn latex_depth_stops_at_64_but_escaped_braces_are_text() {
        for depth in [65, 10000] {
            let b = parse(&format!(
                "@book{{bad,title={{{}x{}}}}}\n@book{{ok,title=\"{}{}\"}}",
                "\\a{".repeat(depth),
                "}".repeat(depth),
                "\\{".repeat(100),
                "\\}".repeat(100)
            ));
            assert_eq!(keys(&b), ["ok"]);
            assert!(b.problems[0].1.contains("64"));
        }
    }

    #[test]
    fn a_field_limits_groups_and_math_but_keeps_normal_abstracts() {
        for mark in ["{a}", "$x$"] {
            let b = parse(&format!(
                "@book{{bad,title={{{}}}}}\n@book{{ok,title={{{}}}}}",
                mark.repeat(2500),
                mark.repeat(500)
            ));
            assert_eq!(keys(&b), ["ok"]);
        }
    }

    #[test]
    fn a_large_export_can_use_the_same_venue_for_each_entry() {
        let mut file = format!(
            "@string{{venue = {{{}}}}}\n",
            "Annual Conference on Data Science ".repeat(3)
        );
        for i in 0..11000 {
            file.push_str(&format!("@article{{paper{i},journal=venue}}\n"));
        }
        let b = parse(&file);
        assert_eq!(b.entries.len(), 11000);
        assert!(b.problems.is_empty());
    }

    #[test]
    fn repeated_xdata_links_count_each_visit() {
        let mut file = String::from("@xdata{x0,year={1994}}\n");
        for i in 1..=15 {
            let j = i - 1;
            file.push_str(&format!("@xdata{{x{i},xdata={{x{j},x{j}}}}}\n"));
        }
        let b = parse(&file);
        assert!(keys(&b).contains(&"x1"));
        assert!(keys(&b).contains(&"x13"));
        assert!(
            b.problems
                .iter()
                .any(|(_, why)| why.contains("x13 is shown without shared fields"))
        );
    }

    #[test]
    fn a_real_key_wins_over_an_alternate_id() {
        let b = parse(
            "@book{a,ids={b,old},year=1997}\n@book{b,ids={a,old},year=1998}\n@book{c,crossref={b}}\n@book{d,crossref={old}}",
        );
        assert_eq!(keys(&b), ["a", "b", "c", "d"]);
        assert!(b.problems.is_empty());
        assert_eq!(b.entries[2].paper.year, "1998");
        assert_eq!(b.entries[3].paper.year, "1997");
    }

    #[test]
    fn a_bad_inherited_date_keeps_the_other_papers() {
        let b = parse(
            "@book{parent, year={invalid}}\n@book{child, crossref={parent}}\n@book{ok, title={Good}}",
        );
        assert!(keys(&b).contains(&"ok"));
        assert!(!b.problems.is_empty());
        assert!(b.problems[0].1.contains("Check"), "{:?}", b.problems);
    }

    #[test]
    fn shared_fields_count_the_bytes_of_each_copy() {
        let text = format!(
            "@xdata{{big, year={{2024}}, note={{{}}}}}\n@book{{lost, xdata={{big,big,big}}}}\n@book{{ok, xdata={{big}}}}",
            "x".repeat(400000)
        );
        let b = parse(&text);
        assert_eq!(keys(&b), ["big", "lost", "ok"]);
        assert!(
            b.problems[0]
                .1
                .contains("Line 2: lost is shown without shared fields")
        );
        assert!(b.entries[1].paper.year.is_empty());
        assert_eq!(b.entries[2].paper.year, "2024");
    }

    #[test]
    fn unsafe_references_keep_papers_with_readable_local_fields() {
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
                let expected = if bad.contains("title=") {
                    vec!["ok"]
                } else if bad.contains("@xdata{other") {
                    vec!["lost", "other", "ok"]
                } else {
                    vec!["lost", "ok"]
                };
                assert_eq!(keys(&b), expected, "{bad}");
                if !bad.contains("title=") {
                    assert!(b.problems.iter().any(|(line, why)| *line == 0
                        && why.contains("lost is shown without shared fields")));
                }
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
