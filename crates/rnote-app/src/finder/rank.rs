//! The pure parts of the finder: fuzzy ranking of names and the match ranges to highlight.

use std::cmp::Reverse;
use std::ops::Range;

use nucleo::pattern::{CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Utf32Str};

use crate::paths::Paths;

/// The name of a file as the finder shows it: strips `.md` on Markdown notes and keeps
/// the extension on other files (such as `.rboard` or `.typ`).
pub fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let s = rnote_core::strip_md(name);
    if s.is_empty() { name } else { s }
}

/// The folder of a note as the finder shows it, such as "Projects / DFTracer".
pub fn folder(path: &str) -> String {
    match path.rfind('/') {
        Some(i) => path[..i].replace('/', " / "),
        None => String::new(),
    }
}

/// Fuzzy matches names against one query; keeps its buffers between keys.
pub struct Ranker {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Ranker {
    pub fn new() -> Ranker {
        Ranker {
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            buf: Vec::new(),
        }
    }

    fn score(&mut self, pattern: &Pattern, text: &str) -> Option<u32> {
        pattern.score(Utf32Str::new(text, &mut self.buf), &mut self.matcher)
    }

    /// The indices of `paths` that match `query`, best first, and how many matched.
    /// An exact name comes first, then name matches, then matches only in the folder.
    /// A tie goes to the shorter name, then the shorter path, then the given order.
    /// An empty query keeps the given order.
    pub fn notes(&mut self, paths: &Paths, query: &str, limit: usize) -> (Vec<usize>, usize) {
        let query = query.trim();
        if query.is_empty() {
            return ((0..paths.len().min(limit)).collect(), paths.len());
        }
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut hits = Vec::new();
        for (i, p) in paths.iter().enumerate() {
            let name = stem(p);
            let key = if let Some(s) = self.score(&pattern, name) {
                (name.eq_ignore_ascii_case(query), true, s)
            } else if let Some(s) = self.score(&pattern, p) {
                (false, false, s)
            } else {
                continue;
            };
            hits.push((key, Reverse(name.len()), Reverse(p.len()), Reverse(i)));
        }
        let total = hits.len();
        if hits.len() > limit {
            hits.select_nth_unstable_by(limit, |a, b| b.cmp(a));
            hits.truncate(limit);
        }
        hits.sort_unstable_by(|a, b| b.cmp(a));
        (hits.into_iter().map(|h| h.3.0).collect(), total)
    }

    /// The indices of `names` that match `query`, best first; an empty query keeps them all in order.
    pub fn names(&mut self, names: &[&str], query: &str) -> Vec<usize> {
        let query = query.trim();
        if query.is_empty() {
            return (0..names.len()).collect();
        }
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut hits: Vec<_> = names
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let s = self.score(&pattern, n)?;
                Some((s, Reverse(n.len()), Reverse(i)))
            })
            .collect();
        hits.sort_unstable_by(|a, b| b.cmp(a));
        hits.into_iter().map(|h| h.2.0).collect()
    }
}

