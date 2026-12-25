use super::*;
use crate::vault::remember::store::Fake;

struct Desk {
    config: tempfile::TempDir,
    dir: tempfile::TempDir,
    win: WindowHandle<Shell>,
    ws: Entity<Workspace>,
    vault: Entity<Vault>,
    fake: Fake,
}

impl Desk {
    fn new(cx: &mut TestAppContext) -> Self {
        let config = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        cx.update(|cx| {
            cx.set_global(fake.clone());
            cx.set_global(crate::settings_view::OwnDir(config.path().into()));
        });
        let (dir, win, ws) = desk(cx);
        let vault = ws.read_with(cx, |w, _| w.vault.clone());
        let main = MainPassword::setup(dir.path(), "first".into()).unwrap();
        vault.update(cx, |v, cx| v.save_password(Some(main), cx));
        draw(win, cx);
        Self {
            config,
            dir,
            win,
            ws,
            vault,
            fake,
        }
    }

    fn read(&self, cx: &mut TestAppContext) {
        self.ws.update(cx, |w, cx| w.preview_note(NOTE, cx));
        draw(self.win, cx);
        draw(self.win, cx);
    }

    fn opened(&self, cx: &TestAppContext) -> bool {
        self.ws.read_with(cx, |w, _| w.is_unlocked(NOTE))
    }
}

#[gpui_kit::test]
fn only_explicit_actions_read_once_across_windows(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let (win, ws) = window_at(d.dir.path().to_str().unwrap(), cx);
    ws.update(cx, |w, cx| w.open_note(NOTE, cx));
    d.vault.update(cx, |v, cx| {
        v.on_event(
            rnote_client::proto::Event::SecretRead {
                id: "ask".into(),
                conn: 1,
                agent: "bot".into(),
                keyed: false,
                path: NOTE.into(),
            },
            cx,
        )
    });
    for _ in 0..3 {
        draw(win, cx);
        draw(d.win, cx);
    }
    assert_eq!(d.fake.0.borrow().reads, 0);
    let wait = d.fake.wait();
    d.read(cx);
    ws.update(cx, |w, cx| w.open_hit(NOTE, None, None, false, cx));
    draw(win, cx);
    assert_eq!(d.fake.0.borrow().reads, 1);
    wait.send(()).unwrap();
    for _ in 0..3 {
        draw(d.win, cx);
        draw(win, cx);
    }
    assert!(d.opened(cx));
    assert!(ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));
    assert_eq!(d.fake.0.borrow().reads, 1);
}

#[gpui_kit::test]
fn errors_leave_the_field_and_do_not_retry(cx: &mut TestAppContext) {
    for error in ["cancel", "locked", "unavailable"] {
        let d = Desk::new(cx);
        match error {
            "cancel" => drop(d.fake.wait()),
            "locked" => d.fake.0.borrow_mut().locked = true,
            _ => d.fake.0.borrow_mut().unavailable = true,
        }
        unlock(d.win, &d.ws, "", cx);
        draw(d.win, cx);
        d.read(cx);
        assert!(!d.opened(cx));
        assert_eq!(d.fake.0.borrow().reads, 1);
        assert_eq!(d.fake.0.borrow().deletes, 0);
        unlock(d.win, &d.ws, "first", cx);
        draw(d.win, cx);
        assert!(d.opened(cx));
    }
}

#[gpui_kit::test]
fn typed_password_wins_and_bad_entries_go(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let wait = d.fake.wait();
    d.read(cx);
    unlock(d.win, &d.ws, "wrong", cx);
    draw(d.win, cx);
    wait.send(()).unwrap();
    draw(d.win, cx);
    assert!(!d.opened(cx));
    assert_eq!(d.fake.0.borrow().reads, 1);
    for bad in [Some(&b"bad"[..]), Some(&b"\xff"[..]), None] {
        let d = Desk::new(cx);
        let mut calls = d.fake.0.borrow_mut();
        if let Some(bad) = bad {
            *calls.entries.values_mut().next().unwrap() = rnote_seal::Zeroizing::new(bad.to_vec());
        } else {
            calls.entries.clear();
        }
        drop(calls);
        d.read(cx);
        assert!(!d.opened(cx));
        assert!(d.fake.0.borrow().entries.is_empty());
        assert!(
            d.vault
                .read_with(cx, |v, _| !v.remember.on() && v.notice.is_some())
        );
        d.read(cx);
        assert_eq!(d.fake.0.borrow().reads, 1);
    }
}

