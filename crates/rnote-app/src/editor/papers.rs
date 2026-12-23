//! The papers that `@` completes from.

use std::rc::Rc;

use rnote_core::Paper;

use super::{COMPLETION_MAX, CompletionItem};

/// A paper with the lowercase text that a query matches, made once per paper list.
pub struct PaperItem {
    paper: Paper,
    key: String,
    authors: String,
    title: String,
}

#[cfg_attr(not(test), expect(dead_code))]
pub fn paper_items<'a>(papers: impl Iterator<Item = &'a Paper>) -> Rc<[PaperItem]> {
    papers
        .map(|p| PaperItem {
            key: p.key.to_lowercase(),
            authors: p.authors.join("\n").to_lowercase(),
            title: p.title.to_lowercase(),
            paper: p.clone(),
        })
        .collect()
}

/// The last name of an author written `First Last` or `Last, First`, with its particles,
/// such as `van der Berg`.
fn last_name(author: &str) -> &str {
    match author.split_once(',') {
        Some((last, _)) => last.trim(),
        None => {
            let mut starts = author.match_indices(' ').map(|(i, _)| &author[i + 1..]);
            let particle = |s: &&str| s.starts_with(char::is_lowercase);
            let last = || author.rsplit(' ').next().unwrap_or(author);
            starts.find(particle).unwrap_or_else(last)
        }
    }
}

fn detail(p: &Paper) -> String {
    let mut parts = Vec::new();
    if let Some(first) = p.authors.first() {
        let more = if p.authors.len() > 1 { " et al." } else { "" };
        parts.push(format!("{}{more}", last_name(first)));
    }
    if !p.year.is_empty() {
        parts.push(p.year.clone());
    }
    parts.push(p.key.clone());
    parts.join(", ")
}

/// The papers that `query` matches by key, author name or title word, those whose key
/// starts with it first. `insert` is the reference alone.
pub(super) fn paper_completions(papers: &[PaperItem], query: &str) -> Vec<CompletionItem> {
    let q = query.to_lowercase();
    let starts_a_word = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(&q))
    };
    let (mut head, mut rest) = (Vec::new(), Vec::new());
    for p in papers {
        if p.key.starts_with(&q) {
            head.push(p);
            if head.len() == COMPLETION_MAX {
                break;
            }
        } else if rest.len() < COMPLETION_MAX
            && (p.key.contains(&q) || starts_a_word(&p.authors) || starts_a_word(&p.title))
        {
            rest.push(p);
        }
    }
    head.extend(rest);
    head.truncate(COMPLETION_MAX);
    head.into_iter()
        .map(|p| {
            let p = &p.paper;
            let label = if p.title.is_empty() { &p.key } else { &p.title };
            CompletionItem {
                label: label.clone(),
                insert: rnote_core::cite_ref(&p.key),
                detail: Some(detail(p)),
                caret_back: 0,
                run: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_last_name_keeps_its_particles() {
        for (author, want) in [
            ("Ada Smith", "Smith"),
            ("Jan van der Berg", "van der Berg"),
            ("Smith, Ada", "Smith"),
            ("CERN", "CERN"),
            ("", ""),
        ] {
            assert_eq!(last_name(author), want);
        }
    }
}
