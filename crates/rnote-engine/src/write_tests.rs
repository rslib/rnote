use std::fs;
use std::path::PathBuf;

use rnote_core::{Hash, hash};

use crate::Error;
use crate::history::{Journal, JournalNote, JournalState, Kind, NewRecord, State, Writer};
use crate::write::{Vault, Who};

struct T {
    _dir: tempfile::TempDir,
    v: Vault,
}

impl T {
    fn new(files: &[(&str, &str)]) -> T {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        for (p, t) in files {
            let f = root.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, t).unwrap();
        }
        fs::create_dir_all(&root).unwrap();
        let v = Vault::open(&root, &dir.path().join("data")).unwrap();
        for e in crate::vault::walk(&root) {
            v.observe(&e.path).unwrap();
        }
        T { _dir: dir, v }
    }

    fn reopen(self) -> T {
        let T { _dir, v } = self;
        let root = v.root.clone();
        drop(v);
        let v = Vault::open(&root, &_dir.path().join("data")).unwrap();
        T { _dir, v }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.v.root.join(rel)
    }

    fn text(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).unwrap()
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn h(&self, rel: &str) -> Hash {
        hash(&fs::read(self.path(rel)).unwrap())
    }

    fn records(&self) -> Vec<crate::history::Record> {
        self.v.history.list(None, 1000).unwrap()
    }

    fn pending(
        &self,
        kind: Kind,
        path: &str,
        path2: Option<&str>,
        parent: Option<Hash>,
        new: Option<Hash>,
    ) -> i64 {
        self.v
            .history
            .begin(&NewRecord {
                group: None,
                kind,
                path,
                path2,
                parent,
                new,
                writer: &Writer::App,
                reason: None,
            })
            .unwrap()
    }
}

fn agent() -> Who {
    Who::agent("codex", Some("tidy"))
}

fn allow_all(t: &T) {
    t.put(
        ".rnote/rules.toml",
        "[default]\nrename = \"allow\"\ndelete = \"allow\"\n",
    );
}