#[gpui_kit::test]
fn incomplete_sync_keeps_entry_but_another_password_removes_it(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let file = d.dir.path().join(".rnote/secret-check.age");
    let check = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
    std::fs::write(&file, "broken").unwrap();
    d.read(cx);
    assert_eq!(d.fake.0.borrow().deletes, 0);
    std::fs::write(&file, check).unwrap();
    d.read(cx);
    assert!(d.opened(cx));
    let d = Desk::new(cx);
    let wait = d.fake.wait();
    d.read(cx);
    MainPassword::setup(d.dir.path(), "second".into()).unwrap();
    wait.send(()).unwrap();
    draw(d.win, cx);
    assert!(!d.opened(cx));
    d.read(cx);
    assert_eq!(d.fake.0.borrow().deletes, 1);
}

#[gpui_kit::test]
fn another_folder_or_a_broken_record_never_reads(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let other = tempfile::tempdir().unwrap();
    let other_path = other.path().join("copy");
    std::fs::create_dir_all(other_path.join(".rnote")).unwrap();
    let check = ".rnote/secret-check.age";
    std::fs::copy(d.dir.path().join(check), other_path.join(check)).unwrap();
    let moved = other.path().join("moved");
    for path in [&other_path, &moved] {
        if path == &moved {
            std::fs::rename(&other_path, &moved).unwrap();
        }
        let name = path.to_str().unwrap();
        let (_vault, _) = setup_at(name, cx);
        let (win, ws) = window_at(name, cx);
        ws.update(cx, |w, cx| w.open_from_list(NOTE, false, cx));
        draw(win, cx);
        assert_eq!(d.fake.0.borrow().reads, 0);
        assert_eq!(d.fake.0.borrow().writes, 1);
    }
    let file = d.config.path().join("remembered.json");
    std::fs::write(&file, "broken").unwrap();
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
    assert_eq!(d.fake.0.borrow().deletes, 0);
    assert!(std::fs::read(file).is_ok_and(|v| v == b"broken"));
}

impl Desk {
    fn marked(&self) -> bool {
        let data = std::fs::read(self.config.path().join("remembered.json")).expect("record");
        let records: serde_json::Value = serde_json::from_slice(&data).expect("valid record");
        records
            .as_object()
            .and_then(|rows| rows.values().next())
            .and_then(|r| r["locked"].as_bool())
            .expect("lock mark")
    }
}

