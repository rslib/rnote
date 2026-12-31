use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use rnote_client::proto::{SuggestedAct, Suggestion};
use rnote_client::script::{ChangeAction, Proposal, ProposedFile, Saved, Verdict};
use rnote_core::{Hash, hash};

use crate::Error;
use crate::history::{
    Journal, JournalMove, JournalNote, JournalState, Kind, NewRecord, State, Writer,
};
use crate::rules::RuleSet;
use crate::write::{Outcome, Vault, Who};
use rnote_client::proto::Ask;

thread_local! {
    pub(crate) static STOP_AFTER_TRUNCATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static FAIL_AFTER_TRUNCATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static AFTER_CHECK: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    pub(crate) static AFTER_STAGE: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    pub(crate) static NO_EXCHANGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static NO_LINKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static FAIL_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static RENAME_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static CHECK_NAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static CLEAR_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static STAGE_HASHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static STOP_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ERROR_AT_STEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static SHORT_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static AFTER_LINK: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn step() -> std::io::Result<()> {
    if STOP_AT.get() > 0 {
        STOP_AT.set(STOP_AT.get() - 1);
        if STOP_AT.get() == 0 {
            if ERROR_AT_STEP.get() {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            panic!("simulated step");
        }
    }
    Ok(())
}

fn sync_note(path: &Path) {
    let other = path.with_extension("incoming");
    fs::write(&other, "synced").unwrap();
    fs::rename(other, path).unwrap();
}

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

fn rule(t: &T, judge: impl Fn(&Proposal) -> Verdict + Send + Sync + 'static) {
    let judge = Arc::new(move |change: &Proposal| Ok(judge(change)));
    t.v.rules.set(Ok(RuleSet::new(&[], Some(judge))));
}

fn asks(why: &str) -> Verdict {
    Verdict {
        ask: vec![Ask::owner(why)],
        ..Default::default()
    }
}

fn allow_all(t: &T) {
    rule(t, |_| Verdict {
        allowed: true,
        ..Default::default()
    });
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
fn a_sync_after_the_last_check_wins_over_a_save_or_rollback() {
    for path in ["a.md", "a.md.enc"] {
        for undo in [false, true] {
            let t = T::new(&[(path, "first")]);
            let app = Who::app();
            let saved = t.v.write(path, t.h(path), b"base", &app).unwrap();
            let before = t.records().len();
            AFTER_CHECK.set(Some(sync_note));
            let result = if undo {
                t.v.rollback(saved.record, &app).map(drop)
            } else {
                t.v.write(path, t.h(path), b"local", &app).map(drop)
            };
            assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
            assert_eq!(t.text(path), "synced");
            assert!(t.v.history.pending().unwrap().is_empty());
            t.v.observe(path).unwrap();
            assert_eq!(t.v.observe(path).unwrap(), None);
            assert_eq!(t.records().len(), before + 1);
            let last = t.v.history.last_at(path).unwrap().unwrap();
            assert_eq!(last.writer, "outside");
            assert_eq!((last.parent, last.new), (saved.hash, Some(hash(b"synced"))));
            assert_eq!(t.v.index.file(path).unwrap().unwrap().hash, hash(b"synced"));
            assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
        }
    }
}

#[test]
fn undoing_an_exchange_keeps_both_syncs_when_the_name_is_taken_again() {
    for crash in [false, true] {
        let t = T::new(&[("a.md", "old"), ("a (recovered 1).md", "taken")]);
        AFTER_CHECK.set(Some(sync_note));
        if crash {
            AFTER_STAGE.set(Some(|path| {
                fs::write(path, "later").unwrap();
                panic!("simulated crash")
            }));
        } else {
            AFTER_STAGE.set(Some(|path| fs::write(path, "later").unwrap()));
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.write("a.md", t.h("a.md"), b"local", &Who::app())
        }));
        if crash {
            assert!(result.is_err());
        } else {
            assert!(matches!(result.unwrap(), Err(Error::Conflict(_))));
        }
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(t.text("a.md"), "later");
        assert_eq!(t.text("a (recovered 1).md"), "taken");
        assert_eq!(t.text("a (recovered 2).md"), "synced");
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 3);
    }
}

#[test]
fn a_save_never_recreates_a_note_deleted_after_the_last_check() {
    for linked in [false, true] {
        let t = T::new(&[("a.md", "old")]);
        if linked {
            fs::hard_link(t.path("a.md"), t._dir.path().join("link")).unwrap();
        }
        AFTER_CHECK.set(Some(|path| fs::remove_file(path).unwrap()));
        let result = t.v.write("a.md", t.h("a.md"), b"local", &Who::app());
        assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
        assert!(t.v.history.pending().unwrap().is_empty());
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 0);
    }
}

#[test]
fn delete_moves_the_original_file_and_keeps_duplicate_names() {
    let t = T::new(&[("sub/a.md", "first"), ("a.md", "second")]);
    let trash = t._dir.path().join("data/test-trash");
    let original = fs::metadata(t.path("sub/a.md")).unwrap();
    t.v.delete("sub/a.md", None, &Who::app()).unwrap();
    t.v.delete("a.md", None, &Who::app()).unwrap();
    assert!(crate::fsutil::same_file(&original, &trash.join("a.md")));
    assert_eq!(fs::read(trash.join("a.md")).unwrap(), b"first");
    assert_eq!(fs::read(trash.join("a.md.1")).unwrap(), b"second");
}

#[test]
fn trash_rechecks_the_result_and_preserves_both_syncs() {
    let mut t = T::new(&[("a.md", "old"), ("a (recovered 1).md", "occupied")]);
    let move_file = t.v.trash.clone();
    t.v.trash = Arc::new(move |item| {
        let path = item.path();
        sync_note(&path);
        let moved = move_file(item)?;
        fs::write(path, "latest")?;
        Ok(moved)
    });
    assert!(matches!(
        t.v.delete("a.md", None, &Who::app()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text("a.md"), "latest");
    assert_eq!(t.text("a (recovered 1).md"), "occupied");
    assert_eq!(t.text("a (recovered 2).md"), "synced");
    assert_eq!(
        t.v.index.search(&t.v.root, "synced", 5).unwrap()[0].path,
        "a (recovered 2).md"
    );
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    assert_eq!(t.v.observe("a (recovered 2).md").unwrap(), None);
    assert!(t.v.history.pending().unwrap().is_empty());
}

#[test]
fn trash_rejects_a_replacement_before_the_move_and_a_failed_restore_keeps_evidence() {
    let mut t = T::new(&[("sub/a.md", "old")]);
    t.v.trash = Arc::new(|item| {
        sync_note(&item.path());
        item.check()?;
        panic!("a replacement passed the last check");
    });
    assert!(matches!(
        t.v.delete("sub/a.md", None, &Who::app()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text("sub/a.md"), "synced");
    let mut t = t.reopen();
    let move_file = t.v.trash.clone();
    t.v.trash = Arc::new(move |item| {
        let path = item.path();
        fs::write(&path, "new bytes")?;
        let moved = move_file(item)?;
        fs::rename(
            path.parent().unwrap(),
            path.parent().unwrap().with_file_name("moved"),
        )?;
        Ok(moved)
    });
    let e = t.v.delete("sub/a.md", None, &Who::app()).unwrap_err();
    assert!(e.to_string().contains("Could not verify the move"), "{e}");
    assert_eq!(t.records()[0].state, State::Kept);
    assert_eq!(
        fs::read(t._dir.path().join("data/test-trash/a.md")).unwrap(),
        b"new bytes"
    );
}

#[test]
fn a_crash_between_highlights_and_pdf_keeps_the_group_recoverable() {
    let side = ".a.pdf.highlights.json";
    let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
    t.v.trash = Arc::new(|_| panic!("simulated crash"));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.delete(
            "a.pdf",
            None,
            &Who::app()
        )))
        .is_err()
    );
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().dropped.len(), 1);
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
    assert_eq!(t.text("a.pdf"), "%PDF");
    assert_eq!(t.text(side), "highlights");
    let records = t.v.history.list(Some(side), 3).unwrap();
    assert_eq!(records[0].kind, Kind::Create);
    assert!(records[1].group.is_some());
    assert_eq!(records[1].kind, Kind::Delete);
    assert!(t.v.rollback(records[1].id, &Who::app()).is_err());
    assert_eq!(t.text(side), "highlights");
}

#[test]
fn trash_publishes_a_delete_before_a_new_file_at_the_same_path() {
    let t = T::new(&[("a.md", "old")]);
    let mut events = t.v.history.events();
    AFTER_STAGE.set(Some(sync_note));
    let gone = t.v.delete("a.md", None, &Who::app()).unwrap();
    let records = t.records();
    assert_eq!(records[1].id, gone.record);
    assert_eq!(
        (records[0].kind, records[0].writer.as_str()),
        (Kind::Create, "outside")
    );
    assert_eq!(
        t.v.index.search(&t.v.root, "synced", 5).unwrap()[0].path,
        "a.md"
    );
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    assert_eq!(events.try_recv().unwrap(), gone.record);
    assert_eq!(events.try_recv().unwrap(), records[0].id);
    assert!(events.try_recv().is_err());
    assert!(t.v.rollback(gone.record, &Who::app()).is_err());
    assert_eq!(t.text("a.md"), "synced");
}

#[cfg(target_os = "macos")]
#[test]
fn trash_reaps_a_stuck_helper_and_checks_the_source_on_a_missing_reply() {
    for script in ["exit 1", "exit 0", "echo broken", "exec sleep 60"] {
        let mut t = T::new(&[("a.md", "old")]);
        let pid = t._dir.path().join("pid");
        let file = pid.clone();
        // Only the stuck helper runs into the limit, also on a busy computer.
        let limit = if script.starts_with("exec") { 1 } else { 30 };
        t.v.trash = Arc::new(move |item| {
            let mut helper = std::process::Command::new("/bin/sh");
            helper
                .args([
                    "-c",
                    &format!("echo $$ > \"$1\"; cat >/dev/null; {script}"),
                    "test",
                ])
                .arg(&file);
            crate::write::trash::run_helper(item, helper, Duration::from_secs(limit))
        });
        let before = std::time::Instant::now();
        let error =
            t.v.delete("a.md", None, &Who::app())
                .unwrap_err()
                .to_string();
        assert!(before.elapsed() < Duration::from_secs(30));
        let child = fs::read_to_string(pid).unwrap().trim().parse().unwrap();
        assert_eq!(
            unsafe { libc::waitpid(child, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        assert!(
            error.contains("Cannot move a.md to Trash. The file is still in the vault."),
            "{error}"
        );
        assert_eq!(
            error.contains("macOS did not answer in time"),
            script.starts_with("exec")
        );
        assert_eq!(t.text("a.md"), "old");
        assert!(t.records().iter().all(|r| r.kind != Kind::Delete));
    }
}

#[test]
fn trash_keeps_the_record_when_the_result_is_lost_or_substituted() {
    for lost in [false, true] {
        let mut t = T::new(&[("a.md", "old")]);
        let move_file = t.v.trash.clone();
        t.v.trash = Arc::new(move |item| {
            let moved = move_file(item)?.unwrap();
            if lost {
                return Ok(None);
            }
            fs::rename(&moved.path, moved.path.with_extension("saved"))?;
            fs::write(&moved.path, "other")?;
            fs::write(item.path(), "latest")?;
            Ok(Some(moved))
        });
        let e = t.v.delete("a.md", None, &Who::app()).unwrap_err();
        assert!(
            e.to_string()
                .contains("Could not verify the move. Check the vault and Trash."),
            "{e}"
        );
        assert!(!e.to_string().contains("test-trash"));
        let rec = &t.records()[0];
        assert_eq!((rec.kind, rec.state), (Kind::Delete, State::Kept));
        assert!(t.v.rollback(rec.id, &Who::app()).is_err());
        assert_eq!(t.v.index.file("a.md").unwrap().is_some(), !lost);
        if !lost {
            assert_eq!(t.text("a.md"), "latest");
            assert_eq!(
                fs::read(t._dir.path().join("data/test-trash/a.md")).unwrap(),
                b"other"
            );
        }
        let t = t.reopen();
        assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
    }
}

#[test]
fn trash_keeps_evidence_for_an_unusable_reply_or_a_failed_folder_sync() {
    for moved in [false, true] {
        let mut t = T::new(&[("a.md", "old")]);
        if moved {
            AFTER_STAGE.set(Some(|_| FAIL_SYNC.set(true)));
        } else {
            let move_file = t.v.trash.clone();
            t.v.trash = Arc::new(move |item| {
                let mut result = move_file(item)?.unwrap();
                fs::rename(&result.path, item.path())?;
                result.path = item.path();
                Ok(Some(result))
            });
        }
        let e = t.v.delete("a.md", None, &Who::app()).unwrap_err();
        assert!(e.to_string().contains("Could not verify the move"), "{e}");
        assert_eq!(t.records()[0].state, State::Kept);
        assert_eq!(t.v.index.file("a.md").unwrap().is_none(), moved);
        let copy = if moved {
            t._dir.path().join("data/test-trash/a.md")
        } else {
            t.path("a.md")
        };
        assert_eq!(fs::read(copy).unwrap(), b"old");
        assert_eq!(
            t.reopen().v.recover().unwrap(),
            crate::recover::Recovered::default()
        );
    }
}

#[test]
fn a_staged_delete_is_cancelled_on_restart_even_if_the_name_is_taken() {
    for occupied in [false, true] {
        let t = T::new(&[("a.md", "old")]);
        let id = t.pending(Kind::Delete, "a.md", None, Some(t.h("a.md")), None);
        let stage = format!(".rnote-mv-{id}");
        t.v.history.set_tmp(id, &stage).unwrap();
        fs::rename(t.path("a.md"), t.path(&stage)).unwrap();
        if occupied {
            t.put("a.md", "new");
        }
        let t = t.reopen();
        assert_eq!(t.v.recover().unwrap().dropped, [id]);
        if occupied {
            assert_eq!(t.text("a.md"), "new");
            assert_eq!(t.text("a (recovered 1).md"), "old");
        } else {
            assert_eq!(t.text("a.md"), "old");
        }
        assert_eq!(
            t.reopen().v.recover().unwrap(),
            crate::recover::Recovered::default()
        );
    }
}

#[test]
fn trash_refusal_preserves_the_approval_pdf_and_highlights() {
    let side = ".a.pdf.highlights.json";
    let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
    let s = suggested(t.v.delete_or_suggest("a.pdf", None, &agent()));
    t.v.trash = Arc::new(|_| Err(std::io::ErrorKind::PermissionDenied.into()));
    let e = t.v.accept_suggestion(s.id, &Who::app()).unwrap_err();
    assert!(
        e.to_string()
            .contains("Cannot move a.pdf to Trash. The file is still in the vault."),
        "{e}"
    );
    assert_eq!(t.text("a.pdf"), "%PDF");
    assert_eq!(t.text(side), "highlights");
    assert!(t.v.lock_collab().get_suggestion(s.id).is_some());
    assert!(t.v.history.pending().unwrap().is_empty());
    assert!(t.v.index.file("a.pdf").unwrap().is_some());
}

#[test]
fn putting_back_a_pdf_restores_only_its_last_highlights_once() {
    let side = "sub/.a.PDF.highlights.json";
    let pdf = "sub/a.PDF";
    for kept in [false, true] {
        for startup in [false, true] {
            let mut t = T::new(&[(pdf, "%PDF"), (side, "first")]);
            let old = t.v.delete(pdf, None, &Who::app()).unwrap().record;
            t.v.rollback(old, &Who::app()).unwrap();
            t.put(side, "latest");
            t.v.observe(side).unwrap();
            if kept {
                let move_file = t.v.trash.clone();
                t.v.trash = Arc::new(move |item| {
                    move_file(item)?;
                    Ok(None)
                });
            }
            assert_eq!(t.v.delete(pdf, None, &Who::app()).is_err(), kept);
            let gone = t.v.history.last_at(side).unwrap().unwrap();
            t.put(pdf, "%PDF");
            let t = if startup {
                let t = t.reopen();
                t.v.recover().unwrap();
                t
            } else {
                t.v.observe(pdf).unwrap();
                t
            };
            assert_eq!(t.text(side), "latest", "{startup} {kept}");
            let error = t.v.rollback(gone.id, &Who::app()).unwrap_err();
            assert!(
                error.to_string().contains("highlights are already"),
                "{error}"
            );
            fs::remove_file(t.path(side)).unwrap();
            t.v.observe(side).unwrap();
            t.v.observe(pdf).unwrap();
            let t = t.reopen();
            t.v.recover().unwrap();
            assert!(!t.path(side).exists());
        }
    }
}

#[test]
fn put_back_ignores_another_pdf_and_never_replaces_new_highlights() {
    let side = ".a.pdf.highlights.json";
    let t = T::new(&[("a.pdf", "%PDF"), (side, "before")]);
    t.v.delete("a.pdf", None, &Who::app()).unwrap();
    t.put("a.pdf", "different");
    t.v.observe("a.pdf").unwrap();
    assert!(!t.path(side).exists());
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(!t.path(side).exists());
    t.put(side, "new");
    t.put("a.pdf", "%PDF");
    t.v.observe("a.pdf").unwrap();
    assert_eq!(t.text(side), "new");
    t.v.observe(side).unwrap();
    fs::remove_file(t.path(side)).unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(!t.path(side).exists());
}

#[test]
fn a_newer_delete_without_highlights_prevents_an_old_put_back() {
    let side = ".a.pdf.highlights.json";
    let t = T::new(&[("a.pdf", "%PDF"), (side, "before")]);
    t.v.delete("a.pdf", None, &Who::app()).unwrap();
    t.put("a.pdf", "different");
    t.v.delete("a.pdf", None, &Who::app()).unwrap();
    t.put("a.pdf", "%PDF");
    t.v.observe("a.pdf").unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(!t.path(side).exists());
}

#[test]
fn a_changed_pdf_keeps_its_highlights_when_the_delete_is_cancelled() {
    for moved in [false, true] {
        let side = ".a.pdf.highlights.json";
        let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
        let move_file = t.v.trash.clone();
        t.v.trash = Arc::new(move |item| {
            fs::write(item.path(), "changed")?;
            if !moved {
                item.check()?;
            }
            move_file(item)
        });
        assert!(matches!(
            t.v.delete("a.pdf", None, &Who::app()),
            Err(Error::Conflict(_))
        ));
        assert_eq!(t.text("a.pdf"), "changed");
        assert_eq!(t.text(side), "highlights");
        assert!(
            !t.records()
                .iter()
                .any(|r| r.path == "a.pdf" && r.kind == Kind::Delete)
        );
    }
}

#[test]
fn a_missing_highlights_copy_does_not_stop_other_recovery() {
    let side = ".a.pdf.highlights.json";
    let mut t = T::new(&[("a.pdf", "%PDF"), (side, "lost")]);
    t.v.trash = Arc::new(|_| panic!("simulated crash"));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.delete(
            "a.pdf",
            None,
            &Who::app()
        )))
        .is_err()
    );
    t.v.store.remove(&hash(b"lost")).unwrap();
    let other = t.pending(Kind::Create, "other.md", None, None, Some(hash(b"ok")));
    t.put("other.md", "ok");
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().done, [other]);
    assert_eq!(t.text("a.pdf"), "%PDF");
    assert!(!t.path(side).exists());
}

#[test]
fn a_lost_pdf_reply_restores_highlights_only_for_the_same_pdf() {
    for moved in [false, true] {
        let side = ".a.pdf.highlights.json";
        let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
        let move_file = t.v.trash.clone();
        t.v.trash = Arc::new(move |item| {
            if moved {
                move_file(item)?;
            }
            Ok(None)
        });
        let e = t.v.delete("a.pdf", None, &Who::app()).unwrap_err();
        if moved {
            assert!(e.to_string().contains("Could not verify the move"), "{e}");
            assert!(!t.path(side).exists());
            t.put("a.pdf", "%PDF");
        } else {
            assert!(
                e.to_string().contains("The file is still in the vault."),
                "{e}"
            );
            assert_eq!(t.text(side), "highlights");
        }
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(t.text(side), "highlights");
        t.put(side, "new highlights");
        let t = t.reopen();
        assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
        assert_eq!(t.text(side), "new highlights");
    }
}

#[test]
fn a_missing_kept_pdf_allows_rollback_of_its_highlights_alone() {
    let side = ".a.pdf.highlights.json";
    let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
    let move_file = t.v.trash.clone();
    t.v.trash = Arc::new(move |item| {
        move_file(item)?;
        Ok(None)
    });
    t.v.delete("a.pdf", None, &Who::app()).unwrap_err();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(!t.path(side).exists());
    let pdf = t.v.history.last_at("a.pdf").unwrap().unwrap();
    let gone = t.v.history.last_at(side).unwrap().unwrap();
    assert_eq!(pdf.state, State::Kept);
    assert!(t.v.rollback(pdf.id, &Who::app()).is_err());
    assert_eq!(t.v.rollback(gone.id, &Who::app()).unwrap().len(), 1);
    assert_eq!(t.text(side), "highlights");
    assert!(!t.path("a.pdf").exists());
    assert_eq!(
        fs::read(t._dir.path().join("data/test-trash/a.pdf")).unwrap(),
        b"%PDF"
    );
    assert!(t.v.rollback(gone.id, &Who::app()).is_err());
}

#[test]
fn trash_never_rolls_back_an_unverified_pdf_over_a_replacement() {
    let side = ".a.pdf.highlights.json";
    let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
    let move_file = t.v.trash.clone();
    t.v.trash = Arc::new(move |item| {
        move_file(item)?;
        fs::write(item.path(), "new")?;
        Ok(None)
    });
    let e = t.v.delete("a.pdf", None, &Who::app()).unwrap_err();
    assert!(e.to_string().contains("Could not verify the move"), "{e}");
    assert_eq!(t.text("a.pdf"), "new");
    assert_eq!(t.records()[0].state, State::Kept);
    let gone = t.records()[1].clone();
    assert!(t.v.rollback(t.records()[0].id, &Who::app()).is_err());
    assert!(t.v.rollback(gone.id, &agent()).is_err());
    assert!(!t.path(side).exists());
    assert_eq!(t.v.store.get(&gone.parent.unwrap()).unwrap(), b"highlights");
    assert_eq!(t.v.rollback(gone.id, &Who::app()).unwrap().len(), 1);
    assert_eq!(t.text(side), "highlights");
    assert_eq!(t.text("a.pdf"), "new");
}

#[test]
fn trash_and_rollback_are_independent_at_the_snapshot_limit() {
    for extra in [0, 1] {
        let t = T::new(&[]);
        let bytes = vec![0xfe; crate::vault::LARGE_FILE as usize + extra];
        fs::write(t.path("a.bin"), &bytes).unwrap();
        let id = t.v.delete("a.bin", None, &Who::app()).unwrap().record;
        let moved = t._dir.path().join("data/test-trash/a.bin");
        assert_eq!(fs::read(&moved).unwrap(), bytes);
        fs::remove_file(moved).unwrap();
        let result = t.v.rollback(id, &Who::app());
        if extra == 0 {
            result.unwrap();
            assert_eq!(fs::read(t.path("a.bin")).unwrap(), bytes);
        } else {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("History has no copy. Check Trash or a backup.")
            );
            assert!(!t.path("a.bin").exists());
        }
    }
}

#[test]
fn trash_gets_a_rolled_back_create_and_put_back_blocks_rollback() {
    let t = T::new(&[]);
    let app = Who::app();
    let created = t.v.create("a.md", b"new", &app).unwrap();
    let ids = t.v.rollback(created.record, &app).unwrap();
    let moved = t._dir.path().join("data/test-trash/a.md");
    assert_eq!(fs::read(&moved).unwrap(), b"new");
    fs::rename(moved, t.path("a.md")).unwrap();
    assert!(t.v.rollback(ids[0], &app).is_err());
    let outside = t.v.observe("a.md").unwrap().unwrap();
    assert_eq!(
        t.v.history.get(outside).unwrap().unwrap().kind,
        Kind::Create
    );
    assert!(t.v.rollback(ids[0], &app).is_err());
    assert_eq!(t.text("a.md"), "new");
}

#[test]
fn a_kept_delete_does_not_block_undo_of_the_last_saved_text() {
    let t = T::new(&[("a.md", "first")]);
    let id =
        t.v.write("a.md", t.h("a.md"), b"second", &Who::app())
            .unwrap()
            .record;
    let kept = t.pending(Kind::Delete, "a.md", None, Some(t.h("a.md")), None);
    t.v.history.set_state(kept, State::Kept).unwrap();
    t.put("a.md", "different");
    assert!(matches!(
        t.v.rollback(id, &Who::app()),
        Err(Error::Conflict(_))
    ));
    t.put("a.md", "second");
    t.v.rollback(id, &Who::app()).unwrap();
    assert_eq!(t.text("a.md"), "first");
}

#[test]
fn a_direct_delete_cannot_send_the_hidden_highlights_to_trash() {
    let side = ".a.pdf.highlights.json";
    let t = T::new(&[(side, "highlights")]);
    assert!(matches!(
        t.v.delete(side, None, &Who::app()),
        Err(Error::Denied(_))
    ));
    assert_eq!(t.text(side), "highlights");
    assert!(!t._dir.path().join("data/test-trash").join(side).exists());
}

