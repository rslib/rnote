use std::fs;
use std::path::Path;

use super::*;
use crate::vault::{is_text, walk};

struct Fixture {
    dir: tempfile::TempDir,
    index: Index,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let index = Index::open(&dir.path().join("data/index.db")).unwrap();
        let f = Fixture { dir, index };
        for (p, t) in files {
            f.put(p, t);
        }
        f.sync_all();
        f
    }

    fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("vault")
    }

    fn put(&self, path: &str, text: &str) {
        let p = self.root().join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn update(&self, path: &str) -> Update {
        let full = self.root().join(path);
        let meta = FileMeta::of(&fs::metadata(&full).unwrap());
        if is_text(path) {
            Update::prepare(path, meta, &fs::read(full).unwrap())
        } else {
            Update::attachment(path, meta)
        }
    }

    fn sync_all(&self) {
        let ups = walk(&self.root())
            .iter()
            .map(|e| self.update(&e.path))
            .collect();
        self.index.apply(ups).unwrap();
    }

    fn write(&self, path: &str, text: &str) {
        self.put(path, text);
        self.index.apply(vec![self.update(path)]).unwrap();
    }

    fn search(&self, q: &str) -> Vec<String> {
        self.index
            .search(&self.root(), q, 50)
            .unwrap()
            .into_iter()
            .map(|h| h.path)
            .collect()
    }

    fn back(&self, path: &str) -> Vec<String> {
        self.index
            .backlinks(path)
            .unwrap()
            .into_iter()
            .map(|l| l.src)
            .collect()
    }
}

fn vault() -> Fixture {
    Fixture::new(&[
        (
            "Projects/Checkpoint.md",
            "---\ntags: [hpc]\n---\n# Checkpoint\nThe stall is metadata, not bandwidth.\nSee [[Mohan 2021|Mohan]] and [[Missing note]].\n",
        ),
        (
            "Papers/Mohan 2021.md",
            "# Mohan\nTwo-level aggregation cuts opens. #io/meta\n![[fig4.png]]\n",
        ),
        ("Papers/fig4.png", "png"),
        (
            "Daily/2026-12-12.md",
            "Worked on [[Checkpoint]] aggregation. #daily\n",
        ),
    ])
}

#[test]
fn links_resolve_and_backlinks_follow() {
    let f = vault();
    assert_eq!(f.back("Papers/Mohan 2021.md"), ["Projects/Checkpoint.md"]);
    assert_eq!(f.back("Projects/Checkpoint.md"), ["Daily/2026-12-12.md"]);
    assert_eq!(f.back("Papers/fig4.png"), ["Papers/Mohan 2021.md"]);
    let out = f.index.outlinks("Projects/Checkpoint.md").unwrap();
    assert_eq!(out[1].target, "Missing note");
    assert_eq!(out[1].resolved, None);
    let text = fs::read_to_string(f.root().join("Projects/Checkpoint.md")).unwrap();
    assert_eq!(&text[out[0].target_start..out[0].target_end], "Mohan 2021");
}

#[test]
fn new_file_resolves_waiting_links_and_removal_unresolves() {
    let f = vault();
    f.write("Inbox/Missing note.md", "now here\n");
    assert_eq!(f.back("Inbox/Missing note.md"), ["Projects/Checkpoint.md"]);
    f.index.remove(&["Inbox/Missing note.md".into()]).unwrap();
    let out = f.index.outlinks("Projects/Checkpoint.md").unwrap();
    assert_eq!(out[1].resolved, None);
    assert!(
        f.index
            .nearby("Projects/Checkpoint.md", 1)
            .unwrap()
            .iter()
            .all(|p| !p.contains("Missing"))
    );
}

#[test]
fn a_second_match_by_case_makes_links_ambiguous() {
    let f = vault();
    f.write("Other/checkpoint.md", "lower\n");
    assert_eq!(
        f.index.resolve("checkpoint").unwrap(),
        Resolution::Ambiguous {
            path: "Other/checkpoint.md".into(),
            matches: 2
        }
    );
    assert_eq!(f.back("Projects/Checkpoint.md"), ["Daily/2026-12-12.md"]);
}

#[test]
fn search_words_phrases_and_operators() {
    let f = vault();
    let mut agg = f.search("aggregation");
    agg.sort();
    assert_eq!(agg, ["Daily/2026-12-12.md", "Papers/Mohan 2021.md"]);
    assert_eq!(f.search("\"not bandwidth\""), ["Projects/Checkpoint.md"]);
    assert_eq!(f.search("aggregation -opens"), ["Daily/2026-12-12.md"]);
    assert_eq!(f.search("tag:io"), ["Papers/Mohan 2021.md"]);
    assert_eq!(f.search("tag:#hpc"), ["Projects/Checkpoint.md"]);
    assert_eq!(
        f.search("aggregation path:Papers"),
        ["Papers/Mohan 2021.md"]
    );
    assert_eq!(
        f.search("aggregation -path:Papers"),
        ["Daily/2026-12-12.md"]
    );
    assert_eq!(f.search("file:mohan"), ["Papers/Mohan 2021.md"]);
    assert_eq!(
        f.search("line:(stall bandwidth)"),
        ["Projects/Checkpoint.md"]
    );
    assert!(f.search("line:(stall aggregation)").is_empty());
    assert!(f.search("").is_empty());
    let hit = &f.index.search(&f.root(), "bandwidth", 5).unwrap()[0];
    assert_eq!(hit.line, Some(5));
    assert_eq!(
        hit.snippet.as_deref(),
        Some("The stall is metadata, not bandwidth.")
    );
}

#[test]
fn edits_replace_old_text_and_tags() {
    let f = vault();
    f.write("Papers/Mohan 2021.md", "# Mohan\nRewritten. #other\n");
    assert!(
        f.search("aggregation")
            .iter()
            .all(|p| p != "Papers/Mohan 2021.md")
    );
    assert_eq!(f.search("rewritten"), ["Papers/Mohan 2021.md"]);
    let tags: Vec<String> = f
        .index
        .tags()
        .unwrap()
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(tags, ["daily", "hpc", "other"]);
    assert!(f.back("Papers/fig4.png").is_empty());
}

#[test]
fn list_and_nearby() {
    let f = vault();
    let papers: Vec<String> = f
        .index
        .list("Papers")
        .unwrap()
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(papers, ["Papers/Mohan 2021.md", "Papers/fig4.png"]);
    assert_eq!(f.index.list("").unwrap().len(), 4);
    let mut near = f.index.nearby("Projects/Checkpoint.md", 1).unwrap();
    near.sort();
    assert_eq!(near, ["Daily/2026-12-12.md", "Papers/Mohan 2021.md"]);
    assert_eq!(f.index.nearby("Daily/2026-12-12.md", 2).unwrap().len(), 2);
}

#[test]
fn graph_survives_reopen() {
    let f = vault();
    let db = f.dir.path().join("data/index.db");
    drop(f.index);
    let index = Index::open(&db).unwrap();
    let near = index.nearby("Daily/2026-12-12.md", 3).unwrap();
    assert_eq!(near.len(), 3);
    assert!(Path::new(&db).exists());
}

#[test]
fn large_note_has_links_but_no_full_text() {
    let f = vault();
    let big = format!(
        "[[Checkpoint]]\n{}\nneedle\n",
        "x".repeat(LARGE_FILE as usize)
    );
    f.write("big.md", &big);
    assert!(
        f.back("Projects/Checkpoint.md")
            .contains(&"big.md".to_string())
    );
    assert!(f.search("needle").is_empty());
}
