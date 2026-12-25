use super::*;

#[test]
fn two_writers_keep_other_vaults_and_refuse_broken_records() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("remembered.json");
    let at = |key: &str| Records::new(dir.path(), key);
    assert!(at("a").load().unwrap().is_none());
    assert!(!file.exists());
    std::thread::scope(|scope| {
        for key in ["a", "b"] {
            scope.spawn(move || {
                let record = Record::adding(key);
                at(key).change(|entry| *entry = Some(record)).unwrap();
            });
        }
    });
    assert_ne!(
        at("a").load().unwrap().unwrap().id,
        at("b").load().unwrap().unwrap().id
    );
    assert!(file.with_extension("json.lock").exists());
    std::fs::write(&file, b"broken").unwrap();
    assert!(at("a").load().is_err());
    assert!(at("a").change(|entry| *entry = None).is_err());
    assert!(std::fs::read(file).is_ok_and(|b| b == b"broken"));
}

use gpui_kit::TestAppContext;
use store::Fake;

fn setup(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Fake,
    gpui_kit::Entity<crate::vault::Vault>,
    MainPassword,
) {
    let root = tempfile::tempdir().unwrap();
    let fake = Fake::default();
    let main = MainPassword::setup(root.path(), "first".into()).unwrap();
    cx.update(|cx| {
        cx.set_global(fake.clone());
        cx.set_global(crate::settings_view::OwnDir(root.path().join("config")));
    });
    let (vault, _) = crate::workspace::windows::setup_at(root.path().to_str().unwrap(), cx);
    cx.run_until_parked();
    (root, fake, vault, main)
}

#[gpui_kit::test]
fn ordered_writes_recover_at_each_crash_and_retry_failed_delete(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    let saved = vault.read_with(cx, |v, _| v.remember.clone());
    let records = saved.records.clone().unwrap();
    assert!(records.load().unwrap().is_none());
    assert_eq!(fake.0.borrow().writes, 0);
    let wait = fake.wait();
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    assert!(
        records
            .load()
            .unwrap()
            .is_some_and(|r| r.state == State::Adding)
    );
    vault.update(cx, |v, cx| v.save_password(None, cx));
    wait.send(()).unwrap();
    cx.run_until_parked();
    assert!(records.load().unwrap().is_none());
    assert!(fake.0.borrow().entries.is_empty());

    for state in [State::Adding, State::Removing] {
        for exists in [true, false] {
            let mut r = Record::adding(&main.check);
            r.state = state;
            records.change(|e| *e = Some(r)).unwrap();
            if exists {
                fake.0.borrow_mut().entries.insert(r.id, Default::default());
            }
            vault.update(cx, |v, cx| v.recover_password(cx));
            cx.run_until_parked();
            assert!(records.load().unwrap().is_none());
            assert!(fake.0.borrow().entries.is_empty());
        }
    }
    fake.0.borrow_mut().fail_write = true;
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    assert!(records.load().unwrap().is_none());
    fake.0.borrow_mut().fail_write = false;
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    vault.update(cx, |v, cx| v.recover_password(cx));
    cx.run_until_parked();
    assert!(
        records
            .load()
            .unwrap()
            .is_some_and(|r| r.state == State::On)
    );
    fake.0.borrow_mut().fail_delete = true;
    vault.update(cx, |v, cx| v.save_password(None, cx));
    cx.run_until_parked();
    assert!(
        records
            .load()
            .unwrap()
            .is_some_and(|r| r.state == State::Removing)
    );
    fake.0.borrow_mut().fail_delete = false;
    vault.update(cx, |v, cx| v.recover_password(cx));
    cx.run_until_parked();
    assert!(records.load().unwrap().is_none());
    assert_eq!(fake.0.borrow().reads, 0);
}

