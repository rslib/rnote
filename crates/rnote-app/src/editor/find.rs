//! Find in the note: the matches of a query with smart case, and the steps between them.

use std::ops::Range;

use caseless::Caseless;

/// Every match of `query` in `text`, in order and not overlapping, as byte ranges on
/// char boundaries. Case is ignored by Unicode case folding unless `query` holds a
/// capital letter.
pub fn find_all(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    if query.chars().any(char::is_uppercase) {
        return text
            .match_indices(query)
            .map(|(i, m)| i..i + m.len())
            .collect();
    }
    if text.is_ascii() && query.is_ascii() {
        let (t, q) = (text.as_bytes(), query.as_bytes());
        let mut out = Vec::new();
        let mut i = 0;
        while i + q.len() <= t.len() {
            if t[i..i + q.len()].eq_ignore_ascii_case(q) {
                out.push(i..i + q.len());
                i += q.len();
            } else {
                i += 1;
            }
        }
        return out;
    }
    let needle: String = query.chars().default_case_fold().collect();
    let (mut out, mut at) = (Vec::new(), 0);
    while let Some(c) = text[at..].chars().next() {
        at += match folded_prefix(&text[at..], &needle) {
            Some(len) => {
                out.push(at..at + len);
                len
            }
            None => c.len_utf8(),
        };
    }
    out
}

/// The bytes at the start of `text` that fold to `needle`. One char can fold to more than
/// one, and a match must take all of them.
fn folded_prefix(text: &str, needle: &str) -> Option<usize> {
    let mut left = needle.chars();
    for (i, c) in text.char_indices() {
        if left.as_str().is_empty() {
            return Some(i);
        }
        if c.is_ascii() {
            if left.next()? != c.to_ascii_lowercase() {
                return None;
            }
            continue;
        }
        for folded in std::iter::once(c).default_case_fold() {
            if left.next()? != folded {
                return None;
            }
        }
    }
    left.as_str().is_empty().then_some(text.len())
}

/// The query, its matches in the current text and the current match.
#[derive(Debug, Default)]
pub struct Find {
    pub query: String,
    pub matches: Vec<Range<usize>>,
    pub current: Option<usize>,
}

impl Find {
    /// Finds `query` in `text`; the current match is the first at or after `from`.
    #[cfg(test)]
    pub fn search(&mut self, text: &str, query: &str, from: usize) {
        self.search_min(text, query, from, 0);
    }

    /// Finds `query` in `text`, ignoring matches that start before `min_byte`.
    pub fn search_min(&mut self, text: &str, query: &str, from: usize, min_byte: usize) {
        self.query = query.to_string();
        self.refresh_min(text, from, min_byte);
    }

    /// Finds the query again in the changed `text`, from `from` as `search` does.
    #[cfg(test)]
    pub fn refresh(&mut self, text: &str, from: usize) {
        self.refresh_min(text, from, 0);
    }

    /// Finds the query again in the changed `text`, ignoring matches before `min_byte`.
    pub fn refresh_min(&mut self, text: &str, from: usize, min_byte: usize) {
        self.matches = find_all(text, &self.query);
        if min_byte > 0 {
            self.matches.retain(|m| m.start >= min_byte);
        }
        self.current = self.wrap(self.matches.partition_point(|m| m.start < from));
    }

    /// Makes the match after (or before) the selection `sel` current, wrapping at the
    /// ends, and gives its range. From a caret, next is the match at or after it.
    pub fn step(&mut self, sel: Range<usize>, forward: bool) -> Option<Range<usize>> {
        let n = self.matches.len();
        if n == 0 {
            return None;
        }
        self.current = if forward {
            self.wrap(self.matches.partition_point(|m| {
                m.start < sel.start || (m.start == sel.start && !sel.is_empty())
            }))
        } else {
            let i = self.matches.partition_point(|m| m.start < sel.start);
            Some(i.checked_sub(1).unwrap_or(n - 1))
        };
        self.current_range()
    }

    /// The range of the current match.
    pub fn current_range(&self) -> Option<Range<usize>> {
        self.matches.get(self.current?).cloned()
    }

    /// "i of N", "No matches", or nothing for an empty query.
    pub fn label(&self) -> String {
        match self.current {
            _ if self.query.is_empty() => String::new(),
            Some(i) => format!("{} of {}", i + 1, self.matches.len()),
            None => "No matches".to_string(),
        }
    }