#[test]
fn a_rollback_of_a_create_removes_lone_highlights_and_never_a_later_text() {
    let side = ".a.pdf.highlights.json";
    let t = T::new(&[]);
    let made = t.v.create(side, b"first", &Who::app()).unwrap().record;
    t.v.rollback(made, &Who::app()).unwrap();
    assert!(!t._dir.path().join("vault").join(side).exists());
    assert!(!t._dir.path().join("data/test-trash").join(side).exists());
    let made = t.v.create(side, b"first", &Who::app()).unwrap().record;
    t.v.write(side, t.h(side), b"second", &Who::app()).unwrap();
    assert!(matches!(
        t.v.rollback(made, &Who::app()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(t.text(side), "second");
}

#[test]
fn a_blocked_pdf_never_breaks_recovery_or_redirects_its_highlights() {
    let side = ".a.pdf.highlights.json";
    let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
    let move_file = t.v.trash.clone();
    t.v.trash = Arc::new(move |item| {
        move_file(item)?;
        Ok(None)
    });
    t.v.delete("a.pdf", None, &Who::app()).unwrap_err();
    t.put("other.pdf", "%PDF");
    std::os::unix::fs::symlink(t.path("other.pdf"), t.path("a.pdf")).unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(!t.path(side).exists());
    assert!(t.path("a.pdf").is_symlink());
}

#[test]
fn a_refused_undo_of_a_restored_pdf_leaves_the_highlights_with_it() {
    let side = ".a.pdf.highlights.json";
    let mut t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
    let gone = t.v.delete("a.pdf", None, &Who::app()).unwrap().record;
    let restored = t.v.rollback(gone, &Who::app()).unwrap();
    t.v.trash = Arc::new(|_| Err(std::io::ErrorKind::PermissionDenied.into()));
    t.v.rollback(restored[0], &Who::app()).unwrap_err();
    assert_eq!(t.text("a.pdf"), "%PDF");
    assert_eq!(t.text(side), "highlights");
}

#[test]
fn undo_of_a_restored_pdf_never_trashes_the_hidden_highlights() {
    let side = ".a.pdf.highlights.json";
    let t = T::new(&[("a.pdf", "%PDF"), (side, "highlights")]);
    let gone = t.v.delete("a.pdf", None, &Who::app()).unwrap().record;
    let restored = t.v.rollback(gone, &Who::app()).unwrap();
    let again = t.v.rollback(restored[0], &Who::app()).unwrap();
    assert!(!t.path("a.pdf").exists() && !t.path(side).exists());
    let dir = t._dir.path().join("data/test-trash");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    assert_eq!(fs::read(dir.join("a.pdf.1")).unwrap(), b"%PDF");
    t.v.rollback(again[0], &Who::app()).unwrap();
    assert_eq!(t.text(side), "highlights");
    assert_eq!(t.text("a.pdf"), "%PDF");
}

#[test]
fn trash_is_not_retried_when_the_index_fails() {
    let t = T::new(&[("a.md", "original")]);
    let db = rusqlite::Connection::open(t._dir.path().join("data/index.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stuck BEFORE DELETE ON files BEGIN SELECT RAISE(ABORT,'stuck'); END",
    )
    .unwrap();
    let mut events = t.v.history.events();
    let s = suggested(t.v.delete_or_suggest("a.md", None, &agent()));
    t.v.accept_suggestion(s.id, &Who::app()).unwrap_err();
    assert!(t.v.lock_collab().get_suggestion(s.id).is_none());
    assert_eq!(t.records()[0].state, State::Done);
    assert_eq!(events.try_recv().unwrap(), t.records()[0].id);
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    assert!(events.try_recv().is_err());
    assert!(t.v.index.file("a.md").unwrap().is_none());
    assert_eq!(
        fs::read(t._dir.path().join("data/test-trash/a.md")).unwrap(),
        b"original"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn trash_info_records_the_original_name_and_never_replaces_a_file() {
    let mut t = T::new(&[("sub/a %#.md", "first"), ("a %#.md", "second")]);
    let dir = t._dir.path().join("private");
    let target = dir.clone();
    t.v.trash = Arc::new(move |item| crate::write::trash::linux(item, &target, &item.path()));
    t.v.delete("sub/a %#.md", None, &Who::app()).unwrap();
    assert_eq!(fs::read(dir.join("files/a %#.md")).unwrap(), b"first");
    let info = fs::read_to_string(dir.join("info/a %#.md.trashinfo")).unwrap();
    assert!(
        info.starts_with(&format!(
            "[Trash Info]\nPath={}/sub/a%20%25%23.md\nDeletionDate=",
            t.v.root.display()
        )),
        "{info}"
    );
    assert_eq!(
        info.lines().last().unwrap().len(),
        "DeletionDate=2000-01-01T00:00:00".len()
    );
    fs::write(dir.join("files/a %#.md.1"), "other").unwrap();
    t.v.delete("a %#.md", None, &Who::app()).unwrap();
    assert_eq!(fs::read(dir.join("files/a %#.md.1")).unwrap(), b"other");
    assert!(!dir.join("info/a %#.md.1.trashinfo").exists());
    assert_eq!(fs::read(dir.join("files/a %#.md.2")).unwrap(), b"second");
    assert!(dir.join("info/a %#.md.2.trashinfo").is_file());
}

#[cfg(target_os = "linux")]
#[test]
fn trash_checks_the_volume_root_and_allows_normal_home_and_volume_modes() {
    use std::os::unix::fs::PermissionsExt;
    for (home, top, mode, allowed) in [
        (true, 0o755, 0o775, true),
        (false, 0o755, 0o755, true),
        (false, 0o777, 0o700, false),
        (false, 0o1777, 0o755, true),
        (false, 0o755, 0o775, false),
    ] {
        let mut t = T::new(&[("a.md", "first")]);
        let disk = t._dir.path().join("volume");
        let dir = disk.join("private");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&disk, fs::Permissions::from_mode(top)).unwrap();
        for folder in [&dir, &dir.join("files"), &dir.join("info")] {
            fs::create_dir_all(folder).unwrap();
            fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
        }
        let target = dir.clone();
        t.v.trash = Arc::new(move |item| {
            let path = if home {
                item.path()
            } else {
                "vault/a.md".into()
            };
            crate::write::trash::linux(item, &target, &path)
        });
        assert_eq!(
            t.v.delete("a.md", None, &Who::app()).is_ok(),
            allowed,
            "{home} {top:o} {mode:o}"
        );
        assert_eq!(t.path("a.md").exists(), !allowed);
        assert_eq!(dir.join("files/a.md").exists(), allowed);
        assert_eq!(dir.join("info/a.md.trashinfo").exists(), allowed);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn trash_refuses_a_shared_volume_folder_and_a_disk_without_exclusive_rename() {
    use std::os::unix::fs::PermissionsExt;
    let mut t = T::new(&[("a.md", "first")]);
    let dir = t._dir.path().join("private");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o775)).unwrap();
    let target = dir.clone();
    t.v.trash =
        Arc::new(move |item| crate::write::trash::linux(item, &target, Path::new("vault/a.md")));
    for fallback in [false, true] {
        NO_EXCHANGE.set(fallback);
        let e = t.v.delete("a.md", None, &Who::app()).unwrap_err();
        assert!(
            e.to_string().contains("The file is still in the vault."),
            "{e}"
        );
        assert_eq!(t.text("a.md"), "first");
        assert!(!dir.join("files/a.md").exists());
        assert!(!dir.join("info/a.md.trashinfo").exists());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn a_sync_after_the_last_check_wins_over_a_delete() {
    for path in ["a.md", "a.md.enc"] {
        let t = T::new(&[(path, "old")]);
        AFTER_CHECK.set(Some(sync_note));
        let result = t.v.delete(path, Some(t.h(path)), &Who::app());
        assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
        assert_eq!(t.text(path), "synced");
        assert!(t.v.history.pending().unwrap().is_empty());
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    }
}

#[test]
fn a_sync_after_the_last_check_wins_over_a_move() {
    for to in ["new.md", "A.md"] {
        let t = T::new(&[("a.md", "old"), ("ref.md", "[[a]]")]);
        AFTER_CHECK.set(Some(sync_note));
        let result = t.v.rename("a.md", to, &Who::app());
        assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
        assert_eq!(t.text("a.md"), "synced");
        assert!(!t.v.exists_exact(to).unwrap());
        assert_eq!(t.text("ref.md"), "[[a]]");
        assert!(t.v.history.pending().unwrap().is_empty());
        assert!(t.v.history.journal_running().unwrap().is_empty());
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 2);
    }
}

#[test]
fn a_delete_while_offline_stays_deleted_on_both_sides_of_an_exchange() {
    for after in [false, true] {
        for stored in [false, true] {
            let t = T::new(&[("a.md", "before")]);
            let stop = if after { &AFTER_STAGE } else { &AFTER_CHECK };
            stop.set(Some(|_| panic!("simulated crash")));
            let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                t.v.write("a.md", t.h("a.md"), b"new", &Who::app())
            }));
            assert!(crash.is_err());
            fs::remove_file(t.path("a.md")).unwrap();
            let held = if after { "before" } else { "new" };
            if !stored {
                t.v.store.remove(&hash(held.as_bytes())).unwrap();
            }
            let t = t.reopen();
            assert_eq!(t.v.recover().unwrap().kept.len(), 1);
            assert!(!t.path("a.md").exists());
            if !stored {
                assert_eq!(t.text("a (recovered 1).md"), held);
            }
            assert_eq!(
                fs::read_dir(&t.v.root).unwrap().count(),
                usize::from(!stored)
            );
        }
    }
}

#[test]
fn an_edit_after_exchange_does_not_restore_a_stored_parent() {
    let t = T::new(&[("a.md", "before")]);
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.v.write("a.md", t.h("a.md"), b"new", &Who::app())
    }));
    assert!(crash.is_err());
    t.put("a.md", "outside");
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().kept.len(), 1);
    assert_eq!(t.text("a.md"), "outside");
    assert_eq!(t.v.store.get(&hash(b"before")).unwrap(), b"before");
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
}

#[test]
fn recovery_checks_the_displaced_text_before_finishing_a_change() {
    let path = "sub/a.md.enc";
    for kind in [Kind::Write, Kind::Delete, Kind::Move] {
        for sync in [true, false] {
            let t = T::new(&[(path, "old")]);
            let app = Who::app();
            let base = t.h(path);
            if sync {
                AFTER_CHECK.set(Some(sync_note));
            }
            AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
            let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match kind {
                Kind::Write => t.v.write(path, base, b"local", &app).map(drop),
                Kind::Delete => t.v.delete(path, Some(base), &app).map(drop),
                Kind::Move => t.v.rename(path, "moved.md.enc", &app).map(drop),
                Kind::Create => unreachable!(),
            }));
            assert!(crash.is_err());
            let t = t.reopen();
            let report = t.v.recover().unwrap();
            if sync {
                assert!(report.done.is_empty(), "{kind:?}");
                assert_eq!(t.text(path), "synced");
                assert_eq!(t.v.index.file(path).unwrap().unwrap().hash, hash(b"synced"));
                assert_eq!(t.v.observe(path).unwrap(), None);
                let last = t.v.history.last_at(path).unwrap().unwrap();
                assert_eq!(last.writer, "outside");
                assert_eq!(last.new, Some(hash(b"synced")));
                assert!(!t.path("moved.md.enc").exists());
            } else {
                assert_eq!(report.done.len(), 1);
                match kind {
                    Kind::Write => assert_eq!(t.text(path), "local"),
                    Kind::Delete => assert!(!t.path(path).exists()),
                    Kind::Move => assert_eq!(t.text("moved.md.enc"), "old"),
                    Kind::Create => unreachable!(),
                }
            }
            assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
            assert!(t.v.history.journal_running().unwrap().is_empty());
            assert_eq!(
                fs::read_dir(t.path("sub")).unwrap().count(),
                usize::from(t.path(path).exists())
            );
        }
    }
}

#[test]
fn an_interrupted_part_keeps_a_readable_sealed_version() {
    for fallback in [true, false] {
        let t = T::new(&[("a.md", "private")]);
        let note = format!("```secret\n{ARMOR}```");
        NO_EXCHANGE.set(fallback);
        AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.seal_part("a.md", t.h("a.md"), &note, &Who::app())
        }));
        assert!(crash.is_err());
        t.put("a.md", "outside");
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(t.text("a.md"), "outside");
        assert!(
            t.v.history(Some("a.md"), 10, &Who::app())
                .unwrap()
                .iter()
                .any(|r| r.state == State::Kept
                    && r.parent.is_none()
                    && r.new == Some(hash(note.as_bytes())))
        );
        assert_eq!(
            t.v.snapshot(&hash(note.as_bytes()).to_string(), &Who::app())
                .unwrap(),
            Some(note)
        );
        assert!(!t.v.store.has(&hash(b"private")));
    }
}

#[test]
fn an_interrupted_large_part_has_a_readable_copy_after_an_outside_delete() {
    let old = "v".repeat(crate::vault::LARGE_FILE as usize + 1);
    let t = T::new(&[("a.md", &old)]);
    let note = format!("{}\n```secret\n{ARMOR}```", "x".repeat(1024 * 1024));
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.seal_part("a.md", t.h("a.md"), &note, &Who::app())
        }))
        .is_err()
    );
    fs::remove_file(t.path("a.md")).unwrap();
    FAIL_SYNC.set(true);
    let t = t.reopen();
    assert!(t.v.purge_pending());
    t.v.recover().unwrap();
    assert!(!t.path("a.md").exists());
    assert_eq!(t.h("a (recovered 1).md"), hash(note.as_bytes()));
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
}

#[test]
fn a_lock_keeps_the_armor_when_sync_wins_before_observation() {
    for delete in [false, true] {
        for crash in [false, true] {
            let t = T::new(&[("a.md", "clear"), ("b.md", "other")]);
            AFTER_CHECK.set(Some(if delete {
                |path| fs::remove_file(path).unwrap()
            } else {
                sync_note
            }));
            if crash {
                crash_at(&t, 8);
                assert!(t._dir.path().join("data/purging.json").exists());
            } else {
                t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
                    .unwrap();
            }
            let t = t.reopen();
            t.v.recover().unwrap();
            assert!(!t.v.purge_pending());
            assert!(!t.v.store.has(&hash(b"clear")));
            assert_eq!(t.path("a.md.enc").exists(), !delete);
            if !delete {
                assert_eq!(t.text("a.md.enc"), "synced");
            }
            let sealed = hash(ARMOR.as_bytes());
            let records = t.v.history(Some("a.md.enc"), 10, &Who::app()).unwrap();
            assert_eq!(
                records
                    .iter()
                    .filter(|r| r.state == State::Kept
                        && r.new == Some(sealed)
                        && r.parent.is_none())
                    .count(),
                1
            );
            assert_eq!(
                t.v.snapshot(&sealed.to_string(), &Who::app())
                    .unwrap()
                    .as_deref(),
                Some(ARMOR)
            );
            t.v.seal_note("b.md", t.h("b.md"), ARMOR, &Who::app())
                .unwrap();
        }
    }
}

#[test]
fn an_interrupted_large_lock_keeps_the_armor_after_a_late_delete() {
    let t = T::new(&[("a.md", "clear")]);
    let armor = ARMOR.replacen(
        '\n',
        &format!("\n{}\n", "x".repeat(crate::vault::LARGE_FILE as usize)),
        1,
    );
    crate::write::seal::STOP.set(10);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.seal_note("a.md", t.h("a.md"), &armor, &Who::app())
                .unwrap()
        }))
        .is_err()
    );
    assert!(t._dir.path().join("data/purging.json").exists());
    fs::remove_file(t.path("a.md.enc")).unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(!t.path("a.md.enc").exists());
    assert!(!t.v.store.has(&hash(b"clear")));
    assert_eq!(t.h("a.md (recovered 1).enc"), hash(armor.as_bytes()));
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
}

#[test]
fn an_interrupted_armor_write_never_publishes_a_broken_note() {
    let t = T::new(&[("a.md", "original")]);
    SHORT_WRITE.set(true);
    let lock = || t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app());
    assert!(matches!(lock(), Err(Error::Io(_))));
    assert!(!t.path("a.md.enc").exists());
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    lock().unwrap();
    assert_eq!(t.text("a.md.enc"), ARMOR);
}

#[test]
fn an_interrupted_temp_write_removes_only_its_own_file() {
    let t = T::new(&[]);
    let tmp = t.path(".rnote-tmp-1");
    SHORT_WRITE.set(true);
    assert!(crate::fsutil::write_new(&tmp, ARMOR.as_bytes()).is_err());
    assert!(!tmp.exists());
    fs::write(&tmp, "outside").unwrap();
    assert!(crate::fsutil::write_new(&tmp, ARMOR.as_bytes()).is_err());
    assert_eq!(fs::read_to_string(tmp).unwrap(), "outside");
}

#[test]
fn an_interrupted_change_follows_its_folder_on_restart() {
    for op in ["write", "delete", "fallback"] {
        let t = T::new(&[("old/a.md", "old")]);
        NO_EXCHANGE.set(op == "fallback");
        AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if op == "delete" {
                t.v.delete("old/a.md", None, &Who::app()).map(drop)
            } else {
                t.v.write("old/a.md", t.h("old/a.md"), b"new", &Who::app())
                    .map(drop)
            }
        }));
        assert!(crash.is_err());
        fs::rename(t.path("old"), t.path("new")).unwrap();
        t.put("old/a.md", "outside");
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(
            fs::read_dir(t.path("new")).unwrap().count(),
            usize::from(op != "delete")
        );
        let t = t.reopen();
        assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
        assert_eq!(t.text("old/a.md"), "outside");
        if op != "delete" {
            assert_eq!(
                t.text("new/a.md"),
                if op == "write" { "new" } else { "old" }
            );
        } else {
            assert_eq!(fs::read_dir(t.path("new")).unwrap().count(), 0);
        }
    }
}

#[test]
fn an_interrupted_delete_does_not_restore_a_note_beside_a_new_one() {
    let t = T::new(&[("a.md", "before")]);
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.delete(
            "a.md",
            None,
            &Who::app()
        )))
        .is_err()
    );
    t.put("a.md", "outside");
    let t = t.reopen();
    let id = t.v.history.pending().unwrap()[0].id;
    let report = t.v.recover().unwrap();
    assert!(report.done.is_empty());
    assert_eq!(report.kept, [id]);
    assert_eq!(
        fs::read(t._dir.path().join("data/test-trash/a.md")).unwrap(),
        b"before"
    );
    assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
    assert_eq!(t.text("a.md"), "outside");
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    assert_eq!(t.v.store.get(&hash(b"before")).unwrap(), b"before");
}

#[test]
fn recovery_skips_links_when_the_old_name_returns_or_the_new_file_is_gone() {
    for restore_old in [false, true] {
        let t = T::new(&[("a.md", "target"), ("ref.md", "[[a]]")]);
        ERROR_AT_STEP.set(true);
        STOP_AT.set(8);
        let result = t.v.rename("a.md", "b.md", &Who::app());
        ERROR_AT_STEP.set(false);
        assert!(matches!(result, Err(Error::Io(_))));
        assert_eq!(t.text("b.md"), "target");
        if restore_old {
            t.put("a.md", "another note");
        } else {
            fs::remove_file(t.path("b.md")).unwrap();
        }
        let t = t.reopen();
        assert!(t.v.recover().unwrap().relinked.is_empty());
        assert_eq!(t.text("ref.md"), "[[a]]");
        assert!(t.v.history.journal_running().unwrap().is_empty());
    }
}

#[test]
fn a_pdf_rename_updates_links_when_the_highlights_change_or_disappear() {
    let old = ".p.pdf.highlights.json";
    for removed in [false, true] {
        let t = T::new(&[("p.pdf", "%PDF"), (old, "marks"), ("Ref.md", "[[p.pdf]]")]);
        AFTER_STAGE.set(Some(if removed {
            |path| fs::remove_file(path.with_file_name(".p.pdf.highlights.json")).unwrap()
        } else {
            |path| fs::write(path.with_file_name(".p.pdf.highlights.json"), "changed").unwrap()
        }));
        let moved = t.v.rename("p.pdf", "q.pdf", &Who::app()).unwrap();
        assert_eq!(moved.updated, ["Ref.md"]);
        assert_eq!(t.text("Ref.md"), "[[q.pdf]]");
        assert!(!t.path(".q.pdf.highlights.json").exists());
        if removed {
            assert!(!t.path(old).exists());
        } else {
            assert_eq!(t.text(old), "changed");
        }
        assert!(t.v.history.journal_running().unwrap().is_empty());
    }
}

#[test]
fn recovery_retries_highlights_only_after_a_temporary_error() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let old = ".p.pdf.highlights.json";
    let new = ".q.pdf.highlights.json";
    for fault in ["folder", "symlink", "socket", "unreadable"] {
        let t = T::new(&[("p.pdf", "%PDF"), (old, "marks"), ("Ref.md", "[[p.pdf]]")]);
        ERROR_AT_STEP.set(true);
        STOP_AT.set(8);
        let result = t.v.rename("p.pdf", "q.pdf", &Who::app());
        ERROR_AT_STEP.set(false);
        assert!(matches!(result, Err(Error::Io(_))));
        let t = t.reopen();
        let path = t.path(old);
        if fault == "unreadable" {
            fs::set_permissions(&path, PermissionsExt::from_mode(0o000)).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
            match fault {
                "folder" => fs::create_dir(&path).unwrap(),
                "symlink" => symlink(t.path("q.pdf"), &path).unwrap(),
                _ => drop(std::os::unix::net::UnixListener::bind(&path).unwrap()),
            }
        }
        t.v.recover().unwrap();
        assert_eq!(t.text("Ref.md"), "[[q.pdf]]");
        assert!(!t.path(new).exists());
        assert!(path.exists());
        if fault == "unreadable" {
            fs::set_permissions(&path, PermissionsExt::from_mode(0o600)).unwrap();
            assert_eq!(t.v.history.journal_running().unwrap().len(), 1);
            t.v.recover().unwrap();
            assert_eq!(t.text(new), "marks");
        }
        assert!(t.v.history.journal_running().unwrap().is_empty(), "{fault}");
    }
}

#[test]
fn an_interrupted_pdf_rename_moves_only_the_original_highlights_once() {
    let old = ".p.pdf.highlights.json";
    let new = "sub/.q.pdf.highlights.json";
    for change in ["none", "source", "destination", "pdf", "publish", "staged"] {
        let t = T::new(&[("p.pdf", "%PDF"), (old, "marks"), ("Ref.md", "[[p.pdf]]")]);
        ERROR_AT_STEP.set(change == "publish");
        STOP_AT.set(if change == "staged" { 12 } else { 8 });
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.rename("p.pdf", "sub/q.pdf", &Who::app())
        }));
        STOP_AT.set(0);
        ERROR_AT_STEP.set(false);
        if change == "publish" {
            assert!(matches!(crash, Ok(Err(Error::Io(_)))));
        } else {
            assert!(crash.is_err());
        }
        let t = t.reopen();
        let journals = t.v.history.journal_running().unwrap();
        assert_eq!(journals.len(), 1, "{change}");
        let group = journals[0].group;
        let rows = t.v.history.group(group).unwrap();
        assert_eq!(rows[0].state, State::Done);
        assert_eq!(t.text("sub/q.pdf"), "%PDF");
        if change == "staged" {
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[1].state, State::Pending);
            assert_eq!(rows[1].path, old);
            assert_eq!(t.text(rows[1].tmp.as_ref().unwrap()), "marks");
            assert!(!t.path(old).exists() && !t.path(new).exists());
        } else {
            assert_eq!(rows.len(), 1);
            assert_eq!(t.text(old), "marks");
        }
        match change {
            "source" => t.put(old, "changed"),
            "destination" => t.put(new, "other"),
            "pdf" => t.put("sub/q.pdf", "different"),
            _ => {}
        }
        t.v.recover().unwrap();
        if change == "pdf" {
            assert_eq!(t.text("sub/q.pdf"), "different");
        }
        if matches!(change, "none" | "publish" | "pdf" | "staged") {
            assert!(!t.path(old).exists());
            assert_eq!(t.text(new), "marks");
            assert_eq!(t.text("Ref.md"), "[[q.pdf]]");
            assert_eq!(t.v.history.group(group).unwrap().len(), 3);
            t.put(old, "marks");
        } else {
            assert_eq!(
                t.text(old),
                if change == "source" {
                    "changed"
                } else {
                    "marks"
                }
            );
            if change == "destination" {
                assert_eq!(t.text(new), "other");
            } else {
                assert!(!t.path(new).exists());
            }
        }
        let records = t.records();
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(t.records(), records);
        assert!(t.path(old).exists());
    }
}

#[test]
fn an_interrupted_rename_retries_an_unreadable_link_update() {
    let t = T::new(&[("a.md", "before"), ("ref.md", "[[a]]")]);
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.rename(
            "a.md",
            "b.md",
            &Who::app()
        )))
        .is_err()
    );
    fs::rename(t.path("ref.md"), t.path("real")).unwrap();
    std::os::unix::fs::symlink(t.path("real"), t.path("ref.md")).unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert_eq!(t.v.history.journal_running().unwrap().len(), 1);
    fs::rename(t.path("real"), t.path("ref.md")).unwrap();
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().relinked, ["ref.md"]);
    assert_eq!(t.text("ref.md"), "[[b]]");
}

