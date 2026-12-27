//! Pandoc citations in note text, and the note of one paper.

use std::ops::Range;

use crate::props::{
    PropNode, PropScalar, PropStep, emit_yaml_map, parse_front_matter_tree, set_prop_at,
};

/// The longest file name stem that [`paper_file_stem`] gives, in characters.
const STEM_MAX: usize = 100;

/// One `@key` inside a bracket group, such as `[@smith2024, p. 3]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    pub key: String,
    /// The bytes of `key` in the source.
    pub key_range: Range<usize>,
    /// This citation with its prefix and locator, without the `;` around it.
    pub range: Range<usize>,
    /// The whole group, brackets included. The citations of one group share it.
    pub group: Range<usize>,
}

/// One entry of a bibliography. An absent field is empty.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Paper {
    pub key: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: String,
    pub venue: String,
    pub doi: String,
}

/// True when `key` can follow `@` with no braces.
pub fn is_plain_cite_key(key: &str) -> bool {
    plain_key_len(key) == key.len() && !key.is_empty()
}

/// `@key`, with braces when the key needs them.
pub fn cite_ref(key: &str) -> String {
    if is_plain_cite_key(key) {
        format!("@{key}")
    } else {
        format!("@{{{key}}}")
    }
}

/// The length of the plain key that `s` starts with. Punctuation belongs to a key only
/// between two word characters, so the full stop after a citation does not.
fn plain_key_len(s: &str) -> usize {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut len = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next_is_word = chars.peek().is_some_and(|&(_, n)| word(n));
        if word(c) || (i > 0 && ":.#$%&-+?<>~/".contains(c) && next_is_word) {
            len = i + c.len_utf8();
        } else {
            break;
        }
    }
    len
}

/// The citations of the bracket group that opens at byte `open`, all on one line that ends
/// at `end`. `None` unless each part between `;` holds one, so `[a@b.c]` stays text, and
/// for a Markdown link such as `[@name](url)`.
pub(crate) fn group_at(text: &str, open: usize, end: usize) -> Option<Vec<Citation>> {
    let inner_at = open + 1;
    let line = &text[inner_at..end];
    let mut depth = 0usize;
    let close = line.char_indices().find_map(|(i, c)| {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '[' | '`' => return Some(None),
            ']' if depth == 0 => return Some(Some(i)),
            _ => {}
        }
        None
    })??;
    if line[close + 1..].starts_with('(') {
        return None;
    }
    let group = open..inner_at + close + 1;
    let mut out = Vec::new();
    let mut at = inner_at;
    for part in line[..close].split(';') {
        let lead = part.len() - part.trim_start().len();
        let start = at + lead;
        let (key, key_at) = key_in(part)?;
        out.push(Citation {
            key: key.to_string(),
            key_range: at + key_at..at + key_at + key.len(),
            range: start..start + part.trim().len(),
            group: group.clone(),
        });
        at += part.len() + 1;
    }
    Some(out)
}

/// The first key of `part` and its byte offset. The `@` starts a word, after an optional `-`.
fn key_in(part: &str) -> Option<(&str, usize)> {
    let mut unclosed = false;
    part.match_indices('@').find_map(|(i, _)| {
        let before = &part[..i];
        let before = before.strip_suffix('-').unwrap_or(before);
        if !(before.is_empty() || before.ends_with(char::is_whitespace)) {
            return None;
        }
        let rest = &part[i + 1..];
        if let Some(braced) = rest.strip_prefix('{') {
            if unclosed {
                return None;
            }
            let Some(end) = braced.find('}') else {
                unclosed = true;
                return None;
            };
            let key = &braced[..end];
            return (!key.trim().is_empty()).then_some((key, i + 2));
        }
        let len = plain_key_len(rest);
        (len > 0).then(|| (&rest[..len], i + 1))
    })
}

/// True for a `.bib` file, in any case.
pub fn is_bib_path(rel: &str) -> bool {
    rel.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("bib"))
}

/// True for the `.csl` file of a citation style, in any case.
pub fn is_style_path(rel: &str) -> bool {
    rel.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("csl"))
}

/// A file name stem for the note and the PDF of `key`, safe on every system. Two keys can
/// give the same stem, so the caller checks that the name is free.
pub fn paper_file_stem(key: &str) -> String {
    let safe: String = key
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .take(STEM_MAX)
        .collect();
    let safe = safe.trim_matches(['.', '-']);
    // Windows takes these names, with any extension, for devices.
    let name = safe.split('.').next().unwrap_or("").to_lowercase();
    let device = ["con", "prn", "aux", "nul"].contains(&name.as_str())
        || ["com", "lpt"].iter().any(|d| {
            name.strip_prefix(d)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        });
    if safe.is_empty() {
        "paper".into()
    } else if device {
        format!("paper-{safe}")
    } else {
        safe.to_string()
    }
}

