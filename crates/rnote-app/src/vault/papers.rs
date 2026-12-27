//! The papers of the vault's `.bib` files and their notes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::{Context, Task};
use rnote_client::proto::{BibProblem, Op, PaperEntry, PaperPdfReply, PaperRow, PapersReply};
use rnote_core::{
    Paper, PropNode, PropScalar, PropStep, is_bib_path, paper_file_stem, paper_note,
    refresh_paper_note, set_prop_at,
};
use rnote_pages::Cited;

use super::{Read, Refresh, Save, Vault};
use crate::engine::EngineError;
use crate::paths::Paths;
use crate::workspace::vault_files::resolve_daily_case;

/// The folder of the notes and PDFs of papers.
const PAPERS_DIR: &str = "papers";

#[derive(Default)]
pub(super) struct Papers {
    reply: Arc<PapersReply>,
    refresh: Refresh,
    /// The notes on the way, by key, so a second click makes no second one.
    making: HashMap<String, String>,
    /// The engine gave the papers once.
    is_read: bool,
    entries: Entries,
}

/// The whole entries of the papers that pages cite, by key.
#[derive(Default)]
struct Entries {
    /// `None` for a paper that has no entry now.
    known: HashMap<String, Option<Arc<str>>>,
    wanted: HashSet<String>,
    reading: bool,
    /// Counts the changes of the `.bib` files.
    rev: u64,
}

/// What a refresh did to one paper note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaperRefresh {
    Written,
    Same,
    /// Left alone: it changed meanwhile, or its front matter cannot be edited.
    Skipped,
}

pub(super) fn bib_files(files: &Paths) -> impl Iterator<Item = &str> {
    files.iter().filter(|p| is_bib_path(p))
}

/// `text` with the owned fields of `p`; `None` when its front matter cannot be edited.
pub fn refreshed_paper(text: &str, p: &Paper) -> Option<String> {
    // Core leaves front matter that it cannot edit as it is, so a probe that changes
    // nothing tells that case apart from a note that is up to date.
    let probe = [PropStep::Key("rnote-probe".into())];
    let null = PropNode::Scalar(PropScalar::Null);
    (set_prop_at(text, &probe, null) != text).then(|| refresh_paper_note(text, p))
}

/// The file of `files` that is `path` when case does not count.
fn file_named<'a>(files: &'a Paths, path: &str) -> Option<&'a str> {
    files
        .iter()
        .find(|f| caseless::default_caseless_match_str(f, path))
}

/// One line for all `problems`, a part per `.bib` file.
fn problem_notice(problems: &[BibProblem]) -> String {
    let mut files = Vec::new();
    let mut grouped = HashMap::new();
    for p in problems {
        let (warnings, other, count, details) = grouped.entry(&p.bib).or_insert_with(|| {
            files.push(&p.bib);
            (Vec::new(), 0, 0, Vec::new())
        });
        if p.line == 0 {
            if warnings.len() < 3 {
                warnings.push(p.message.clone());
            } else {
                *other += 1;
            }
        } else {
            *count += 1;
            if details.len() < 3 {
                details.push(p);
            }
        }
    }
    let mut parts = Vec::new();
    for bib in files {
        let (mut warnings, more, n, mut entries) = grouped.remove(bib).unwrap();
        if more > 0 {
            warnings.push(format!("and {more} more"));
        }
        if n > 0 {
            if n <= 3 {
                entries.dedup_by_key(|entry| &entry.message);
            }
            let what = if n == 1 { "entry was" } else { "entries were" };
            let mut details: Vec<_> = entries
                .iter()
                .map(|p| format!("line {}: {}", p.line, p.message))
                .collect();
            if n > 3 {
                details.push(format!("and {} more", n - details.len()));
            }
            warnings.push(format!("{n} {what} skipped ({})", details.join(", ")));
        }
        let mut part = format!("{bib}: ");
        for (i, warning) in warnings.iter().enumerate() {
            if i != 0 {
                part.push_str(if part.ends_with('.') { " " } else { ". " });
            }
            part.push_str(warning);
        }
        parts.push(part);
    }
    parts.join("; ")
}

impl Vault {
    /// Every paper as the engine last gave them.
    pub fn papers(&self) -> &Arc<PapersReply> {
        &self.papers.reply
    }