#[gpui_kit::test]
fn a_second_process_leaves_a_live_save_alone(cx: &mut TestAppContext) {
    if let Ok(path) = std::env::var("RNOTE_TEST_LIVE_SAVE") {
        let fake = Fake::default();
        cx.update(|cx| {
            cx.set_global(fake.clone());
            cx.set_global(crate::settings_view::OwnDir(
                Path::new(&path).join("config"),
            ));
        });
        let (vault, _) = crate::workspace::windows::setup_at(&path, cx);
        cx.run_until_parked();
        vault.update(cx, |v, cx| v.mark_locked(cx));
        cx.run_until_parked();
        assert_eq!(fake.0.borrow().deletes, 0);
        return;
    }
    let (root, fake, vault, main) = setup(cx);
    let wait = fake.wait();
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    assert_eq!(fake.0.borrow().writes, 1);
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "vault::remember::tests::a_second_process_leaves_a_live_save_alone",
        ])
        .env("RNOTE_TEST_LIVE_SAVE", root.path())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    wait.send(()).unwrap();
    cx.run_until_parked();
    assert!(vault.read_with(cx, |v, _| v.remember.on()));
    assert!(!vault.read_with(cx, |v, _| v.remember.can_read()));
    assert_eq!(fake.0.borrow().entries.len(), 1);
    assert_eq!(fake.0.borrow().deletes, 0);
}

#[gpui_kit::test]
fn another_process_removes_the_id_during_a_write(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    let wait = fake.wait();
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "vault::remember::tests::second_process"])
        .env(
            "RNOTE_TEST_REMEMBER_FOLDER",
            records.file.path.parent().unwrap(),
        )
        .env("RNOTE_TEST_REMEMBER_KEY", &records.key)
        .output()
        .unwrap();
    assert!(result.status.success() && records.load().unwrap().is_none());
    wait.send(()).unwrap();
    cx.run_until_parked();
    assert!(fake.0.borrow().entries.is_empty());
    assert_eq!(fake.0.borrow().deletes, 1);
    assert!(records.load().unwrap().is_none());
    let error = vault.read_with(cx, |v, _| v.remember.run.error.borrow().clone());
    assert_eq!(error.as_deref(), Some(SAVE_FAILED));
}

#[test]
fn second_process() {
    if let Ok(dir) = std::env::var("RNOTE_TEST_REMEMBER_FOLDER") {
        let key = std::env::var("RNOTE_TEST_REMEMBER_KEY").unwrap();
        Records::new(Path::new(&dir), &key)
            .change(|entry| *entry = None)
            .unwrap();
    }
}

#[gpui_kit::test]
fn a_lock_marks_the_record_while_a_write_waits(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_root, fake, vault, main) = setup(cx);
    let wait = fake.wait();
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    vault.update(cx, |v, cx| v.mark_locked(cx));
    cx.run_until_parked();
    assert!(cx.update(|cx| writes_pending(cx)));
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    assert!(records.load().unwrap().is_some_and(|r| r.locked));
    wait.send(()).unwrap();
    cx.run_until_parked();
    assert!(!cx.update(|cx| writes_pending(cx)));
    cx.update(forget_runs);
    let path = vault.read_with(cx, |v, _| v.path.clone());
    let (restarted, _) = crate::workspace::windows::setup_at(&path, cx);
    let (window, ws) = crate::workspace::windows::window_at(&path, cx);
    ws.update(cx, |w, cx| w.preview_note("note.enc", cx));
    crate::workspace::windows::draw(window, cx);
    assert!(restarted.read_with(cx, |v, _| v.remember.on() && !v.remember.can_read()));
    assert_eq!(fake.0.borrow().reads, 0);
}

#[gpui_kit::test]
fn a_refused_first_write_leaves_the_switch_off(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    fake.0.borrow_mut().locked = true;
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    let (on, _, error) = vault.read_with(cx, |v, _| v.remember.switch());
    assert!(!on);
    assert_eq!(fake.0.borrow().reads, 0);
    assert!(error.is_some());
    let left = records.load().unwrap().unwrap();
    assert!(left.state == State::Adding);
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    vault.read_with(cx, |v, _| {
        assert!(!v.remember.switch().0);
        assert_eq!(v.remember.run.error.borrow().as_deref(), Some(SAVE_FAILED));
    });
    vault.update(cx, |v, cx| v.recover_password(cx));
    cx.run_until_parked();
    assert!(!vault.read_with(cx, |v, _| v.remember.switch().0));
    let left = records.load().unwrap().unwrap();
    fake.0.borrow_mut().locked = false;
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    let kept = records.load().unwrap().unwrap();
    assert!(kept.state == State::On && kept.id != left.id);
    assert_eq!(fake.0.borrow().entries.len(), 1);
}