#[test]
fn write_checks_the_hash_and_records_the_change() {
    let t = T::new(&[("a.md", "one\n")]);
    let base = t.h("a.md");
    let c = t.v.write("a.md", base, b"two\n", &agent()).unwrap();
    assert_eq!(t.text("a.md"), "two\n");
    let r = t.v.history.get(c.record).unwrap().unwrap();
    assert_eq!(
        (r.kind, r.state, r.writer.as_str()),
        (Kind::Write, State::Done, "agent:codex")
    );
    assert_eq!(r.reason.as_deref(), Some("tidy"));
    assert_eq!(t.v.store.get(&base).unwrap(), b"one\n");
    assert!(matches!(
        t.v.write("a.md", base, b"three\n", &agent()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text("a.md"), "two\n");
    assert_eq!(
        t.v.index.search(&t.v.root, "two", 5).unwrap()[0].path,
        "a.md"
    );
    assert!(crate::vault::temp_files(&t.v.root).is_empty());
}

#[test]
fn write_keeps_hard_links_and_mode() {
    use std::os::unix::fs::PermissionsExt;
    let t = T::new(&[("a.md", "one\n")]);
    fs::set_permissions(t.path("a.md"), fs::Permissions::from_mode(0o600)).unwrap();
    t.v.write("a.md", t.h("a.md"), b"two\n", &Who::app())
        .unwrap();
    assert_eq!(
        fs::metadata(t.path("a.md")).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::hard_link(t.path("a.md"), t._dir.path().join("other")).unwrap();
    t.v.write("a.md", t.h("a.md"), b"three\n", &Who::app())
        .unwrap();
    assert_eq!(
        fs::read_to_string(t._dir.path().join("other")).unwrap(),
        "three\n"
    );
}

#[test]
fn edit_rebases_on_a_stale_hash() {
    let t = T::new(&[("a.md", "# A\nalpha line\n\nbeta line\n")]);
    let (_, base) = t.v.read("a.md", &agent()).unwrap();
    t.put("a.md", "# A\nalpha line changed\n\nbeta line\n");
    t.v.observe("a.md").unwrap();
    t.v.edit("a.md", base, "beta", "BETA", &agent()).unwrap();
    assert_eq!(t.text("a.md"), "# A\nalpha line changed\n\nBETA line\n");
    let e = t.v.edit("a.md", base, "line changed", "x", &agent());
    assert!(matches!(e, Err(Error::Conflict(_))), "{e:?}");
    t.v.edit("a.md", base, "alpha", "ALPHA", &agent()).unwrap();
    assert_eq!(t.text("a.md"), "# A\nALPHA line changed\n\nBETA line\n");
    let unknown = hash(b"never read");
    assert!(matches!(
        t.v.edit("a.md", unknown, "BETA", "b", &agent()),
        Err(Error::Conflict(_))
    ));
    let cur = t.h("a.md");
    assert!(matches!(
        t.v.edit("a.md", cur, "line", "x", &agent()),
        Err(Error::Bad(_))
    ));
    assert!(matches!(
        t.v.edit("a.md", cur, "missing", "x", &agent()),
        Err(Error::Bad(_))
    ));
    t.v.edit("a.md", cur, "# A", "# B", &agent()).unwrap();
    assert!(t.text("a.md").starts_with("# B\n"));
}

#[test]
fn rebase_rule() {
    use crate::write::rebase;
    let base = "a\nb\nc\n";
    assert_eq!(rebase(base, "a\nb\nc\nd\n", "b"), Ok(2));
    assert!(rebase(base, "a\nbx\nc\n", "bx").is_err());
    assert!(rebase(base, "a\nc\n", "a\nc").is_err());
    assert_eq!(rebase(base, "a\nc\n", "c"), Ok(2));
    assert!(rebase("aa\n", "aaa\n", "aa").is_err());
}

#[test]
fn create_refuses_clashes() {
    let t = T::new(&[("Note.md", "n\n")]);
    t.v.create("New/deep/x.md", b"x\n", &agent()).unwrap();
    assert_eq!(t.text("New/deep/x.md"), "x\n");
    assert!(matches!(
        t.v.create("note.md", b"y", &agent()),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        t.v.create("Note.md", b"y", &agent()),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        t.v.create("../out.md", b"y", &agent()),
        Err(Error::Bad(_))
    ));
    assert!(matches!(
        t.v.create("pic.png", b"y", &agent()),
        Err(Error::Bad(_))
    ));
    assert_eq!(t.text("Note.md"), "n\n");
}

#[test]
fn rules_gate_agents_only() {
    let t = T::new(&[("a.md", "a\n"), ("b.md", "b\n")]);
    assert!(matches!(
        t.v.delete("a.md", None, &agent()),
        Err(Error::NeedsApproval(_))
    ));
    assert!(matches!(
        t.v.rename("a.md", "c.md", &agent()),
        Err(Error::NeedsApproval(_))
    ));
    assert!(matches!(
        t.v.create(".rnote/x.md", b"x", &agent()),
        Err(Error::Denied(_))
    ));
    assert!(matches!(
        t.v.create(".rnote/x.md", b"x", &Who::app()),
        Err(Error::Denied(_))
    ));
    t.v.delete("b.md", None, &Who::app()).unwrap();
    allow_all(&t);
    let stale = hash(b"old");
    assert!(matches!(
        t.v.delete("a.md", Some(stale), &agent()),
        Err(Error::Conflict(_))
    ));
    t.v.delete("a.md", Some(t.h("a.md")), &agent()).unwrap();
    assert!(!t.path("a.md").exists());
    assert!(t.v.index.file("a.md").unwrap().is_none());
}

#[test]
fn rename_updates_links_and_rolls_back_as_one() {
    let t = T::new(&[
        ("Projects/Ckpt.md", "# Ckpt\nself [[Ckpt#Ckpt]]\n"),
        (
            "a.md",
            "see [[Ckpt]] and [[Projects/Ckpt|alias]] and [[other]]\n",
        ),
        (
            "b.md",
            "embed ![[Ckpt.md]]\n\n| a | b |\n|---|---|\n| [[Ckpt\\|x]] | y |\n",
        ),
        ("c.md", "no link here\n"),
    ]);
    allow_all(&t);
    let before: Vec<(String, String)> = ["Projects/Ckpt.md", "a.md", "b.md"]
        .iter()
        .map(|p| (p.to_string(), t.text(p)))
        .collect();
    let r =
        t.v.rename("Projects/Ckpt.md", "Archive/Checkpoint.md", &agent())
            .unwrap();
    assert_eq!(r.updated, ["Archive/Checkpoint.md", "a.md", "b.md"]);
    assert!(r.stale.is_empty());
    assert!(!t.path("Projects/Ckpt.md").exists());
    assert_eq!(
        t.text("Archive/Checkpoint.md"),
        "# Ckpt\nself [[Checkpoint#Ckpt]]\n"
    );
    assert_eq!(
        t.text("a.md"),
        "see [[Checkpoint]] and [[Archive/Checkpoint|alias]] and [[other]]\n"
    );
    assert_eq!(
        t.text("b.md"),
        "embed ![[Checkpoint.md]]\n\n| a | b |\n|---|---|\n| [[Checkpoint\\|x]] | y |\n"
    );
    let back: Vec<String> =
        t.v.index
            .backlinks("Archive/Checkpoint.md")
            .unwrap()
            .into_iter()
            .map(|l| l.src)
            .collect();
    assert_eq!(back, ["a.md", "a.md", "b.md", "b.md"]);
    let group = t.v.history.group(r.group).unwrap();
    assert_eq!(group.len(), 4);
    assert_eq!(group[0].kind, Kind::Move);

    let undone = t.v.rollback(group[2].id, &agent()).unwrap();
    assert_eq!(undone.len(), 4);
    for (p, text) in &before {
        assert_eq!(&t.text(p), text, "{p}");
    }
    assert!(!t.path("Archive/Checkpoint.md").exists());
}

#[test]
fn case_only_rename() {
    let t = T::new(&[("note.md", "n\n"), ("a.md", "[[note]]\n")]);
    allow_all(&t);
    t.v.rename("note.md", "Note.md", &agent()).unwrap();
    let names: Vec<String> = fs::read_dir(&t.v.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".md"))
        .collect();
    assert!(names.contains(&"Note.md".to_string()), "{names:?}");
    assert!(!names.contains(&"note.md".to_string()));
    assert_eq!(t.text("a.md"), "[[Note]]\n");
    let mv = t
        .records()
        .into_iter()
        .find(|r| r.kind == Kind::Move)
        .unwrap();
    assert!(mv.tmp.unwrap().starts_with(".rnote-mv-"));
}

#[test]
fn rollback_never_overwrites_a_newer_text() {
    let t = T::new(&[("a.md", "one\n")]);
    allow_all(&t);
    let c = t.v.write("a.md", t.h("a.md"), b"two\n", &agent()).unwrap();
    t.put("a.md", "three\n");
    assert!(matches!(
        t.v.rollback(c.record, &agent()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text("a.md"), "three\n");
    t.put("a.md", "two\n");
    t.v.rollback(c.record, &agent()).unwrap();
    assert_eq!(t.text("a.md"), "one\n");

    let c = t.v.create("n.md", b"new\n", &agent()).unwrap();
    t.v.rollback(c.record, &agent()).unwrap();
    assert!(!t.path("n.md").exists());
    let d = t.v.delete("a.md", None, &agent()).unwrap();
    t.v.rollback(d.record, &agent()).unwrap();
    assert_eq!(t.text("a.md"), "one\n");
}

#[test]
fn outside_change_gets_one_record_and_own_writes_none() {
    let t = T::new(&[("a.md", "one\n")]);
    let n = t.records().len();
    t.v.write("a.md", t.h("a.md"), b"two\n", &Who::app())
        .unwrap();
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    assert_eq!(t.records().len(), n + 1);
    t.put("a.md", "outside words\n");
    let id = t.v.observe("a.md").unwrap().unwrap();
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    let r = t.v.history.get(id).unwrap().unwrap();
    assert_eq!(
        (r.kind, r.writer.as_str(), r.parent),
        (Kind::Write, "outside", Some(hash(b"two\n")))
    );
    assert_eq!(t.v.index.search(&t.v.root, "outside", 5).unwrap().len(), 1);
    fs::remove_file(t.path("a.md")).unwrap();
    let id = t.v.observe("a.md").unwrap().unwrap();
    assert_eq!(t.v.history.get(id).unwrap().unwrap().kind, Kind::Delete);
    assert!(t.v.index.file("a.md").unwrap().is_none());
}

#[test]
fn recovery_settles_write_and_create_rows() {
    let t = T::new(&[
        ("new.md", "new\n"),
        ("old.md", "old\n"),
        ("third.md", "third\n"),
    ]);
    let w_done = t.pending(
        Kind::Write,
        "new.md",
        None,
        Some(hash(b"x")),
        Some(hash(b"new\n")),
    );
    let w_drop = t.pending(
        Kind::Write,
        "old.md",
        None,
        Some(hash(b"old\n")),
        Some(hash(b"y")),
    );
    let w_keep = t.pending(
        Kind::Write,
        "third.md",
        None,
        Some(hash(b"a")),
        Some(hash(b"b")),
    );
    let w_gone = t.pending(
        Kind::Write,
        "gone.md",
        None,
        Some(hash(b"a")),
        Some(hash(b"b")),
    );
    let c_drop = t.pending(Kind::Create, "nofile.md", None, None, Some(hash(b"z")));
    let c_done = t.pending(Kind::Create, "new.md", None, None, Some(hash(b"new\n")));
    t.put(".rnote-tmp-99", "leftover");
    t.put("sub/.rnote-tmp-7", "leftover");
    t.put(".rnote-mv-5", "keep me");
    let t = t.reopen();
    let rep = t.v.recover().unwrap();
    assert_eq!(rep.done, [w_done, c_done]);
    assert_eq!(rep.dropped, [w_drop, c_drop]);
    assert_eq!(rep.kept, [w_keep, w_gone]);
    assert_eq!(rep.temp_removed, 2);
    assert!(t.path(".rnote-mv-5").exists());
    assert!(t.v.history.get(w_drop).unwrap().is_none());
    assert_eq!(t.v.history.get(w_keep).unwrap().unwrap().state, State::Kept);
    assert!(t.v.recover().unwrap().kept.is_empty());
}

#[test]
fn recovery_settles_delete_and_move_rows() {
    let t = T::new(&[
        ("del.md", "d\n"),
        ("m1new.md", "m1\n"),
        ("m3old.md", "m3\n"),
        ("m4a.md", "m4\n"),
        ("m4b.md", "x\n"),
    ]);
    let d_done = t.pending(Kind::Delete, "gone.md", None, Some(hash(b"d\n")), None);
    let d_drop = t.pending(Kind::Delete, "del.md", None, Some(hash(b"d\n")), None);
    let m1 = hash(b"m1\n");
    let mv_done = t.pending(Kind::Move, "m1old.md", Some("m1new.md"), Some(m1), Some(m1));
    let m2 = hash(b"m2\n");
    let mv_tmp = t.pending(Kind::Move, "m2.md", Some("M2.md"), Some(m2), Some(m2));
    t.v.history.set_tmp(mv_tmp, ".rnote-mv-1").unwrap();
    t.put(".rnote-mv-1", "m2\n");
    let m3 = hash(b"m3\n");
    let mv_drop = t.pending(Kind::Move, "m3old.md", Some("m3new.md"), Some(m3), Some(m3));
    let m4 = hash(b"m4\n");
    let mv_abort = t.pending(Kind::Move, "m4a.md", Some("m4b.md"), Some(m4), Some(m4));
    let t = t.reopen();
    let rep = t.v.recover().unwrap();
    assert_eq!(rep.done, [d_done, mv_done, mv_tmp]);
    assert_eq!(rep.dropped, [d_drop, mv_drop]);
    assert_eq!(rep.aborted, [mv_abort]);
    assert_eq!(t.text("M2.md"), "m2\n");
    assert!(!t.path(".rnote-mv-1").exists());
    assert_eq!(t.text("m4a.md"), "m4\n");
    assert_eq!(t.v.index.file("M2.md").unwrap().unwrap().hash, m2);
}

#[test]
fn crash_in_a_rename_finishes_once_at_start() {
    let t = T::new(&[
        ("old.md", "o\n"),
        ("a.md", "[[old]]\n"),
        ("b.md", "[[old]] too\n"),
    ]);
    let who = Who::app();
    let g = t.v.history.new_group().unwrap();
    let after_a = b"[[new]]\n";
    let after_b = b"[[new]] too\n";
    t.v.snap(after_a).unwrap();
    t.v.snap(after_b).unwrap();
    t.v.history
        .journal_begin(&Journal {
            group: g,
            old: "old.md".into(),
            new: "new.md".into(),
            notes: vec![
                JournalNote {
                    path: "a.md".into(),
                    before: t.h("a.md"),
                    after: hash(after_a),
                },
                JournalNote {
                    path: "b.md".into(),
                    before: t.h("b.md"),
                    after: hash(after_b),
                },
            ],
            state: JournalState::Running,
        })
        .unwrap();
    t.v.do_move("old.md", "new.md", None, Some(g), &who)
        .unwrap();
    t.v.do_write("a.md", t.h("a.md"), after_a, false, Some(g), &who)
        .unwrap();
    // An outside edit puts a.md back to its before text; the replay must not write it again.
    t.put("a.md", "[[old]]\n");

    let t = t.reopen();
    let rep = t.v.recover().unwrap();
    assert_eq!(rep.relinked, ["b.md"]);
    assert_eq!(t.text("a.md"), "[[old]]\n");
    assert_eq!(t.text("b.md"), "[[new]] too\n");
    let n = t.v.history.group(g).unwrap().len();
    assert_eq!(n, 3);
    assert!(t.v.history.journal_running().unwrap().is_empty());
    t.v.recover().unwrap();
    assert_eq!(t.v.history.group(g).unwrap().len(), 3);

    let g2 = t.v.history.new_group().unwrap();
    t.v.history
        .journal_begin(&Journal {
            group: g2,
            old: "a.md".into(),
            new: "z.md".into(),
            notes: vec![],
            state: JournalState::Running,
        })
        .unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(t.v.history.journal_running().unwrap().is_empty());
    assert!(t.path("a.md").exists());
}

#[test]
fn prune_drops_old_records_over_the_cap_and_keeps_used_texts() {
    let mut t = T::new(&[("a.md", "v0\n")]);
    for i in 1..=5 {
        let text = format!("v{i} {}\n", "x".repeat(2000 + i));
        t.v.write("a.md", t.h("a.md"), text.as_bytes(), &Who::app())
            .unwrap();
    }
    let db = rusqlite::Connection::open(t._dir.path().join("data/history.db")).unwrap();
    let old = crate::history::now_ms() - crate::write::KEEP_MS - 1000;
    db.execute("UPDATE changes SET time_ms = ?1 WHERE id <= 4", [old])
        .unwrap();
    t.v.store_cap = 1;
    t.v.prune().unwrap();
    let left: Vec<i64> = t.records().iter().map(|r| r.id).collect();
    assert!(
        !left.contains(&1) && left.contains(&5) && left.contains(&6),
        "{left:?}"
    );
    for r in t.records() {
        for h in r.parent.iter().chain(r.new.iter()) {
            assert!(t.v.store.has(h), "record {} lost a text", r.id);
        }
    }
    assert!(t.v.store.has(&t.h("a.md")), "the current text must stay");
}

#[test]
fn rename_to_a_root_name_shared_with_a_subfolder_note() {
    let t = T::new(&[
        ("x.md", "x\n"),
        ("A/New.md", "other\n"),
        ("a.md", "[[x]]\n"),
    ]);
    allow_all(&t);
    t.v.rename("x.md", "New.md", &agent()).unwrap();
    let out = t.v.index.outlinks("a.md").unwrap();
    assert_eq!(out[0].resolved.as_deref(), Some("New.md"));
}

#[test]
fn rename_refuses_names_links_cannot_carry() {
    let t = T::new(&[("x.md", "x\n")]);
    allow_all(&t);
    for bad in ["a#b.md", "a|b.md", "a[b.md", "a^b.md"] {
        assert!(matches!(
            t.v.rename("x.md", bad, &agent()),
            Err(Error::Bad(_))
        ));
    }
}

#[test]
fn agent_rename_leaves_notes_it_may_not_edit() {
    let t = T::new(&[
        ("x.md", "x\n"),
        ("Locked/a.md", "[[x]]\n"),
        ("b.md", "[[x]]\n"),
    ]);
    t.put(
        ".rnote/rules.toml",
        "[default]\nrename = \"allow\"\n[folders.Locked]\nedit = \"deny\"\n",
    );
    let r = t.v.rename("x.md", "y.md", &agent()).unwrap();
    assert_eq!(r.updated, ["b.md"]);
    assert_eq!(r.stale, ["Locked/a.md"]);
    assert_eq!(t.text("Locked/a.md"), "[[x]]\n");
}

#[test]
fn rename_sees_a_link_the_watch_has_not_reported() {
    let t = T::new(&[("x.md", "x\n")]);
    allow_all(&t);
    t.put("late.md", "[[x]]\n");
    t.v.rename("x.md", "y.md", &agent()).unwrap();
    assert_eq!(t.text("late.md"), "[[y]]\n");
}

#[test]
fn group_rollback_checks_every_record_first() {
    let t = T::new(&[("x.md", "x\n"), ("a.md", "[[x]]\n"), ("b.md", "[[x]] b\n")]);
    allow_all(&t);
    let r = t.v.rename("x.md", "y.md", &agent()).unwrap();
    t.put("b.md", "someone else\n");
    let first = t.v.history.group(r.group).unwrap()[0].id;
    assert!(matches!(
        t.v.rollback(first, &agent()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text("a.md"), "[[y]]\n");
    assert!(t.path("y.md").exists());
}

#[test]
fn history_hides_records_an_agent_may_not_read() {
    let t = T::new(&[("Secret/s.md", "s\n"), ("a.md", "a\n")]);
    t.put(".rnote/rules.toml", "[folders.Secret]\nread = \"deny\"\n");
    t.v.write("a.md", t.h("a.md"), b"a2\n", &Who::app())
        .unwrap();
    let seen: Vec<String> =
        t.v.history(None, 10, &agent())
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
    assert!(seen.iter().all(|p| !p.starts_with("Secret")), "{seen:?}");
    assert!(!seen.is_empty());
    assert_eq!(
        t.v.history(None, 10, &Who::app()).unwrap().len(),
        seen.len() + 1
    );
}

#[test]
fn writes_refuse_symlinked_folders_and_odd_spellings() {
    let t = T::new(&[("Projects/a.md", "a\n")]);
    let out = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(out.path(), t.path("out")).unwrap();
    assert!(matches!(
        t.v.create("out/x.md", b"x", &agent()),
        Err(Error::Denied(_))
    ));
    allow_all(&t);
    assert!(matches!(
        t.v.rename("Projects/a.md", "out/a.md", &agent()),
        Err(Error::Denied(_))
    ));
    assert!(fs::read_dir(out.path()).unwrap().next().is_none());
    assert!(matches!(
        t.v.create(".RNOTE/x.md", b"x", &agent()),
        Err(Error::Denied(_))
    ));
    assert!(matches!(
        t.v.create("projects/b.md", b"x", &agent()),
        Err(Error::Bad(_))
    ));
    t.v.create("Projects/b.md", b"x", &agent()).unwrap();
}

#[test]
fn rollback_refuses_when_a_later_change_touched_the_path() {
    let t = T::new(&[]);
    allow_all(&t);
    let c = t.v.create("A.md", b"same\n", &agent()).unwrap();
    t.v.delete("A.md", None, &Who::app()).unwrap();
    t.v.create("A.md", b"same\n", &Who::app()).unwrap();
    assert!(matches!(
        t.v.rollback(c.record, &agent()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text("A.md"), "same\n");

    let t = T::new(&[("x.md", "x\n"), ("a.md", "[[x]]\n")]);
    allow_all(&t);
    let r = t.v.rename("x.md", "y.md", &agent()).unwrap();
    t.v.rename("y.md", "z.md", &Who::app()).unwrap();
    t.v.rename("z.md", "y.md", &Who::app()).unwrap();
    let first = t.v.history.group(r.group).unwrap()[0].id;
    assert!(matches!(
        t.v.rollback(first, &agent()),
        Err(Error::Conflict(_))
    ));
    assert!(t.path("y.md").exists());
}

/// Puts the index row of `rel` back to `bytes`, as if the index update after a change failed.
fn stale_index(t: &T, rel: &str, bytes: &[u8], meta: &fs::Metadata) {
    let meta = crate::vault::FileMeta::of(meta);
    t.v.index
        .apply(vec![crate::index::Update::prepare(rel, meta, bytes)])
        .unwrap();
}

#[test]
fn a_change_whose_index_update_failed_is_not_recorded_again() {
    let t = T::new(&[("a.md", "one\n"), ("c.md", "c\n")]);
    let meta = fs::metadata(t.path("a.md")).unwrap();
    t.v.write("a.md", t.h("a.md"), b"two\n", &Who::app())
        .unwrap();
    stale_index(&t, "a.md", b"one\n", &meta);
    let n = t.records().len();
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    assert_eq!(t.records().len(), n, "the write is in history once");
    assert_eq!(
        t.v.index.file("a.md").unwrap().unwrap().hash,
        hash(b"two\n")
    );

    stale_index(&t, "a.md", b"one\n", &meta);
    t.put("a.md", "outside\n");
    let id = t.v.observe("a.md").unwrap().unwrap();
    let r = t.v.history.get(id).unwrap().unwrap();
    assert_eq!(r.parent, Some(hash(b"two\n")), "the text history knows");

    let cmeta = fs::metadata(t.path("c.md")).unwrap();
    {
        let _w = t.v.lock();
        t.v.do_move("c.md", "d.md", None, None, &Who::app())
            .unwrap();
    }
    t.v.index.remove(&["d.md".to_string()]).unwrap();
    stale_index(&t, "c.md", b"c\n", &cmeta);
    let n = t.records().len();
    assert_eq!(t.v.observe("c.md").unwrap(), None);
    assert_eq!(t.v.observe("d.md").unwrap(), None);
    assert_eq!(t.records().len(), n, "the move is in history once");
    assert!(t.v.index.file("c.md").unwrap().is_none());
    assert!(t.v.index.file("d.md").unwrap().is_some());
}

#[test]
fn a_subscriber_sees_the_new_backlink_once_it_gets_the_event() {
    let t = T::new(&[("target.md", "t\n")]);
    for i in 0..40 {
        let mut rx = t.v.history.events();
        let seen = std::thread::scope(|s| {
            let v = &t.v;
            let h = s.spawn(move || {
                rx.blocking_recv().unwrap();
                v.index.backlinks("target.md").unwrap().len()
            });
            t.v.create(&format!("n{i}.md"), b"[[target]]\n", &Who::app())
                .unwrap();
            h.join().unwrap()
        });
        assert_eq!(seen, i + 1, "round {i}");
    }
}

#[test]
fn a_stale_index_hides_no_outside_edit_back_to_its_text() {
    let t = T::new(&[("a.md", "one\n")]);
    let meta = fs::metadata(t.path("a.md")).unwrap();
    t.v.write("a.md", t.h("a.md"), b"two\n", &Who::app())
        .unwrap();
    stale_index(&t, "a.md", b"one\n", &meta);
    t.put("a.md", "one\n");
    let id = t.v.observe("a.md").unwrap().expect("an outside record");
    let r = t.v.history.get(id).unwrap().unwrap();
    assert_eq!(
        (r.kind, r.parent, r.new),
        (Kind::Write, Some(hash(b"two\n")), Some(hash(b"one\n")))
    );
    assert_eq!(t.v.observe("a.md").unwrap(), None, "recorded once");
}

/// Records an outside write of `rel` to `text` whose publish failed after the
/// index update, and returns its ID.
fn unpublished_write(t: &T, rel: &str, text: &str) -> i64 {
    let before = t.h(rel);
    t.put(rel, text);
    let id =
        t.v.history
            .record_quiet(&NewRecord {
                group: None,
                kind: Kind::Write,
                path: rel,
                path2: None,
                parent: Some(before),
                new: Some(t.h(rel)),
                writer: &Writer::Outside,
                reason: None,
            })
            .unwrap();
    stale_index(t, rel, text.as_bytes(), &fs::metadata(t.path(rel)).unwrap());
    id
}

#[test]
fn an_edit_back_after_a_failed_publish_is_recorded_and_both_go_out() {
    let t = T::new(&[("a.md", "one\n")]);
    let two = unpublished_write(&t, "a.md", "two\n");
    t.put("a.md", "one\n");
    let back =
        t.v.observe("a.md")
            .unwrap()
            .expect("a record of the edit back");
    let r = t.v.history.get(back).unwrap().unwrap();
    assert_eq!(
        (r.parent, r.new),
        (Some(hash(b"two\n")), Some(hash(b"one\n")))
    );
    let seen: Vec<i64> =
        t.v.history
            .list_after(None, 0, 100)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
    assert!(seen.ends_with(&[two, back]), "{seen:?}");
}

#[test]
fn an_observe_with_no_new_record_retries_a_failed_publish() {
    let t = T::new(&[("a.md", "one\n")]);
    let two = unpublished_write(&t, "a.md", "two\n");
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    assert!(
        t.v.history.get(two).unwrap().unwrap().seq.is_some(),
        "the record is published"
    );
}

#[test]
fn a_delete_behind_a_stale_index_keeps_the_text_history_knows() {
    let t = T::new(&[("a.md", "one\n")]);
    let meta = fs::metadata(t.path("a.md")).unwrap();
    t.v.write("a.md", t.h("a.md"), b"two\n", &Who::app())
        .unwrap();
    stale_index(&t, "a.md", b"one\n", &meta);
    fs::remove_file(t.path("a.md")).unwrap();
    let id = t.v.observe("a.md").unwrap().expect("a delete record");
    let r = t.v.history.get(id).unwrap().unwrap();
    assert_eq!((r.kind, r.parent), (Kind::Delete, Some(hash(b"two\n"))));
    assert!(t.v.index.file("a.md").unwrap().is_none());
    t.v.rollback(id, &Who::app()).unwrap();
    assert_eq!(t.text("a.md"), "two\n", "undo brings back the newest text");
}

/// Records an outside change of `rel` whose publish failed, after the disk and
/// index already match it.
fn unpublished(t: &T, kind: Kind, rel: &str, parent: Option<Hash>, new: Option<Hash>) -> i64 {
    let id =
        t.v.history
            .record_quiet(&NewRecord {
                group: None,
                kind,
                path: rel,
                path2: None,
                parent,
                new,
                writer: &Writer::Outside,
                reason: None,
            })
            .unwrap();
    match fs::read(t.path(rel)) {
        Ok(b) => stale_index(t, rel, &b, &fs::metadata(t.path(rel)).unwrap()),
        Err(_) => t.v.index.remove(&[rel.to_string()]).unwrap(),
    }
    id
}

#[test]
fn rollback_sees_a_later_change_whose_publish_failed() {
    let t = T::new(&[]);
    allow_all(&t);
    let c = t.v.create("A.md", b"same\n", &agent()).unwrap();
    let h = hash(b"same\n");
    fs::remove_file(t.path("A.md")).unwrap();
    unpublished(&t, Kind::Delete, "A.md", Some(h), None);
    t.put("A.md", "same\n");
    unpublished(&t, Kind::Create, "A.md", None, Some(h));
    assert!(matches!(
        t.v.rollback(c.record, &agent()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text("A.md"), "same\n", "the newer note stays");
}

#[test]
fn rollback_of_a_change_whose_publish_failed_is_not_blocked_by_older_ones() {
    let t = T::new(&[("a.md", "one\n")]);
    let two = unpublished_write(&t, "a.md", "two\n");
    t.v.rollback(two, &Who::app()).unwrap();
    assert_eq!(t.text("a.md"), "one\n");
}

#[test]
fn a_write_over_bytes_that_are_not_utf8_needs_lossy() {
    let t = T::new(&[]);
    fs::write(t.path("a.md"), b"one \xff\n").unwrap();
    t.v.observe("a.md").unwrap();
    let base = t.h("a.md");
    assert!(matches!(
        t.v.write("a.md", base, b"one ?\n", &Who::app()),
        Err(Error::Bad(_))
    ));
    assert_eq!(fs::read(t.path("a.md")).unwrap(), b"one \xff\n");
    t.v.write_lossy("a.md", base, b"one ?\n", &Who::app())
        .unwrap();
    assert_eq!(t.text("a.md"), "one ?\n");
}

#[test]
fn snapshot_reads_for_app_and_denies_agents() {
    let t = T::new(&[("a.md", "before\n")]);
    let base = t.h("a.md");
    t.v.write("a.md", base, b"after\n", &Who::app()).unwrap();
    let hex = base.to_string();
    assert_eq!(
        t.v.snapshot(&hex, &Who::app()).unwrap().as_deref(),
        Some("before\n")
    );
    assert!(matches!(
        t.v.snapshot(&hex, &agent()),
        Err(Error::Denied(_))
    ));
    assert!(matches!(
        t.v.snapshot("not-a-hash", &Who::app()),
        Err(Error::Bad(_))
    ));
    assert_eq!(t.v.snapshot(&"0".repeat(64), &Who::app()).unwrap(), None);
}