    /// The paper of `key`: the exact key first, then one that differs only in case.
    pub fn paper(&self, key: &str) -> Option<&PaperRow> {
        let papers = &self.papers.reply.papers;
        // The engine folds keys in this way too.
        let folded = key.to_lowercase();
        papers
            .iter()
            .find(|p| p.paper.key == key)
            .or_else(|| papers.iter().find(|p| p.paper.key.to_lowercase() == folded))
    }

    /// Reads the papers from the engine. A failed call changes nothing and says nothing.
    pub fn refresh_papers(&mut self, cx: &mut Context<Self>) {
        if self.name.is_none() || !self.start.lets_read() || !self.papers.refresh.begin() {
            return;
        }
        let call = self.call::<PapersReply>(Op::Papers);
        cx.spawn(async move |this, cx| {
            let r = call.await;
            this.update(cx, |v, cx| {
                let stale = v.papers.refresh.end();
                if stale {
                    v.refresh_papers(cx);
                } else if let Ok(reply) = r {
                    v.set_papers(reply, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn set_papers(&mut self, reply: PapersReply, cx: &mut Context<Self>) {
        self.papers.is_read = true;
        if *self.papers.reply == reply {
            return;
        }
        if reply.problems != self.papers.reply.problems && !reply.problems.is_empty() {
            self.set_notice(problem_notice(&reply.problems), cx);
        }
        self.papers.reply = Arc::new(reply);
        cx.notify();
    }

    /// The entry of the paper `key` for a list of references. It notifies when one that was
    /// not read yet is there.
    pub fn paper_entry(&mut self, key: &str, cx: &mut Context<Self>) -> Cited {
        let Some(key) = self.paper(key).map(|row| row.paper.key.clone()) else {
            let has_files = !self.fresh || bib_files(&self.files).next().is_some();
            return if has_files && !self.papers.is_read {
                Cited::Loading
            } else {
                Cited::Missing
            };
        };
        match self.papers.entries.known.get(&key) {
            Some(Some(entry)) => Cited::Found {
                key: key.into(),
                entry: entry.clone(),
            },
            Some(None) => Cited::Missing,
            None => {
                self.papers.entries.wanted.insert(key);
                self.read_entries(cx);
                Cited::Loading
            }
        }
    }

    pub(crate) fn forget_entries(&mut self, cx: &mut Context<Self>) {
        let entries = &mut self.papers.entries;
        entries.known.clear();
        entries.wanted.clear();
        entries.rev += 1;
        cx.notify();
    }

    fn read_entries(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.papers.entries.reading, true) {
            return;
        }
        // The task starts after all papers of a note are asked for.
        cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |v, _| {
                    let wanted = std::mem::take(&mut v.papers.entries.wanted);
                    if wanted.is_empty() {
                        v.papers.entries.reading = false;
                        return None;
                    }
                    let keys: Vec<String> = wanted.into_iter().collect();
                    let op = Op::PaperEntries { keys: keys.clone() };
                    let call = v.call::<Vec<PaperEntry>>(op);
                    Some((keys, v.papers.entries.rev, call))
                });
                let Ok(Some((keys, rev, call))) = next else {
                    return;
                };
                let reply = call.await;
                let done = this.update(cx, |v, cx| {
                    let entries = &mut v.papers.entries;
                    match reply {
                        Ok(found) if entries.rev == rev => {
                            v.set_entries(keys, found);
                        }
                        Ok(_) => {}
                        // The next frame asks again.
                        Err(_) => return entries.reading = false,
                    }
                    cx.notify();
                });
                if done.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    pub(crate) fn set_entries(&mut self, keys: Vec<String>, found: Vec<PaperEntry>) {
        let known = &mut self.papers.entries.known;
        known.extend(keys.into_iter().map(|key| (key, None)));
        known.extend(found.into_iter().map(|e| (e.key, Some(e.text.into()))));
    }

    /// `papers/name` as the vault spells the folder and an existing file of that name.
    pub(crate) fn paper_path(&self, name: &str) -> String {
        resolve_daily_case(self.files.iter(), &format!("{PAPERS_DIR}/{name}"))
    }

    /// Makes the note of the paper `key` at the first free name. Gives its path, or `None`
    /// when it is not made: an unknown key, one that is being made or a failed create.
    pub fn make_paper_note(&mut self, key: &str, cx: &mut Context<Self>) -> Task<Option<String>> {
        let Some(paper) = self.paper(key).map(|row| row.paper.clone()) else {
            return Task::ready(None);
        };
        if self.papers.making.contains_key(&paper.key) {
            return Task::ready(None);
        }
        let stem = paper_file_stem(&paper.key);
        let mut n = 1;
        let path = loop {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            let path = self.paper_path(&format!("{stem}{suffix}.md"));
            let taken = file_named(&self.files, &path).is_some()
                || self
                    .papers
                    .making
                    .values()
                    .any(|p| caseless::default_caseless_match_str(p, &path));
            if !taken {
                break path;
            }
            n += 1;
        };
        // Two keys can give one stem, and then the PDF can be of the other paper.
        let shared = self.papers.reply.papers.iter().any(|row| {
            row.paper.key != paper.key
                && caseless::default_caseless_match_str(&paper_file_stem(&row.paper.key), &stem)
        });
        let pdf =
            file_named(&self.files, &self.paper_path(&format!("{stem}.pdf"))).filter(|_| !shared);
        let text = paper_note(&paper, pdf);
        self.papers.making.insert(paper.key.clone(), path.clone());
        let made = self.create(path, text, cx);
        cx.spawn(async move |this, cx| {
            let made = made.await;
            this.update(cx, |v, cx| {
                v.papers.making.remove(&paper.key);
                let path = made.as_ref()?;
                let reply = Arc::make_mut(&mut v.papers.reply);
                if let Some(row) = reply.papers.iter_mut().find(|r| r.paper.key == paper.key) {
                    row.note = Some(path.clone());
                }
                v.refresh_papers(cx);
                made
            })
            .ok()
            .flatten()
        })
    }

    /// Refreshes the closed note at `path` from `paper`, if it did not change meanwhile.
    pub fn refresh_closed_paper(
        &mut self,
        path: String,
        paper: Paper,
        cx: &mut Context<Self>,
    ) -> Task<PaperRefresh> {
        let read = self.call::<Read>(Op::Read { path: path.clone() });
        cx.spawn(async move |this, cx| {
            let Ok(note) = read.await else {
                return PaperRefresh::Skipped;
            };
            if note.lossy == Some(true) {
                return PaperRefresh::Skipped;
            }
            let (text, base) = (note.text, note.hash);
            let new = cx.background_executor().spawn(async move {
                refreshed_paper(&text, &paper).map(|new| (new != text).then_some(new))
            });
            let new = match new.await {
                Some(Some(new)) => new,
                Some(None) => return PaperRefresh::Same,
                None => return PaperRefresh::Skipped,
            };
            let Ok(save) = this.update(cx, |v, _| v.save(&path, new, base)) else {
                return PaperRefresh::Skipped;
            };
            match save.await {
                Save::Saved(_) => PaperRefresh::Written,
                _ => PaperRefresh::Skipped,
            }
        })
    }

    /// The PDF outside the vault that the `.bib` entry of `key` names.
    pub fn paper_pdf(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<PaperPdfReply, EngineError>> + use<> {
        self.call(Op::PaperPdf { key: key.into() })
    }

    /// The app made the file `path` itself, so links to it resolve before the engine says.
    pub fn added_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.files.contains(path) {
            self.files = Arc::new(self.files.with_inserted(path));
            self.tree_rev += 1;
        }
        self.content_rev += 1;
        self.refresh_tree(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_warnings_are_separate_from_the_first_three_skipped_entries() {
        let problems = (0..=5)
            .map(|line| BibProblem {
                bib: "a.bib".into(),
                line,
                message: format!("problem {line}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(problem_notice(&problems[..1]), "a.bib: problem 0");
        assert_eq!(
            problem_notice(&problems),
            "a.bib: problem 0. 5 entries were skipped (line 1: problem 1, line 2: problem 2, line 3: problem 3, and 2 more)"
        );
    }

    #[test]
    fn repeated_errors_show_the_first_three_lines_of_a_long_list() {
        let problems = (1..=7)
            .map(|line| BibProblem {
                bib: "a.bib".into(),
                line,
                message: "no key".into(),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            problem_notice(&problems),
            "a.bib: 7 entries were skipped (line 1: no key, line 2: no key, line 3: no key, and 4 more)"
        );
    }

    #[test]
    fn front_matter_that_cannot_be_edited_is_told_from_a_current_note() {
        let paper = Paper {
            key: "k".into(),
            title: "T".into(),
            ..Paper::default()
        };
        assert_eq!(refreshed_paper("---\n- a\n---\nBody\n", &paper), None);
        let current = "---\ntitle: T\n---\nBody\n";
        assert_eq!(refreshed_paper(current, &paper).as_deref(), Some(current));
        assert!(refreshed_paper("Body\n", &paper).is_some_and(|t| t.contains("title: T")));
    }
}