#[gpui_kit::test]
fn a_lock_counts_with_an_old_or_a_broken_record(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    vault.update(cx, |v, cx| {
        v.remember.run.record.replace(Some(Ok(None)));
        v.mark_locked(cx);
    });
    cx.run_until_parked();
    assert!(records.load().unwrap().is_some_and(|r| r.locked));
    std::fs::write(&records.file.path, "broken").unwrap();
    vault.update(cx, |v, cx| {
        v.remember.run.record.replace(Some(records.load()));
        v.mark_locked(cx);
    });
    cx.run_until_parked();
    assert!(fake.0.borrow().entries.is_empty());
}

#[gpui_kit::test]
fn a_lock_with_no_record_makes_no_file(cx: &mut TestAppContext) {
    let (root, _fake, vault, _main) = setup(cx);
    vault.update(cx, |v, cx| v.mark_locked(cx));
    cx.run_until_parked();
    let made = std::fs::read_dir(root.path().join("config"));
    assert!(made.map_or(0, |d| d.count()) == 0);
}

#[gpui_kit::test]
fn a_second_save_is_fine_and_an_old_cache_still_takes_a_new_password(cx: &mut TestAppContext) {
    let (root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    for _ in 0..2 {
        vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
        cx.run_until_parked();
        assert!(vault.read_with(cx, |v, _| v.remember.run.error.borrow().is_none()));
    }
    assert_eq!(fake.0.borrow().writes, 1);
    std::fs::remove_file(root.path().join(".rnote/secret-check.age")).unwrap();
    let new = MainPassword::setup(root.path(), "second".into()).unwrap();
    vault.update(cx, |v, cx| {
        v.remember.run.record.replace(Some(Ok(None)));
        v.mark_locked(cx);
        v.remember.run.record.replace(Some(Ok(None)));
        v.replace_password(new.clone(), cx);
        v.typed_main(&new, cx);
    });
    cx.run_until_parked();
    let kept = records.load().unwrap().unwrap();
    assert!(kept.state == State::On && !kept.locked);
    let entries = &fake.0.borrow().entries;
    assert!(entries[&kept.id].as_slice() == b"second" && entries.len() == 1);
}

#[gpui_kit::test]
fn a_lock_during_a_refused_change_still_removes_the_old_password(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    let wait = fake.wait();
    vault.update(cx, |v, cx| v.replace_password(main, cx));
    cx.run_until_parked();
    vault.update(cx, |v, cx| v.mark_locked(cx));
    cx.run_until_parked();
    assert!(records.load().unwrap().is_some_and(|r| r.locked));
    drop(wait);
    cx.run_until_parked();
    assert!(records.load().unwrap().is_none());
    assert!(fake.0.borrow().entries.is_empty());
}

#[gpui_kit::test]
fn a_save_next_to_one_of_another_process_keeps_one_entry(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    let wait = fake.wait();
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    let other = records.clone();
    vault.update(cx, |_, cx| {
        cx.spawn(async move |_, cx| {
            assert_eq!(other.save(main, false, cx).await, Err(BUSY.into()));
        })
        .detach();
    });
    cx.run_until_parked();
    wait.send(()).unwrap();
    cx.run_until_parked();
    let kept = records.load().unwrap().unwrap();
    assert!(kept.state == State::On);
    let entries = &fake.0.borrow().entries;
    assert!(entries.len() == 1 && entries.contains_key(&kept.id));
}

#[gpui_kit::test]
fn a_typed_password_keeps_the_error_of_the_switch(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    fake.0.borrow_mut().fail_delete = true;
    vault.update(cx, |v, cx| v.save_password(None, cx));
    cx.run_until_parked();
    vault.update(cx, |v, cx| v.typed_main(&main, cx));
    cx.run_until_parked();
    let error = vault.read_with(cx, |v, _| v.remember.run.error.borrow().clone());
    assert_eq!(error.as_deref(), Some(REMOVE_FAILED));
}

#[gpui_kit::test]
fn a_check_changed_before_removal_keeps_the_entry(cx: &mut TestAppContext) {
    let (root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    let seen = records.load().unwrap().unwrap();
    vault.update(cx, |v, cx| {
        v.queue_password(Work::Remove(seen, Some(seen.check)), cx)
    });
    std::fs::write(root.path().join(".rnote/secret-check.age"), "syncing").unwrap();
    cx.run_until_parked();
    assert_eq!(fake.0.borrow().deletes, 0);
    assert!(records.load().unwrap() == Some(seen));
}

#[gpui_kit::test]
fn a_lock_does_not_keep_a_record_with_no_entry(cx: &mut TestAppContext) {
    let (_root, _fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    let seen = records.load().unwrap().unwrap();
    records.mark().unwrap();
    vault.update(cx, |v, cx| v.queue_password(Work::Missing(seen), cx));
    cx.run_until_parked();
    assert!(records.load().unwrap().is_none());
}

#[gpui_kit::test]
fn a_second_save_leaves_the_record_of_a_live_one(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    let write = fake.wait();
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    let other = records.clone();
    vault.update(cx, |_, cx| {
        cx.spawn(async move |_, cx| {
            assert_eq!(other.save(main, false, cx).await, Err(BUSY.into()));
        })
        .detach();
    });
    cx.run_until_parked();
    write.send(()).unwrap();
    cx.run_until_parked();
    let kept = records.load().unwrap().unwrap();
    assert!(kept.state == State::On);
    let entries = &fake.0.borrow().entries;
    assert!(entries.len() == 1 && entries.contains_key(&kept.id));
}

#[gpui_kit::test]
fn a_password_that_changes_during_a_save_is_not_kept(cx: &mut TestAppContext) {
    let (root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    let write = fake.wait();
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    let other = MainPassword::prepare("other".into()).unwrap();
    other.install(root.path()).unwrap();
    write.send(()).unwrap();
    cx.run_until_parked();
    assert!(records.load().unwrap().is_none());
    assert!(fake.0.borrow().entries.is_empty());
}

#[gpui_kit::test]
fn the_error_of_a_lock_ends_with_the_next_one_that_works(cx: &mut TestAppContext) {
    let (_root, _fake, vault, _main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    let error =
        |cx: &TestAppContext| vault.read_with(cx, |v, _| v.remember.run.error.borrow().clone());
    let file = &records.file.path;
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, "broken").unwrap();
    vault.update(cx, |v, cx| v.mark_locked(cx));
    cx.run_until_parked();
    assert!(error(cx).is_some());
    std::fs::write(file, "{}").unwrap();
    vault.update(cx, |v, cx| v.mark_locked(cx));
    cx.run_until_parked();
    assert!(error(cx).is_none());
}

#[gpui_kit::test]
fn a_crashed_replacement_stays_removable_after_a_failed_delete(cx: &mut TestAppContext) {
    let (root, fake, vault, main) = setup(cx);
    let records = vault.read_with(cx, |v, _| v.remember.records.clone().unwrap());
    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    cx.run_until_parked();
    let next = MainPassword::setup(root.path(), "second".into()).unwrap();
    let wait = fake.wait();
    vault.update(cx, |v, cx| v.replace_password(next, cx));
    cx.run_until_parked();
    let pending = records.load().unwrap().unwrap();
    assert!(fake.0.borrow().entries.contains_key(&pending.id));
    wait.send(()).unwrap();
    cx.run_until_parked();

    records.change(|e| *e = Some(pending)).unwrap();
    fake.0.borrow_mut().fail_delete = true;
    cx.update(forget_runs);
    let (restarted, _) = crate::workspace::windows::setup_at(&records.key, cx);
    cx.run_until_parked();
    let (on, enabled, error) = restarted.read_with(cx, |v, _| v.remember.switch());
    assert!(on && enabled);
    assert_eq!(error.as_deref(), Some(REMOVE_FAILED));
    assert!(!restarted.read_with(cx, |v, _| v.remember.can_read()));
    fake.0.borrow_mut().fail_delete = false;
    restarted.update(cx, |v, cx| v.save_password(None, cx));
    cx.run_until_parked();
    assert!(records.load().unwrap().is_none());
    assert!(fake.0.borrow().entries.is_empty());
}

#[gpui_kit::test]
fn a_change_that_cannot_remove_the_old_password_keeps_the_switch_on(cx: &mut TestAppContext) {
    let (_root, fake, vault, main) = setup(cx);
    vault.update(cx, |v, cx| v.save_password(Some(main.clone()), cx));
    cx.run_until_parked();
    fake.0.borrow_mut().locked = true;
    vault.update(cx, |v, cx| v.replace_password(main, cx));
    cx.run_until_parked();
    let (on, _, error) = vault.read_with(cx, |v, _| v.remember.switch());
    assert!(on && error.as_deref() == Some(REMOVE_FAILED));
}
