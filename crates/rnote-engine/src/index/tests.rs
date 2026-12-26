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

fn paths(v: Vec<LinkRow>) -> Vec<String> {
    v.into_iter().map(|l| l.src).collect()
}

#[test]
fn link_edge_moves_to_exact_case_match_and_back() {
    let f = vault();
    f.write("Inbox/x.md", "see [[checkpoint]]\n");
    let resolved = |f: &Fixture| f.index.outlinks("Inbox/x.md").unwrap()[0].resolved.clone();
    assert_eq!(resolved(&f).as_deref(), Some("Projects/Checkpoint.md"));
    f.write("Other/checkpoint.md", "lower\n");
    assert_eq!(resolved(&f).as_deref(), Some("Other/checkpoint.md"));
    assert_eq!(
        paths(f.index.backlinks("Other/checkpoint.md").unwrap()),
        ["Inbox/x.md"]
    );
    assert_eq!(f.back("Projects/Checkpoint.md"), ["Daily/2026-12-12.md"]);
    assert_eq!(
        f.index.nearby("Inbox/x.md", 1).unwrap(),
        ["Other/checkpoint.md"]
    );
    f.index.remove(&["Other/checkpoint.md".into()]).unwrap();
    assert_eq!(resolved(&f).as_deref(), Some("Projects/Checkpoint.md"));
    assert_eq!(
        f.back("Projects/Checkpoint.md"),
        ["Daily/2026-12-12.md", "Inbox/x.md"]
    );
    assert_eq!(
        f.index.nearby("Inbox/x.md", 1).unwrap(),
        ["Projects/Checkpoint.md"]
    );
}

#[test]
fn anchor_link_resolves_to_its_own_note() {
    let f = vault();
    f.write("a.md", "# Head\nsee [[#Head]] and [[a#Head]]\n");
    let out = f.index.outlinks("a.md").unwrap();
    assert_eq!(out[0].resolved.as_deref(), Some("a.md"));
    assert_eq!(out[0].target_start, out[0].target_end);
    assert!(f.back("a.md").is_empty());
    assert!(f.index.nearby("a.md", 2).unwrap().is_empty());
}

#[test]
fn search_negatives_lines_and_unicode_paths() {
    let f = vault();
    f.write("École/Note.md", "the red fox ran\nred and a fox\n");
    let mut all = f.search("-aggregation");
    all.sort();
    assert_eq!(
        all,
        ["Papers/fig4.png", "Projects/Checkpoint.md", "École/Note.md"]
    );
    assert_eq!(f.search("path:école"), ["École/Note.md"]);
    assert_eq!(f.search("file:NOTE.md"), ["École/Note.md"]);
    assert_eq!(f.search("line:\"red fox\""), ["École/Note.md"]);
    assert!(f.search("line:\"fox red\"").is_empty());
    assert_eq!(f.search("red -line:(red fox)"), Vec::<String>::new());
    assert_eq!(f.search("fox -line:(fox stall)"), ["École/Note.md"]);
    assert!(f.search("line:(red talog)").is_empty());
}

#[test]
fn a_note_with_unreadable_properties_and_its_neighbor_stay_searchable() {
    let text = format!("---\na:\n  {}x\n---\nfindme", "- ".repeat(10000));
    let f = Fixture::new(&[("bad.md", &text), ("good.md", "neighbor")]);
    assert_eq!(f.search("findme"), ["bad.md"]);
    assert_eq!(f.search("neighbor"), ["good.md"]);
    assert_eq!(fs::read_to_string(f.root().join("bad.md")).unwrap(), text);
}