#[test]
fn an_interrupted_temp_cleanup_does_not_block_recovery() {
    let t = T::new(&[]);
    t.put(".rnote-tmp-100", "unused");
    FAIL_SYNC.set(true);
    t.v.recover().unwrap();
    assert!(!t.path(".rnote-tmp-100").exists());
}

#[test]
fn a_same_size_edit_with_the_same_time_survives_a_save_and_a_delete() {
    for delete in [false, true] {
        let t = T::new(&[("a.md", "before")]);
        NO_EXCHANGE.set(true);
        AFTER_CHECK.set(Some(|p| {
            let time = fs::metadata(p).unwrap().modified().unwrap();
            fs::write(p, "edited").unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }));
        let result = if delete {
            t.v.delete("a.md", None, &Who::app()).map(drop)
        } else {
            t.v.write("a.md", t.h("a.md"), b"saved", &Who::app())
                .map(drop)
        };
        assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
        assert_eq!(t.text("a.md"), "edited");
    }
}

#[test]
fn an_interrupted_short_linked_write_returns_a_visible_copy() {
    let t = T::new(&[("a.md", "old")]);
    fs::hard_link(t.path("a.md"), t._dir.path().join("other")).unwrap();
    STOP_AFTER_TRUNCATE.set(true);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.write(
            "a.md",
            t.h("a.md"),
            b"complete",
            &Who::app()
        )))
        .is_err()
    );
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().kept.len(), 1);
    assert_eq!(t.text("a (recovered 1).md"), "complete");
}

#[test]
fn an_interrupted_purge_owns_its_stage_until_it_can_retry() {
    let t = T::new(&[("a.md", "private")]);
    let note = format!("```secret\n{ARMOR}```");
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.seal_part(
            "a.md",
            t.h("a.md"),
            &note,
            &Who::app()
        )))
        .is_err()
    );
    t.put("a.md", "outside");
    FAIL_SYNC.set(true);
    let t = t.reopen();
    assert!(t.v.purge_pending());
    FAIL_SYNC.set(true);
    t.v.recover().unwrap();
    assert_eq!(t.v.history.pending().unwrap().len(), 1);
    assert!(t.v.purge_pending());
    t.v.observe("a.md").unwrap();
    t.v.recover().unwrap();
    assert!(!t.v.purge_pending());
    assert!(!t.v.store.has(&hash(b"private")));
    assert_eq!(t.text("a.md"), "outside");
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
}

#[test]
fn a_lock_settles_a_pending_plain_save_before_purging_its_history() {
    for part in [false, true] {
        let t = T::new(&[("a.md", "first")]);
        AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.write("a.md", t.h("a.md"), b"private", &Who::app())
        }));
        assert!(crash.is_err());
        assert_eq!(t.text("a.md"), "private");
        let base = t.h("a.md");
        if part {
            let note = format!("```secret\n{ARMOR}```");
            t.v.seal_part("a.md", base, &note, &Who::app()).unwrap();
            t.v.retry_purge(true);
            assert_eq!(t.text("a.md"), note);
        } else {
            t.v.seal_note("a.md", base, ARMOR, &Who::app()).unwrap();
            assert_eq!(t.text("a.md.enc"), ARMOR);
        }
        assert!(t.v.history.pending().unwrap().is_empty());
        assert!(!t.v.store.has(&hash(b"first")));
        assert!(!t.v.store.has(&base));
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    }
}

#[test]
fn an_interrupted_link_install_keeps_the_change_pending() {
    for op in ["move", "write", "part"] {
        let t = T::new(&[("a.md", "old")]);
        let note = format!("```secret\n{ARMOR}```");
        NO_EXCHANGE.set(true);
        AFTER_STAGE.set(Some(|_| AFTER_LINK.set(Some(|| FAIL_SYNC.set(true)))));
        let result = match op {
            "move" => t.v.rename("a.md", "b.md", &Who::app()).map(drop),
            "part" => {
                t.v.seal_part("a.md", t.h("a.md"), &note, &Who::app())
                    .map(drop)
            }
            _ => {
                t.v.write("a.md", t.h("a.md"), b"new", &Who::app())
                    .map(drop)
            }
        };
        assert!(matches!(result, Err(Error::Io(_))));
        assert_eq!(t.v.history.pending().unwrap().len(), 1);
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
        assert!(t.v.history.pending().unwrap().is_empty());
        if op == "part" {
            assert!(!t.v.store.has(&hash(b"old")));
            assert_eq!(t.text("a.md"), note);
        }
    }
}

#[test]
fn an_interrupted_move_replay_does_not_restore_a_link_that_landed() {
    let t = T::new(&[("a.md", "old")]);
    NO_EXCHANGE.set(true);
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.rename("a.md", "b.md", &Who::app())
        }))
        .is_err()
    );
    let t = t.reopen();
    AFTER_LINK.set(Some(|| FAIL_SYNC.set(true)));
    assert_eq!(t.v.recover().unwrap().done.len(), 1);
    assert_eq!(t.text("b.md"), "old");
    assert!(!t.path("a.md").exists());
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
}

#[test]
fn an_interrupted_link_followed_by_a_delete_keeps_the_name_free() {
    let t = T::new(&[("a.md", "old")]);
    NO_EXCHANGE.set(true);
    AFTER_STAGE.set(Some(|_| AFTER_LINK.set(Some(|| panic!("simulated crash")))));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.write(
            "a.md",
            t.h("a.md"),
            b"new",
            &Who::app()
        )))
        .is_err()
    );
    assert_eq!(t.text("a.md"), "new");
    fs::remove_file(t.path("a.md")).unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert!(!t.path("a.md").exists());
}

#[test]
fn an_unclaimed_stage_keeps_the_type_of_a_canvas_or_pdf() {
    let t = T::new(&[]);
    t.put(".rnote-mv-80.pdf", "%PDF-1.7");
    t.put(".rnote-mv-82.rboard.ready", "board");
    t.put(".rnote-mv-81.canvas", r#"{"nodes":[],"edges":[]}"#);
    t.v.recover().unwrap();
    assert_eq!(t.text("Recovered.pdf"), "%PDF-1.7");
    assert_eq!(t.text("Recovered.rboard"), "board");
    assert_eq!(t.text("Recovered.canvas"), r#"{"nodes":[],"edges":[]}"#);
}

#[test]
fn every_change_recovers_at_each_step_with_or_without_an_outside_edit() {
    std::thread::scope(|scope| {
        for (fallback, no_links) in [(false, false), (true, true), (true, false)] {
            scope.spawn(move || {
                NO_EXCHANGE.set(fallback);
                NO_LINKS.set(no_links);
                for op in ["write", "delete", "move", "seal", "linked", "part"] {
                    let mut steps = None;
                    for change in ["none", "create", "edit", "delete", "folder", "error"] {
                        for stop in 1.. {
                            let case = format!("{op}, step {stop}, {change}, fallback {fallback}, no links {no_links}");
                            if !recover_step(op, change, stop, &case) {
                                assert!(stop > 4, "{case}");
                                assert_eq!(stop, *steps.get_or_insert(stop), "{case}");
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
}

fn recover_step(op: &str, change: &str, stop: usize, case: &str) -> bool {
    let note = format!("before\n```secret\n{ARMOR}```\nafter");
    let t = T::new(&[("sub/a.md", "original")]);
    let base = t.h("sub/a.md");
    let app = Who::app();
    if op == "linked" {
        fs::hard_link(t.path("sub/a.md"), t._dir.path().join("link")).unwrap();
    }
    ERROR_AT_STEP.set(change == "error");
    STOP_AT.set(stop);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match op {
        "write" | "linked" => t.v.write("sub/a.md", base, b"saved", &app).map(drop),
        "delete" => t.v.delete("sub/a.md", Some(base), &app).map(drop),
        "move" => t.v.rename("sub/a.md", "sub/b.md", &app).map(drop),
        "seal" => t.v.seal_note("sub/a.md", base, ARMOR, &app).map(drop),
        "part" => {
            t.v.seal_part("sub/a.md", base, &note, &app)
                .and_then(|saved| {
                    t.v.purge_versions(vec![("sub/a.md".to_owned(), saved)], &app)
                        .map(drop)
                })
        }
        _ => unreachable!(),
    }));
    let hit = STOP_AT.replace(0) == 0;
    ERROR_AT_STEP.set(false);
    match result {
        Ok(done) if !hit => {
            done.unwrap();
            return false;
        }
        Ok(_) if change == "error" => {}
        Ok(done) => panic!("{case}: {done:?}"),
        Err(panic) if panic.downcast_ref::<&str>() == Some(&"simulated step") => {}
        Err(panic) => std::panic::resume_unwind(panic),
    }
    let target = if t.path("sub/a.md.enc").exists() {
        "sub/a.md.enc"
    } else if t.path("sub/b.md").exists() {
        "sub/b.md"
    } else {
        "sub/a.md"
    };
    let sealed = (op == "part" && t.path("sub/a.md").exists() && t.text("sub/a.md") == note)
        || t._dir.path().join("data/purging.json").exists()
        || (matches!(op, "seal" | "part") && !t.v.store.has(&base));
    let deleted = change == "delete" && t.path(target).exists();
    match change {
        "create" => sync_note(&t.path(target)),
        "edit" => t.put(target, "synced"),
        "delete" if deleted => fs::remove_file(t.path(target)).unwrap(),
        "folder" => fs::rename(t.path("sub"), t.path("moved")).unwrap(),
        _ => {}
    }
    let t = t.reopen();
    t.v.recover().unwrap();
    let dir = if change == "folder" { "moved" } else { "sub" };
    let names: Vec<_> = crate::vault::walk(&t.v.root).collect();
    assert_eq!(
        names.len(),
        fs::read_dir(t.path(dir)).unwrap().count(),
        "{case}"
    );
    let visible = |text: &str| names.iter().any(|e| t.text(&e.path) == text);
    let records = t.v.history(None, 100, &app).unwrap();
    let readable = |text: &str| {
        let h = hash(text.as_bytes());
        visible(text)
            || (records
                .iter()
                .any(|r| r.parent == Some(h) || r.new == Some(h))
                && t.v.snapshot(&h.to_string(), &app).unwrap().as_deref() == Some(text))
    };
    if matches!(change, "create" | "edit") {
        assert_eq!(t.text(target), "synced", "{case}");
        if op == "move" && target == "sub/b.md" {
            assert_ne!(
                fs::read(t.path("sub/a.md")).ok().as_deref(),
                Some(b"synced".as_slice()),
                "{case}"
            );
        }
    }
    if deleted {
        assert!(!t.path(target).exists(), "{case}");
    }
    let new = match op {
        "seal" => ARMOR,
        "part" => &note,
        "linked" | "write" => "saved",
        _ => "original",
    };
    assert!(
        readable("original") || readable(new),
        "{case}: neither version can be opened"
    );
    if matches!(change, "none" | "folder") {
        if op == "linked" && visible("") {
            assert_eq!(names.len(), 2, "{case}");
            assert!(visible("saved"), "{case}");
        } else if op == "delete" {
            assert!(
                names.is_empty() || (names.len() == 1 && visible("original")),
                "{case}"
            );
        } else {
            assert_eq!(names.len(), 1, "{case}");
            assert!(visible("original") || visible(new), "{case}");
        }
    }
    if sealed || (matches!(op, "part" | "seal") && visible(new) && !visible("original")) {
        assert!(!visible("original") && !t.v.store.has(&base), "{case}");
        assert!(
            records
                .iter()
                .all(|r| r.parent != Some(base) && r.new != Some(base)),
            "{case}"
        );
        assert!(readable(new), "{case}");
        if op == "part" && !deleted {
            assert_eq!(names.len(), 1, "{case}");
        }
    }
    assert!(!t.v.purge_pending(), "{case}");
    assert!(!t._dir.path().join("data/sealing.json").exists(), "{case}");
    assert!(!t._dir.path().join("data/purging.json").exists(), "{case}");
    assert!(t.v.history.pending().unwrap().is_empty(), "{case}");
    assert!(t.v.history.journal_running().unwrap().is_empty(), "{case}");
    let t = t.reopen();
    assert_eq!(
        t.v.recover().unwrap(),
        crate::recover::Recovered::default(),
        "{case}"
    );
    assert_eq!(crate::vault::walk(&t.v.root).count(), names.len(), "{case}");
    assert_eq!(t.v.history(None, 100, &app).unwrap(), records, "{case}");
    true
}

#[test]
fn a_disk_without_rename_flags_supports_all_note_changes() {
    NO_EXCHANGE.set(true);
    for no_links in [false, true] {
        NO_LINKS.set(no_links);
        let t = T::new(&[]);
        let app = Who::app();
        t.v.create("a.md", b"old", &app).unwrap();
        t.v.write("a.md", t.h("a.md"), b"new", &app).unwrap();
        t.v.rename("a.md", "sub/b.md", &app).unwrap();
        assert_eq!(t.text("sub/b.md"), "new");
        t.v.delete("sub/b.md", None, &app).unwrap();
        assert!(!t.path("sub/b.md").exists());
        t.put("b.md", "outside");
        t.put("c.md", "other");
        let error = crate::fsutil::rename_noreplace(&t.path("b.md"), &t.path("c.md")).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(t.text("c.md"), "other");
        t.v.seal_note("b.md", t.h("b.md"), ARMOR, &app).unwrap();
        assert_eq!(t.text("b.md.enc"), ARMOR);
        assert!(!t.path("b.md").exists());
    }
}

#[test]
fn a_sync_error_after_staging_returns_the_note_before_the_call_ends() {
    for kind in [Kind::Delete, Kind::Move, Kind::Write] {
        for fallback in [false, true] {
            let t = T::new(&[("a.md", "old")]);
            let app = Who::app();
            NO_EXCHANGE.set(fallback);
            AFTER_CHECK.set(Some(|p| {
                sync_note(p);
                FAIL_SYNC.set(true);
            }));
            let result = match kind {
                Kind::Write => t.v.write("a.md", t.h("a.md"), b"local", &app).map(drop),
                Kind::Delete => t.v.delete("a.md", None, &app).map(drop),
                Kind::Move => t.v.rename("a.md", "b.md", &app).map(drop),
                Kind::Create => unreachable!(),
            };
            assert!(matches!(result, Err(Error::Io(_))), "{result:?}");
            assert_eq!(t.text("a.md"), "synced");
            assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
            assert!(t.v.history.pending().unwrap().is_empty());
            assert!(t.v.history.journal_running().unwrap().is_empty());
        }
    }
}

#[test]
fn a_case_change_during_the_second_read_stops_the_save_before_exchange() {
    let t = T::new(&[("a.md", "old")]);
    RENAME_OPEN.set(true);
    AFTER_CHECK.set(Some(|_| panic!("a wrong spelling reached the exchange")));
    let result = t.v.write("a.md", t.h("a.md"), b"new", &Who::app());
    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    assert_eq!(t.text("A.md"), "old");
    assert!(!t.v.exists_exact("a.md").unwrap());
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    assert!(t.v.history.pending().unwrap().is_empty());
}

#[test]
fn a_move_hashes_while_the_original_is_visible_and_rechecks_a_replacement() {
    for replace in [false, true] {
        let t = T::new(&[("a.md", "old")]);
        if replace {
            AFTER_CHECK.set(Some(sync_note));
        }
        STAGE_HASHES.set(0);
        let result = t.v.rename("a.md", "b.md", &Who::app());
        assert_eq!(STAGE_HASHES.get(), usize::from(replace));
        if replace {
            assert!(matches!(result, Err(Error::Conflict(_))));
            assert_eq!(t.text("a.md"), "synced");
        } else {
            result.unwrap();
            assert_eq!(t.text("b.md"), "old");
        }
    }
}

#[test]
fn a_save_without_exchange_keeps_the_note_through_a_crash_or_sync() {
    let path = "a.md";
    for during in ["save", "replace", "create", "crash"] {
        let t = T::new(&[(path, "old")]);
        NO_EXCHANGE.set(true);
        match during {
            "replace" => AFTER_CHECK.set(Some(sync_note)),
            "create" => AFTER_STAGE.set(Some(sync_note)),
            "crash" => AFTER_STAGE.set(Some(|_| panic!("simulated crash"))),
            _ => {}
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.write(path, t.h(path), b"local", &Who::app())
        }));
        let t = t.reopen();
        t.v.recover().unwrap();
        match during {
            "save" => {
                result.unwrap().unwrap();
                assert_eq!(t.text(path), "local");
            }
            "crash" => {
                assert!(result.is_err());
                assert_eq!(t.text(path), "old");
            }
            _ => {
                assert!(matches!(result.unwrap(), Err(Error::Conflict(_))));
                assert_eq!(t.text(path), "synced");
            }
        }
        assert!(crate::vault::temp_files(&t.v.root).is_empty());
        assert!(t.v.history.pending().unwrap().is_empty());
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1, "{during}");
    }
}

#[test]
fn a_part_in_a_renamed_folder_never_exposes_its_old_clear_text() {
    let t = T::new(&[("old/a.md", "private")]);
    let base = t.h("old/a.md");
    let note = format!("```secret\n{ARMOR}```");
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.v.seal_part("old/a.md", base, &note, &Who::app())
    }));
    assert!(crash.is_err());
    fs::rename(t.path("old"), t.path("new")).unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert_eq!(t.text("new/a.md"), note);
    assert_eq!(fs::read_dir(t.path("new")).unwrap().count(), 1);
    assert!(!t.v.store.has(&base));
}

#[test]
fn a_part_purge_retry_keeps_one_record_after_its_folder_moves() {
    let t = T::new(&[("old/a.md", "private")]);
    let note = format!("```secret\n{ARMOR}```");
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.v.seal_part("old/a.md", t.h("old/a.md"), &note, &Who::app())
    }));
    assert!(crash.is_err());
    fs::rename(t.path("old"), t.path("new")).unwrap();
    t.put("new/a.md", "outside");
    STOP_AT.set(3);
    ERROR_AT_STEP.set(true);
    let t = t.reopen();
    ERROR_AT_STEP.set(false);
    assert!(t.v.purge_pending());
    assert!(t.records().iter().any(|r| r.state == State::Kept));
    fs::rename(t.path("new"), t.path("again")).unwrap();
    let db = stuck_purge(&t);
    let t = t.reopen();
    assert!(t.v.purge_pending());
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    let records = t.v.history(None, 100, &Who::app()).unwrap();
    let kept: Vec<_> = records.iter().filter(|r| r.state == State::Kept).collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].path, "new/a.md");
    assert_eq!(kept[0].new, Some(hash(note.as_bytes())));
    assert!(!t.v.store.has(&hash(b"private")));
    assert_eq!(t.text("again/a.md"), "outside");
}

#[test]
fn a_note_with_a_long_name_blocks_no_lock() {
    let long = format!("{}.md", "a".repeat(252));
    let t = T::new(&[(&long, "long"), ("a.md", "private")]);
    let lock = |path: &str| t.v.seal_note(path, t.h(path), ARMOR, &Who::app());
    assert!(matches!(lock(&long), Err(Error::Bad(why)) if why.contains("too long")));
    assert_eq!(t.text(&long), "long");
    assert_eq!(t.v.recovery_hash(&format!("{long}.enc")).unwrap(), None);
    lock("a.md").unwrap();

    let deep = format!("sub/{long}");
    t.put(&deep, "new");
    let staged = t.path("staged");
    for n in 1..3 {
        fs::write(&staged, "old").unwrap();
        let to = t.v.restore_staged(&staged, &deep).unwrap();
        assert!(to.ends_with(&format!("a (recovered {n}).md")), "{to}");
        assert_eq!(t.text(&to), "old");
    }
    assert_eq!(t.text(&deep), "new");
}

#[test]
fn pending_names_too_long_for_the_disk_do_not_block_recovery() {
    let t = T::new(&[]);
    let ids = [256, 1024].map(|n| {
        t.pending(
            Kind::Create,
            &"a".repeat(n),
            None,
            None,
            Some(hash(b"body")),
        )
    });
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().kept, ids);
    assert!(t.v.history.pending().unwrap().is_empty());
    assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
}

#[test]
fn a_move_that_can_never_land_gives_the_note_back() {
    use std::os::unix::fs::PermissionsExt;
    let mut tried = false;
    for stop in 1..12 {
        let t = T::new(&[("a.md", "note"), ("sub/other.md", "other")]);
        STOP_AT.set(stop);
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.rename("a.md", "sub/b.md", &Who::app())
        }));
        STOP_AT.set(0);
        if crash.is_ok() || t.path("a.md").exists() || t.path("sub/b.md").exists() {
            continue;
        }
        tried = true;
        let mode = |mode| fs::set_permissions(t.path("sub"), PermissionsExt::from_mode(mode));
        mode(0o555).unwrap();
        let recovered = t.v.recover();
        mode(0o755).unwrap();
        recovered.unwrap();
        assert_eq!(t.text("a.md"), "note");
    }
    assert!(tried);
}

#[test]
fn an_edit_with_a_sealed_parent_needs_no_recovered_copy() {
    let t = T::new(&[("a.md", "private")]);
    let note = format!("{}\n```secret\n{ARMOR}```", "x".repeat(1024 * 1024));
    let sealed =
        t.v.seal_part("a.md", t.h("a.md"), &note, &Who::app())
            .unwrap();
    t.v.write("a.md", sealed, b"edited", &Who::app()).unwrap();
    let t = t.reopen();
    t.v.recover().unwrap();
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    assert_eq!(t.text("a.md"), "edited");
    let records = t.v.history(Some("a.md"), 100, &Who::app()).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].parent, Some(sealed));
    assert_eq!(records[0].state, State::Done);
    assert!(!t.v.store.has(&hash(b"private")));
}

#[test]
fn a_landed_part_purges_the_clear_text_even_after_an_edit_or_delete() {
    let old = "secretquokka2341";
    let note = format!("before\n```secret\n{ARMOR}```\nafter");
    for delete in [false, true] {
        let t = T::new(&[("a.md", old)]);
        let base = t.h("a.md");
        AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.seal_part("a.md", base, &note, &Who::app())
        }));
        assert!(crash.is_err());
        assert_eq!(t.text("a.md"), note);
        if delete {
            fs::remove_file(t.path("a.md")).unwrap();
        } else {
            t.put("a.md", "outside");
        }
        let t = t.reopen();
        t.v.recover().unwrap();
        assert!(!t.v.store.has(&base));
        assert_eq!(
            t.v.store.get(&hash(note.as_bytes())).unwrap(),
            note.as_bytes()
        );
        assert_data_omits(&t, old);
        assert_eq!(
            fs::read_dir(&t.v.root).unwrap().count(),
            usize::from(!delete)
        );
        if !delete {
            assert_eq!(t.text("a.md"), "outside");
        }
        assert!(!t.v.purge_pending());
        assert!(t.v.history.pending().unwrap().is_empty());
    }
}

#[test]
fn a_crash_during_a_secret_part_save_settles_the_exchange_before_purge() {
    for sync in [true, false] {
        let t = T::new(&[("a.md", "plain")]);
        if sync {
            AFTER_CHECK.set(Some(sync_note));
        }
        AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
        let note = format!("```secret\n{ARMOR}```");
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.seal_part("a.md", t.h("a.md"), &note, &Who::app())
        }));
        assert!(crash.is_err());
        let t = t.reopen();
        t.v.recover().unwrap();
        assert_eq!(t.text("a.md"), if sync { "synced" } else { &note });
        assert_eq!(t.v.store.has(&hash(b"plain")), sync);
        assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    }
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
fn a_full_disk_during_a_linked_write_returns_the_complete_copy_at_once() {
    let t = T::new(&[("a.md", "before")]);
    fs::hard_link(t.path("a.md"), t._dir.path().join("other")).unwrap();
    FAIL_AFTER_TRUNCATE.set(true);
    let result = t.v.write("a.md", t.h("a.md"), b"complete", &Who::app());
    assert!(matches!(result, Err(Error::Io(e)) if e.raw_os_error() == Some(libc::ENOSPC)));
    assert_eq!(t.text("a (recovered 1).md"), "complete");
    assert_eq!(t.text("a.md"), "");
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 2);
    assert!(t.v.history.pending().unwrap().is_empty());
}

#[test]
fn a_crash_during_a_large_linked_write_keeps_the_complete_note() {
    let len = crate::vault::LARGE_FILE as usize + 1;
    let old = "o".repeat(len);
    let new = vec![b'n'; len];
    for (path, copy, sync) in [
        ("sub/a.md", "sub/a (recovered 1).md", false),
        ("a.md.enc", "a.md (recovered 1).enc", true),
    ] {
        let t = T::new(&[(path, &old)]);
        let link = t._dir.path().join("link");
        fs::hard_link(t.path(path), &link).unwrap();
        STOP_AFTER_TRUNCATE.set(true);
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.write(path, t.h(path), &new, &Who::app())
        }));
        assert!(crash.is_err());
        assert_eq!(fs::metadata(&link).unwrap().len(), 0);
        if sync {
            t.put(path, "outside");
        }
        let t = t.reopen();
        assert_eq!(t.v.recover().unwrap().kept.len(), 1);
        assert_eq!(t.h(copy), hash(&new));
        if sync {
            assert_eq!(t.text(path), "outside");
        }
        assert!(t.v.recover().unwrap().kept.is_empty());
        assert_eq!(t.h(copy), hash(&new));
        assert!(crate::vault::temp_files(&t.v.root).is_empty());
        t.v.write(path, t.h(path), &new, &Who::app()).unwrap();
        assert_eq!(hash(&fs::read(link).unwrap()), hash(&new));
        assert!(!t.v.store.has(&hash(&new)));
        assert_eq!(
            fs::read_dir(t.path(path).parent().unwrap())
                .unwrap()
                .count(),
            2
        );
    }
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