#[gpui_kit::test]
fn lock_now_on_a_locked_page_survives_quit_and_only_main_clears_it(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    assert!(d.vault.read_with(cx, |v, cx| v.can_lock(cx)));
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    cx.update(crate::shell::quit);
    draw(d.win, cx);
    assert!(d.marked());
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
    let path = d.dir.path().to_str().unwrap();
    cx.update(crate::vault::remember::forget_runs);
    let (_new, _) = setup_at(path, cx);
    let (win, ws) = window_at(path, cx);
    ws.update(cx, |w, cx| w.preview_note(NOTE, cx));
    draw(win, cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
    external(&d.ws, "separate", "own", cx);
    draw(d.win, cx);
    unlock(d.win, &d.ws, "own", cx);
    draw(d.win, cx);
    assert!(d.opened(cx) && d.marked());
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    external(&d.ws, "main", "first", cx);
    draw(d.win, cx);
    unlock(d.win, &d.ws, "first", cx);
    draw(d.win, cx);
    assert!(d.opened(cx) && !d.marked());
    assert_eq!(d.fake.0.borrow().reads, 0);
}

#[gpui_kit::test]
fn hand_lock_during_read_and_a_failed_mark(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let wait = d.fake.wait();
    d.read(cx);
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    wait.send(()).unwrap();
    d.read(cx);
    assert!(!d.opened(cx) && d.marked());
    assert_eq!(d.fake.0.borrow().reads, 1);
    let d = Desk::new(cx);
    std::fs::write(d.config.path().join("remembered.json"), "bad").unwrap();
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    draw(d.win, cx);
    assert_eq!(d.fake.0.borrow().deletes, 1);
}

#[gpui_kit::test]
fn idle_with_nothing_open_does_not_count_and_other_locks_last_one_run(cx: &mut TestAppContext) {
    for lock in ["idle", "close", "quit", "sleep", "changed"] {
        let d = Desk::new(cx);
        cx.executor().advance_clock(Duration::from_secs(310));
        d.read(cx);
        assert!(d.opened(cx));
        match lock {
            "idle" => cx.executor().advance_clock(Duration::from_secs(310)),
            "close" => d.ws.update(cx, |w, cx| w.lock_window(cx)),
            "quit" => d.ws.update(cx, |w, cx| w.lock_for_quit(cx)),
            "sleep" => d.ws.update(cx, |w, cx| w.lock_for(idle::Reason::Sleep, cx)),
            _ => {
                d.ws.update(cx, |w, cx| w.lock_for(idle::Reason::Changed, cx))
            }
        }
        d.read(cx);
        assert!(!d.opened(cx) && !d.marked(), "{lock}");
        assert_eq!(d.fake.0.borrow().reads, 1, "{lock}");
    }
}

#[gpui_kit::test]
fn missing_entry_needs_no_permission_to_delete(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.fake.0.borrow_mut().entries.clear();
    d.fake.0.borrow_mut().fail_delete = true;
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 1);
    assert_eq!(d.fake.0.borrow().deletes, 0);
    assert!(!d.vault.read_with(cx, |v, _| v.remember.switch()).0);
}

#[gpui_kit::test]
fn unplugged_vault_and_excessive_work_keep_the_entry(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let offline = tempfile::tempdir().unwrap();
    let moved = offline.path().join("offline");
    std::fs::rename(d.dir.path(), &moved).unwrap();
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
    std::fs::rename(moved, d.dir.path()).unwrap();
    let fixture = include_str!("../../../../../rnote-seal/tests/armor_scrypt.txt");
    std::fs::write(
        d.dir.path().join(".rnote/secret-check.age"),
        fixture.replace("IDEw", "IDIz"),
    )
    .unwrap();
    d.read(cx);
    assert!(!d.opened(cx));
    assert_eq!(d.fake.0.borrow().deletes, 0);
    assert!(d.vault.read_with(cx, |v, _| v.remember.on()));
}

#[gpui_kit::test]
fn an_agent_cannot_open_a_saved_secret_but_unlock_first_can(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.ws.update(cx, |w, cx| {
        w.close_tab(cx);
        w.on_ext_command(ExtUiCommand::OpenNote(NOTE.into()), cx);
    });
    ask(&d.vault, 1, cx);
    draw(d.win, cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
    cx.executor().advance_clock(Duration::from_millis(500));
    crate::workspace::wiring_tests::press(
        "secret-unlock",
        &mut gpui_kit::VisualTestContext::from_window(d.win.into(), cx),
    );
    draw(d.win, cx);
    draw(d.win, cx);
    assert!(d.opened(cx));
    assert_eq!(d.fake.0.borrow().reads, 1);
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 1);
}

#[gpui_kit::test]
fn the_existing_field_follows_the_switch_without_reading(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let placeholder = |cx: &TestAppContext| {
        d.ws.read_with(cx, |w, cx| {
            let prompt = &w.secrets.prompts[&(w.layout.focused, NOTE.into())];
            prompt
                .input
                .read(cx)
                .presentation()
                .placeholder()
                .to_string()
        })
    };
    assert_eq!(placeholder(cx), "Press Return, or type the password");
    d.vault.update(cx, |v, cx| v.save_password(None, cx));
    draw(d.win, cx);
    assert_eq!(placeholder(cx), "Password");
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
}