#[test]
fn search_front_matter_properties() {
    let f = vault();
    f.write(
        "Tasks/t1.md",
        "---\r\nstatus: Todo\r\npriority: 1\r\ndone: false\r\nlabels: [backend, perf]\r\nowner:\r\n---\r\nFix store\r\n",
    );
    f.write(
        "Tasks/t2.md",
        "---\nstatus: Done\npriority: 2\nlabels: []\n---\nShipped\n",
    );
    assert_eq!(f.search("prop:status=todo"), ["Tasks/t1.md"]);
    assert_eq!(f.search("prop:labels=perf"), ["Tasks/t1.md"]);
    assert_eq!(f.search("prop:priority=1"), ["Tasks/t1.md"]);
    assert_eq!(f.search("prop:done=false"), ["Tasks/t1.md"]);
    assert_eq!(f.search("prop:owner"), ["Tasks/t1.md"]);
    let mut has_labels = f.search("prop:labels");
    has_labels.sort();
    assert_eq!(has_labels, ["Tasks/t1.md", "Tasks/t2.md"]);
    assert_eq!(f.search("prop:status -prop:owner"), ["Tasks/t2.md"]);
    let mut has_status = f.search("prop:status");
    has_status.sort();
    assert_eq!(has_status, ["Tasks/t1.md", "Tasks/t2.md"]);
    assert_eq!(f.search("prop:status -prop:status=done"), ["Tasks/t1.md"]);
}

#[test]
fn tasks_query_returns_task_notes_and_dated_items() {
    let f = vault();
    f.write(
        "Tasks/ship.md",
        "---\nstatus: in-progress\npriority: high\nscheduled: 2026-12-16\ndeadline: 2026-12-20\nrepeat: +1w\nassignee: agent:claude\n---\n# Ship\n- [ ] Bench 100k (due 2026-12-18)\n",
    );
    f.write(
        "Meetings/sync.md",
        "# Sync\n- [ ] Send PDF (due 2026-12-19)\n- [ ] Plain item\n",
    );
    let reply = f.index.tasks(None).unwrap();
    assert_eq!(reply.notes.len(), 1);
    assert_eq!(reply.notes[0].path, "Tasks/ship.md");
    assert_eq!(reply.notes[0].status, "in-progress");
    assert_eq!(reply.notes[0].priority.as_deref(), Some("high"));
    assert_eq!(reply.notes[0].repeat.as_deref(), Some("+1w"));
    assert_eq!(reply.notes[0].assignee.as_deref(), Some("agent:claude"));
    assert_eq!(reply.items.len(), 2);
    assert_eq!(reply.items[0].path, "Meetings/sync.md");
    assert_eq!(reply.items[0].text, "Send PDF");
    assert_eq!(reply.items[0].deadline.as_deref(), Some("2026-12-19"));
    assert_eq!(reply.items[1].path, "Tasks/ship.md");
    assert_eq!(reply.items[1].text, "Bench 100k");
}

#[test]
fn line_filter_is_not_cut_by_a_candidate_cap() {
    let f = vault();
    let ups = (0..400)
        .map(|i| {
            let p = format!("bulk/{i:03}.md");
            f.put(&p, "common word\nand target elsewhere\n");
            f.update(&p)
        })
        .collect();
    f.index.apply(ups).unwrap();
    f.write("zz.md", "common target together\n");
    assert_eq!(
        f.index
            .search(&f.root(), "line:(common target)", 5)
            .unwrap()
            .into_iter()
            .map(|h| h.path)
            .collect::<Vec<_>>(),
        ["zz.md"]
    );
}

#[test]
fn snippet_cut_keeps_char_boundary() {
    let f = vault();
    f.write("u.md", &format!("x\nneedle {}\n", "é".repeat(200)));
    let hit = &f.index.search(&f.root(), "needle", 5).unwrap()[0];
    assert_eq!(hit.line, Some(2));
    assert!(hit.snippet.as_ref().unwrap().len() <= 160);
}

#[test]
fn snippet_read_does_not_follow_a_symlink() {
    let f = vault();
    let out = tempfile::tempdir().unwrap();
    fs::write(out.path().join("s.md"), "secret needle\n").unwrap();
    f.write("n.md", "needle here\n");
    fs::remove_file(f.root().join("n.md")).unwrap();
    std::os::unix::fs::symlink(out.path().join("s.md"), f.root().join("n.md")).unwrap();
    let hit = &f.index.search(&f.root(), "needle", 5).unwrap()[0];
    assert_eq!(hit.path, "n.md");
    assert_eq!(hit.snippet, None);
}

#[test]
fn invalid_utf8_keeps_byte_offsets() {
    let f = vault();
    let bytes = b"\xff\xfe\xfd x [[Checkpoint]] \xc3 [[Mohan 2021]]\n";
    let p = f.root().join("bad.md");
    fs::write(&p, bytes).unwrap();
    f.index.apply(vec![f.update("bad.md")]).unwrap();
    let out = f.index.outlinks("bad.md").unwrap();
    assert_eq!(
        &bytes[out[0].target_start..out[0].target_end],
        b"Checkpoint"
    );
    assert_eq!(&bytes[out[1].start..out[1].end], b"[[Mohan 2021]]");
}

