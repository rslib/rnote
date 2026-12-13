use std::ops::Range;

/// One `[[...]]` or `![[...]]` found in the source, with exact byte ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawWikiLink {
    pub range: Range<usize>,
    pub target_range: Range<usize>,
    pub subpath: Option<String>,
    pub alias: Option<String>,
    pub embed: bool,
}

/// Finds wiki links outside fenced code, inline code and `%%` comments.
///
/// Rename rewrites links by these ranges, so they come from the source
/// itself and not from the Markdown tree, whose inline positions are not exact.
pub(crate) fn wiki_links(text: &str) -> Vec<RawWikiLink> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut in_comment = false;
    let mut line_start = 0;
    while line_start < b.len() {
        let line_end = memchr(b'\n', &b[line_start..]).map_or(b.len(), |i| line_start + i);
        let line = &b[line_start..line_end];
        if let Some(open) = fence_marker(line) {
            match fence {
                None if !in_comment => {
                    fence = Some(open);
                    line_start = line_end + 1;
                    continue;
                }
                Some((ch, len)) if ch == open.0 && open.1 >= len && is_bare_fence(line) => {
                    fence = None;
                    line_start = line_end + 1;
                    continue;
                }
                _ => {}
            }
        }
        if fence.is_none() {
            scan_line(text, line_start, line_end, &mut in_comment, &mut out);
        }
        line_start = line_end + 1;
    }
    out
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&c| c == needle)
}

/// The fence char and its run length when `line` opens or closes a code fence.
fn fence_marker(line: &[u8]) -> Option<(u8, usize)> {
    let indent = line.iter().take_while(|&&c| c == b' ').count();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let ch = *rest.first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let run = rest.iter().take_while(|&&c| c == ch).count();
    (run >= 3).then_some((ch, run))
}

fn is_bare_fence(line: &[u8]) -> bool {
    let t = line.trim_ascii();
    t.iter().all(|&c| c == t[0])
}

fn scan_line(
    text: &str,
    start: usize,
    end: usize,
    in_comment: &mut bool,
    out: &mut Vec<RawWikiLink>,
) {
    let b = text.as_bytes();
    let mut i = start;
    while i < end {
        if *in_comment {
            match find(b, i, end, b"%%") {
                Some(j) => {
                    *in_comment = false;
                    i = j + 2;
                }
                None => return,
            }
            continue;
        }
        match b[i] {
            b'\\' => i += 2,
            b'%' if b.get(i + 1) == Some(&b'%') => {
                *in_comment = true;
                i += 2;
            }
            b'`' => {
                let run = b[i..end].iter().take_while(|&&c| c == b'`').count();
                i = close_code_span(b, i + run, end, run).unwrap_or(i + run);
            }
            b'[' if b.get(i + 1) == Some(&b'[') => {
                let embed = i > start && b[i - 1] == b'!';
                match link_at(text, i, end, embed) {
                    Some(link) => {
                        i = link.range.end;
                        out.push(link);
                    }
                    None => i += 2,
                }
            }
            _ => i += 1,
        }
    }
}

fn find(b: &[u8], from: usize, end: usize, pat: &[u8]) -> Option<usize> {
    (from..end.saturating_sub(pat.len() - 1)).find(|&j| &b[j..j + pat.len()] == pat)
}

/// The end of a code span whose opening run of `run` backticks ends at `from`.
fn close_code_span(b: &[u8], from: usize, end: usize, run: usize) -> Option<usize> {
    let mut j = from;
    while j < end {
        if b[j] == b'`' {
            let n = b[j..end].iter().take_while(|&&c| c == b'`').count();
            if n == run {
                return Some(j + n);
            }
            j += n;
        } else {
            j += 1;
        }
    }
    None
}

fn link_at(text: &str, open: usize, end: usize, embed: bool) -> Option<RawWikiLink> {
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

/// Splits at the first `|`, also the `\|` that Obsidian writes inside tables.
fn split_alias(inner: &str) -> Option<(&str, &str)> {
    let p = inner.find('|')?;
    let target = inner[..p].strip_suffix('\\').unwrap_or(&inner[..p]);
    Some((target, &inner[p + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(text: &str) -> Vec<String> {
        wiki_links(text)
            .iter()
            .map(|l| text[l.target_range.clone()].to_string())
            .collect()
    }

    #[test]
    fn finds_parts_and_exact_ranges() {
        let text = "see [[Folder/Note#Head|the note]] and ![[img.png]] then [[n#^blk]]";
        let links = wiki_links(text);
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
    fn skips_code_and_comments() {
        let text = "a [[one]] `[[two]]` %%[[three]]%% b\n```\n[[four]]\n```\n%% start\n[[five]]\nend %% [[six]]\n``x`` [[seven]]";
        assert_eq!(targets(text), ["one", "six", "seven"]);
    }

    #[test]
    fn table_alias_and_same_note_heading() {
        let text = "| [[note\\|alias]] | [[#Local]] |";
        let links = wiki_links(text);
        assert_eq!(&text[links[0].target_range.clone()], "note");
        assert_eq!(links[0].alias.as_deref(), Some("alias"));
        assert_eq!(&text[links[1].target_range.clone()], "");
        assert_eq!(links[1].subpath.as_deref(), Some("Local"));
    }

    #[test]
    fn unclosed_is_not_a_link() {
        assert!(wiki_links("[[open\nclosed]]").is_empty());
    }
}