#[gpui_kit::test]
fn off_by_default_never_calls_the_store(cx: &mut TestAppContext) {
    let config = tempfile::tempdir().unwrap();
    let fake = Fake::default();
    cx.update(|cx| {
        cx.set_global(fake.clone());
        cx.set_global(crate::settings_view::OwnDir(config.path().into()));
    });
    let (dir, win, ws) = desk(cx);
    MainPassword::setup(dir.path(), "first".into()).unwrap();
    ws.update(cx, |w, cx| w.preview_note(NOTE, cx));
    draw(win, cx);
    unlock(win, &ws, "first", cx);
    draw(win, cx);
    assert!(ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));
    ws.update(cx, |w, cx| w.lock_windows(cx));
    draw(win, cx);
    let calls = fake.0.borrow();
    assert_eq!((calls.reads, calls.writes, calls.deletes), (0, 0, 0));
    assert!(!config.path().join("remembered.json").exists());
}

#[gpui_kit::test]
fn two_vaults_have_independent_reads_and_locks(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let (other, win, ws) = desk(cx);
    let main = MainPassword::setup(other.path(), "first".into()).unwrap();
    let second = ws.read_with(cx, |w, _| w.vault.clone());
    second.update(cx, |v, cx| {
        v.files = Arc::new(v.files.with_inserted(NOTE));
        v.save_password(Some(main), cx);
    });
    draw(win, cx);
    assert_eq!(d.fake.0.borrow().entries.len(), 2);
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    d.read(cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
    ws.update(cx, |w, cx| w.open_link_target(NOTE, false, cx));
    draw(win, cx);
    draw(win, cx);
    assert!(ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));
    assert_eq!(d.fake.0.borrow().reads, 1);
    assert!(!d.opened(cx));
}

#[gpui_kit::test]
fn restored_tab_field_focus_and_finder_arrows_wait_for_return(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let path = d.dir.path().to_str().unwrap();
    let (vault, _) = setup_at(path, cx);
    let note = d.vault.read_with(cx, |v, _| v.notes[NOTE].clone());
    vault.update(cx, |v, _| {
        v.state.layout.open(NOTE);
        v.notes.insert(NOTE.into(), note);
        v.files = Arc::new([NOTE].iter().collect());
    });
    cx.update(crate::actions::bind_keys);
    let (win, ws) = window_at(path, cx);
    draw(win, cx);
    win.update(cx, |_, window, cx| {
        window.activate_window();
        ws.update(cx, |w, cx| {
            let p = &w.secrets.prompts[&(w.layout.focused, NOTE.into())];
            window.focus(&p.input.focus_handle(cx), cx);
        });
        window.dispatch_action(Box::new(crate::actions::OpenFinder), cx);
    })
    .unwrap();
    draw(win, cx);
    let mut visual = gpui_kit::VisualTestContext::from_window(win.into(), cx);
    visual.simulate_keystrokes("down up");
    visual.run_until_parked();
    assert_eq!(d.fake.0.borrow().reads, 0);
    visual.simulate_keystrokes("enter");
    draw(win, cx);
    draw(win, cx);
    assert!(ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));
    assert_eq!(d.fake.0.borrow().reads, 1);
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn screen_lock_blocks_new_reads(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.read(cx);
    assert!(d.opened(cx));
    d.ws.update(cx, |w, cx| {
        w.vault
            .read(cx)
            .secrets
            .idle
            .as_ref()
            .unwrap()
            .screen
            .simulate_lock();
        assert!(w.expire_secrets(cx));
    });
    d.read(cx);
    assert!(!d.opened(cx));
    assert_eq!(d.fake.0.borrow().reads, 1);
}

#[gpui_kit::test]
fn scripted_previews_never_read_the_store(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    cx.update(|cx| cx.set_global(crate::shell::Scripted));
    let path = d.dir.path().to_str().unwrap();
    let (_vault, _) = setup_at(path, cx);
    let (win, ws) = window_at(path, cx);
    ws.update(cx, |w, cx| w.preview_note(NOTE, cx));
    draw(win, cx);
    assert_eq!(d.fake.0.borrow().reads, 0);
}

#[gpui_kit::test]
fn last_window_waits_for_hand_lock(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    assert!(!gpui_kit::VisualTestContext::from_window(d.win.into(), cx).simulate_close());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(d.marked());
    assert!(d.win.read_with(cx, |_, _| ()).is_err());
}