const FAMILY: &[(&str, &str)] = &[
    ("Plans.md", "[[Plans/Method]] and [[Results]]"),
    ("Plans/Method.md", "up to [[Plans]]"),
    ("Plans/deep/Results.md", "[[Plans/Method|m]]"),
    ("Plans/p.pdf", "%PDF"),
    ("Plans/.p.pdf.highlights.json", "marks"),
    ("Plans2/x.md", "x"),
    ("ref.md", "[[Plans/deep/Results]] [[Method]] [[Plans]]"),
];

#[test]
fn a_note_takes_its_folder_along_and_one_undo_brings_all_back() {
    let t = T::new(FAMILY);
    let who = Who::app();
    let done =
        t.v.rename_with_folder("Plans.md", "Work/Ideas.md", "Plans", &who)
            .unwrap();
    assert_eq!(done.moved.len(), 4);
    assert!(!t.path("Plans").exists() && !t.path("Plans.md").exists());
    assert_eq!(
        t.text("Work/Ideas.md"),
        "[[Work/Ideas/Method]] and [[Results]]"
    );
    assert_eq!(t.text("Work/Ideas/Method.md"), "up to [[Ideas]]");
    assert_eq!(
        t.text("Work/Ideas/deep/Results.md"),
        "[[Work/Ideas/Method|m]]"
    );
    assert_eq!(t.text("Work/Ideas/.p.pdf.highlights.json"), "marks");
    assert_eq!(t.text("Plans2/x.md"), "x");
    assert_eq!(
        t.text("ref.md"),
        "[[Work/Ideas/deep/Results]] [[Method]] [[Ideas]]"
    );
    t.v.rollback(done.record, &who).unwrap();
    for (path, text) in FAMILY {
        assert_eq!(t.text(path), *text, "{path}");
    }
    assert!(t.v.index.list("Work").unwrap().is_empty());
    assert!(!t.path("Work/Ideas").exists());
}

#[test]
fn a_link_to_a_file_that_stays_still_means_it_after_a_folder_moves() {
    let t = T::new(&[
        ("Notes/Method.md", "n"),
        ("Plans.md", "p"),
        ("Plans/Method.md", "m"),
        ("ref.md", "[[Method]] and [[method|two]]"),
    ]);
    let who = Who::app();
    let target = |t: &T| t.v.index.outlinks("ref.md").unwrap()[0].resolved.clone();
    assert_eq!(target(&t).as_deref(), Some("Notes/Method.md"));
    t.v.rename_with_folder("Plans.md", "Ideas.md", "Plans", &who)
        .unwrap();
    assert_eq!(
        t.text("ref.md"),
        "[[Notes/Method]] and [[Notes/Method|two]]"
    );
    assert_eq!(target(&t).as_deref(), Some("Notes/Method.md"));
}

#[test]
fn a_disk_error_while_a_folder_moves_leaves_no_half() {
    let (mut back, mut done) = (0, 0);
    for step in (4..64).step_by(4) {
        let t = T::new(FAMILY);
        STOP_AT.set(step);
        ERROR_AT_STEP.set(true);
        let result =
            t.v.rename_with_folder("Plans.md", "Ideas.md", "Plans", &Who::app());
        STOP_AT.set(0);
        ERROR_AT_STEP.set(false);
        // The next start ends what the error left open.
        let t = t.reopen();
        t.v.recover().unwrap();
        let moved = t.path("Ideas.md").exists();
        back += usize::from(result.is_err() && !moved);
        done += usize::from(moved);
        assert_eq!(t.path("Plans").exists(), !moved, "{step}");
        assert_eq!(t.path("Ideas").exists(), moved, "{step}");
        for name in ["Method.md", "deep/Results.md", "p.pdf"] {
            let folder = if moved { "Ideas" } else { "Plans" };
            assert!(
                t.path(&format!("{folder}/{name}")).exists(),
                "{name} {step}"
            );
        }
        let link = if moved { "[[Ideas]]" } else { "[[Plans]]" };
        assert!(t.text("ref.md").ends_with(link), "{step}");
    }
    assert!(back > 2 && done > 2, "{back} {done}");
}

#[test]
fn a_folder_that_went_back_only_in_part_is_finished_at_start() {
    let t = T::new(FAMILY);
    let who = Who::app();
    let group = t.v.history.new_group().unwrap();
    let files = ["Method.md", "deep/Results.md", "p.pdf"];
    let paths = files.map(|name| (format!("Plans/{name}"), format!("Ideas/{name}")));
    let also = paths.iter().map(|(from, to)| JournalMove {
        from: from.clone(),
        to: to.clone(),
        hash: None,
    });
    let journal = Journal {
        group,
        old: "Plans.md".into(),
        new: "Ideas.md".into(),
        also: also.collect(),
        notes: vec![],
        state: JournalState::Running,
    };
    t.v.history.journal_begin(&journal).unwrap();
    let go = |from: &str, to: &str| t.v.do_move(from, to, None, Some(group), &who).unwrap();
    go("Plans.md", "Ideas.md");
    go(&paths[0].0, &paths[0].1);
    go(&paths[1].0, &paths[1].1);
    go(&paths[1].1, &paths[1].0);
    let t = t.reopen();
    t.v.recover().unwrap();
    for (from, to) in &paths {
        assert!(!t.path(from).exists() && t.path(to).exists(), "{to}");
    }
}

#[test]
fn a_large_file_in_the_folder_does_not_stop_the_undo_of_the_rest() {
    let t = T::new(FAMILY);
    let file = fs::File::create(t.path("Plans/big.pdf")).unwrap();
    file.set_len(crate::vault::LARGE_FILE + 1).unwrap();
    t.v.observe("Plans/big.pdf").unwrap();
    let who = Who::app();
    let with = [
        "Plans/big.pdf",
        "Plans/Method.md",
        "Plans.md",
        "Plans/Method.md",
    ];
    let with = with.map(str::to_string);
    let done = t.v.delete_with("Plans.md", None, &with, &who).unwrap();
    assert_eq!(done.files, ["Plans/Method.md", "Plans/big.pdf", "Plans.md"]);
    t.v.rollback(done.record, &who).unwrap();
    assert_eq!(t.text("Plans/Method.md"), "up to [[Plans]]");
    assert!(t.path("Plans.md").exists() && !t.path("Plans/big.pdf").exists());
}

#[test]
fn a_note_and_its_folder_stay_when_one_file_cannot_move() {
    let who = Who::app();
    let refused = |t: &T, to: &str| {
        let records = t.records();
        let done = t.v.rename_with_folder("Plans.md", to, "Plans", &who);
        assert!(done.is_err(), "{to}");
        assert_eq!(t.records(), records, "{to}");
        assert_eq!(t.text("Plans/Method.md"), "up to [[Plans]]");
    };
    let t = T::new(FAMILY);
    refused(&t, "Plans/Plans.md");
    refused(&t, "Plans/a/b.md");
    t.put("Ideas/method.md", "taken");
    t.v.observe("Ideas/method.md").unwrap();
    refused(&t, "Ideas.md");
    for folder in ["", "/", "Plans/", "Plans2", "Plans/deep"] {
        let done =
            t.v.rename_with_folder("Plans.md", "Ideas2.md", folder, &who);
        assert!(matches!(done, Err(Error::Bad(_))), "{folder}");
    }
    let done =
        t.v.rename_with_folder("Plans.md", "Ideas2.md", "Plans", &agent());
    assert!(matches!(done, Err(Error::Denied(_))));
    // The folder keeps its name when only the case of the note changes.
    let done =
        t.v.rename_with_folder("Plans.md", "plans.md", "Plans", &who)
            .unwrap();
    assert!(done.moved.is_empty());
    assert_eq!(t.text("Plans/Method.md"), "up to [[plans]]");
}

#[test]
fn a_crash_while_a_folder_moves_is_finished_at_start() {
    let mut crashed = 0;
    for step in (5..60).step_by(5) {
        let t = T::new(FAMILY);
        STOP_AT.set(step);
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.rename_with_folder("Plans.md", "Ideas.md", "Plans", &Who::app())
        }));
        STOP_AT.set(0);
        crashed += usize::from(crash.is_err());
        let t = t.reopen();
        t.v.recover().unwrap();
        assert!(t.v.history.journal_running().unwrap().is_empty());
        let moved = t.path("Ideas.md").exists();
        assert!(moved || crash.is_err());
        for (from, to) in [
            ("Plans.md", "Ideas.md"),
            ("Plans/Method.md", "Ideas/Method.md"),
            ("Plans/deep/Results.md", "Ideas/deep/Results.md"),
            ("Plans/p.pdf", "Ideas/p.pdf"),
            (
                "Plans/.p.pdf.highlights.json",
                "Ideas/.p.pdf.highlights.json",
            ),
        ] {
            assert_eq!(t.path(from).exists(), !moved, "{from} at {step}");
            assert_eq!(t.path(to).exists(), moved, "{to} at {step}");
        }
        let link = if moved { "[[Ideas]]" } else { "[[Plans]]" };
        assert!(t.text("ref.md").ends_with(link), "{step}");
    }
    assert!(crashed > 5, "{crashed}");
}

#[test]
fn a_note_goes_to_trash_with_its_folder_as_one() {
    let t = T::new(FAMILY);
    let who = Who::app();
    let with: Vec<String> = ["Method.md", "deep/Results.md", "p.pdf", "gone.md"]
        .iter()
        .map(|name| format!("Plans/{name}"))
        .collect();
    let old = Some(hash(b"old"));
    let records = t.records();
    assert!(t.v.delete_with("Plans.md", old, &with, &who).is_err());
    assert!(t.v.delete_with("Plans.md", None, &with, &agent()).is_err());
    assert_eq!(t.records(), records);
    let base = Some(t.h("Plans.md"));
    let done = t.v.delete_with("Plans.md", base, &with, &who).unwrap();
    assert!(!t.path("Plans").exists() && !t.path("Plans.md").exists());
    assert_eq!(t.text("Plans2/x.md"), "x");
    t.v.rollback(done.record, &who).unwrap();
    for (path, text) in FAMILY {
        assert_eq!(t.text(path), *text, "{path}");
    }
}

#[test]
fn a_case_only_rename_cannot_change_the_spelling_of_the_folder() {
    let t = T::new(&[("Folder/a.md", "target"), ("ref.md", "[[a]]")]);
    allow_all(&t);
    let before = t.records();
    for who in [Who::app(), agent()] {
        let result = t.v.rename("Folder/a.md", "folder/a.md", &who);
        assert!(
            matches!(result, Err(Error::Bad(ref why)) if why.contains("folder")),
            "{result:?}"
        );
        assert_eq!(t.text("Folder/a.md"), "target");
        assert!(t.v.index.file("folder/a.md").unwrap().is_none());
        assert!(t.v.index.file("Folder/a.md").unwrap().is_some());
        assert_eq!(t.records(), before);
        assert!(t.v.history.journal_running().unwrap().is_empty());
    }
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
    t.v.rollback(mv.id, &Who::app()).unwrap();
    assert!(t.v.exists_exact("note.md").unwrap());
    assert_eq!(t.text("a.md"), "[[note]]\n");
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
fn recovery_finds_a_move_in_a_renamed_folder() {
    let t = T::new(&[("old/a.md", "only copy")]);
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.rename("old/a.md", "b.md", &Who::app())
        }))
        .is_err()
    );
    fs::rename(t.path("old"), t.path("new")).unwrap();
    t.put("old/a.md", "outside");
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().aborted.len(), 1);
    assert_eq!(t.text("new/a.md"), "only copy");
    assert_eq!(t.text("old/a.md"), "outside");
    assert_eq!(
        t.v.index.file("new/a.md").unwrap().unwrap().hash,
        hash(b"only copy")
    );
    assert!(t.v.history.journal_running().unwrap().is_empty());
}

#[test]
fn recovery_makes_an_unclaimed_stage_visible() {
    let t = T::new(&[("sub/Recovered.md", "outside")]);
    t.put("sub/.rnote-mv-888", "orphan");
    let t = t.reopen();
    t.v.recover().unwrap();
    assert_eq!(t.text("sub/Recovered.md"), "outside");
    assert_eq!(t.text("sub/Recovered (recovered 1).md"), "orphan");
    assert_eq!(
        t.reopen().v.recover().unwrap(),
        crate::recover::Recovered::default()
    );
}

#[test]
fn recovery_restores_a_move_when_the_destination_folder_disappears() {
    let t = T::new(&[("a.md", "only copy")]);
    AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.rename("a.md", "gone/b.md", &Who::app())
        }))
        .is_err()
    );
    fs::remove_dir(t.path("gone")).unwrap();
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().aborted.len(), 1);
    assert_eq!(t.text("a.md"), "only copy");
    assert!(t.v.history.journal_running().unwrap().is_empty());
    assert_eq!(
        t.reopen().v.recover().unwrap(),
        crate::recover::Recovered::default()
    );
}

#[test]
fn a_link_at_a_deleted_name_survives_recovery_of_the_staged_file() {
    let t = T::new(&[("a.md", "old")]);
    let id = t.pending(Kind::Delete, "a.md", None, Some(t.h("a.md")), None);
    let stage = format!(".rnote-mv-{id}");
    t.v.history.set_tmp(id, &stage).unwrap();
    fs::rename(t.path("a.md"), t.path(&stage)).unwrap();
    std::os::unix::fs::symlink("a.md", t.path("a.md")).unwrap();
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().dropped, [id]);
    assert_eq!(t.text("a (recovered 1).md"), "old");
    assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
    assert!(t.path("a.md").is_symlink());
    assert!(!t.path(&stage).exists());
}

#[test]
fn recovery_retries_a_delete_or_rename_after_a_failed_sync() {
    for rename in [false, true] {
        let t = T::new(&[("a.md", "old"), ("ref.md", "[[a]]")]);
        AFTER_STAGE.set(Some(|_| panic!("simulated crash")));
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if rename {
                t.v.rename("a.md", "b.md", &Who::app()).map(drop)
            } else {
                t.v.delete("a.md", None, &Who::app()).map(drop)
            }
        }));
        assert!(crash.is_err());
        let t = t.reopen();
        let id = t.v.history.pending().unwrap()[0].id;
        FAIL_SYNC.set(true);
        t.v.recover().unwrap();
        assert_eq!(t.v.history.get(id).unwrap().unwrap().state, State::Pending);
        assert_eq!(
            t.v.history.journal_running().unwrap().len(),
            usize::from(rename)
        );
        let t = t.reopen();
        assert_eq!(t.v.recover().unwrap().done, [id]);
        assert!(!t.path("a.md").exists());
        assert!(!t.path("Recovered.md").exists());
        if rename {
            assert_eq!(t.text("b.md"), "old");
            assert_eq!(t.text("ref.md"), "[[b]]");
            assert!(t.v.history.journal_running().unwrap().is_empty());
        }
    }
}

#[test]
fn recovery_keeps_the_only_ready_copy_until_the_next_try() {
    let t = T::new(&[("a.md", "old")]);
    let new = "x".repeat(crate::vault::LARGE_FILE as usize + 1);
    NO_EXCHANGE.set(true);
    AFTER_STAGE.set(Some(|_| AFTER_LINK.set(Some(|| panic!("simulated crash")))));
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.v.write("a.md", t.h("a.md"), new.as_bytes(), &Who::app())
    }));
    assert!(crash.is_err());
    fs::remove_file(t.path("a.md")).unwrap();
    let t = t.reopen();
    let id = t.v.history.pending().unwrap()[0].id;
    let ready = format!(".rnote-tmp-{id}.ready");
    assert!(!t.v.store.has(&hash(new.as_bytes())));
    assert!(t.path(&ready).exists());
    STOP_AT.set(1);
    ERROR_AT_STEP.set(true);
    t.v.recover().unwrap();
    ERROR_AT_STEP.set(false);
    assert!(t.path(&ready).exists());
    assert_eq!(t.v.history.get(id).unwrap().unwrap().state, State::Pending);
    let t = t.reopen();
    t.v.recover().unwrap();
    assert_eq!(t.h("a (recovered 1).md"), hash(new.as_bytes()));
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 1);
    assert!(t.v.history.pending().unwrap().is_empty());
}

#[test]
fn recovery_keeps_a_record_when_its_index_update_fails() {
    let t = T::new(&[("a.md", "old")]);
    let stuck = t.pending(Kind::Delete, "a.md", None, Some(t.h("a.md")), None);
    fs::remove_file(t.path("a.md")).unwrap();
    let db = rusqlite::Connection::open(t._dir.path().join("data/index.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stuck BEFORE DELETE ON files BEGIN SELECT RAISE(ABORT,'stuck'); END",
    )
    .unwrap();
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().kept, [stuck]);
    assert_eq!(t.v.history.get(stuck).unwrap().unwrap().state, State::Kept);
}

