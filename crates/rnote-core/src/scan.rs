use std::ops::Range;

use crate::cite::{self, Citation};

/// One `[[...]]` or `![[...]]` found in the source, with exact byte ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawWikiLink {
    pub range: Range<usize>,
    pub target_range: Range<usize>,
    pub subpath: Option<String>,
    pub alias: Option<String>,
    pub embed: bool,
}

/// Finds wiki links and citations outside `skip`, inline code and `%%` comments.
///
/// `skip` holds the sorted ranges the Markdown parser marks as front matter, code,
/// HTML or math. Rename rewrites links by these ranges, so they come from the source
/// itself and not from the Markdown tree, whose inline positions are not exact.
pub(crate) fn inline_links(text: &str, skip: &[Range<usize>]) -> (Vec<RawWikiLink>, Vec<Citation>) {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut citations = Vec::new();
    let mut skip = skip.iter().peekable();
    let mut in_comment = false;
    let mut line_end = 0;
    let mut spans = CodeSpans::default();
    let mut i = 0;
    while i < b.len() {
        while skip.peek().is_some_and(|r| r.end <= i) {
            skip.next();
        }
        if let Some(r) = skip.peek()
            && r.start <= i
        {
            i = r.end;
            continue;
        }
        if in_comment {
            match find(b, i, b.len(), b"%%") {
                Some(j) => {
                    in_comment = false;
                    i = j + 2;
                }
                None => break,
            }
            continue;
        }
        if b[i] == b'[' && i >= line_end {
            line_end = memchr(b'\n', &b[i..]).map_or(b.len(), |n| i + n);
        }
        match b[i] {
            b'\\' => i += 2,
            b'%' if b.get(i + 1) == Some(&b'%') => {
                in_comment = true;
                i += 2;
            }
            b'`' => {
                let run = b[i..].iter().take_while(|&&c| c == b'`').count();
                i = spans.close(b, i + run, run).unwrap_or(i + run);
            }
            b'[' if b.get(i + 1) == Some(&b'[') => {
                let embed = i > 0 && b[i - 1] == b'!';
                match link_at(text, i, line_end, embed) {
                    Some(link) => {
                        i = link.range.end;
                        out.push(link);
                    }
                    None => i += 2,
                }
            }
            b'[' => match cite::group_at(text, i, line_end) {
                Some(group) => {
                    i = group[0].group.end;
                    citations.extend(group);
                }
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    (out, citations)
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&c| c == needle)
}

fn find(b: &[u8], from: usize, end: usize, pat: &[u8]) -> Option<usize> {
    (from..end.saturating_sub(pat.len() - 1)).find(|&j| &b[j..j + pat.len()] == pat)
}

#[derive(Default)]
struct CodeSpans {
    scanned: usize,
    ends: std::collections::HashMap<usize, std::collections::VecDeque<usize>>,
}

impl CodeSpans {
    /// A code span can cross a line end but stops at a blank line.
    fn close(&mut self, b: &[u8], from: usize, run: usize) -> Option<usize> {
        if from <= self.scanned {
            let ends = self.ends.get_mut(&run)?;
            while let Some(end) = ends.pop_front() {
                if end > from {
                    return Some(end);
                }
            }
            return None;
        }
        self.ends = Default::default();
        let mut j = from;
        while j < b.len() {
            match b[j] {
                b'`' => {
                    let n = b[j..].iter().take_while(|&&c| c == b'`').count();
                    j += n;
                    if n == run {
                        self.scanned = j;
                        return Some(j);
                    }
                    self.ends.entry(n).or_default().push_back(j);
                }
                b'\n' => {
                    let next = b[j + 1..].iter().position(|&c| c != b' ' && c != b'\t');
                    if next.is_none_or(|k| b[j + 1 + k] == b'\n') {
                        self.scanned = j;
                        return None;
                    }
                    j += 1;
                }
                _ => j += 1,
            }
        }
        self.scanned = j;
        None
    }
}

fn link_at(text: &str, open: usize, end: usize, embed: bool) -> Option<RawWikiLink> {
    let b = text.as_bytes();
    let inner_start = open + 2;
    let close = (inner_start..end.saturating_sub(1))
        .find(|&j| matches!((b[j], b[j + 1]), (b'[', b'[') | (b']', b']')))?;
    let inner = &text[inner_start..close];
    if inner.is_empty() || b[close] == b'[' {
        return None;
    }
    let (target_part, alias) = match split_alias(inner) {
        Some((t, a)) => (t, Some(a.trim().to_string())),
        None => (inner, None),
    };
    let (note, subpath) = match target_part.find('#') {
        Some(h) => (
            &target_part[..h],
            Some(target_part[h + 1..].trim().to_string()),
        ),
        None => (target_part, None),
    };
    let lead = note.len() - note.trim_start().len();
    let target_start = inner_start + lead;
    let target_end = target_start + note.trim().len();
    Some(RawWikiLink {
        range: if embed { open - 1 } else { open }..close + 2,
        target_range: target_start..target_end,
        subpath,
        alias,
        embed,
    })
}

/// Splits at the first `|`, also the `\|` that Obsidian writes inside tables.
pub fn split_alias(inner: &str) -> Option<(&str, &str)> {
    let p = inner.find('|')?;
    let target = inner[..p].strip_suffix('\\').unwrap_or(&inner[..p]);
    Some((target, &inner[p + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A code span can cross a line end but stops at a blank line.
    fn close_code_span(b: &[u8], from: usize, run: usize) -> Option<usize> {
        let mut j = from;
        while j < b.len() {
            match b[j] {
                b'`' => {
                    let n = b[j..].iter().take_while(|&&c| c == b'`').count();
                    if n == run {
                        return Some(j + n);
                    }
                    j += n;
                }
                b'\n' => {
                    let next = b[j + 1..].iter().position(|&c| c != b' ' && c != b'\t');
                    if next.is_none_or(|k| b[j + 1 + k] == b'\n') {
                        return None;
                    }
                    j += 1;
                }
                _ => j += 1,
            }
        }
        None
    }

    fn old_inline_links(text: &str, skip: &[Range<usize>]) -> (Vec<RawWikiLink>, Vec<Citation>) {
        let b = text.as_bytes();
        let mut out = Vec::new();
        let mut citations = Vec::new();
        let mut skip = skip.iter().peekable();
        let mut in_comment = false;
        let mut i = 0;
        while i < b.len() {
            while skip.peek().is_some_and(|r| r.end <= i) {
                skip.next();
            }
            if let Some(r) = skip.peek()
                && r.start <= i
            {
                i = r.end;
                continue;
            }
            if in_comment {
                match find(b, i, b.len(), b"%%") {
                    Some(j) => {
                        in_comment = false;
                        i = j + 2;
                    }
                    None => break,
                }
                continue;
            }
            match b[i] {
                b'\\' => i += 2,
                b'%' if b.get(i + 1) == Some(&b'%') => {
                    in_comment = true;
                    i += 2;
                }
                b'`' => {
                    let run = b[i..].iter().take_while(|&&c| c == b'`').count();
                    i = close_code_span(b, i + run, run).unwrap_or(i + run);
                }
                b'[' if b.get(i + 1) == Some(&b'[') => {
                    let embed = i > 0 && b[i - 1] == b'!';
                    let line_end = memchr(b'\n', &b[i..]).map_or(b.len(), |n| i + n);
                    match old_link_at(text, i, line_end, embed) {
                        Some(link) => {
                            i = link.range.end;
                            out.push(link);
                        }
                        None => i += 2,
                    }
                }
                b'[' => {
                    let line_end = memchr(b'\n', &b[i..]).map_or(b.len(), |n| i + n);
                    match cite::group_at(text, i, line_end) {
                        Some(group) => {
                            i = group[0].group.end;
                            citations.extend(group);
                        }
                        None => i += 1,
                    }
                }
                _ => i += 1,
            }
        }
        (out, citations)
    }

    fn old_link_at(text: &str, open: usize, end: usize, embed: bool) -> Option<RawWikiLink> {
        let b = text.as_bytes();
        let inner_start = open + 2;
        let close = find(b, inner_start, end, b"]]")?;
        let inner = &text[inner_start..close];
        if inner.is_empty() || inner.contains("[[") {
            return None;
        }
        let (target_part, alias) = match split_alias(inner) {
            Some((t, a)) => (t, Some(a.trim().to_string())),
            None => (inner, None),
        };
        let (note, subpath) = match target_part.find('#') {
            Some(h) => (
                &target_part[..h],
                Some(target_part[h + 1..].trim().to_string()),
            ),
            None => (target_part, None),
        };
        let lead = note.len() - note.trim_start().len();
        let target_start = inner_start + lead;
        let target_end = target_start + note.trim().len();
        Some(RawWikiLink {
            range: if embed { open - 1 } else { open }..close + 2,
            target_range: target_start..target_end,
            subpath,
            alias,
            embed,
        })
    }

    #[test]
    fn two_megabytes_of_unclosed_backticks_finish_in_seconds() {
        let mut text = String::new();
        for n in 1..=2048 {
            text.push_str(&"\x60".repeat(n));
            text.push(' ');
        }
        let start = std::time::Instant::now();
        assert_eq!(inline_links(&text, &[]), (vec![], vec![]));
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn long_unclosed_links_take_less_than_a_second() {
        let text = "[".repeat(2 * 1024 * 1024);
        let start = std::time::Instant::now();
        assert_eq!(inline_links(&text, &[]), (vec![], vec![]));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn random_links_and_citations_match_the_old_scanner() {
        let pieces = [
            "[", "[[", "]", "]]", "!", "\\", "\n", "%%", "\x60", "\x60\x60", "#", "a", "@x", "|",
            " ", "\u{e9}", "[[a|b]]", "[@k]",
        ];
        let mut seed = 42_u32;
        for _ in 0..2000 {
            let mut text = String::new();
            for _ in 0..80 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                text.push_str(pieces[seed as usize % pieces.len()]);
            }
            let skip = [5..13, 41..55];
            assert_eq!(
                inline_links(&text, &skip),
                old_inline_links(&text, &skip),
                "{text:?}"
            );
        }
    }

    fn wiki_links(text: &str, skip: &[Range<usize>]) -> Vec<RawWikiLink> {
        inline_links(text, skip).0
    }

    fn targets(text: &str) -> Vec<String> {
        wiki_links(text, &[])
            .iter()
            .map(|l| text[l.target_range.clone()].to_string())
            .collect()
    }

    #[test]
    fn finds_parts_and_exact_ranges() {
        let text = "see [[Folder/Note#Head|the note]] and ![[img.png]] then [[n#^blk]]";
        let links = wiki_links(text, &[]);
        assert_eq!(links.len(), 3);
        assert_eq!(
            &text[links[0].range.clone()],
            "[[Folder/Note#Head|the note]]"
        );
        assert_eq!(&text[links[0].target_range.clone()], "Folder/Note");
        assert_eq!(links[0].subpath.as_deref(), Some("Head"));
        assert_eq!(links[0].alias.as_deref(), Some("the note"));
        assert!(links[1].embed);
        assert_eq!(&text[links[1].range.clone()], "![[img.png]]");
        assert_eq!(links[2].subpath.as_deref(), Some("^blk"));
    }

    #[test]
    fn skips_code_spans_and_comments() {
        let text = "a [[one]] `[[two]]` %%[[three]]%% b\n%% start\n[[five]]\nend %% [[six]]\n``x`` [[seven]]";
        assert_eq!(targets(text), ["one", "six", "seven"]);
    }

    #[test]
    fn code_span_crosses_lines_but_not_paragraphs() {
        assert_eq!(targets("`start\n[[inspan]]\nend` [[out]]"), ["out"]);
        assert_eq!(targets("`open\n\n[[after]]"), ["after"]);
    }

    #[test]
    fn skips_given_ranges() {
        let text = "[[a]] [[b]] [[c]]";
        assert_eq!(
            wiki_links(text, std::slice::from_ref(&(6..11)))
                .iter()
                .map(|l| &text[l.target_range.clone()])
                .collect::<Vec<_>>(),
            ["a", "c"]
        );
    }

    #[test]
    fn table_alias_and_same_note_heading() {
        let text = "| [[note\\|alias]] | [[#Local]] |";
        let links = wiki_links(text, &[]);
        assert_eq!(&text[links[0].target_range.clone()], "note");
        assert_eq!(links[0].alias.as_deref(), Some("alias"));
        assert_eq!(&text[links[1].target_range.clone()], "");
        assert_eq!(links[1].subpath.as_deref(), Some("Local"));
    }

    #[test]
    fn unclosed_is_not_a_link() {
        assert!(wiki_links("[[open\nclosed]]", &[]).is_empty());
    }
}