#[gpui_kit::test]
fn lock_now_shows_only_where_a_click_would_open_the_note(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let shows = |cx: &mut TestAppContext| {
        draw(d.win, cx);
        gpui_kit::VisualTestContext::from_window(d.win.into(), cx)
            .debug_bounds("lock-now")
            .is_some()
    };
    d.ws.update(cx, |w, cx| w.open_note("plain.md", cx));
    assert!(!shows(cx));
    d.ws.update(cx, |w, cx| w.open_note(NOTE, cx));
    assert!(shows(cx) && !d.opened(cx));
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    assert!(!shows(cx));
}

#[gpui_kit::test]
fn a_store_that_never_answers_does_not_hold_the_last_window(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    let _wait = d.fake.wait();
    d.vault.update(cx, |v, cx| v.save_password(None, cx));
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    assert!(!gpui_kit::VisualTestContext::from_window(d.win.into(), cx).simulate_close());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(d.win.read_with(cx, |_, _| ()).is_ok());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    cx.run_until_parked();
    assert!(d.win.read_with(cx, |_, _| ()).is_err());
    assert!(d.marked());
}

#[gpui_kit::test]
fn text_typed_while_a_close_waits_for_the_store_is_kept(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.vault.update(cx, |v, _| {
        let text = NoteBody::Text("plain".into(), "base".into());
        v.notes.insert("plain.md".into(), text);
    });
    d.ws.update(cx, |w, cx| w.open_note("plain.md", cx));
    draw(d.win, cx);
    let _wait = d.fake.wait();
    d.vault.update(cx, |v, cx| v.save_password(None, cx));
    assert!(!gpui_kit::VisualTestContext::from_window(d.win.into(), cx).simulate_close());
    crate::workspace::windows::type_in(&d.ws, "x", cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(12));
    cx.run_until_parked();
    assert!(d.win.read_with(cx, |_, _| ()).is_ok());
}

#[gpui_kit::test]
fn an_empty_return_after_a_wrong_password_opens_the_note(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    unlock(d.win, &d.ws, "wrong", cx);
    draw(d.win, cx);
    assert!(!d.opened(cx));
    unlock(d.win, &d.ws, "", cx);
    draw(d.win, cx);
    draw(d.win, cx);
    assert!(d.opened(cx));
    assert_eq!(d.fake.0.borrow().reads, 1);
}

#[gpui_kit::test]
fn a_record_that_breaks_later_stops_the_reads(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    std::fs::write(d.config.path().join("remembered.json"), "broken").unwrap();
    d.read(cx);
    assert!(!d.opened(cx));
    d.vault.read_with(cx, |v, _| {
        assert!(!v.remember.on() && v.notice.is_some());
    });
    assert_eq!(d.fake.0.borrow().reads, 0);
}

#[gpui_kit::test]
fn a_quit_keeps_the_text_typed_while_it_waits_for_the_store(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.vault.update(cx, |v, _| {
        let text = NoteBody::Text("plain".into(), "base".into());
        v.notes.insert("plain.md".into(), text);
    });
    d.ws.update(cx, |w, cx| w.open_note("plain.md", cx));
    draw(d.win, cx);
    let _wait = d.fake.wait();
    d.vault.update(cx, |v, cx| v.save_password(None, cx));
    cx.update(crate::shell::quit);
    cx.run_until_parked();
    crate::workspace::windows::type_in(&d.ws, "x", cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(11));
    cx.run_until_parked();
    let said = d.ws.read_with(cx, |w, _| w.notice.clone());
    assert!(said.is_some_and(|n| n.contains("Cmd+Q again")));
}

#[gpui_kit::test]
fn the_main_password_typed_for_a_restore_ends_a_lock_now(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    cx.run_until_parked();
    assert!(d.marked());
    let old = seal("old", &"first".into()).unwrap();
    d.ws.update(cx, |w, cx| {
        w.open_history(NOTE, None, cx);
        w.ask_restore(w.layout.focused, NOTE, old.into(), cx);
    });
    draw(d.win, cx);
    d.ws.update(cx, |w, cx| {
        let key = w.secrets.restore.as_ref().unwrap().0.clone();
        w.restore_secret(key, "first".into(), cx);
    });
    cx.run_until_parked();
    assert!(!d.marked());
}