#[test]
fn recovery_keeps_a_record_that_cannot_finish_and_continues() {
    let t = T::new(&[("other.md", "ok")]);
    let stuck = t.pending(
        Kind::Write,
        "bad/a.md",
        None,
        Some(hash(b"x")),
        Some(hash(b"y")),
    );
    t.v.history.set_tmp(stuck, "bad/.rnote-mv-42").unwrap();
    std::os::unix::fs::symlink(t.path("other.md"), t.path("bad")).unwrap();
    let done = t.pending(Kind::Create, "other.md", None, None, Some(hash(b"ok")));
    let t = t.reopen();
    let rep = t.v.recover().unwrap();
    assert_eq!(rep.kept, [stuck]);
    assert_eq!(rep.done, [done]);
    assert_eq!(t.v.history.get(stuck).unwrap().unwrap().state, State::Kept);
    assert_eq!(t.text("other.md"), "ok");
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
fn an_unreadable_journal_aborts_without_stopping_the_vault() {
    let mut t = T::new(&[("a.md", "note")]);
    let db = rusqlite::Connection::open(t._dir.path().join("data/history.db")).unwrap();
    t.v.store_cap = 1;
    for (group, data) in [(1, "["), (2, "[]"), (3, "null")] {
        db.execute(
            "INSERT INTO journal VALUES (?1, 'a.md', 'b.md', ?2, 'running')",
            rusqlite::params![group, data],
        )
        .unwrap();
        match group {
            1 => {
                t.v.recover().unwrap();
            }
            2 => {
                t.v.prune().unwrap();
            }
            _ => {
                t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
                    .unwrap();
            }
        }
        let state: String = db
            .query_row("SELECT state FROM journal WHERE grp=?1", [group], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(state, "aborted");
    }
    assert!(t.v.history.journal_hashes().unwrap().is_empty());
    assert_eq!(t.text("a.md.enc"), ARMOR);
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
            also: vec![],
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
            also: vec![],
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
fn a_rename_ends_when_a_linking_note_grew_too_large() {
    let t = T::new(&[("old.md", "o"), ("ref.md", "[[old]]")]);
    let group = t.v.history.new_group().unwrap();
    let note = JournalNote {
        path: "ref.md".into(),
        before: t.h("ref.md"),
        after: t.v.snap(b"[[new]]").unwrap(),
    };
    t.v.history
        .journal_begin(&Journal {
            group,
            old: "old.md".into(),
            new: "new.md".into(),
            also: vec![],
            notes: vec![note],
            state: JournalState::Running,
        })
        .unwrap();
    t.v.do_move("old.md", "new.md", None, Some(group), &Who::app())
        .unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(t.path("ref.md"))
        .unwrap()
        .set_len((64 << 20) + 1)
        .unwrap();
    let t = t.reopen();
    assert!(t.v.recover().unwrap().relinked.is_empty());
    assert!(t.v.history.journal_running().unwrap().is_empty());
}

#[test]
fn a_rename_that_waits_for_the_disk_holds_back_no_other() {
    use std::os::unix::fs::PermissionsExt;
    let t = T::new(&[
        ("shut.md", "shut"),
        ("old.md", "old"),
        ("ref.md", "[[old]]"),
    ]);
    let begin = |old: &str, new: &str, notes| {
        let group = t.v.history.new_group().unwrap();
        let (old, new) = (old.into(), new.into());
        let state = JournalState::Running;
        let journal = Journal {
            group,
            old,
            new,
            also: vec![],
            notes,
            state,
        };
        t.v.history.journal_begin(&journal).unwrap();
        group
    };
    let shut = begin("shut.md", "to.md", vec![]);
    let text = Some(t.h("shut.md"));
    t.v.history
        .begin(&NewRecord {
            group: Some(shut),
            kind: Kind::Move,
            path: "shut.md",
            path2: Some("to.md"),
            parent: text,
            new: text,
            writer: &Writer::App,
            reason: None,
        })
        .unwrap();
    let after = t.v.snap(b"[[new]]").unwrap();
    let before = t.h("ref.md");
    let path = "ref.md".into();
    let open = begin(
        "old.md",
        "new.md",
        vec![JournalNote {
            path,
            before,
            after,
        }],
    );
    t.v.do_move("old.md", "new.md", None, Some(open), &Who::app())
        .unwrap();

    let mode = |mode| fs::set_permissions(t.path("shut.md"), PermissionsExt::from_mode(mode));
    mode(0).unwrap();
    let recovered = t.v.recover();
    mode(0o644).unwrap();
    assert_eq!(recovered.unwrap().relinked, ["ref.md"]);
    let waiting = t.v.history.journal_running().unwrap();
    assert_eq!(waiting.iter().map(|j| j.group).collect::<Vec<_>>(), [shut]);
    t.v.recover().unwrap();
    assert!(t.v.history.journal_running().unwrap().is_empty());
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
fn rename_takes_in_the_changes_that_the_watch_did_not_report() {
    let t = T::new(&[
        ("x.md", "x\n"),
        ("edited.md", "no link\n"),
        ("gone.md", "[[x]]\n"),
    ]);
    allow_all(&t);
    t.put("edited.md", "now a link [[x]]\n");
    t.put("a/new.md", "[[x]]\n");
    fs::remove_file(t.path("gone.md")).unwrap();
    let r = t.v.rename("x.md", "y.md", &agent()).unwrap();
    assert_eq!(r.updated, ["a/new.md", "edited.md"]);
    assert!(r.stale.is_empty());
    assert_eq!(t.text("edited.md"), "now a link [[y]]\n");
    assert!(t.v.index.file("gone.md").unwrap().is_none());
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
    rule(&t, |change| {
        let path = &change.before.as_ref().unwrap().path;
        let locked = path.starts_with("Locked/");
        Verdict {
            allowed: true,
            deny: locked.then(|| "It is locked.".into()).into_iter().collect(),
            ..Default::default()
        }
    });
    let r = t.v.rename("x.md", "y.md", &agent()).unwrap();
    assert_eq!(r.updated, ["b.md"]);
    assert_eq!(r.stale, ["Locked/a.md"]);
    assert_eq!(t.text("Locked/a.md"), "[[x]]\n");
}

#[test]
fn rename_lists_unreadable_sources_as_stale_and_updates_other_links() {
    use std::os::unix::fs::PermissionsExt;
    let t = T::new(&[("x.md", "x"), ("a.md", "[[x]]"), ("b.md", "[[x]]")]);
    fs::set_permissions(t.path("a.md"), PermissionsExt::from_mode(0o000)).unwrap();
    let rename = t.v.rename("x.md", "y.md", &Who::app());
    fs::set_permissions(t.path("a.md"), PermissionsExt::from_mode(0o600)).unwrap();
    let rename = rename.unwrap();
    assert_eq!(rename.stale, ["a.md"]);
    assert_eq!(rename.updated, ["b.md"]);
    assert_eq!(t.text("a.md"), "[[x]]");
    assert_eq!(t.text("b.md"), "[[y]]");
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
fn group_rollback_takes_back_landed_steps_on_a_disk_error() {
    for fault in ["before", "after", "publish", "outside edit"] {
        let t = T::new(&[("a.md", "target"), ("ref.md", "[[a]]")]);
        let app = Who::app();
        let moved = t.v.rename("a.md", "b.md", &app).unwrap();
        let events = t.v.history.events();
        let db = rusqlite::Connection::open(t._dir.path().join("data/history.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE sent(state TEXT);
             CREATE TRIGGER log AFTER UPDATE OF seq ON changes WHEN NEW.seq IS NOT NULL
             BEGIN INSERT INTO sent VALUES (NEW.state); END",
        )
        .unwrap();
        match fault {
            "publish" => db
                .execute_batch(
                    "CREATE TRIGGER stuck BEFORE UPDATE OF seq ON changes
                 WHEN NEW.seq IS NOT NULL AND NEW.state = 'done'
                 BEGIN SELECT RAISE(ABORT, 'stuck'); END",
                )
                .unwrap(),
            "after" => AFTER_STAGE.set(Some(|_| AFTER_STAGE.set(Some(|_| FAIL_SYNC.set(true))))),
            "before" => AFTER_STAGE.set(Some(|_| AFTER_CHECK.set(Some(|_| FAIL_SYNC.set(true))))),
            _ => AFTER_STAGE.set(Some(|_| {
                AFTER_CHECK.set(Some(|path| {
                    sync_note(&path.with_file_name("ref.md"));
                    FAIL_SYNC.set(true);
                }))
            })),
        }
        let err = t.v.rollback(moved.record, &app).unwrap_err();
        db.execute_batch("DROP TRIGGER IF EXISTS stuck").unwrap();
        assert_eq!(
            t.text("ref.md"),
            if fault == "outside edit" {
                "synced"
            } else {
                "[[b]]"
            }
        );
        assert_eq!(t.text("b.md"), "target");
        assert!(!t.path("a.md").exists());
        assert!(t.v.history.pending().unwrap().is_empty());
        let message = err.to_string();
        assert!(
            matches!(err, Error::Io(_)) && message.contains("b.md"),
            "{message}"
        );
        assert_eq!(
            message.contains("ref.md"),
            fault == "outside edit",
            "{message}"
        );
        let t = t.reopen();
        assert_eq!(t.v.recover().unwrap(), crate::recover::Recovered::default());
        if fault == "outside edit" {
            assert!(matches!(
                t.v.rollback(moved.record, &app),
                Err(Error::Conflict(_))
            ));
            assert_eq!(t.text("ref.md"), "synced");
        } else {
            let latest = t.v.history.last_at("ref.md").unwrap().unwrap();
            let cancelled = t.records()[0].group.unwrap();
            assert_ne!(cancelled, moved.group);
            let rows = t.v.history.group(cancelled).unwrap();
            let published: i64 = db
                .query_row(
                    "SELECT count(*) FROM sent WHERE state != 'aborted'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(published, 0);
            assert_eq!(events.len(), rows.len());
            assert!(rows.iter().all(|r| r.state == State::Aborted));
            t.v.rollback(moved.record, &app).unwrap();
            assert_eq!(latest.group, Some(moved.group));
            assert_eq!(t.text("a.md"), "target");
            assert_eq!(t.text("ref.md"), "[[a]]");
        }
    }
}

#[test]
fn a_move_back_that_landed_before_a_sync_error_counts_as_restored() {
    let t = T::new(&[("a.md", "target"), ("ref.md", "[[a]]")]);
    let app = Who::app();
    let moved = t.v.rename("a.md", "b.md", &app).unwrap();
    AFTER_STAGE.set(Some(|_| {
        AFTER_STAGE.set(Some(|_| {
            FAIL_SYNC.set(true);
            AFTER_STAGE.set(Some(|_| FAIL_SYNC.set(true)));
        }))
    }));
    let err = t.v.rollback(moved.record, &app).unwrap_err();
    assert_eq!(t.text("b.md"), "target");
    assert!(t.v.history.pending().unwrap().is_empty());
    assert_eq!(t.text("ref.md"), "[[b]]");
    assert!(!err.to_string().contains("Could not restore"), "{err}");
    assert_eq!(
        t.v.history.last_at("b.md").unwrap().unwrap().id,
        moved.record
    );
    t.v.rollback(moved.record, &app).unwrap();
    assert_eq!(t.text("a.md"), "target");
    assert_eq!(t.text("ref.md"), "[[a]]");
}

#[test]
fn a_failed_highlights_move_back_still_restores_links_to_the_pdf() {
    let side = ".p.pdf.highlights.json";
    let t = T::new(&[("p.pdf", "%PDF"), (side, "marks"), ("ref.md", "[[p.pdf]]")]);
    let app = Who::app();
    let moved = t.v.rename("p.pdf", "q.pdf", &app).unwrap();
    AFTER_STAGE.set(Some(|_| {
        AFTER_STAGE.set(Some(|_| {
            AFTER_CHECK.set(Some(|path| {
                sync_note(&path.with_file_name(".p.pdf.highlights.json"));
                FAIL_SYNC.set(true);
            }));
        }));
    }));
    let e = t.v.rollback(moved.record, &app).unwrap_err().to_string();
    assert_eq!(t.text("q.pdf"), "%PDF");
    assert_eq!(t.text(side), "synced");
    assert_eq!(t.text("ref.md"), "[[q.pdf]]");
    assert!(e.contains(side) && !e.contains("ref.md"), "{e}");
    assert!(t.v.history.pending().unwrap().is_empty());
}

#[test]
fn an_aborted_move_restores_links_only_when_the_file_is_back() {
    use crate::vault::{MOVE_PREFIX, named_files};
    for (from, to, link) in [("a.md", "b.md", "[[a]]"), ("b.md", "a.md", "[[b]]")] {
        let t = T::new(&[(from, "target"), ("ref.md", link)]);
        let app = Who::app();
        let moved = t.v.rename(from, to, &app).unwrap();
        AFTER_STAGE.set(Some(|_| {
            AFTER_STAGE.set(Some(|p| {
                let staged = named_files(p.parent().unwrap(), |n| n.starts_with(MOVE_PREFIX));
                let dest = p.with_file_name("a.md");
                fs::rename(&staged[0], &dest).unwrap();
                sync_note(&dest);
            }))
        }));
        let msg = t.v.rollback(moved.record, &app).unwrap_err().to_string();
        assert_eq!(t.text("a.md"), "synced");
        assert!(!t.path("b.md").exists());
        assert_eq!(t.text("ref.md"), "[[a]]");
        assert_eq!(msg.contains("ref.md"), from == "a.md", "{msg}");
        assert!(t.v.history.pending().unwrap().is_empty());
    }
}

#[test]
fn a_failed_move_back_leaves_links_with_the_file_and_names_them() {
    let t = T::new(&[("a.md", "target"), ("ref.md", "[[a]]")]);
    let app = Who::app();
    let moved = t.v.rename("a.md", "b.md", &app).unwrap();
    AFTER_STAGE.set(Some(|_| {
        AFTER_STAGE.set(Some(|_| {
            FAIL_SYNC.set(true);
            AFTER_CHECK.set(Some(|_| FAIL_SYNC.set(true)));
        }))
    }));
    let e = t.v.rollback(moved.record, &app).unwrap_err().to_string();
    assert_eq!(t.text("a.md"), "target");
    assert!(!t.path("b.md").exists());
    assert_eq!(t.text("ref.md"), "[[a]]");
    assert!(
        e.contains("a.md") && e.contains("b.md") && e.contains("ref.md"),
        "{e}"
    );
    assert!(t.v.history.pending().unwrap().is_empty());
    let t = t.reopen();
    t.v.recover().unwrap();
    assert_eq!(t.text("ref.md"), "[[a]]");
    assert_eq!(
        t.v.history.last_at("a.md").unwrap().unwrap().state,
        State::Done
    );
}

#[test]
fn a_disconnected_vault_keeps_a_staged_undo_pending() {
    let t = T::new(&[("a.md", "target"), ("ref.md", "[[a]]")]);
    let app = Who::app();
    let moved = t.v.rename("a.md", "b.md", &app).unwrap();
    AFTER_STAGE.set(Some(|_| {
        AFTER_STAGE.set(Some(|p| {
            let root = p.parent().unwrap();
            fs::rename(root, root.with_file_name("offline")).unwrap();
        }))
    }));
    let err = t.v.rollback(moved.record, &app).unwrap_err();
    assert!(err.to_string().contains("b.md"), "{err}");
    let pending = t.v.history.pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].path, "b.md");
    let root = &t.v.root;
    fs::write(root, "occupied").unwrap();
    let mut row = pending[0].clone();
    assert!(matches!(t.v.recover_record(&mut row), Err(Error::Io(_))));
    assert_eq!(t.v.history.pending().unwrap(), pending);
    fs::remove_file(root).unwrap();
    fs::rename(root.with_file_name("offline"), root).unwrap();
    let t = t.reopen();
    assert_eq!(t.v.recover().unwrap().done, [row.id]);
    assert_eq!(t.text("a.md"), "target");
    assert_eq!(t.text("ref.md"), "[[a]]");
    assert!(!t.path("Recovered.md").exists());
    assert!(t.v.history.pending().unwrap().is_empty());
}

#[test]
fn group_rollback_names_the_files_when_it_cannot_read_back_its_records() {
    let t = T::new(&[("a.md", "target"), ("ref.md", "[[a]]")]);
    let moved = t.v.rename("a.md", "b.md", &Who::app()).unwrap();
    let db = rusqlite::Connection::open(t._dir.path().join("data/history.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER unreadable AFTER UPDATE OF seq ON changes WHEN NEW.path = 'ref.md'
         BEGIN UPDATE changes SET kind = 'bad' WHERE id = NEW.id; END",
    )
    .unwrap();
    AFTER_STAGE.set(Some(|_| AFTER_CHECK.set(Some(|_| FAIL_SYNC.set(true)))));
    let e =
        t.v.rollback(moved.record, &Who::app())
            .unwrap_err()
            .to_string();
    assert_eq!(t.text("ref.md"), "[[a]]");
    assert!(e.contains("ref.md") && e.contains("b.md"), "{e}");
}

#[test]
fn group_rollback_restores_links_in_large_notes() {
    let large = format!(
        "[[Target]]\n{}",
        "x".repeat(crate::vault::LARGE_FILE as usize)
    );
    let t = T::new(&[
        ("Target.md", "target"),
        ("A.md", &large),
        ("Z.md", "[[Target]]"),
    ]);
    let app = Who::app();
    let moved = t.v.rename("Target.md", "New.md", &app).unwrap();
    assert_eq!(moved.updated, ["A.md", "Z.md"]);
    t.v.rollback(moved.record, &app).unwrap();
    assert_eq!(t.text("A.md"), large);
    assert_eq!(t.text("Z.md"), "[[Target]]");
    assert_eq!(t.text("Target.md"), "target");
}

#[test]
fn group_rollback_requires_all_copies_before_restoring_links() {
    let t = T::new(&[
        ("Target.md", "target"),
        ("A.md", "[[Target]] A"),
        ("Z.md", "[[Target]] Z"),
    ]);
    let app = Who::app();
    let moved = t.v.rename("Target.md", "New.md", &app).unwrap();
    t.v.store.remove(&hash(b"[[Target]] A")).unwrap();
    let before = t.records();
    assert!(matches!(
        t.v.rollback(moved.record, &app),
        Err(Error::NotFound(_))
    ));
    assert_eq!(t.text("Z.md"), "[[New]] Z");
    assert_eq!(t.text("A.md"), "[[New]] A");
    assert_eq!(t.text("New.md"), "target");
    assert_eq!(t.records(), before);
}

#[test]
fn group_rollback_checks_names_before_restoring_links() {
    for path in ["A.md", "Folder/A.md"] {
        let t = T::new(&[(path, "target"), ("Ref.md", "[[A]]")]);
        let app = Who::app();
        let moved = t.v.rename(path, "B.md", &app).unwrap();
        if path == "A.md" {
            t.put("a.md", "another note");
        } else {
            fs::remove_dir(t.path("Folder")).unwrap();
            fs::create_dir(t.path("folder")).unwrap();
        }
        let before = t.records();
        let error = t.v.rollback(moved.record, &app).unwrap_err();
        if path == "A.md" {
            assert!(error.to_string().contains("a.md already exists"), "{error}");
            assert_eq!(t.text("a.md"), "another note");
        } else {
            assert!(error.to_string().contains("spelled folder"), "{error}");
        }
        assert_eq!(t.text("Ref.md"), "[[B]]");
        assert_eq!(t.text("B.md"), "target");
        assert_eq!(t.records(), before);
    }
}

#[test]
fn pdf_rename_undo_checks_for_highlights_added_at_either_name() {
    let app = Who::app();
    let old = ".p.pdf.highlights.json";
    let new = ".q.pdf.highlights.json";
    for side in [old, new] {
        let t = T::new(&[("p.pdf", "%PDF")]);
        let moved = t.v.rename("p.pdf", "q.pdf", &app).unwrap();
        t.v.create(side, b"[]", &app).unwrap();
        let before = t.records();
        assert!(
            matches!(t.v.rollback(moved.record, &app), Err(Error::Conflict(_))),
            "{side}"
        );
        assert_eq!(t.records(), before);
        assert_eq!(t.text(side), "[]");
        assert_eq!(t.text("q.pdf"), "%PDF");
        assert!(!t.path("p.pdf").exists());
    }
    let t = T::new(&[("p.pdf", "%PDF")]);
    t.v.create(old, b"[]", &app).unwrap();
    let moved = t.v.rename("p.pdf", "q.pdf", &app).unwrap();
    t.v.rollback(moved.record, &app).unwrap();
    assert_eq!(t.text(old), "[]");
    assert!(!t.path(new).exists());
}

#[test]
fn group_rollback_checks_highlight_names_before_restoring_the_pdf() {
    let side = ".a.pdf.highlights.json";
    let t = T::new(&[("a.pdf", "%PDF"), (side, "saved")]);
    let app = Who::app();
    let deleted = t.v.delete("a.pdf", None, &app).unwrap();
    t.put(".A.pdf.highlights.json", "other");
    let before = t.records();
    assert!(matches!(
        t.v.rollback(deleted.record, &app),
        Err(Error::Conflict(_))
    ));
    assert!(!t.path("a.pdf").exists());
    assert_eq!(t.text(".A.pdf.highlights.json"), "other");
    assert_eq!(t.records(), before);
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
    t.v.rules.set(Ok(RuleSet::new(&["Secret".into()], None)));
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
fn an_outside_pdf_delete_reaches_subscribers_once() {
    let t = T::new(&[("p.PDF", "%PDF")]);
    let mut events = t.v.history.events();
    fs::remove_file(t.path("p.PDF")).unwrap();
    let id = t.v.observe("p.PDF").unwrap().expect("a PDF delete");
    assert_eq!(events.try_recv().unwrap(), id);
    assert!(t.v.index.file("p.PDF").unwrap().is_none());
    let delete = t.v.history.get(id).unwrap().unwrap();
    assert_eq!(delete.kind, Kind::Delete);
    assert_eq!(delete.path, "p.PDF");
    assert_eq!(delete.writer, "outside");
    assert_eq!(t.v.observe("p.PDF").unwrap(), None);
    assert!(events.is_empty());
}

#[test]
fn a_missing_vault_folder_does_not_delete_the_index_or_record_deletes() {
    let t = T::new(&[("a.md", "one"), ("b.md", "two")]);
    let before = t.records();
    let root = &t.v.root;
    let offline = t._dir.path().join("offline");
    fs::rename(root, &offline).unwrap();
    for replaced in [false, true] {
        if replaced {
            fs::write(root, "file").unwrap();
        }
        assert!(t.v.observe("a.md").is_err());
        assert!(t.v.pass_quick().is_err());
        assert!(t.v.rename("a.md", "c.md", &Who::app()).is_err());
        assert!(t.v.reindex("b.md").is_err());
        assert_eq!(t.v.index.files().unwrap().len(), 2);
        assert_eq!(t.records(), before);
    }
    fs::remove_file(root).unwrap();
    fs::rename(offline, root).unwrap();
    t.v.pass_quick().unwrap();
    assert_eq!(t.records(), before);
}

#[test]
fn an_unreadable_note_keeps_its_row_and_history_until_the_next_read() {
    use std::os::unix::fs::PermissionsExt;
    let t = T::new(&[("a.md", "before")]);
    let path = t.path("a.md");
    let before = t.records();
    let mode = |mode| fs::set_permissions(&path, PermissionsExt::from_mode(mode)).unwrap();
    mode(0);
    let event = t.v.observe("a.md");
    let row = t.v.index.file("a.md").unwrap();
    mode(0o600);
    assert_eq!(event.unwrap(), None);
    assert_eq!(row.unwrap().hash, hash(b"before"));
    assert_eq!(t.v.observe("a.md").unwrap(), None);
    assert_eq!(t.records(), before);
    t.put("a.md", "changed while unreadable");
    mode(0);
    let scan = t.v.pass_quick();
    mode(0o600);
    scan.unwrap();
    assert_eq!(t.records(), before);
    t.v.pass_quick().unwrap();
    let records = t.records();
    assert_eq!(records.len(), before.len() + 1);
    assert_eq!(records[0].kind, Kind::Write);
    assert_eq!(records[0].parent, Some(hash(b"before")));
}

#[test]
fn a_write_that_landed_succeeds_when_the_index_cannot_read_it_yet() {
    use std::os::unix::fs::PermissionsExt;
    for scan in [false, true] {
        let t = T::new(&[("a.md", "one")]);
        let before = t.records().len();
        AFTER_STAGE.set(Some(|p| {
            fs::set_permissions(p, PermissionsExt::from_mode(0o000)).unwrap()
        }));
        let saved = t.v.write("a.md", t.h("a.md"), b"changed", &Who::app());
        fs::set_permissions(t.path("a.md"), PermissionsExt::from_mode(0o600)).unwrap();
        saved.unwrap();
        assert_eq!(t.text("a.md"), "changed");
        let indexed = || t.v.index.file("a.md").unwrap().unwrap().hash;
        assert_eq!(indexed(), hash(b"one"));
        if scan {
            t.v.pass_quick().unwrap();
        } else {
            assert_eq!(t.v.observe("a.md").unwrap(), None);
        }
        assert_eq!(indexed(), hash(b"changed"));
        assert_eq!(t.records().len(), before + 1);
    }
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
    t.v.write_or_suggest("a.md", base, "one ?\n", true, &Who::app())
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

fn suggested<T: std::fmt::Debug>(outcome: crate::Result<Outcome<T>>) -> Suggestion {
    match outcome.unwrap() {
        Outcome::Suggested(s) => s,
        Outcome::Applied(done) => panic!("it was done: {done:?}"),
    }
}

#[test]
fn clearing_suggestions_only_visits_queued_paths_once() {
    let t = T::new(&[("a.md", "a"), ("b.md", "b")]);
    let names: Vec<_> = (0..10_000).map(|i| format!("{i}.md")).collect();
    let mut paths: Vec<_> = names.iter().map(String::as_str).collect();
    paths.extend(["a.md", "a.md"]);
    CLEAR_CALLS.set(0);
    t.v.clear_suggestions_for(&paths);
    assert_eq!(CLEAR_CALLS.get(), 0);
    suggested(t.v.delete_or_suggest("a.md", None, &agent()));
    let other = suggested(t.v.delete_or_suggest("b.md", None, &agent()));
    let mut events = t.v.collab_events();
    t.v.clear_suggestions_for(&paths);
    assert_eq!(CLEAR_CALLS.get(), 1);
    assert_eq!(t.v.suggestions(None, &Who::app()).unwrap(), [other]);
    assert!(
        matches!(events.try_recv(), Ok(crate::proto::Event::Suggestions { path, suggestions })
        if path == "a.md" && suggestions.is_empty())
    );
    assert!(events.is_empty());
}

#[test]
fn each_kind_of_change_waits_for_the_owner_and_then_lands_as_the_agent() {
    let t = T::new(&[("a.md", "one\n"), ("b.md", "[[a]]\n"), ("c.md", "c\n")]);
    rule(&t, |change| match change.action {
        ChangeAction::Edit if change.before.as_ref().unwrap().path == "b.md" => Verdict::default(),
        _ => asks("Sure?"),
    });
    let edit = suggested(t.v.edit_or_suggest("a.md", t.h("a.md"), "one", "two", &agent()));
    let create = suggested(t.v.create_or_suggest("n.md", "new\n", &agent()));
    let rename = suggested(t.v.rename_or_suggest("a.md", "z.md", &agent()));
    let delete = suggested(t.v.delete_or_suggest("c.md", None, &agent()));
    assert_eq!(create.act, SuggestedAct::Create);
    assert_eq!(rename.act, SuggestedAct::Rename { to: "z.md".into() });
    assert_eq!(delete.act, SuggestedAct::Delete);
    for s in [&edit, &create, &rename, &delete] {
        assert_eq!(
            (s.why.as_slice(), s.held),
            ([Ask::owner("Sure?")].as_slice(), false)
        );
    }
    let untouched = t.records();
    assert!(untouched.iter().all(|r| r.writer == "outside"));
    assert_eq!(t.v.suggestions(None, &Who::app()).unwrap().len(), 4);

    for s in [&edit, &create, &rename, &delete] {
        t.v.accept_suggestion(s.id, &Who::app()).unwrap();
    }
    assert_eq!(t.text("z.md"), "two\n");
    assert_eq!(t.text("b.md"), "[[z]]\n");
    assert_eq!(t.text("n.md"), "new\n");
    assert!(!t.path("c.md").exists() && !t.path("a.md").exists());
    assert!(t.v.suggestions(None, &Who::app()).unwrap().is_empty());
    let made = t.records().len() - untouched.len();
    let by_agent = |r: &&crate::history::Record| r.writer == "agent:codex";
    assert_eq!(t.records().iter().filter(by_agent).count(), made);
}

#[test]
fn with_no_rules_a_rename_and_a_delete_ask_and_the_rest_goes_on() {
    let t = T::new(&[("a.md", "one\n")]);
    let new = t.v.create_or_suggest("n.md", "x\n", &agent()).unwrap();
    assert!(matches!(new, Outcome::Applied(_)));
    let delete = suggested(t.v.delete_or_suggest("a.md", None, &agent()));
    assert!(delete.why.is_empty());
    let rename = suggested(t.v.rename_or_suggest("a.md", "b.md", &agent()));
    // What cannot work makes no suggestion.
    for e in [
        t.v.rename_or_suggest("a.md", "n.md", &agent()).unwrap_err(),
        t.v.create_or_suggest("a.md", "x", &agent()).unwrap_err(),
    ] {
        assert!(matches!(e, Error::Conflict(_)), "{e}");
    }
    // The file that the owner sees is not the one that the agent asked about.
    t.v.write("a.md", t.h("a.md"), b"mine\n", &Who::app())
        .unwrap();
    let e = t.v.accept_suggestion(delete.id, &Who::app()).unwrap_err();
    assert!(matches!(e, Error::Conflict(_)), "{e}");
    assert_eq!(t.text("a.md"), "mine\n");
    t.v.accept_suggestion(rename.id, &Who::app()).unwrap();
    // A second click on the old one does nothing. The new one went with the note.
    let e = t.v.accept_suggestion(delete.id, &Who::app()).unwrap_err();
    assert!(matches!(e, Error::NotFound(_)), "{e}");
    let shown = t.v.suggestions(None, &Who::app()).unwrap().remove(0);
    assert_eq!((shown.path.as_str(), &shown.act), ("b.md", &delete.act));
    t.v.accept_suggestion(shown.id, &Who::app()).unwrap();
    assert!(!t.path("b.md").exists());
}

fn asks_bot(why: &str) -> Verdict {
    Verdict {
        ask: vec![Ask {
            text: why.into(),
            to: Some("review-bot".into()),
        }],
        ..Default::default()
    }
}

fn reviewer() -> Who {
    Who::agent("review-bot", None)
}

/// Fails unless the bot may neither see `id` as its own nor answer it.
fn not_for_the_bot(t: &T, id: u64) {
    let list = t.v.reviews(&reviewer()).unwrap();
    assert!(list.iter().all(|s| s.id != id));
    for e in [
        t.v.accept_suggestion(id, &reviewer()).map(drop),
        t.v.reject_suggestion(id, &reviewer()),
    ] {
        assert!(matches!(&e, Err(Error::Denied(_))), "{e:?}");
    }
}

#[test]
fn a_bot_answers_what_the_rules_ask_it() {
    let t = T::new(&[("a.md", "one\n"), ("b.md", "b\n")]);
    rule(&t, |change| Verdict {
        allowed: change.action == ChangeAction::Delete,
        ..asks_bot("Safe?")
    });
    let who = Who::agent("codex", Some("tidy"));
    let edit = suggested(t.v.edit_or_suggest("a.md", t.h("a.md"), "one", "two", &who));
    let delete = suggested(t.v.delete_or_suggest("b.md", None, &Who::agent("codex", None)));
    let create = suggested(t.v.create_or_suggest("n.md", "n\n", &agent()));
    let list = t.v.reviews(&reviewer()).unwrap();
    assert_eq!(list, [edit.clone(), delete.clone(), create.clone()]);
    assert!(t.v.reviews(&agent()).unwrap().is_empty());
    let e = t.v.accept_suggestion(edit.id, &agent()).unwrap_err();
    assert!(matches!(e, Error::Denied(_)), "{e}");

    let first = t.records().len();
    t.v.accept_suggestion(edit.id, &reviewer()).unwrap();
    t.v.accept_suggestion(delete.id, &reviewer()).unwrap();
    t.v.reject_suggestion(create.id, &reviewer()).unwrap();
    assert_eq!(t.text("a.md"), "two\n");
    assert!(!t.path("b.md").exists() && !t.path("n.md").exists());
    let records = t.records();
    assert_eq!(records.len(), first + 2);
    let signed = |why: &str| {
        let mut found = records.iter().filter(|r| r.reason.as_deref() == Some(why));
        found.next().map(|r| r.writer.as_str())
    };
    let by = Some("agent:codex");
    assert_eq!(signed("tidy (accepted by review-bot)"), by);
    assert_eq!(signed("accepted by review-bot"), by);
}

#[test]
fn a_bot_cannot_answer_for_the_owner() {
    let t = T::new(&[("a.md", "one\n"), ("Private/p.md", "p\n")]);
    rule(&t, |_| asks_bot("Safe?"));
    // No `allow` covers this delete, so the owner has a say too.
    let delete = suggested(t.v.delete_or_suggest("a.md", None, &agent()));
    assert_eq!(delete.why[1], Ask::owner("A delete needs the owner."));
    not_for_the_bot(&t, delete.id);
    let own = suggested(t.v.create_or_suggest("own.md", "x", &reviewer()));
    not_for_the_bot(&t, own.id);

    rule(&t, |_| Verdict {
        ask: [asks("Mine.").ask, asks_bot("Safe?").ask].concat(),
        ..Default::default()
    });
    let both = suggested(t.v.create_or_suggest("both.md", "x", &agent()));
    not_for_the_bot(&t, both.id);

    rule(&t, |_| Verdict::default());
    let built_in = suggested(t.v.rename_or_suggest("a.md", "z.md", &agent()));
    not_for_the_bot(&t, built_in.id);
    t.v.set_caret(Some("a.md".into()), Some(0), &Who::app())
        .unwrap();
    let edit =
        t.v.edit_or_suggest("a.md", t.h("a.md"), "one", "two", &agent());
    let held = suggested(edit);
    assert!(held.held);
    not_for_the_bot(&t, held.id);

    rule(&t, |_| asks_bot("Safe?"));
    let hidden = suggested(t.v.create_or_suggest("Private/n.md", "x", &agent()));
    t.v.rules
        .set(Ok(RuleSet::new(&["Private".to_string()], None)));
    not_for_the_bot(&t, hidden.id);
    // The owner can answer each of them.
    t.v.accept_suggestion(both.id, &Who::app()).unwrap();
    assert_eq!(t.text("both.md"), "x");
}

#[test]
fn the_yes_of_a_bot_holds_for_what_it_saw() {
    let t = T::new(&[("a.md", "one\n\n\ntwo\n")]);
    rule(&t, |_| asks_bot("Safe?"));
    let ask = |new| suggested(t.v.edit_or_suggest("a.md", t.h("a.md"), "one", new, &agent()));
    let conflict = |id| {
        let e = t.v.accept_suggestion(id, &reviewer()).unwrap_err();
        assert!(matches!(e, Error::Conflict(_)), "{e}");
        t.v.suggestions(None, &Who::app()).unwrap().remove(0)
    };
    let s = ask("uno");
    t.v.edit("a.md", t.h("a.md"), "two", "due", &Who::app())
        .unwrap();
    let merged = conflict(s.id);
    assert_eq!(merged.text, "uno\n\n\ndue\n");
    assert_ne!(merged.id, s.id);

    // The owner now types in the line that the change is about.
    t.v.set_caret(Some("a.md".into()), Some(0), &Who::app())
        .unwrap();
    assert_eq!(conflict(merged.id).id, merged.id);
    t.v.set_caret(None, None, &Who::app()).unwrap();

    // A change that needs no answer now is still not the one that the bot saw.
    rule(&t, |_| Verdict::default());
    t.v.edit("a.md", t.h("a.md"), "due", "DUE", &Who::app())
        .unwrap();
    let merged = conflict(merged.id);
    assert_eq!(merged.text, "uno\n\n\nDUE\n");
    assert_eq!(t.v.reviews(&reviewer()).unwrap().len(), 1);

    // The same words, but now for the owner.
    rule(&t, |_| asks("Safe?"));
    let shown = conflict(merged.id);
    assert_eq!(shown.why, [Ask::owner("Safe?")]);
    not_for_the_bot(&t, shown.id);
    assert_eq!(t.text("a.md"), "one\n\n\nDUE\n");

    rule(&t, |_| asks_bot("Safe?"));
    let s = ask("uno");
    t.v.accept_suggestion(s.id, &reviewer()).unwrap();
    assert_eq!(t.text("a.md"), "uno\n\n\nDUE\n");

    rule(&t, |change| Verdict {
        allowed: true,
        ask: match change.action {
            ChangeAction::Rename => asks_bot("Public?").ask,
            _ => Vec::new(),
        },
        ..Default::default()
    });
    let rename = suggested(t.v.rename_or_suggest("a.md", "Public/a.md", &agent()));
    t.v.edit("a.md", t.h("a.md"), "uno", "secret", &agent())
        .unwrap();
    let shown = conflict(rename.id);
    assert!(t.path("a.md").exists());
    t.v.accept_suggestion(shown.id, &reviewer()).unwrap();
    assert_eq!(t.text("Public/a.md"), "secret\n\n\nDUE\n");
}

#[test]
fn an_accept_covers_only_the_reasons_that_the_owner_saw() {
    let t = T::new(&[("a.md", "one\n\n\ntwo\n")]);
    rule(&t, |change| {
        let text = change.after.as_ref().unwrap().text.clone().unwrap();
        match text.contains("deny") {
            true => Verdict {
                deny: vec!["Never.".into()],
                ..Default::default()
            },
            false if text.contains("TODO") => asks("A TODO is open."),
            false => asks("Papers are mine."),
        }
    });
    let edit = |new| {
        t.v.edit_or_suggest("a.md", t.h("a.md"), "one", new, &agent())
    };
    let s = suggested(edit("uno"));
    assert_eq!(s.why, [Ask::owner("Papers are mine.")]);
    // The owner writes at the other end, and the merged note breaks another rule.
    t.v.edit("a.md", t.h("a.md"), "two", "TODO", &Who::app())
        .unwrap();
    let e = t.v.accept_suggestion(s.id, &Who::app()).unwrap_err();
    assert!(matches!(e, Error::Conflict(_)), "{e}");
    let shown = t.v.suggestions(None, &Who::app()).unwrap().remove(0);
    assert_eq!(shown.why, [Ask::owner("A TODO is open.")]);
    assert_eq!(shown.text, "uno\n\n\nTODO\n");
    t.v.edit("a.md", t.h("a.md"), "TODO", "deny", &Who::app())
        .unwrap();
    let e = t.v.accept_suggestion(shown.id, &Who::app()).unwrap_err();
    assert!(
        matches!(&e, Error::Denied(why) if why.contains("Never.")),
        "{e}"
    );
    t.v.edit("a.md", t.h("a.md"), "deny", "TODO", &Who::app())
        .unwrap();
    t.v.accept_suggestion(shown.id, &Who::app()).unwrap();
    assert_eq!(t.text("a.md"), "uno\n\n\nTODO\n");
}

#[test]
fn a_change_is_judged_as_it_lands_and_once_for_each_text() {
    let t = T::new(&[("a.md", "one\n\ntwo\n")]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (at, log) = (t.path("a.md"), seen.clone());
    rule(&t, move |change| {
        let before = change.before.as_ref().unwrap().text.clone().unwrap();
        if log.lock().unwrap().is_empty() {
            // The lock is free, so another writer can come in between.
            fs::write(&at, "one\n\nmore\n").unwrap();
        }
        log.lock().unwrap().push(before);
        Verdict::default()
    });
    let base = t.h("a.md");
    t.v.read("a.md", &agent()).unwrap();
    t.v.edit("a.md", base, "one", "uno", &agent()).unwrap();
    assert_eq!(t.text("a.md"), "uno\n\nmore\n");
    assert_eq!(*seen.lock().unwrap(), ["one\n\ntwo\n", "one\n\nmore\n"]);
}

#[test]
fn a_rename_with_many_links_is_judged_in_two_rounds() {
    let names: Vec<String> = (0..20).map(|n| format!("n{n}.md")).collect();
    let mut files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "[[x]]\n")).collect();
    files.push(("x.md", "x\n"));
    let t = T::new(&files);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    rule(&t, move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        Verdict {
            allowed: true,
            ..Default::default()
        }
    });
    let r = t.v.rename("x.md", "y.md", &agent()).unwrap();
    assert_eq!(r.updated.len(), 20);
    assert_eq!(calls.load(Ordering::Relaxed), 21);
}

#[test]
fn a_rollback_is_judged_as_the_change_that_it_makes() {
    let t = T::new(&[("a.md", "one\n"), ("b.md", "b\n")]);
    let edit =
        t.v.write("a.md", t.h("a.md"), b"two\n", &Who::app())
            .unwrap();
    let gone = t.v.delete("b.md", None, &Who::app()).unwrap();
    rule(&t, |change| {
        let text = |f: &Option<_>| -> String {
            let file: &Option<rnote_client::script::ProposedFile> = f;
            file.as_ref()
                .and_then(|f| f.text.clone())
                .unwrap_or_default()
        };
        Verdict {
            deny: vec![format!(
                "{:?} {:?} {:?}",
                change.action,
                text(&change.before),
                text(&change.after)
            )],
            ..Default::default()
        }
    });
    for (id, want) in [
        (edit.record, r#"Edit "two\n" "one\n""#),
        (gone.record, r#"Create "" "b\n""#),
    ] {
        let e = t.v.rollback(id, &agent()).unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
    rule(&t, |_| asks("Sure?"));
    assert!(matches!(
        t.v.rollback(edit.record, &agent()),
        Err(Error::NeedsApproval(why)) if why.contains("Sure?")
    ));
    t.v.rollback(edit.record, &Who::app()).unwrap();
}

#[test]
fn hidden_files_are_closed_from_both_sides() {
    let t = T::new(&[
        ("Private/s.md", "[[a]]\n"),
        ("a.md", "a\n"),
        ("scan.pdf", "%PDF"),
    ]);
    let allow: crate::rules::Judge = Arc::new(|_| {
        Ok(Verdict {
            allowed: true,
            ..Default::default()
        })
    });
    let hide = ["Private".to_string(), "scan.pdf".to_string()];
    t.v.rules.set(Ok(RuleSet::new(&hide, Some(allow))));
    let who = agent();
    for r in [
        t.v.read("Private/s.md", &who).map(drop),
        t.v.create("private/n.md", b"x", &who).map(drop),
        t.v.write("Private/s.md", t.h("Private/s.md"), b"x", &who)
            .map(drop),
        t.v.rename("Private/s.md", "s.md", &who).map(drop),
        t.v.rename("a.md", "Private/a.md", &who).map(drop),
        t.v.delete("scan.pdf", None, &who).map(drop),
        t.v.create(".scan.pdf.highlights.json", b"{}", &who)
            .map(drop),
    ] {
        assert!(
            matches!(&r, Err(Error::Denied(why)) if why.contains("hidden")),
            "{r:?}"
        );
    }
    // The link of a hidden note stays whole.
    let r = t.v.rename("a.md", "b.md", &who).unwrap();
    assert_eq!(r.updated, [] as [&str; 0]);
    assert_eq!(t.text("Private/s.md"), "[[b]]\n");
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_must_spell_the_folders_as_the_disk_does() {
    let t = T::new(&[("Journal/a.md", "a\n")]);
    if !t.path("JOURNAL").exists() {
        return;
    }
    let e = t.v.create("JOURNAL/b.md", b"x", &agent()).unwrap_err();
    assert!(e.to_string().contains("in another way"), "{e}");
    t.v.create("Journal/New/b.md", b"x", &agent()).unwrap();
}

#[test]
fn a_delete_of_a_pdf_asks_again_when_its_highlights_changed() {
    let side = ".p.pdf.highlights.json";
    let t = T::new(&[("p.pdf", "%PDF")]);
    let delete = suggested(t.v.delete_or_suggest("p.pdf", None, &agent()));
    fs::write(t.path(side), "[]").unwrap();
    let e = t.v.accept_suggestion(delete.id, &Who::app()).unwrap_err();
    assert!(matches!(e, Error::Conflict(_)), "{e}");
    assert!(t.path("p.pdf").exists() && t.path(side).exists());
    let shown = t.v.suggestions(None, &Who::app()).unwrap().remove(0);
    t.v.accept_suggestion(shown.id, &Who::app()).unwrap();
    assert!(!t.path("p.pdf").exists() && !t.path(side).exists());
}

#[test]
fn a_rename_moves_only_the_file_that_the_rules_judged() {
    let t = T::new(&[("a.md", "one\n"), ("b.md", "[[a]]\n")]);
    let (at, seen) = (t.path("a.md"), Arc::new(Mutex::new(Vec::new())));
    let log = seen.clone();
    rule(&t, move |change| {
        if change.action == ChangeAction::Edit && log.lock().unwrap().len() == 1 {
            fs::write(&at, "TODO\n").unwrap();
        }
        let before = change.before.as_ref().unwrap();
        log.lock().unwrap().push(before.text.clone().unwrap());
        Verdict {
            allowed: true,
            ..Default::default()
        }
    });
    t.v.rename("a.md", "z.md", &agent()).unwrap();
    assert_eq!(*seen.lock().unwrap(), ["one\n", "[[a]]\n", "TODO\n"]);
    assert_eq!(t.text("z.md"), "TODO\n");
}

#[test]
fn a_rename_does_not_name_a_note_that_was_hidden_while_the_rules_judged() {
    let t = T::new(&[("a.md", "one\n"), ("s.md", "[[a]]\n"), ("b.md", "[[a]]\n")]);
    let allow = |_: &Proposal| {
        Ok(Verdict {
            allowed: true,
            ..Default::default()
        })
    };
    let (asked, was_asked) = mpsc::channel();
    let (hide, hidden) = mpsc::channel::<()>();
    let hidden = Mutex::new(hidden);
    let judge = Arc::new(move |change: &Proposal| {
        let _ = asked.send(());
        let _ = hidden.lock().unwrap().recv();
        allow(change)
    });
    t.v.rules.set(Ok(RuleSet::new(&[], Some(judge))));
    let r = std::thread::scope(|scope| {
        let rename = scope.spawn(|| t.v.rename("a.md", "z.md", &agent()).unwrap());
        was_asked.recv().unwrap();
        let rules = RuleSet::new(&["s.md".into()], Some(Arc::new(allow)));
        t.v.rules.set(Ok(rules));
        // The rest of the first round needs no answer.
        drop(hide);
        rename.join().unwrap()
    });
    assert_eq!((r.updated, r.stale), (vec!["b.md".to_string()], vec![]));
    assert_eq!(t.text("s.md"), "[[z]]\n");
}

#[test]
fn a_rename_does_not_write_the_path_of_a_hidden_note() {
    for who in [Who::app(), agent()] {
        let t = T::new(&[
            ("Private/Method.md", "p"),
            ("x.md", "x"),
            ("ref.md", "[[Method]] [[x]]"),
        ]);
        let allow = |_: &Proposal| {
            Ok(Verdict {
                allowed: true,
                ..Default::default()
            })
        };
        let rules = RuleSet::new(&["Private".into()], Some(Arc::new(allow)));
        t.v.rules.set(Ok(rules));
        let r = t.v.rename("x.md", "A/Method.md", &who).unwrap();
        let is_agent = who.agent_name().is_some();
        assert_eq!(t.text("ref.md").contains("Private"), !is_agent);
        assert!(t.text("ref.md").ends_with(" [[Method]]"));
        assert_eq!(r.stale.is_empty(), !is_agent);
    }
}

#[test]
fn a_rename_card_does_not_follow_the_note_with_its_old_answer() {
    let t = T::new(&[("a.md", "one\n")]);
    let rename = suggested(t.v.rename_or_suggest("a.md", "c.md", &agent()));
    t.v.rename("a.md", "b.md", &Who::app()).unwrap();
    let e = t.v.accept_suggestion(rename.id, &Who::app()).unwrap_err();
    assert!(matches!(e, Error::NotFound(_)), "{e}");
    let shown = t.v.suggestions(None, &Who::app()).unwrap().remove(0);
    assert_eq!((shown.path.as_str(), &shown.act), ("b.md", &rename.act));
    t.v.accept_suggestion(shown.id, &Who::app()).unwrap();
    assert!(t.path("c.md").exists());
    assert!(t.v.suggestions(None, &Who::app()).unwrap().is_empty());
}

#[test]
fn a_delete_takes_only_the_file_that_the_rules_judged() {
    let t = T::new(&[("a.md", "one\n")]);
    let (at, seen) = (t.path("a.md"), Arc::new(Mutex::new(Vec::new())));
    let log = seen.clone();
    rule(&t, move |change| {
        let text = change.before.as_ref().unwrap().text.clone().unwrap();
        if log.lock().unwrap().is_empty() {
            fs::write(&at, "keep\n").unwrap();
        }
        let deny = text.contains("keep").then(|| "Keep it.".to_string());
        log.lock().unwrap().push(text);
        Verdict {
            allowed: true,
            deny: deny.into_iter().collect(),
            ..Default::default()
        }
    });
    let e = t.v.delete("a.md", None, &agent()).unwrap_err();
    assert!(matches!(&e, Error::Denied(why) if why.contains("Keep it.")));
    assert_eq!(*seen.lock().unwrap(), ["one\n", "keep\n"]);
    assert_eq!(t.text("a.md"), "keep\n");
}

#[test]
fn a_rollback_is_judged_on_the_texts_that_it_brings_back() {
    let t = T::new(&[("a.md", "[[a]]\n")]);
    let id = t.v.rename("a.md", "b.md", &Who::app()).unwrap().record;
    assert_eq!(t.text("b.md"), "[[b]]\n");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    rule(&t, move |change| {
        let text = |f: &Option<ProposedFile>| f.as_ref().unwrap().text.clone().unwrap();
        let both = (change.action, text(&change.before), text(&change.after));
        log.lock().unwrap().push(both);
        Verdict {
            allowed: true,
            ..Default::default()
        }
    });
    t.v.rollback(id, &agent()).unwrap();
    assert_eq!(t.text("a.md"), "[[a]]\n");
    let (old, new) = ("[[a]]\n".to_string(), "[[b]]\n".to_string());
    let mut seen = seen.lock().unwrap().clone();
    seen.sort_by_key(|(_, before, _)| before.clone());
    assert_eq!(
        seen,
        [
            (ChangeAction::Rename, old.clone(), old.clone()),
            (ChangeAction::Edit, new, old),
        ]
    );
}

#[test]
fn a_rollback_to_a_note_name_is_judged_on_the_note() {
    let t = T::new(&[("a.md", "#keep\n")]);
    let id = t.v.rename("a.md", "a.bak", &Who::app()).unwrap().record;
    rule(&t, |change| {
        let after = change.after.as_ref().unwrap();
        assert_eq!(
            (after.path.as_str(), after.text.as_deref()),
            ("a.md", Some("#keep\n"))
        );
        asks("Tagged.")
    });
    let e = t.v.rollback(id, &agent()).unwrap_err();
    assert!(matches!(e, Error::NeedsApproval(_)), "{e}");
}

#[cfg(target_os = "macos")]
#[test]
fn highlights_come_back_when_their_pdf_cannot_go() {
    let side = ".p.pdf.highlights.json";
    let t = T::new(&[("p.pdf", "%PDF"), (side, "[]")]);
    let big = vec![b'x'; crate::vault::LARGE_FILE as usize + 1];
    fs::write(t.path("p.pdf"), &big).unwrap();
    let flag = |flag| {
        let mut chflags = std::process::Command::new("chflags");
        assert!(
            chflags
                .arg(flag)
                .arg(t.path("p.pdf"))
                .status()
                .unwrap()
                .success()
        );
    };
    let s = suggested(t.v.delete_or_suggest("p.pdf", None, &agent()));
    flag("uchg");
    let gone = t.v.delete("p.pdf", None, &Who::app());
    let accepted = t.v.accept_suggestion(s.id, &Who::app());
    flag("nouchg");
    gone.unwrap_err();
    accepted.unwrap_err();
    assert!(t.v.lock_collab().get_suggestion(s.id).is_some());
    assert_eq!(fs::read(t.path("p.pdf")).unwrap().len(), big.len());
    assert_eq!(t.text(side), "[]");
    t.v.delete("p.pdf", None, &Who::app()).unwrap();
    assert!(!t.path("p.pdf").exists() && !t.path(side).exists());
}

#[test]
fn a_changed_file_shows_the_reasons_that_hold_for_it_now() {
    let t = T::new(&[("a.md", "one\n")]);
    rule(&t, |change| {
        let text = change.before.as_ref().unwrap().text.clone().unwrap();
        match text.contains("deny") {
            true => Verdict {
                deny: vec!["Never.".into()],
                ..Default::default()
            },
            false => asks(text.trim()),
        }
    });
    let s = suggested(t.v.delete_or_suggest("a.md", None, &agent()));
    assert_eq!(s.why, [Ask::owner("one")]);
    t.put("a.md", "two\n");
    t.v.accept_suggestion(s.id, &Who::app()).unwrap_err();
    let shown = t.v.suggestions(None, &Who::app()).unwrap().remove(0);
    assert_eq!(shown.why, [Ask::owner("two")]);
    t.put("a.md", "deny\n");
    let e = t.v.accept_suggestion(shown.id, &Who::app()).unwrap_err();
    assert!(
        matches!(&e, Error::Denied(why) if why.contains("Never.")),
        "{e}"
    );
}

#[test]
fn a_delete_of_a_pdf_that_changed_leaves_its_highlights_alone() {
    let t = T::new(&[("p.pdf", "%PDF"), (".p.pdf.highlights.json", "[]")]);
    let old = t.h("p.pdf");
    t.put("p.pdf", "%PDF new");
    let before = t.records().len();
    let e = t.v.delete("p.pdf", Some(old), &Who::app()).unwrap_err();
    assert!(matches!(e, Error::Conflict(_)), "{e}");
    assert_eq!(t.records().len(), before);
}

#[test]
fn a_delete_that_fails_half_way_leaves_a_pdf_and_its_highlights_together() {
    let side = ".p.pdf.highlights.json";
    for (stuck, left) in [(side, true), ("p.pdf", false)] {
        let t = T::new(&[("p.pdf", "%PDF"), (side, "[]")]);
        let db = rusqlite::Connection::open(t._dir.path().join("data/history.db")).unwrap();
        db.execute_batch(&format!(
            "CREATE TRIGGER stuck BEFORE UPDATE OF seq ON changes \
             WHEN OLD.path = '{stuck}' AND OLD.kind = 'delete' AND NOT EXISTS \
             (SELECT 1 FROM changes WHERE path = OLD.path AND id > OLD.id) \
             BEGIN SELECT RAISE(ABORT, 'stuck'); END"
        ))
        .unwrap();
        t.v.delete("p.pdf", None, &Who::app()).unwrap_err();
        assert_eq!(t.path("p.pdf").exists(), left, "{stuck}");
        assert_eq!(t.path(side).exists(), left, "{stuck}");
        db.execute_batch("DROP TRIGGER stuck").unwrap();
        t.v.observe(side).unwrap();
        let last = t.records().into_iter().find(|r| r.path == side).unwrap();
        let kind = if left { Kind::Create } else { Kind::Delete };
        assert_eq!((last.kind, last.seq.is_some()), (kind, true), "{stuck}");
    }
}

#[test]
fn a_delete_of_a_pdf_names_its_folder_as_the_disk_does() {
    let t = T::new(&[
        ("Papers/p.pdf", "%PDF"),
        ("Papers/.p.pdf.highlights.json", "[]"),
    ]);
    t.v.delete("papers/p.pdf", None, &Who::app()).unwrap_err();
    assert!(t.path("Papers/p.pdf").exists());
    assert_eq!(t.text("Papers/.p.pdf.highlights.json"), "[]");
}

/// Counts the stamps of a note, and asks about an edit.
fn stamps(t: &T, judge: Option<crate::rules::Judge>) {
    let n = AtomicUsize::new(0);
    let stamper = move |saved: &Saved| {
        let n = n.fetch_add(1, Ordering::Relaxed);
        Ok(Some(format!("{}stamp {n}\n", saved.text)))
    };
    let rules = RuleSet::new(&[], judge).with_stamper(Some(Arc::new(stamper)));
    t.v.rules.set(Ok(rules));
}

#[test]
fn an_agent_writes_the_stamped_text_and_the_rules_see_it() {
    let t = T::new(&[("a.md", "one\n"), ("b.txt", "one\n")]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let judge = move |change: &Proposal| {
        log.lock().unwrap().push(change.after.clone().unwrap().text);
        Ok(Verdict::default())
    };
    stamps(&t, Some(Arc::new(judge)));
    let c = t.v.write("a.md", t.h("a.md"), b"two\n", &agent()).unwrap();
    assert_eq!(t.text("a.md"), "two\nstamp 0\n");
    assert_eq!(c.hash, Some(t.h("a.md")));
    let c = t.v.create("n.md", b"new\n", &agent()).unwrap();
    assert_eq!(t.text("n.md"), "new\nstamp 1\n");
    assert_eq!(c.hash, Some(t.h("n.md")));
    t.v.edit("a.md", t.h("a.md"), "two", "three", &agent())
        .unwrap();
    assert_eq!(t.text("a.md"), "three\nstamp 0\nstamp 2\n");
    t.v.write("b.txt", t.h("b.txt"), b"two\n", &agent())
        .unwrap();
    assert_eq!(t.text("b.txt"), "two\n");
    assert_eq!(
        seen.lock().unwrap().iter().flatten().collect::<Vec<_>>(),
        [
            "two\nstamp 0\n",
            "new\nstamp 1\n",
            "three\nstamp 0\nstamp 2\n",
            "two\n"
        ]
    );
}

#[test]
fn an_accepted_suggestion_lands_as_the_owner_saw_it() {
    let t = T::new(&[("a.md", "one\n")]);
    stamps(&t, Some(Arc::new(|_: &Proposal| Ok(asks("Mine.")))));
    let done =
        t.v.write_or_suggest("a.md", t.h("a.md"), "two\n", false, &agent());
    let Outcome::Suggested(s) = done.unwrap() else {
        panic!("the rule asks");
    };
    assert_eq!(s.text, "two\nstamp 0\n");
    t.v.accept_suggestion(s.id, &Who::app()).unwrap();
    assert_eq!(t.text("a.md"), "two\nstamp 0\n");
    let done = t.v.create_or_suggest("n.md", "new\n", &agent());
    let Outcome::Suggested(s) = done.unwrap() else {
        panic!("the rule asks");
    };
    t.v.accept_suggestion(s.id, &Who::app()).unwrap();
    assert_eq!(t.text("n.md"), "new\nstamp 1\n");
}

#[test]
fn a_stamp_that_fails_stops_the_agent() {
    let t = T::new(&[("a.md", "one\n")]);
    let rules = RuleSet::new(&[], None).with_stamper(Some(Arc::new(|_| Err("broken".into()))));
    t.v.rules.set(Ok(rules));
    let done = t.v.write("a.md", t.h("a.md"), b"two\n", &agent());
    assert!(matches!(done, Err(Error::Denied(why)) if why.contains("broken")));
    assert_eq!(t.text("a.md"), "one\n");
}

/// Waits out the pause and stamps each note that is due.
async fn stamp_due(t: &T) {
    t.v.stamps.pause().await;
    for (path, of) in t.v.stamps.due() {
        t.v.stamp_saved(&path, &of).unwrap();
    }
}

fn owner_writes(t: &T, rel: &str, text: &str) {
    t.v.write(rel, t.h(rel), text.as_bytes(), &Who::app())
        .unwrap();
}

/// Stamps each note with the text before, and keeps the saves that it saw.
fn log_stamps(t: &T) -> Arc<Mutex<Vec<Saved>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let stamper = move |saved: &Saved| {
        log.lock().unwrap().push(saved.clone());
        Ok(Some(format!("{}stamp\n", saved.text)))
    };
    let rules = RuleSet::new(&[], None).with_stamper(Some(Arc::new(stamper)));
    t.v.rules.set(Ok(rules));
    seen
}

#[tokio::test(start_paused = true)]
async fn the_owner_gets_the_stamps_in_a_second_write() {
    let t = T::new(&[("a.md", "one\n"), ("b.md", "one\n")]);
    let seen = log_stamps(&t);
    owner_writes(&t, "a.md", "two\n");
    tokio::time::advance(Duration::from_secs(4)).await;
    owner_writes(&t, "a.md", "three\n");
    tokio::time::advance(Duration::from_secs(4)).await;
    assert!(t.v.stamps.due().is_empty());
    assert_eq!(t.text("a.md"), "three\n");
    stamp_due(&t).await;
    assert_eq!(t.text("a.md"), "three\nstamp\n");
    let last = &t.records()[0];
    assert_eq!(
        (last.writer.as_str(), last.reason.as_deref()),
        ("app", Some("stamp"))
    );
    let saved = seen.lock().unwrap().pop().unwrap();
    assert_eq!(
        (saved.before.as_deref(), saved.agent),
        (Some("one\n"), None)
    );

    // The text is what it was before the saves.
    owner_writes(&t, "b.md", "two\n");
    owner_writes(&t, "b.md", "one\n");
    stamp_due(&t).await;
    assert_eq!(t.text("b.md"), "one\n");
    tokio::time::advance(Duration::from_secs(9)).await;
    assert!(t.v.stamps.due().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_save_while_the_script_runs_moves_the_stamp_and_keeps_the_text_before() {
    let t = T::new(&[]);
    let seen = log_stamps(&t);
    t.v.create("a.md", b"one\n", &Who::app()).unwrap();
    t.v.stamps.pause().await;
    let due = t.v.stamps.due();
    owner_writes(&t, "a.md", "two\n");
    t.v.stamp_saved(&due[0].0, &due[0].1).unwrap();
    assert_eq!(t.text("a.md"), "two\n");
    assert!(seen.lock().unwrap().is_empty());
    stamp_due(&t).await;
    assert_eq!(t.text("a.md"), "two\nstamp\n");
    assert_eq!(seen.lock().unwrap()[0].before, None);
}

#[tokio::test(start_paused = true)]
async fn the_stamp_of_the_owner_never_lands_on_the_text_of_another() {
    let t = T::new(&[("a.md", "one\n"), ("b.md", "one\n")]);
    owner_writes(&t, "a.md", "two\n");
    owner_writes(&t, "b.md", "two\n");
    t.v.write("a.md", t.h("a.md"), b"agent\n", &agent())
        .unwrap();
    t.v.delete("b.md", None, &Who::app()).unwrap();
    t.v.create("b.md", b"new\n", &Who::app()).unwrap();
    let seen = log_stamps(&t);
    stamp_due(&t).await;
    assert_eq!(t.text("a.md"), "agent\n");
    assert_eq!(t.text("b.md"), "new\nstamp\n");
    assert_eq!(seen.lock().unwrap()[0].before, None);
}

#[tokio::test(start_paused = true)]
async fn an_owner_who_takes_back_the_text_of_an_agent_gets_a_stamp() {
    let t = T::new(&[("a.md", "one\n"), ("b.md", "one\n"), ("c.md", "two\n")]);
    owner_writes(&t, "a.md", "two\n");
    t.v.write("a.md", t.h("a.md"), b"agent\n", &agent())
        .unwrap();
    t.v.write("a.md", t.h("a.md"), b"two\n", &agent()).unwrap();
    owner_writes(&t, "a.md", "one\n");
    owner_writes(&t, "b.md", "two\n");
    t.v.delete("b.md", None, &Who::app()).unwrap();
    t.v.rename("c.md", "b.md", &Who::app()).unwrap();
    let seen = log_stamps(&t);
    stamp_due(&t).await;
    assert_eq!(t.text("a.md"), "one\nstamp\n");
    assert_eq!(t.text("b.md"), "two\n");
    let before = seen.lock().unwrap()[0].before.clone();
    assert_eq!(before.as_deref(), Some("two\n"));
}

#[tokio::test(start_paused = true)]
async fn the_stamps_follow_a_rename_and_leave_other_writes() {
    let t = T::new(&[("d/a.md", "one\n"), ("b.md", "one\n"), ("c.md", "one\n")]);
    log_stamps(&t);
    owner_writes(&t, "d/a.md", "two\n");
    owner_writes(&t, "c.md", "two\n");
    rule(&t, |_| asks("Mine."));
    let done = t.v.rename_or_suggest("d/a.md", "d/e.md", &agent()).unwrap();
    let Outcome::Suggested(s) = done else {
        panic!("a rename asks");
    };
    t.v.accept_suggestion(s.id, &Who::app()).unwrap();
    t.v.rename("c.md", "c.txt", &Who::app()).unwrap();
    log_stamps(&t);
    let script = Who {
        reason: Some("extension".into()),
        ..Who::app()
    };
    t.v.write("b.md", t.h("b.md"), b"two\n", &script).unwrap();
    stamp_due(&t).await;
    assert_eq!(t.text("d/e.md"), "two\nstamp\n");
    assert_eq!(t.text("c.txt"), "two\n");
    assert_eq!(t.text("b.md"), "two\n");
}

#[tokio::test(start_paused = true)]
async fn sealed_history_keeps_armor_without_parsing_or_stamping() {
    let t = T::new(&[("ref.md", "[[Diary]]"), ("target.md", "")]);
    let v = &t.v;
    let app = Who::app();
    let stamps = log_stamps(&t);
    let path = "home/Diary.md.EnC";
    let body = "---\nstatus: todo\n---\n#private\n- [ ] secretword [[target]]\n";
    let base = v.create(path, body.as_bytes(), &app).unwrap().hash.unwrap();
    assert_eq!(
        v.read(path, &app).unwrap(),
        (body.as_bytes().to_vec(), base)
    );
    assert_eq!(v.index.list("home").unwrap()[0].path, path);
    assert_eq!(rnote_core::FileKind::of(path).as_str(), "sealed");
    assert_eq!(v.index.backlinks(path).unwrap().len(), 1);
    assert!(v.index.outlinks(path).unwrap().is_empty());
    assert!(v.index.tag_paths().unwrap().is_empty());
    assert!(
        v.index
            .search(&v.root, "secretword", 10)
            .unwrap()
            .is_empty()
    );
    let tasks = v.index.tasks(None).unwrap();
    assert!(tasks.notes.is_empty() && tasks.items.is_empty());
    v.create("Diary.md", b"plain", &app).unwrap();
    assert!(v.index.backlinks(path).unwrap().is_empty());
    assert_eq!(v.index.backlinks("Diary.md").unwrap().len(), 1);
    assert_eq!(
        v.index.resolve(path).unwrap(),
        rnote_core::Resolution::Found(path.into())
    );
    v.delete("Diary.md", None, &app).unwrap();
    assert_eq!(v.index.backlinks(path).unwrap().len(), 1);
    let change = v.write(path, base, b"new armor", &app).unwrap();
    assert_eq!(
        v.history.get(change.record).unwrap().unwrap().parent,
        Some(base)
    );
    assert_eq!(
        v.snapshot(&base.to_string(), &app).unwrap().as_deref(),
        Some(body)
    );
    assert!(matches!(
        v.write(path, base, b"stale", &app),
        Err(Error::Conflict(_))
    ));
    assert!(
        v.edit(path, change.hash.unwrap(), "new", "bad", &app)
            .is_err()
    );
    tokio::time::advance(Duration::from_secs(6)).await;
    assert!(v.stamps.due().is_empty());
    assert!(stamps.lock().unwrap().is_empty());
    assert!(v.rename(path, "plain.md", &app).is_err());
    v.rename(path, "new.md.enc", &app).unwrap();
    assert_eq!(t.text("new.md.enc"), "new armor");
    assert_eq!(v.index.backlinks("new.md.enc").unwrap().len(), 1);
    assert_eq!(t.text("ref.md"), "[[new]]");
    v.create("other.md", b"plain", &app).unwrap();
    v.rename("new.md.enc", "other.md.enc", &app).unwrap();
    assert_eq!(t.text("ref.md"), "[[other.md.enc]]");
    v.rename("other.md.enc", "new.md.enc", &app).unwrap();
    let gone = v.delete("new.md.enc", None, &app).unwrap();
    let encrypted = fs::read(t._dir.path().join("data/test-trash/new.md.enc")).unwrap();
    assert_eq!(encrypted, b"new armor");
    assert!(matches!(
        v.rollback(gone.record, &agent()),
        Err(Error::Denied(_))
    ));
    v.rollback(gone.record, &app).unwrap();
    assert_eq!(fs::read(t.path("new.md.enc")).unwrap(), encrypted);
    v.delete("new.md.enc", None, &app).unwrap();
    assert!(!t.path("new.md.enc").exists());
}

#[test]
fn sealed_large_saves_roll_back_without_a_snapshot() {
    let t = T::new(&[]);
    let app = Who::app();
    let path = "Diary.md.enc";
    let body = vec![b'x'; (1 << 20) + 1];
    let hash = t.v.create(path, &body, &app).unwrap().hash.unwrap();
    assert_eq!(t.v.read(path, &app).unwrap().0, body);
    assert_eq!(t.v.snapshot(&hash.to_string(), &app).unwrap(), None);
    let small = t.v.write(path, hash, b"small", &app).unwrap();
    t.v.rollback(small.record, &app).unwrap();
    assert_eq!(t.v.read(path, &app).unwrap().0, body);
    let gone = t.v.delete(path, None, &app).unwrap();
    t.v.rollback(gone.record, &app).unwrap();
    assert_eq!(t.v.read(path, &app).unwrap().0, body);
}

#[test]
fn oversized_text_is_listed_without_content_on_each_index_path() {
    let t = T::new(&[]);
    let path = "large.md";
    let limit = 64 << 20;
    assert!(crate::vault::reads_bytes(path, limit));
    assert!(!crate::vault::reads_bytes(path, limit + 1));
    let file = fs::File::create(t.path(path)).unwrap();
    file.set_len(limit + 1).unwrap();
    let listed = || {
        let row = t.v.index.file(path).unwrap().unwrap();
        assert_eq!(row.hash, rnote_core::Hash([0; 32]));
        assert_eq!(row.size, limit + 1);
        assert!(t.v.index.outlinks(path).unwrap().is_empty());
        assert!(
            t.v.index
                .search(&t.v.root, "oldbody", 10)
                .unwrap()
                .is_empty()
        );
    };
    t.v.pass_quick().unwrap();
    listed();
    stale_index(&t, path, b"[[old]]", &file.metadata().unwrap());
    t.v.pass_quick().unwrap();
    listed();
    t.put(path, "oldbody [[old]]");
    t.v.observe(path).unwrap();
    assert_eq!(t.v.index.outlinks(path).unwrap().len(), 1);
    assert_eq!(t.v.index.search(&t.v.root, "oldbody", 10).unwrap().len(), 1);
    assert_ne!(
        t.v.index.file(path).unwrap().unwrap().hash,
        rnote_core::Hash([0; 32])
    );
    file.set_len(limit + 1).unwrap();
    let change = t.v.observe(path).unwrap().expect("notify open tabs");
    let record = t.v.history.get(change).unwrap().unwrap();
    assert_eq!(record.kind, Kind::Write);
    assert!(record.new.is_none());
    listed();
    t.v.reindex(path).unwrap();
    listed();
    file.set_len(5).unwrap();
    let change = t.v.observe(path).unwrap().expect("reload open tabs");
    assert_eq!(t.v.history.get(change).unwrap().unwrap().kind, Kind::Write);
}

#[test]
fn recovery_keeps_an_oversized_replacement_after_an_interrupted_delete() {
    let t = T::new(&[("note.md", "old")]);
    let id = t.pending(Kind::Delete, "note.md", None, Some(hash(b"old")), None);
    let file = fs::File::create(t.path("note.md")).unwrap();
    let size = (64 << 20) + 1;
    file.set_len(size).unwrap();
    assert_eq!(t.v.recover().unwrap().kept, [id]);
    assert_eq!(file.metadata().unwrap().len(), size);
    assert_eq!(
        t.v.index.file("note.md").unwrap().unwrap().hash,
        Hash([0; 32])
    );
}

#[test]
fn oversized_files_refuse_reads_but_agents_can_rename_and_delete_them() {
    let t = T::new(&[]);
    let size = (64 << 20) + 1;
    rule(&t, |change| {
        assert!(change.before.as_ref().unwrap().text.is_none());
        assert!(change.after.as_ref().is_none_or(|file| file.text.is_none()));
        Verdict {
            allowed: true,
            ..Default::default()
        }
    });
    for path in ["movie.bin", "large.md"] {
        let file = fs::File::create(t.path(path)).unwrap();
        file.set_len(size).unwrap();
        for who in [agent(), Who::app()] {
            assert!(matches!(t.v.read(path, &who), Err(Error::Bad(why)) if why.contains("64 MiB")));
        }
        let to = format!("moved-{path}");
        let moved = t.v.rename(path, &to, &agent()).unwrap();
        assert_eq!(fs::metadata(t.path(&to)).unwrap().len(), size);
        if path == "large.md" {
            t.v.rollback(moved.record, &agent()).unwrap();
            assert_eq!(fs::metadata(t.path(path)).unwrap().len(), size);
            t.v.rename(path, &to, &agent()).unwrap();
        }
        assert!(matches!(
            t.v.delete(&to, Some(hash(b"stale")), &agent()),
            Err(Error::Conflict(_))
        ));
        t.v.delete(&to, None, &agent()).unwrap();
        assert!(!t.path(&to).exists());
        assert_eq!(
            fs::metadata(t._dir.path().join("data/test-trash").join(&to))
                .unwrap()
                .len(),
            size
        );
    }
}

#[test]
fn a_huge_sealed_file_is_listed_and_never_read() {
    let t = T::new(&[]);
    let path = "backup.tar.enc";
    let huge = std::fs::File::create(t.path(path)).unwrap();
    huge.set_len(crate::vault::MAX_SEALED + 1).unwrap();
    assert_eq!(t.v.observe(path).unwrap(), None);
    let row = t.v.index.file(path).unwrap().unwrap();
    assert_eq!(row.hash, rnote_core::Hash([0; 32]));
    assert!(
        matches!(t.v.read(path, &Who::app()), Err(Error::Bad(reason)) if reason == "rnote cannot open this file.")
    );
    huge.set_len(5).unwrap();
    assert!(t.v.observe(path).unwrap().is_some());
    huge.set_len(crate::vault::MAX_SEALED + 1).unwrap();
    assert_eq!(t.v.observe(path).unwrap(), None);
    std::fs::remove_file(t.path(path)).unwrap();
    t.v.observe(path).unwrap();
    assert!(t.v.index.file(path).unwrap().is_none());
}

#[test]
fn sealed_agent_operations_never_reach_rules_or_cards() {
    let path = "Diary.md.EnC";
    let t = T::new(&[("ref.md", "[[Diary]]")]);
    rule(&t, |_| panic!("rule saw a sealed operation"));
    let v = &t.v;
    let app = Who::app();
    let a = agent();
    let change = v.create(path, b"armor", &app).unwrap();
    let base = change.hash.unwrap();
    let denied = |e: Error| {
        assert!(
            matches!(e, Error::Denied(ref msg) if msg.contains("encrypted")),
            "{e}"
        )
    };
    denied(v.read(path, &a).unwrap_err());
    denied(
        v.write_or_suggest(path, base, "edit", false, &a)
            .unwrap_err(),
    );
    denied(v.edit_or_suggest(path, base, "armor", "", &a).unwrap_err());
    denied(v.create_or_suggest("new.enc", "new", &a).unwrap_err());
    denied(v.rename_or_suggest("ref.md", "new.enc", &a).unwrap_err());
    denied(v.rename_or_suggest(path, "a.md", &a).unwrap_err());
    denied(v.delete_or_suggest(path, None, &a).unwrap_err());
    denied(v.rollback(change.record, &a).unwrap_err());
    assert!(matches!(
        v.snapshot(&base.to_string(), &a),
        Err(Error::Denied(_))
    ));
    let moved = v.rename(path, "other.enc", &app).unwrap();
    let group = v.history.group(moved.group).unwrap();
    assert_eq!(group.len(), 2);
    denied(v.rollback(group[1].id, &a).unwrap_err());
    v.rollback(group[1].id, &app).unwrap();
    assert_eq!(t.text(path), "armor");
    assert!(v.suggestions(None, &app).unwrap().is_empty());
}

#[test]
fn sealed_rename_keeps_trailing_dots_and_spaces_in_links() {
    for name in ["Diary.md.enc.", "Diary.md.enc "] {
        let t = T::new(&[("ref.md", "[[Diary]]")]);
        let app = Who::app();
        t.v.create("Diary.md.enc", b"armor", &app).unwrap();
        t.v.rename("Diary.md.enc", name, &app).unwrap();
        assert_eq!(t.text("ref.md"), format!("[[{name}]]"));
    }
}

const ARMOR: &str = include_str!("../../rnote-seal/tests/armor_scrypt.txt");

#[test]
fn seal_note_checks_source_target_and_owner() {
    let t = T::new(&[("a.md", "first")]);
    let seal = |who: &Who| t.v.seal_note("a.md", hash(b"first"), ARMOR, who);
    assert!(seal(&Who::agent("bot", None)).is_err());
    t.put("a.md", "outside");
    assert!(seal(&Who::app()).is_err());
    assert!(!t.path("a.md.enc").exists());
    assert_eq!(t.text("a.md"), "outside");
    t.put("a.md", "first");
    t.put("a.md.enc", "taken");
    assert!(seal(&Who::app()).is_err());
    assert_eq!(t.text("a.md.enc"), "taken");
    assert_eq!(t.text("a.md"), "first");
    fs::remove_file(t.path("a.md.enc")).unwrap();
    seal(&Who::app()).unwrap();
    assert_eq!(t.text("a.md.enc"), ARMOR);
    assert!(!t.path("a.md").exists());
    assert!(t.v.index.file("a.md").unwrap().is_none());
    assert!(t.v.index.file("a.md.enc").unwrap().is_some());
}

#[test]
fn seal_note_purges_only_unshared_bytes() {
    let rare = "rarequokka7283";
    let t = T::new(&[("a.md", "shared"), ("b.md", "shared")]);
    t.v.write("a.md", hash(b"shared"), rare.as_bytes(), &Who::app())
        .unwrap();
    t.v.record_presence("bot", "a.md", "read", None);
    let data = t._dir.path().join("data");
    fs::write(data.join("store/pack.db.bad-123"), rare).unwrap();
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    assert!(t.v.presence(&Who::app()).unwrap().is_empty());
    assert!(t.v.history.list(Some("a.md"), 100).unwrap().is_empty());
    assert_eq!(t.v.store.get(&hash(b"shared")).unwrap(), b"shared");
    assert!(!t.v.store.has(&hash(rare.as_bytes())));
    assert_data_omits(&t, rare);
}

#[test]
fn seal_note_recovers_at_every_step() {
    for stop in 1..=16 {
        let t = T::new(&[("a.md", "age")]);
        crate::write::seal::STOP.set(stop);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
                .unwrap();
        }));
        crate::write::seal::STOP.set(0);
        assert!(result.is_err(), "step {stop}");
        let t = t.reopen();
        assert_ne!(t.path("a.md").exists(), t.path("a.md.enc").exists());
        if t.path("a.md").exists() {
            assert_eq!(t.text("a.md"), "age");
        } else {
            assert_eq!(t.text("a.md.enc"), ARMOR);
            assert!(!t.v.store.has(&hash(b"age")));
        }
        assert!(crate::vault::temp_files(&t.v.root).is_empty());
    }
}

#[test]
fn purge_versions_requires_current_armor_and_owner() {
    let t = T::new(&[("x.md.enc", "older"), ("y.md.enc", "other")]);
    let purge = |base, who: &Who| t.v.purge_versions(vec![("x.md.enc".into(), base)], who);
    assert_eq!(purge(t.h("x.md.enc"), &Who::app()).unwrap(), ["x.md.enc"]);
    t.v.write("x.md.enc", hash(b"older"), ARMOR.as_bytes(), &Who::app())
        .unwrap();
    let current = t.h("x.md.enc");
    assert!(purge(current, &Who::agent("bot", None)).is_err());
    assert_eq!(purge(hash(b"older"), &Who::app()).unwrap(), ["x.md.enc"]);
    assert!(t.v.store.has(&hash(b"older")));
    assert!(purge(current, &Who::app()).unwrap().is_empty());
    assert!(t.v.store.has(&current) && t.v.store.has(&hash(b"other")));
    assert!(!t.v.store.has(&hash(b"older")));
}

#[test]
fn seal_note_drops_approvals_for_the_source_and_destination() {
    let t = T::new(&[("a.md", "one"), ("b.md", "two")]);
    rule(&t, |_| asks("Review?"));
    let card = suggested(t.v.edit_or_suggest("a.md", t.h("a.md"), "one", "three", &agent()));
    let other = suggested(t.v.edit_or_suggest("b.md", t.h("b.md"), "two", "four", &agent()));
    t.v.queue_suggestion(
        crate::write::Card {
            act: SuggestedAct::Rename { to: "a.md".into() },
            path: "b.md",
            base: Some(t.h("b.md")),
            text: "",
        },
        &agent(),
        vec![],
        false,
    )
    .unwrap();
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    assert!(t.v.accept_suggestion(card.id, &Who::app()).is_err());
    assert_eq!(t.v.suggestions(None, &Who::app()).unwrap().len(), 1);
    assert!(t.v.lock_collab().get_suggestion(other.id).is_some());
}

#[test]
fn seal_note_replay_keeps_a_new_file_at_the_old_path() {
    let t = T::new(&[("a.md", "age")]);
    crate::write::seal::STOP.set(9);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
                .unwrap();
        }))
        .is_err()
    );
    crate::write::seal::STOP.set(0);
    assert!(!t.path("a.md").exists());
    t.put("a.md", "another file");
    t.v.observe("a.md").unwrap();
    let t = t.reopen();
    assert!(t.v.index.file("a.md").unwrap().is_some());
    assert_eq!(t.text("a.md"), "another file");
    assert_eq!(t.text("a.md.enc"), ARMOR);
    assert!(!t.v.store.has(&hash(b"age")));
}

#[test]
fn seal_note_restores_the_source_when_the_index_refuses() {
    let t = T::new(&[("a.md", "age")]);
    let db = rusqlite::Connection::open(t._dir.path().join("data/index.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stuck BEFORE DELETE ON files BEGIN SELECT RAISE(ABORT,'stuck'); END",
    )
    .unwrap();
    assert!(
        t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
            .is_err()
    );
    assert_eq!(t.text("a.md"), "age");
    assert!(!t.path("a.md.enc").exists());
    assert!(t.v.store.has(&hash(b"age")));
    assert!(t.v.index.file("a.md").unwrap().is_some());
}

#[test]
fn sealing_a_linked_note_purges_both_texts_of_a_running_rename() {
    for delayed in [false, true] {
        let t = T::new(&[
            ("a.md", "target"),
            ("ref.md", "secret [[a]]"),
            ("other.md", "[[a]]"),
        ]);
        ERROR_AT_STEP.set(true);
        STOP_AT.set(8);
        let result = t.v.rename("a.md", "b.md", &Who::app());
        ERROR_AT_STEP.set(false);
        assert!(matches!(result, Err(Error::Io(_))));
        let texts = [hash(b"secret [[a]]"), hash(b"secret [[b]]")];
        assert!(texts.iter().all(|h| t.v.store.has(h)));
        let db = delayed.then(|| stuck_purge(&t));
        let (_, pending) =
            t.v.seal_note("ref.md", t.h("ref.md"), ARMOR, &Who::app())
                .unwrap();
        assert_eq!(pending, delayed);
        if let Some(db) = db {
            t.v.recover().unwrap();
            db.execute_batch("DROP TRIGGER stuck").unwrap();
        }
        let t = t.reopen();
        assert!(texts.iter().all(|h| !t.v.store.has(h)));
        t.v.recover().unwrap();
        assert_eq!(t.text("ref.md.enc"), ARMOR);
        assert_eq!(t.text("other.md"), "[[b]]");
    }
}

#[test]
fn seal_note_reports_a_pending_purge_and_finishes_on_reopen() {
    let t = T::new(&[("a.md", "age")]);
    let db = stuck_purge(&t);
    let result = t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app());
    assert_eq!(result.unwrap(), (hash(ARMOR.as_bytes()), true));
    assert_eq!(t.text("a.md.enc"), ARMOR);
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    drop(db);
    let t = t.reopen();
    assert!(!t.v.store.has(&hash(b"age")));
}

#[test]
fn seal_note_follows_renames_and_unpublished_writes_but_stops_at_reuse() {
    let t = T::new(&[("first.md", "oldest")]);
    t.v.rename("first.md", "a.md", &Who::app()).unwrap();
    t.v.create("first.md", b"unrelated", &Who::app()).unwrap();
    unpublished_write(&t, "a.md", "age");
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    assert!(t.v.history.list(Some("a.md"), 100).unwrap().is_empty());
    assert_eq!(t.v.history.list(Some("first.md"), 100).unwrap().len(), 1);
    assert!(t.v.store.has(&hash(b"unrelated")));
    assert!(!t.v.store.has(&hash(b"oldest")));
}

fn stuck_purge(t: &T) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(t._dir.path().join("data/history.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stuck BEFORE DELETE ON changes BEGIN SELECT RAISE(ABORT,'stuck'); END",
    )
    .unwrap();
    db
}

#[test]
fn a_pending_purge_finishes_after_the_new_note_changed_or_went_away() {
    for gone in [false, true] {
        let t = T::new(&[("a.md", "age")]);
        let db = stuck_purge(&t);
        let (sealed, pending) =
            t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
                .unwrap();
        assert!(pending);
        db.execute_batch("DROP TRIGGER stuck").unwrap();
        drop(db);
        if gone {
            fs::remove_file(t.path("a.md.enc")).unwrap();
        } else {
            t.v.write("a.md.enc", sealed, b"edited", &Who::app())
                .unwrap();
        }
        let t = t.reopen();
        assert!(!t.v.store.has(&hash(b"age")));
        assert!(!t._dir.path().join("data/purging.json").exists());
        assert_eq!(t.path("a.md.enc").exists(), !gone);
        assert!(!t.path("a.md").exists());
    }
}

#[test]
fn a_pending_purge_of_versions_finishes_after_an_edit() {
    let t = T::new(&[("x.md.enc", "older")]);
    t.v.write("x.md.enc", hash(b"older"), ARMOR.as_bytes(), &Who::app())
        .unwrap();
    let db = stuck_purge(&t);
    let current = t.h("x.md.enc");
    assert!(
        t.v.purge_versions(vec![("x.md.enc".into(), current)], &Who::app())
            .is_err()
    );
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    drop(db);
    t.v.write("x.md.enc", current, b"edited", &Who::app())
        .unwrap();
    let t = t.reopen();
    assert!(!t.v.store.has(&hash(b"older")));
    assert_eq!(t.text("x.md.enc"), "edited");
}

#[test]
fn the_next_seal_finishes_a_pending_purge() {
    let t = T::new(&[("a.md", "age"), ("b.md", "two")]);
    let db = stuck_purge(&t);
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    assert!(
        t.v.seal_note("b.md", t.h("b.md"), ARMOR, &Who::app())
            .is_err()
    );
    assert_eq!(t.text("b.md"), "two");
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    t.v.seal_note("b.md", t.h("b.md"), ARMOR, &Who::app())
        .unwrap();
    assert!(!t.v.store.has(&hash(b"age")) && !t.v.store.has(&hash(b"two")));
}

#[test]
fn a_damaged_purge_marker_does_not_close_the_vault() {
    let t = T::new(&[("a.md", "age")]);
    let marker = t._dir.path().join("data/purging.json");
    fs::write(&marker, "{").unwrap();
    let t = t.reopen();
    assert_eq!(t.text("a.md"), "age");
    assert!(marker.exists());
    assert!(
        t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
            .is_err()
    );
    assert_eq!(t.text("a.md"), "age");
}

#[test]
fn one_purge_drops_the_versions_of_many_notes_and_names_those_it_kept() {
    let names = ["a.md.enc", "b.md.enc", "c.md.enc"];
    let t = T::new(&[
        ("a.md.enc", "old a"),
        ("b.md.enc", "old b"),
        ("c.md.enc", "old c"),
    ]);
    let mut notes = vec![];
    for name in names {
        t.v.write(name, t.h(name), ARMOR.as_bytes(), &Who::app())
            .unwrap();
        notes.push((name.to_owned(), t.h(name)));
    }
    t.v.write("c.md.enc", t.h("c.md.enc"), b"edited", &Who::app())
        .unwrap();
    assert_eq!(
        t.v.purge_versions(notes, &Who::app()).unwrap(),
        ["c.md.enc"]
    );
    assert!(!t.v.store.has(&hash(b"old a")) && !t.v.store.has(&hash(b"old b")));
    assert!(t.v.store.has(&hash(b"old c")));
}

fn crash_at(t: &T, stop: usize) {
    crash_on(t, "a.md", stop);
}

fn crash_on(t: &T, path: &str, stop: usize) {
    crate::write::seal::STOP.set(stop);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.v.seal_note(path, t.h(path), ARMOR, &Who::app()).unwrap();
    }));
    crate::write::seal::STOP.set(0);
    assert!(result.is_err(), "step {stop}");
}

#[test]
fn a_delete_outside_during_a_crashed_lock_never_blocks_the_next_lock() {
    for stop in 1..=5 {
        for new_note in [false, true] {
            let t = T::new(&[("a.md", "age"), ("b.md", "two")]);
            crash_at(&t, stop);
            fs::remove_file(t.path("a.md")).unwrap();
            let linked = t.path("a.md.enc").exists();
            if new_note {
                t.put("a.md", "another");
            }
            let t = t.reopen();
            assert_eq!(t.path("a.md.enc").exists(), linked, "step {stop}");
            assert_eq!(t.path("a.md").exists(), new_note);
            if linked && !new_note {
                assert!(!t.v.store.has(&hash(b"age")));
            }
            t.v.seal_note("b.md", t.h("b.md"), ARMOR, &Who::app())
                .unwrap();
            assert!(crate::vault::temp_files(&t.v.root).is_empty());
        }
    }
}

#[test]
fn a_second_crash_during_seal_cleanup_leaves_the_sync_in_a_stage() {
    let t = T::new(&[("a.md", "age")]);
    crash_at(&t, 3);
    AFTER_CHECK.set(Some(sync_note));
    crate::write::seal::STOP.set(1);
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.v.retry_purge(true)));
    assert!(crash.is_err());
    assert!(crate::vault::temp_files(&t.v.root).is_empty());
    let t = t.reopen();
    t.v.recover().unwrap();
    assert_eq!(t.text("a.md"), "age");
    assert_eq!(t.text("a.md.enc"), "synced");
    assert_eq!(fs::read_dir(&t.v.root).unwrap().count(), 2);
}