/// The front matter that rnote owns in a paper note. An empty field is left out.
fn owned_props(p: &Paper) -> Vec<(&'static str, PropNode)> {
    let text = |s: &str| PropNode::Scalar(PropScalar::Text(s.to_string()));
    let mut out = Vec::new();
    if !p.title.is_empty() {
        out.push(("title", text(&p.title)));
    }
    if !p.authors.is_empty() {
        let authors = p.authors.iter().map(|a| text(a)).collect();
        out.push(("authors", PropNode::List(authors)));
    }
    if !p.year.is_empty() {
        let year = if p.year.bytes().all(|b| b.is_ascii_digit()) {
            PropNode::Scalar(PropScalar::Number(p.year.clone()))
        } else {
            text(&p.year)
        };
        out.push(("year", year));
    }
    if !p.doi.is_empty() {
        out.push(("doi", text(&p.doi)));
    }
    out
}

/// The text of a new paper note. `pdf` is the vault path of its PDF.
pub fn paper_note(p: &Paper, pdf: Option<&str>) -> String {
    let text = |s: &str| PropNode::Scalar(PropScalar::Text(s.to_string()));
    let mut props: Vec<(String, PropNode)> = owned_props(p)
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    props.push(("citekey".into(), text(&p.key)));
    props.push(("reading".into(), text("unread")));
    let heading = if p.title.is_empty() { &p.key } else { &p.title };
    let pdf = pdf.map_or(String::new(), |path| format!("{}\n\n", pdf_line(path)));
    format!(
        "---\n{}---\n\n# {heading}\n\n{pdf}## Highlights\n\n```highlights\n```\n\n## Notes\n\n",
        emit_yaml_map(&props)
    )
}

fn pdf_line(path: &str) -> String {
    format!("PDF: [[{path}]]")
}

/// `text` with a link to the PDF at `path` under its first heading, or under the front
/// matter when it has no heading.
pub fn add_pdf_link(text: &str, path: &str) -> String {
    let note = crate::parse(text);
    let at = note.headings.first().map_or_else(
        || text.len() - crate::strip_front_matter(text).len(),
        |h| h.range.end,
    );
    let (before, after) = text.split_at(at);
    let before = before.trim_end_matches(['\n', '\r']);
    let gap = if before.is_empty() { "" } else { "\n\n" };
    format!(
        "{before}{gap}{}\n\n{}",
        pdf_line(path),
        after.trim_start_matches(['\n', '\r'])
    )
}