    /// Index `i`, or the first match when `i` is past the last; `None` with no matches.
    fn wrap(&self, i: usize) -> Option<usize> {
        match self.matches.len() {
            0 => None,
            n => Some(if i < n { i } else { 0 }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, query: &str) -> Vec<&'a str> {
        find_all(text, query)
            .into_iter()
            .map(|r| &text[r])
            .collect()
    }

    #[test]
    fn a_lowercase_query_ignores_case() {
        assert_eq!(
            found("Alpha alpha ALPHA alp", "alpha"),
            ["Alpha", "alpha", "ALPHA"]
        );
        assert_eq!(find_all("Alpha alpha", "alpha"), [0..5, 6..11]);
    }

    #[test]
    fn a_capital_in_the_query_matches_case() {
        assert_eq!(found("Alpha alpha ALPHA", "Alpha"), ["Alpha"]);
        assert_eq!(found("Alpha alpha ALPHA", "ALPHA"), ["ALPHA"]);
    }

    #[test]
    fn matches_do_not_overlap_and_an_empty_query_finds_nothing() {
        assert_eq!(find_all("aaaa", "aa"), [0..2, 2..4]);
        assert!(find_all("abc", "").is_empty());
        assert!(find_all("", "a").is_empty());
        assert!(find_all("abc", "abcd").is_empty());
    }

    #[test]
    fn matches_in_any_utf8_sit_on_char_boundaries() {
        let text = "Caf\u{e9} caf\u{c9} \u{1f600}x \u{130}x Stra\u{df}e";
        assert_eq!(found(text, "caf\u{e9}"), ["Caf\u{e9}", "caf\u{c9}"]);
        assert_eq!(found(text, "\u{1f600}x"), ["\u{1f600}x"]);
        // The capital dotted I folds to two chars; half of it is no match.
        assert!(find_all(text, "ix").is_empty());
        assert_eq!(found(text, "i\u{307}x"), ["\u{130}x"]);
        assert_eq!(found(text, "stra\u{df}e"), ["Stra\u{df}e"]);
        for r in find_all(text, "x") {
            assert!(text.is_char_boundary(r.start) && text.is_char_boundary(r.end));
        }
    }

    #[test]
    fn a_lowercase_query_matches_by_unicode_case_folding() {
        let text =
            "\u{3a3}\u{3bf}\u{3c6}\u{3b9}\u{3b1} \u{3bb}\u{3cc}\u{3b3}\u{3bf}\u{3c2} \u{3c3}x";
        // A final sigma, a capital sigma and a small sigma fold to one letter.
        assert_eq!(found(text, "\u{3c2}"), ["\u{3a3}", "\u{3c2}", "\u{3c3}"]);
        assert_eq!(found(text, "\u{3c3}x"), ["\u{3c3}x"]);
        assert_eq!(
            found("Stra\u{df}e STRASSE", "strasse"),
            ["Stra\u{df}e", "STRASSE"]
        );
        assert_eq!(found("\u{17f}a", "sa"), ["\u{17f}a"], "a long s is an s");
    }

    #[test]
    fn search_starts_at_the_first_match_from_the_caret() {
        let mut f = Find::default();
        f.search("ab ab ab", "ab", 4);
        assert_eq!(f.current_range(), Some(6..8));
        assert_eq!(f.label(), "3 of 3");
        f.search("ab ab ab", "ab", 7);
        assert_eq!(
            f.current_range(),
            Some(0..2),
            "past the last match it wraps"
        );
        f.search("ab ab ab", "zz", 0);
        assert_eq!(f.current_range(), None);
        assert_eq!(f.label(), "No matches");
        f.search("ab ab ab", "", 0);
        assert_eq!(f.label(), "");
    }

    #[test]
    fn next_and_previous_wrap_at_the_ends() {
        let mut f = Find::default();
        f.search("ab ab ab", "ab", 0);
        assert_eq!(f.step(0..2, true), Some(3..5));
        assert_eq!(f.label(), "2 of 3");
        assert_eq!(f.step(3..5, true), Some(6..8));
        assert_eq!(f.step(6..8, true), Some(0..2));
        assert_eq!(f.step(0..2, false), Some(6..8));
        assert_eq!(f.step(6..8, false), Some(3..5));
        // From a caret, next is the match at or after it; previous the one before it.
        assert_eq!(f.step(3..3, true), Some(3..5));
        assert_eq!(f.step(4..4, true), Some(6..8));
        assert_eq!(f.step(4..4, false), Some(3..5));
        let mut none = Find::default();
        none.search("ab", "zz", 0);
        assert_eq!(none.step(0..0, true), None);
    }

    #[test]
    fn ranges_follow_an_edit() {
        let mut f = Find::default();
        f.search("ab ab", "ab", 0);
        assert_eq!(f.matches, [0..2, 3..5]);
        // "x" typed at the start; one more match pasted at the end.
        f.refresh("xab ab ab", 4);
        assert_eq!(f.matches, [1..3, 4..6, 7..9]);
        assert_eq!(f.current_range(), Some(4..6));
        f.refresh("x", 0);
        assert!(f.matches.is_empty());
        assert_eq!(f.current_range(), None);
        assert_eq!(f.label(), "No matches");
    }
}