#[test]
fn seal_recovery_keeps_a_sync_during_cleanup() {
    let t = T::new(&[("a.md", "age")]);
    crash_at(&t, 3);
    AFTER_CHECK.set(Some(sync_note));
    let t = t.reopen();
    assert_eq!(t.text("a.md"), "age");
    assert_eq!(t.text("a.md.enc"), "synced");
    assert!(crate::vault::temp_files(&t.v.root).is_empty());
}

#[test]
fn seal_recovery_keeps_an_in_place_sync_of_the_target() {
    for stop in [6, 3] {
        let t = T::new(&[("a.md", "age")]);
        crash_at(&t, stop);
        assert!(t.path("a.md.enc").exists());
        t.put("a.md.enc", "synced armor");
        let t = t.reopen();
        assert_eq!(t.text("a.md"), "age");
        assert_eq!(t.text("a.md.enc"), "synced armor");
        assert!(crate::vault::temp_files(&t.v.root).is_empty());
    }
}

#[test]
fn a_moved_note_comes_back_beside_a_new_one_when_the_sealed_file_is_gone() {
    let t = T::new(&[("a.md", "age")]);
    crash_at(&t, 6);
    assert!(!t.path("a.md").exists());
    fs::remove_file(t.path("a.md.enc")).unwrap();
    t.put("a.md", "another");
    let t = t.reopen();
    assert_eq!(t.text("a.md"), "another");
    assert_eq!(t.text("a (recovered 1).md"), "age");
    assert!(!t._dir.path().join("data/sealing.json").exists());
}