/// The plain words of an engine query, lowercased: what a match highlights.
/// Negated words (`-x`) and filters (`tag:x`, `path:x`) are not text to find.
pub fn words(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .filter(|w| !w.starts_with('-') && !w.contains(':') && !w.starts_with('#'))
        .map(|w| {
            w.trim_matches(|c: char| matches!(c, '"' | '(' | ')'))
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// The byte ranges of `text` that hold one of `words`, sorted and merged.
/// The match ignores ASCII case only, so byte offsets stay those of `text`.
pub fn match_ranges(text: &str, words: &[String]) -> Vec<Range<usize>> {
    let lower = text.to_ascii_lowercase();
    let mut out: Vec<Range<usize>> = Vec::new();
    for w in words {
        let w = w.to_ascii_lowercase();
        out.extend(lower.match_indices(&w).map(|(i, m)| i..i + m.len()));
    }
    out.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(out.len());
    for r in out {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn paths(v: &[&str]) -> Paths {
        v.iter().collect()
    }

    fn ranked(v: &Paths, q: &str) -> Vec<String> {
        let (ix, _) = Ranker::new().notes(v, q, 50);
        ix.into_iter().map(|i| v[i].to_string()).collect()
    }

    #[test]
    fn stem_and_folder() {
        assert_eq!(stem("a/b/Plan v2.md"), "Plan v2");
        assert_eq!(stem("Plan"), "Plan");
        assert_eq!(stem(".hidden"), ".hidden");
        assert_eq!(folder("Projects/DFTracer/x.md"), "Projects / DFTracer");
        assert_eq!(folder("x.md"), "");
    }

    #[test]
    fn exact_name_beats_a_fuzzy_path_hit() {
        let v = paths(&["plan/alpha/notes.md", "work/planning.md", "z/plan.md"]);
        assert_eq!(ranked(&v, "plan")[0], "z/plan.md");
    }

    #[test]
    fn name_match_beats_a_folder_only_match() {
        let v = paths(&["meeting/today.md", "x/meeting notes.md"]);
        assert_eq!(ranked(&v, "meeting")[0], "x/meeting notes.md");
    }

    #[test]
    fn shorter_name_wins_a_tie() {
        let v = paths(&["a/roadmap 2027.md", "b/roadmap 27.md"]);
        assert_eq!(
            ranked(&v, "roadmap"),
            ["b/roadmap 27.md", "a/roadmap 2027.md"]
        );
    }

    #[test]
    fn empty_query_keeps_the_given_order() {
        let v = paths(&["c.md", "a.md", "b.md"]);
        assert_eq!(ranked(&v, "  "), ["c.md", "a.md", "b.md"]);
        let (ix, total) = Ranker::new().notes(&v, "", 2);
        assert_eq!((ix, total), (vec![0, 1], 3));
    }

    #[test]
    fn no_match_is_left_out_and_counted() {
        let v = paths(&["alpha.md", "beta.md", "gamma.md"]);
        let (ix, total) = Ranker::new().notes(&v, "zz", 10);
        assert!(ix.is_empty());
        assert_eq!(total, 0);
    }

    #[test]
    fn limit_keeps_the_best() {
        let v = paths(&["x/abc long name.md", "x/abc.md", "x/abc mid.md"]);
        let (ix, total) = Ranker::new().notes(&v, "abc", 2);
        assert_eq!(total, 3);
        assert_eq!(ix, vec![1, 2]);
    }

    #[test]
    fn names_rank_commands() {
        let names = ["Split right", "Split down", "New note"];
        let mut r = Ranker::new();
        assert_eq!(r.names(&names, "down"), vec![1]);
        assert_eq!(r.names(&names, ""), vec![0, 1, 2]);
        assert_eq!(r.names(&names, "split")[0], 1);
    }

    #[test]
    fn words_skip_filters_and_negations() {
        assert_eq!(
            words("Metadata \"stall\" -io tag:x path:y #t"),
            ["metadata", "stall"]
        );
    }

    #[test]
    fn match_ranges_merge_and_ignore_case() {
        let w = words("meta metadata stall");
        assert_eq!(match_ranges("The Metadata stall", &w), vec![4..12, 13..18]);
        assert!(match_ranges("nothing", &w).is_empty());
    }

    /// 50,000 names must rank in well under a frame; the bar holds in release.
    #[test]
    fn fifty_thousand_names_are_fast() {
        let v: Paths = (0..50_000)
            .map(|i| format!("area {}/topic {}/note {i} about things.md", i % 37, i % 211))
            .collect();
        let mut r = Ranker::new();
        let mut worst = std::time::Duration::ZERO;
        for q in ["n", "note 4", "topic 12 things", "zzzz"] {
            let t = Instant::now();
            let _ = r.notes(&v, q, 20);
            worst = worst.max(t.elapsed());
        }
        if cfg!(debug_assertions) {
            println!("50k names, worst query: {worst:?} (debug build)");
        } else {
            assert!(worst.as_millis() < 20, "50k names took {worst:?}");
        }
    }
}