/// `text` with the owned front matter of `p`. The body, the other properties and the
/// comments stay, and so does an owned property whose field `p` does not have.
pub fn refresh_paper_note(text: &str, p: &Paper) -> String {
    let now = parse_front_matter_tree(text);
    let mut out = text.to_string();
    for (key, value) in owned_props(p) {
        if now.iter().any(|(k, v)| k == key && *v == value) {
            continue;
        }
        out = set_prop_at(&out, &[PropStep::Key(key.to_string())], value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cites(text: &str) -> Vec<(String, String)> {
        crate::parse(text)
            .citations
            .iter()
            .map(|c| {
                assert_eq!(&text[c.key_range.clone()], c.key);
                (c.key.clone(), text[c.range.clone()].to_string())
            })
            .collect()
    }

    fn keys(text: &str) -> Vec<String> {
        cites(text).into_iter().map(|c| c.0).collect()
    }

    fn paper() -> Paper {
        Paper {
            key: "smith2024".into(),
            title: "Bursts: a \"study\"".into(),
            authors: vec!["Ada Smith".into(), "Bo Ng".into()],
            year: "2024".into(),
            venue: "SC".into(),
            doi: "10.1/x".into(),
        }
    }

    #[test]
    fn missing_key_braces_do_not_hide_a_later_key() {
        let text = format!("{}@ok", "@{ ".repeat(700000));
        let start = std::time::Instant::now();
        assert_eq!(key_in(&text), Some(("ok", text.len() - 2)));
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn reads_a_group_with_prefix_locator_and_suppressed_author() {
        let text = "As [see @smith2024, pp. 3-4; -@doe_99] shows.";
        assert_eq!(
            cites(text),
            [
                ("smith2024".into(), "see @smith2024, pp. 3-4".into()),
                ("doe_99".into(), "-@doe_99".into())
            ]
        );
        let c = &crate::parse(text).citations;
        assert_eq!(
            &text[c[1].group.clone()],
            "[see @smith2024, pp. 3-4; -@doe_99]"
        );
    }

    #[test]
    fn keys_keep_inner_punctuation_and_braces_hold_odd_ones() {
        assert_eq!(keys("[@DBLP:conf/sc/Li24.]"), ["DBLP:conf/sc/Li24"]);
        assert_eq!(keys("[@{a b--c}, p. 1]"), ["a b--c"]);
        assert_eq!(keys("[@müller20]"), ["müller20"]);
        assert_eq!(cite_ref("smith2024"), "@smith2024");
        assert_eq!(cite_ref("a--b"), "@{a--b}");
        assert_eq!(keys(&format!("[{}]", cite_ref("a--b"))), ["a--b"]);
    }

    #[test]
    fn text_that_only_looks_like_a_citation_is_none() {
        for text in [
            "@smith2024 says",
            "[mail a@b.com]",
            "[@name](https://a.com)",
            "[@a; no key]",
            "`[@a]`",
            "```\n[@a]\n```",
            "---\nx: \"[@a]\"\n---\n",
            "%%[@a]%%",
            "\\[@a]",
            "[@a\nb]",
            "[[@a]]",
            "[@]",
            "[@{}]",
        ] {
            assert_eq!(keys(text), Vec::<String>::new(), "{text}");
        }
    }

    #[test]
    fn citations_and_wiki_links_share_a_line() {
        let note = crate::parse("[@a] and [[b]] and [@c]");
        assert_eq!(note.citations.len(), 2);
        assert_eq!(note.links.len(), 1);
    }

    #[test]
    fn a_file_stem_is_safe_on_every_system() {
        assert_eq!(paper_file_stem("DBLP:conf/sc/Li24"), "DBLP-conf-sc-Li24");
        assert_eq!(paper_file_stem("../../etc"), "etc");
        assert_eq!(paper_file_stem("..."), "paper");
        assert_eq!(paper_file_stem("Aux.2"), "paper-Aux.2");
        assert_eq!(paper_file_stem("com1"), "paper-com1");
        assert_eq!(paper_file_stem("com2024"), "com2024");
        assert!(paper_file_stem(&"a".repeat(400)).len() <= STEM_MAX);
    }

    #[test]
    fn a_new_paper_note_parses_back_and_is_no_task() {
        let text = paper_note(&paper(), Some("papers/smith2024.pdf"));
        let note = crate::parse(&text);
        let get = |k: &str| {
            note.properties
                .iter()
                .find(|p| p.key == k)
                .map(|p| p.value.clone())
        };
        use crate::PropValue::{List, Number, Text};
        assert_eq!(get("title"), Some(Text("Bursts: a \"study\"".into())));
        assert_eq!(
            get("authors"),
            Some(List(vec!["Ada Smith".into(), "Bo Ng".into()]))
        );
        assert_eq!(get("year"), Some(Number("2024".into())));
        assert_eq!(get("citekey"), Some(Text("smith2024".into())));
        assert_eq!(get("reading"), Some(Text("unread".into())));
        assert_eq!(get("status"), None);
        assert_eq!(get("venue"), None);
        assert_eq!(note.links[0].target, "papers/smith2024.pdf");
        assert!(text.contains("```highlights\n```"));
    }

    #[test]
    fn a_number_like_key_stays_text() {
        let p = Paper {
            key: "2024".into(),
            ..Paper::default()
        };
        let note = crate::parse(&paper_note(&p, None));
        let key = note.properties.iter().find(|p| p.key == "citekey").unwrap();
        assert_eq!(key.value, crate::PropValue::Text("2024".into()));
    }

    #[test]
    fn a_refresh_changes_only_the_owned_fields() {
        let text = "---\n# mine\ntitle: Old\nvenue: mine\nreading: read\nrating: 5\ndoi: 10.1/hand\ncitekey: smith2024\n---\n# My heading\n\nMy words.\n";
        let p = Paper {
            doi: String::new(),
            ..paper()
        };
        let out = refresh_paper_note(text, &p);
        for kept in [
            "# mine\n",
            "reading: read\n",
            "rating: 5\n",
            "venue: mine\n",
            "doi: 10.1/hand\n",
            "---\n# My heading\n\nMy words.\n",
        ] {
            assert!(out.contains(kept), "{kept:?} in {out}");
        }
        assert!(!out.contains("Old"));
        assert!(out.contains("2024"));
        assert_eq!(refresh_paper_note(&out, &p), out, "a second one is a no-op");
    }

    #[test]
    fn a_pdf_link_goes_under_the_heading_and_keeps_the_text() {
        assert_eq!(
            add_pdf_link("---\na: 1\n---\n# T\n\nBody\n", "papers/x.pdf"),
            "---\na: 1\n---\n# T\n\nPDF: [[papers/x.pdf]]\n\nBody\n"
        );
        assert_eq!(
            add_pdf_link("---\na: 1\n---\nBody\n", "x.pdf"),
            "---\na: 1\n---\n\nPDF: [[x.pdf]]\n\nBody\n"
        );
        assert_eq!(add_pdf_link("Body\n", "x.pdf"), "PDF: [[x.pdf]]\n\nBody\n");
    }
}