#[test]
fn a_lock_purges_versions_from_before_an_undone_delete() {
    let t = T::new(&[("a.md", "oldest")]);
    t.v.write("a.md", hash(b"oldest"), b"age", &Who::app())
        .unwrap();
    t.v.delete("a.md", None, &Who::app()).unwrap();
    let id = t.v.history.last_at("a.md").unwrap().unwrap().id;
    t.v.rollback(id, &Who::app()).unwrap();
    assert_eq!(t.text("a.md"), "age");
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    let trash = t._dir.path().join("data/test-trash");
    assert_eq!(fs::read(trash.join("a.md")).unwrap(), b"age");
    assert_eq!(fs::read_dir(&trash).unwrap().count(), 1);
    assert!(!t.v.store.has(&hash(b"age")) && !t.v.store.has(&hash(b"oldest")));
    assert!(t.v.history.list(Some("a.md"), 100).unwrap().is_empty());
}

#[test]
fn a_lock_purges_unclear_records_and_keeps_an_earlier_note_with_the_name() {
    let t = T::new(&[("a.md", "first note")]);
    t.v.delete("a.md", None, &Who::app()).unwrap();
    t.v.create("a.md", b"one", &Who::app()).unwrap();
    for (text, state) in [("two", State::Kept), ("three", State::Aborted)] {
        t.v.write("a.md", t.h("a.md"), text.as_bytes(), &Who::app())
            .unwrap();
        let id = t.v.history.last_at("a.md").unwrap().unwrap().id;
        t.v.history.set_state(id, state).unwrap();
    }
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    for gone in ["one", "two", "three"] {
        assert!(!t.v.store.has(&hash(gone.as_bytes())), "{gone}");
    }
    assert!(t.v.store.has(&hash(b"first note")));
}