#[test]
fn readers_stay_capped_and_recover_from_a_failed_open() {
    let f = vault();
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| {
                for _ in 0..20 {
                    f.index.files().unwrap();
                }
            });
        }
    });
    assert!(f.index.readers.lock().unwrap().open <= READERS);

    let g = Fixture::new(&[("a.md", "a\n")]);
    let data = g.dir.path().join("data");
    let away = g.dir.path().join("away");
    fs::rename(&data, &away).unwrap();
    let failed = g.index.files();
    fs::rename(&away, &data).unwrap();
    assert!(failed.is_err());
    assert_eq!(g.index.readers.lock().unwrap().open, 0);
    assert_eq!(g.index.files().unwrap().len(), 1);
}

#[test]
fn citations_are_backlinks_of_the_note_with_their_key() {
    let f = Fixture::new(&[
        (
            "papers/a.md",
            "---\ncitekey: Smith2024\n---\nI cite [@smith2024].\n",
        ),
        ("n.md", "x [@Smith2024, p. 2] and [[papers/a]]\n"),
        ("m.md", "`[@Smith2024]` and [@other]\n"),
    ]);
    assert_eq!(f.back("papers/a.md"), ["n.md", "n.md"]);
    let cited: Vec<String> = f
        .index
        .cited_by("SMITH2024")
        .unwrap()
        .into_iter()
        .map(|r| r.src)
        .collect();
    assert_eq!(cited, ["n.md", "papers/a.md"]);
    assert_eq!(
        f.index.citekey_notes().unwrap(),
        [("smith2024".to_string(), "papers/a.md".to_string())]
    );
    f.write("n.md", "nothing\n");
    assert!(f.back("papers/a.md").is_empty());
}

#[test]
fn an_index_from_before_citations_is_built_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let meta = FileMeta {
        size: 5,
        mtime_ns: 1,
    };
    let index = Index::open(&db).unwrap();
    index
        .apply(vec![Update::prepare("a.md", meta, b"[@k]\n")])
        .unwrap();
    drop(index);
    let index = Index::open(&db).unwrap();
    assert_eq!(index.cited_by("k").unwrap().len(), 1, "a reopen keeps it");
    drop(index);
    Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE cites")
        .unwrap();
    let index = Index::open(&db).unwrap();
    assert!(index.file("a.md").unwrap().is_none());
    assert!(index.cited_by("k").unwrap().is_empty());
}

#[test]
fn folder_lists_match_the_scan_in_path_order_and_seek_the_prefix() {
    let f = Fixture::new(&[("a", "same name")]);
    let folders = ["a", "a0", "a.", "a/b", "é", "é/0", "é0", "a%", "a_"];
    let mut seed = 9_u64;
    let updates = (0..500)
        .map(|n| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let dir = folders[(seed >> 32) as usize % folders.len()];
            Update::prepare(
                &format!("{dir}/{n}.md"),
                FileMeta {
                    size: 1,
                    mtime_ns: 0,
                },
                b"x",
            )
        })
        .collect();
    f.index.apply(updates).unwrap();
    for folder in folders.into_iter().chain(["", "/", "/a/", "a/1.md"]) {
        let expected = f
            .index
            .read(|db| {
                Ok(db
                    .prepare(
                        "SELECT id, path, size, mtime_ns, hash FROM files
                WHERE ?1 = '' OR substr(path, 1, length(?1) + 1) = ?1 || '/' ORDER BY path",
                    )?
                    .query_map([folder.trim_matches('/')], row_of)?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap();
        assert_eq!(f.index.list(folder).unwrap(), expected);
    }
    let plan: String = f
        .index
        .read(|db| {
            Ok(
                db.query_row(&format!("EXPLAIN QUERY PLAN {LIST_FOLDER}"), ["a"], |r| {
                    r.get(3)
                })?,
            )
        })
        .unwrap();
    assert!(
        plan.contains("SEARCH files") && plan.contains("path>? AND path<?"),
        "{plan}"
    );
}