#[test]
fn a_waiting_purge_retries_without_a_restart_and_takes_the_late_delete() {
    let t = T::new(&[("a.md", "age")]);
    let db = stuck_purge(&t);
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    t.v.observe("a.md").unwrap();
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    t.v.after_write();
    assert!(t.v.store.has(&hash(b"age")));
    t.v.retry_purge(true);
    assert!(!t.v.store.has(&hash(b"age")));
    assert!(t.v.history.list(Some("a.md"), 100).unwrap().is_empty());
}

#[test]
fn a_lock_keeps_the_records_of_other_notes_that_started_with_the_same_text() {
    let t = T::new(&[]);
    let start = |text: &str| {
        t.v.create("a.md", b"", &Who::app()).unwrap();
        t.v.write("a.md", hash(b""), text.as_bytes(), &Who::app())
            .unwrap();
    };
    start("moved note");
    t.v.rename("a.md", "b.md", &Who::app()).unwrap();
    start("");
    t.v.delete("a.md", None, &Who::app()).unwrap();
    start("deleted note");
    t.v.delete("a.md", None, &Who::app()).unwrap();
    start("locked note");
    let before = t.v.history.list(None, 100).unwrap().len();
    t.v.seal_note("a.md", t.h("a.md"), ARMOR, &Who::app())
        .unwrap();
    assert!(t.v.store.has(&hash(b"moved note")) && t.v.store.has(&hash(b"deleted note")));
    assert!(!t.v.store.has(&hash(b"locked note")));
    // Its create and its first write go, and the sealed file gets one record.
    assert_eq!(t.v.history.list(None, 100).unwrap().len(), before - 2 + 1);
}

#[test]
fn a_moved_folder_never_blocks_the_next_lock_and_leaves_no_clear_text() {
    for stop in 1..=9 {
        for then in ["gone", "moved", "linked", "replaced"] {
            let gone = then == "gone";
            let t = T::new(&[("sub/a.md", "age"), ("b.md", "two")]);
            crash_on(&t, "sub/a.md", stop);
            if gone {
                fs::remove_dir_all(t.path("sub")).unwrap();
            } else {
                fs::rename(t.path("sub"), t.path("new")).unwrap();
                match then {
                    "linked" => std::os::unix::fs::symlink(t.path("new"), t.path("sub")).unwrap(),
                    "replaced" => fs::create_dir(t.path("sub")).unwrap(),
                    _ => {}
                }
            }
            let t = t.reopen();
            let (clear, sealed) = (t.path("new/a.md"), t.path("new/a.md.enc"));
            assert_eq!(
                clear.exists() || sealed.exists(),
                !gone,
                "step {stop} {then}"
            );
            assert!(!(clear.exists() && sealed.exists()), "step {stop} {then}");
            for entry in fs::read_dir(t.path("new")).into_iter().flatten() {
                let name = entry.unwrap().file_name();
                assert!(
                    name == "a.md" || name == "a.md.enc",
                    "{name:?} at step {stop} {then}"
                );
            }
            t.v.pass_quick().unwrap();
            if sealed.exists() {
                assert!(!t.v.store.has(&hash(b"age")), "step {stop} {then}");
                assert!(t.v.index.file("sub/a.md").unwrap().is_none());
                assert!(t.v.history.list(Some("sub/a.md"), 9).unwrap().is_empty());
            }
            t.v.seal_note("b.md", t.h("b.md"), ARMOR, &Who::app())
                .unwrap();
        }
    }
}

#[test]
fn a_loop_at_the_old_name_cannot_stop_a_committed_lock() {
    let t = T::new(&[("a.md", "private")]);
    crash_at(&t, 8);
    std::os::unix::fs::symlink("a.md", t.path("a.md")).unwrap();
    let t = t.reopen();
    assert!(!t.v.purge_pending());
    assert!(!t.v.store.has(&hash(b"private")));
    assert_eq!(t.text("a.md.enc"), ARMOR);
    assert!(t.path("a.md").is_symlink());
}

#[test]
fn a_blocked_path_cannot_stop_a_committed_purge_or_redirect_a_copy() {
    for part in [true, false] {
        for obstruction in ["link", "directory", "linked parent", "file parent"] {
            let t = T::new(&[("sub/a.md", "private"), ("b.md", "other")]);
            let path = if part { "sub/a.md" } else { "sub/a.md.enc" };
            let large = "x".repeat(1024 * 1024);
            let sealed = if part {
                let note = format!("{large}\n```secret\n{ARMOR}```");
                t.v.seal_part(path, t.h(path), &note, &Who::app()).unwrap()
            } else {
                let db = stuck_purge(&t);
                let armor = ARMOR.replacen('\n', &format!("\n{large}\n"), 1);
                let (sealed, pending) =
                    t.v.seal_note("sub/a.md", t.h("sub/a.md"), &armor, &Who::app())
                        .unwrap();
                assert!(pending);
                db.execute_batch("DROP TRIGGER stuck").unwrap();
                sealed
            };
            fs::remove_file(t.path(path)).unwrap();
            let outside = t._dir.path().join("outside");
            fs::create_dir(&outside).unwrap();
            let other = outside.join("a.md");
            fs::write(&other, "untouched").unwrap();
            let parent = obstruction.ends_with("parent");
            if parent {
                fs::remove_dir(t.path("sub")).unwrap();
            }
            match obstruction {
                "link" => std::os::unix::fs::symlink(&other, t.path(path)).unwrap(),
                "directory" => fs::create_dir(t.path(path)).unwrap(),
                "linked parent" => std::os::unix::fs::symlink(&outside, t.path("sub")).unwrap(),
                _ => t.put("sub", "blocked"),
            }
            let t = t.reopen();
            t.v.recover().unwrap();
            assert!(!t.v.purge_pending(), "{obstruction}, part {part}");
            assert!(!t.v.store.has(&hash(b"private")));
            assert_eq!(fs::read_to_string(other).unwrap(), "untouched");
            assert_eq!(fs::read_dir(outside).unwrap().count(), 1);
            let copy = if part {
                "a (recovered 1).md"
            } else {
                "a.md (recovered 1).enc"
            };
            assert_eq!(
                t.h(&format!("{}{copy}", if parent { "" } else { "sub/" })),
                sealed
            );
            t.v.seal_note("b.md", t.h("b.md"), ARMOR, &Who::app())
                .unwrap();
        }
    }
}

#[test]
fn a_waiting_purge_finishes_after_its_folder_is_gone() {
    let t = T::new(&[("sub/a.md", "age")]);
    let db = stuck_purge(&t);
    let (_, pending) =
        t.v.seal_note("sub/a.md", t.h("sub/a.md"), ARMOR, &Who::app())
            .unwrap();
    assert!(pending);
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    fs::rename(t.path("sub"), t.path("new")).unwrap();
    std::os::unix::fs::symlink(t.path("new"), t.path("sub")).unwrap();
    t.v.retry_purge(true);
    assert!(!t.v.store.has(&hash(b"age")));
    assert!(t.path("new/a.md.enc").exists());
}

#[test]
fn a_folder_that_moves_during_a_lock_keeps_the_marker_for_the_next_try() {
    for then in ["gone", "linked", "replaced"] {
        let t = T::new(&[("sub/a.md", "age")]);
        crash_on(&t, "sub/a.md", 6);
        fs::rename(t.path("sub"), t.path("new")).unwrap();
        match then {
            "linked" => std::os::unix::fs::symlink(t.path("new"), t.path("sub")).unwrap(),
            "replaced" => fs::create_dir(t.path("sub")).unwrap(),
            _ => {}
        }
        assert!(t.v.finish_live().is_err());
        t.v.retry_purge(true);
        let names: Vec<_> = fs::read_dir(t.path("new"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.md.enc"]);
        assert!(!t.v.store.has(&hash(b"age")));
    }
}

#[test]
fn a_lock_whose_folder_leaves_the_vault_is_an_error_and_blocks_nothing() {
    for file in [false, true] {
        let t = T::new(&[("sub/a.md", "age"), ("b.md", "two")]);
        crash_on(&t, "sub/a.md", 6);
        fs::remove_dir_all(t.path("sub")).unwrap();
        if file {
            fs::write(t.path("sub"), "").unwrap();
        }
        assert!(t.v.finish_live().is_err());
        t.v.seal_note("b.md", t.h("b.md"), ARMOR, &Who::app())
            .unwrap();
    }
}

#[test]
fn a_waiting_purge_of_versions_finishes_when_a_link_has_the_folder_name() {
    let t = T::new(&[("sub/a.md.enc", "older")]);
    let path = "sub/a.md.enc";
    t.v.write(path, hash(b"older"), ARMOR.as_bytes(), &Who::app())
        .unwrap();
    let db = stuck_purge(&t);
    let notes = vec![(path.to_owned(), t.h(path))];
    assert!(t.v.purge_versions(notes, &Who::app()).is_err());
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    fs::rename(t.path("sub"), t.path("new")).unwrap();
    std::os::unix::fs::symlink(t.path("new"), t.path("sub")).unwrap();
    t.v.retry_purge(true);
    assert!(!t.v.store.has(&hash(b"older")));
}

#[test]
fn secret_fences_merge_as_units() {
    use crate::write::{merge_three_way, rebase};
    let part = |s: &str| {
        format!(
            "```secret\n-----BEGIN AGE ENCRYPTED FILE-----\n{s}\n-----END AGE ENCRYPTED FILE-----\n```"
        )
    };
    let (a, b, c) = (part("YWJj"), part("YmNk"), part("Y2Rl"));
    assert!(rebase(&a, &b, "BEGIN AGE").is_err());
    let merged = merge_three_way(&a, &b, &c).unwrap();
    assert!(merged.contains(&b) && merged.contains(&c));
    assert_eq!(rnote_core::secret_parts(&merged).len(), 2);
    let base = format!("before\n{a}\nafter");
    let cur = format!("changed\n{b}\nafter");
    let proposed = format!("before\n{c}\nlast");
    let both = merge_three_way(&base, &cur, &proposed).unwrap();
    assert_eq!(both, format!("changed\n{b}\n{c}\nlast"));
    // Only one side changed the part, which ends the note with no line end.
    let (longer, want) = (format!("{a}\nnew"), format!("{b}\nnew"));
    assert_eq!(merge_three_way(&a, &b, &longer).as_ref(), Ok(&want));
    assert_eq!(merge_three_way(&a, &longer, &b).as_ref(), Ok(&want));
    // A deleted part never comes back as a copy of the next one.
    let d = part("ZGVm");
    let gone = merge_three_way(
        &format!("{a}\n\n{b}\n"),
        &format!("{a}\n\n{d}\n"),
        &format!("{b}\n\n{c}\n"),
    );
    assert!(gone.is_err() || gone.is_ok_and(|t| t.matches(&b).count() < 2));
    assert_eq!(rebase(&base, &cur, "after"), Ok(cur.len() - 5));
    assert!(rebase(&base, &cur, &b).is_err());
}

#[test]
fn secret_part_purge_replays_and_scrubs_data() {
    let rare = "rarequokka7283";
    let note = format!("above\n```secret\n{}\n```\nbelow", ARMOR.trim_end());
    for stop in 0..=7 {
        let t = T::new(&[("a.md", rare)]);
        t.v.write("a.md", t.h("a.md"), note.as_bytes(), &Who::app())
            .unwrap();
        let now = t.h("a.md");
        let purge = |base, who: &Who| t.v.purge_versions(vec![("a.md".into(), base)], who);
        assert!(purge(now, &Who::agent("bot", None)).is_err());
        assert_eq!(purge(hash(rare.as_bytes()), &Who::app()).unwrap(), ["a.md"]);
        crate::write::seal::STOP.set(stop);
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| purge(now, &Who::app())));
        crate::write::seal::STOP.set(0);
        if stop == 0 {
            assert!(result.unwrap().unwrap().is_empty());
        } else {
            assert!(result.is_err());
        }
        let t = t.reopen();
        assert_eq!(t.text("a.md"), note);
        assert!(t.v.store.has(&now));
        assert!(!t.v.store.has(&hash(rare.as_bytes())));
        assert_data_omits(&t, rare);
    }
}

#[test]
fn make_secret_replays_a_crash_between_write_and_purge() {
    let old = "quokkarare6223";
    let note = format!("before\n```secret\n{ARMOR}```\nafter");
    for stop in 0..=8 {
        let t = T::new(&[("a.md", old)]);
        let base = t.h("a.md");
        assert!(t.v.seal_part("a.md", base, &note, &agent()).is_err());
        crate::write::seal::STOP.set(stop);
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let saved = t.v.seal_part("a.md", base, &note, &Who::app()).unwrap();
            let kept =
                t.v.purge_versions(vec![("a.md".into(), saved)], &Who::app())
                    .unwrap();
            assert!(kept.is_empty());
        }));
        crate::write::seal::STOP.set(0);
        assert_eq!(crash.is_err(), stop != 0);
        let t = t.reopen();
        if stop == 1 {
            assert_eq!(t.text("a.md"), old);
            assert!(t.v.store.has(&base));
        } else {
            assert_eq!(t.text("a.md"), note);
            assert!(!t.v.store.has(&base));
            assert!(t.v.history.list(Some("a.md"), 100).unwrap().is_empty());
            assert_data_omits(&t, old);
        }
    }
}

#[test]
fn a_link_in_place_of_the_note_ends_a_stopped_part() {
    let t = T::new(&[("a.md", "old"), ("b.md", "other")]);
    let note = format!("```secret\n{ARMOR}```");
    crate::write::seal::STOP.set(1);
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        t.v.seal_part("a.md", t.h("a.md"), &note, &Who::app())
    }));
    crate::write::seal::STOP.set(0);
    assert!(crash.is_err());
    let marker = t._dir.path().join("data/sealing.json");
    assert!(marker.exists());
    fs::remove_file(t.path("a.md")).unwrap();
    std::os::unix::fs::symlink(t.path("b.md"), t.path("a.md")).unwrap();
    let t = t.reopen();
    assert!(!marker.exists());
    assert_eq!(t.text("b.md"), "other");
    t.v.write("b.md", t.h("b.md"), b"next", &Who::app())
        .unwrap();
}

fn assert_data_omits(t: &T, rare: &str) {
    let mut dirs = vec![t._dir.path().join("data")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                assert!(
                    !fs::read(&path)
                        .unwrap()
                        .windows(rare.len())
                        .any(|b| b == rare.as_bytes()),
                    "{path:?}"
                );
            }
        }
    }
}
