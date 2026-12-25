use super::*;

#[test]
fn a_changed_or_deleted_check_forgets_the_main_password() {
    let root = tempfile::tempdir().unwrap();
    let password = SecretString::from("first");
    let mut keys = Session {
        main: Some(MainPassword::setup(root.path(), password.clone()).unwrap()),
        ..Default::default()
    };
    keys.check_main(crate::secret::read_check(root.path()).as_deref());
    assert!(keys.main.is_some());
    let check = crate::secret::read_check(root.path()).unwrap();
    assert!(rnote_seal::open(&check, &password).is_ok());
    assert!(rnote_seal::open(&check, &"wrong".into()).is_err());
    let path = root.path().join(".rnote/secret-check.age");
    std::fs::remove_file(&path).unwrap();
    keys.check_main(crate::secret::read_check(root.path()).as_deref());
    assert!(keys.main.is_none());
    keys.main = Some(MainPassword::setup(root.path(), "second".into()).unwrap());
    std::fs::write(&path, check).unwrap();
    keys.check_main(crate::secret::read_check(root.path()).as_deref());
    assert!(keys.main.is_none());
    keys.main = MainPassword::verify(root.path(), password);
    keys.check_main(crate::secret::read_check(root.path()).as_deref());
    assert!(keys.main.is_some());
    keys.lock();
    keys.check_main(crate::secret::read_check(root.path()).as_deref());
    assert!(keys.main.is_none());
}

use crate::shell::Shell;
use crate::workspace::windows::{draw, setup_at, window_at};
use gpui_kit::{TestAppContext, WindowHandle};
const NOTE: &str = "Diary.md.enc";

fn desk(cx: &mut TestAppContext) -> (tempfile::TempDir, WindowHandle<Shell>, Entity<Workspace>) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let (vault, _) = setup_at(root, cx);
    let armor = seal("one\n\ntwo\n", &"first".into()).unwrap();
    vault.update(cx, |v, _| {
        v.notes
            .insert(NOTE.into(), NoteBody::Sealed(armor.into(), "base".into()));
    });
    let (win, ws) = window_at(root, cx);
    ws.update(cx, |w, cx| w.open_note(NOTE, cx));
    draw(win, cx);
    (dir, win, ws)
}

fn unlock(
    win: WindowHandle<Shell>,
    ws: &Entity<Workspace>,
    password: &str,
    cx: &mut TestAppContext,
) {
    win.update(cx, |_, window, cx| {
        ws.update(cx, |w, cx| {
            w.unlock(
                (w.layout.focused, NOTE.into()),
                password.into(),
                false,
                window,
                cx,
            );
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_locked_page_rejects_wrong_password_and_late_results(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    unlock(win, &ws, "wrong", cx);
    draw(win, cx);
    ws.read_with(cx, |w, _| {
        assert!(w.secrets.open.is_empty());
        assert!(
            w.secrets
                .prompts
                .values()
                .any(|p| matches!(p.state, PromptState::WrongPassword(_)))
        );
    });
    unlock(win, &ws, "first", cx);
    ws.update(cx, |w, cx| w.lock(cx));
    draw(win, cx);
    ws.read_with(cx, |w, _| assert!(w.secrets.open.is_empty()));
    unlock(win, &ws, "first", cx);
    ws.update(cx, |w, cx| w.close_tab(cx));
    draw(win, cx);
    ws.read_with(cx, |w, _| assert!(w.secrets.open.is_empty()));
    ws.update(cx, |w, cx| w.open_note(NOTE, cx));
    draw(win, cx);
    unlock(win, &ws, "first", cx);
    ws.update(cx, |w, cx| {
        w.close_tab(cx);
        w.open_note(NOTE, cx);
    });
    draw(win, cx);
    ws.read_with(cx, |w, _| assert!(w.secrets.open.is_empty()));
    unlock(win, &ws, "first", cx);
    draw(win, cx);
    ws.read_with(cx, |w, cx| {
        let ed = &w.secrets.open.values().next().unwrap().view;
        assert!(ed.read(cx).text() == "one\n\ntwo\n");
    });
}

fn opened(
    win: WindowHandle<Shell>,
    ws: &Entity<Workspace>,
    cx: &mut TestAppContext,
) -> Entity<EditorView> {
    unlock(win, ws, "first", cx);
    draw(win, cx);
    ws.read_with(cx, |w, _| {
        w.secrets.open.values().next().unwrap().view.clone()
    })
}

#[gpui_kit::test]
fn a_second_edit_saves_over_the_first_reply_after_three_seconds(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    ws.update(cx, |w, _| w.secrets.open.clear());
    let log = Rc::new(std::cell::RefCell::new(Vec::new()));
    let events = log.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&ed, move |view, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::SecretSave) {
                events
                    .borrow_mut()
                    .push(view.read(cx).secret_save().unwrap());
            }
            assert!(!matches!(event, EditorEvent::SaveRequested { .. }));
        })
    });
    ed.update(cx, |e, cx| e.insert("A", cx));
    cx.executor().advance_clock(Duration::from_secs(2));
    assert!(log.borrow().is_empty());
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(log.borrow().len(), 1);
    ed.update(cx, |e, cx| {
        e.insert("B", cx);
        e.flush(cx);
        e.saved("next".into(), cx);
    });
    assert_eq!(log.borrow().len(), 2);
    let events = log.borrow();
    assert!(events[0].0.starts_with('A') && events[0].1 == "base");
    assert!(events[1].0.starts_with("AB") && events[1].1 == "next");
}

fn external(ws: &Entity<Workspace>, text: &str, pass: &str, cx: &mut TestAppContext) {
    let armor = seal(text, &pass.into()).unwrap();
    let hash = text_hash(&armor);
    let vault = ws.read_with(cx, |w, _| w.vault.clone());
    vault.update(cx, |v, cx| {
        v.notes.insert(
            NOTE.into(),
            NoteBody::Sealed(armor.clone().into(), hash.clone().into()),
        );
        cx.emit(VaultEvent::Disk {
            path: NOTE.into(),
            text: armor,
            hash,
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn outside_edits_reload_or_merge(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    external(&ws, "one\n\nnew\n", "first", cx);
    assert!(ed.read_with(cx, |e, _| e.text() == "one\n\nnew\n" && !e.is_dirty()));
    ed.update(cx, |e, cx| e.insert("A", cx));
    external(&ws, "one\n\nlater\n", "first", cx);
    assert!(ed.read_with(cx, |e, _| e.text() == "Aone\n\nlater\n" && e.is_dirty()));
}

fn recovered(root: &Path, expected: &str) {
    let mut found = false;
    for file in std::fs::read_dir(root).unwrap().flatten() {
        let path = file.path();
        if path.extension().is_some_and(|e| e == "enc") {
            assert_ne!(path.file_name().unwrap(), NOTE);
            assert!(std::fs::read_to_string(path).is_ok_and(|armor| {
                rnote_seal::open(&armor, &"first".into()).is_ok_and(|t| *t == expected)
            }));
            found = true;
        }
    }
    assert!(found);
}

#[gpui_kit::test]
fn a_lock_during_a_failed_save_recovers_the_latest_edit(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    ed.update(cx, |e, cx| {
        e.insert("A", cx);
        e.flush(cx);
    });
    ed.update(cx, |e, cx| e.insert("B", cx));
    ws.update(cx, |w, cx| w.lock(cx));
    draw(win, cx);
    recovered(dir.path(), "ABone\n\ntwo\n");
    ws.read_with(cx, |w, cx| assert!(!w.has_drafts(cx)));
}

#[gpui_kit::test]
fn a_secret_lock_retries_only_ciphertext_when_the_folder_is_read_only(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    ed.update(cx, |e, cx| e.insert("A", cx));
    let weak = ed.downgrade();
    drop(ed);
    let path = dir.path();
    let perms = path.metadata().unwrap().permissions();
    let mut locked = perms.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(path, locked).unwrap();
    ws.update(cx, |w, cx| w.lock(cx));
    draw(win, cx);
    std::fs::set_permissions(path, perms).unwrap();
    assert!(weak.upgrade().is_none());
    assert!(ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    cx.executor().advance_clock(Duration::from_secs(5));
    draw(win, cx);
    recovered(path, "Aone\n\ntwo\n");
    assert!(!ws.read_with(cx, |w, cx| w.has_drafts(cx)));
}

#[gpui_kit::test]
fn a_conflict_or_different_password_preserves_both_versions(cx: &mut TestAppContext) {
    for pass in ["first", "other"] {
        let (dir, win, ws) = desk(cx);
        let ed = opened(win, &ws, cx);
        ed.update(cx, |e, cx| e.insert("A", cx));
        external(&ws, "B\n\ntwo\n", pass, cx);
        recovered(dir.path(), "Aone\n\ntwo\n");
    }
}

#[gpui_kit::test]
fn only_owner_input_extends_a_deadline_and_a_late_key_cannot_revive_it(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    let vault = ws.read_with(cx, |w, _| w.vault.clone());
    vault.update(cx, |v, _| v.config.lock_after_ms = Some(60_000));
    let _ed = opened(win, &ws, cx);
    cx.executor().advance_clock(Duration::from_secs(50));
    ws.update(cx, |w, cx| w.secret_input(cx));
    cx.executor().advance_clock(Duration::from_secs(30));
    draw(win, cx);
    ws.read_with(cx, |w, _| assert_eq!(w.secrets.open.len(), 1));
    cx.executor().advance_clock(Duration::from_secs(30));
    ws.update(cx, |w, cx| w.secret_input(cx));
    draw(win, cx);
    ws.read_with(cx, |w, _| assert!(w.secrets.open.is_empty()));
}

#[gpui_kit::test]
fn a_draw_after_idle_and_a_quit_clear_the_editor(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    let weak = opened(win, &ws, cx).downgrade();
    cx.executor().advance_clock(Duration::from_secs(300));
    draw(win, cx);
    ws.read_with(cx, |w, _| assert!(w.secrets.open.is_empty()));
    assert!(weak.upgrade().is_none());
    let ed = opened(win, &ws, cx);
    ed.update(cx, |e, cx| e.insert("z", cx));
    ws.update(cx, |w, cx| w.flush_all(cx));
    draw(win, cx);
    ws.read_with(cx, |w, cx| {
        assert!(w.secrets.open.is_empty() && !w.has_drafts(cx))
    });
}

#[gpui_kit::test]
fn a_secret_editor_never_feeds_the_workspace_and_refuses_files(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    ed.update(cx, |e, cx| e.insert("private marker", cx));
    ws.update(cx, |w, cx| {
        w.on_ext_command(ExtUiCommand::InsertText("changed".into()), cx);
        assert!(w.focused_editor().is_none() && w.active_note_text(cx).is_none());
        assert!(w.active_note_key(cx).is_none() && w.checks.is_empty());
        assert!(w.saved_text(&(w.layout.focused, NOTE.into()), cx).is_none());
        assert!(
            w.ext.note.is_none()
                && !w
                    .workspace_state_snapshot()
                    .to_string()
                    .contains("private marker")
        );
        assert!(w.vault.read(cx).carets.is_empty());
        assert!(ed.read(cx).text().starts_with("private marker"));
        assert!(!ed.read(cx).source_mode());
    });
    for event in [
        EditorEvent::PasteImage {
            bytes: vec![0],
            ext: "png".into(),
        },
        EditorEvent::DropFiles {
            paths: vec![dir.path().join("image.png")],
        },
    ] {
        ed.update(cx, |_, cx| cx.emit(event));
        draw(win, cx);
        assert!(ws.read_with(cx, |w, cx| {
            w.notice(cx)
                .is_some_and(|(msg, _)| msg.contains("secret note"))
        }));
        assert!(!dir.path().join("attachments").exists());
    }
}

#[test]
fn creation_rechecks_the_password_file_before_sealing() {
    let root = tempfile::tempdir().unwrap();
    let pw = SecretString::from("first");
    let main = MainPassword::setup(root.path(), pw.clone()).unwrap();
    let armor = main.seal_new(root.path(), "new").unwrap();
    assert!(rnote_seal::open(&armor, &pw).is_ok_and(|t| *t == "new"));
    std::fs::remove_file(root.path().join(".rnote/secret-check.age")).unwrap();
    assert!(main.seal_new(root.path(), "new").is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn secret_window_draws_both_pages() {
    use crate::engine::Engine;
    use crate::state::Saved;
    use crate::theme::ThemeConfig;
    use crate::vault::EngineHandle;
    let root = tempfile::tempdir().unwrap();
    let mut cx = gpui_kit::HeadlessAppContext::with_platform(
        Arc::new(gpui_apple::AppleTextSystem::new()),
        Arc::new(gpui_kit::assets::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    let vault = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::fonts::register(cx);
        cx.set_global(Look {
            config: ThemeConfig::default(),
            dark_window: false,
            palette: Palette::LIGHT,
        });
        cx.set_global(Saved::load_from(root.path().into()));
        cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
        let armor = seal(
            "Heading\n\nA sample paragraph.\n\n```mermaid\nflowchart TD\n A --> B\n```",
            &"first".into(),
        )
        .unwrap();
        cx.new(|cx| {
            let mut v = Vault::bare(root.path().to_string_lossy().into_owned(), cx);
            v.notes
                .insert(NOTE.into(), NoteBody::Sealed(armor.into(), "base".into()));
            v
        })
    });
    let win = cx
        .open_window(gpui_kit::size(px(920.), px(640.)), |_, cx| {
            cx.new(|cx| Workspace::new(vault, cx))
        })
        .unwrap();
    win.update(&mut cx, |w, _, cx| w.open_note(NOTE, cx))
        .unwrap();
    let mut locked = None;
    for label in ["locked", "open"] {
        cx.run_until_parked();
        cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        let image = cx.capture_screenshot(win.into()).unwrap();
        assert!(image.width() > 0);
        if let Some(before) = locked.take() {
            assert!(before != image);
        } else {
            locked = Some(image);
        }
        if label == "locked" {
            win.update(&mut cx, |w, window, cx| {
                w.unlock(
                    (w.layout.focused, NOTE.into()),
                    "first".into(),
                    false,
                    window,
                    cx,
                )
            })
            .unwrap();
        }
    }
}

#[gpui_kit::test]
fn secret_lock_times_out_a_silent_engine(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    let socket = dir.path().join("s");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let engine = Arc::new(crate::engine::Engine::connected_to(&socket));
    let vault = ws.read_with(cx, |w, _| w.vault.clone());
    vault.update(cx, |v, _| v.use_engine(engine));
    ed.update(cx, |e, cx| e.insert("A", cx));
    let weak = ed.downgrade();
    drop(ed);
    ws.update(cx, |w, cx| w.lock(cx));
    draw(win, cx);
    assert!(ws.read_with(cx, |w, cx| w.saving(cx)));
    cx.executor().advance_clock(Duration::from_secs(3));
    draw(win, cx);
    assert!(weak.upgrade().is_none());
    recovered(dir.path(), "Aone\n\ntwo\n");
}

#[gpui_kit::test]
fn secret_main_password_opens_another_tab_but_not_a_different_password(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    MainPassword::setup(dir.path(), "first".into()).unwrap();
    let _ed = opened(win, &ws, cx);
    for (path, password, opens) in [("next.enc", "first", true), ("own.enc", "other", false)] {
        let armor = seal("note", &password.into()).unwrap();
        ws.update(cx, |w, cx| {
            w.vault.update(cx, |v, _| {
                v.notes
                    .insert(path.into(), NoteBody::Sealed(armor.into(), "h".into()));
            });
            w.open_note(path, cx);
        });
        draw(win, cx);
        draw(win, cx);
        ws.read_with(cx, |w, _| {
            let key = (w.layout.focused, path.into());
            assert_eq!(w.secrets.open.contains_key(&key), opens);
            if !opens {
                assert!(matches!(
                    w.secrets.prompts[&key].state,
                    PromptState::MainRejected
                ));
            }
        });
    }
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn secret_screen_notification_locks_before_drawing(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    let weak = opened(win, &ws, cx).downgrade();
    ws.update(cx, |w, cx| {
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
    draw(win, cx);
    assert!(weak.upgrade().is_none());
}

#[test]
fn secret_recovery_preserves_utf8_across_the_seal_limit() {
    let text = "a big caf\u{e9} in town";
    let password = SecretString::from("first");
    let parts = save::recovery_copies(text, &password, 10).unwrap();
    assert_eq!(parts.len(), 2);
    let mut joined = String::new();
    for part in parts {
        let opened = rnote_seal::open(&part, &password);
        assert!(opened.is_ok());
        if let Ok(text) = opened {
            joined.push_str(&text);
        }
    }
    assert!(joined == text);
}

#[gpui_kit::test]
fn closing_a_split_keeps_the_other_secret_and_main(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    MainPassword::setup(dir.path(), "first".into()).unwrap();
    let ed = opened(win, &ws, cx);
    ws.update(cx, |w, cx| {
        w.layout.split(Axis::Row);
        w.layout_changed(cx);
    });
    draw(win, cx);
    draw(win, cx);
    ws.update(cx, |w, cx| {
        assert_eq!(w.secrets.open.len(), 2);
        w.close_tab(cx);
        assert!(w.secrets.open.values().any(|n| n.view == ed));
        assert!(w.vault.read(cx).secrets.main.is_some());
    });
}

#[gpui_kit::test]
fn two_windows_keep_both_secret_edits(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let a = opened(win, &ws, cx);
    let (other, second) = window_at(dir.path().to_str().unwrap(), cx);
    second.update(cx, |w, cx| w.open_note(NOTE, cx));
    draw(other, cx);
    draw(other, cx);
    let b = second.read_with(cx, |w, _| {
        w.secrets.open.values().next().unwrap().view.clone()
    });
    a.update(cx, |e, cx| e.insert("A", cx));
    b.update(cx, |e, cx| e.insert("B", cx));
    external(&ws, "Aone\n\ntwo\n", "first", cx);
    recovered(dir.path(), "Bone\n\ntwo\n");
    assert!(a.read_with(cx, |e, _| e.text().starts_with('A')));
}

#[gpui_kit::test]
fn sleep_counts_and_clock_rollback_cannot_extend_idle(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    opened(win, &ws, cx);
    ws.update(cx, |w, cx| {
        w.vault.update(cx, |v, _| {
            v.secrets.idle.as_mut().unwrap().wall -= Duration::from_secs(301)
        });
        assert!(w.expire_secrets(cx));
    });
    draw(win, cx);
    opened(win, &ws, cx);
    ws.update(cx, |w, cx| {
        w.vault.update(cx, |v, _| {
            v.secrets.idle.as_mut().unwrap().wall += Duration::from_secs(3600)
        })
    });
    cx.executor().advance_clock(Duration::from_secs(301));
    draw(win, cx);
    ws.read_with(cx, |w, _| assert!(w.secrets.open.is_empty()));
}

#[gpui_kit::test]
fn creation_requires_the_setting_and_setup_is_discarded_at_lock(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    ws.update(cx, |w, cx| {
        w.new_secret(cx);
        assert_eq!(w.layout.current(), Some(NOTE));
        w.vault
            .update(cx, |v, _| v.config.lock_after_ms = Some(60000));
        w.new_secret(cx);
    });
    draw(win, cx);
    ws.update(cx, |w, cx| {
        assert!(w.secrets.form.as_ref().unwrap().setup);
        w.lock(cx);
        assert!(w.secrets.form.is_none());
    });
}

#[gpui_kit::test]
fn a_damaged_check_returns_to_setup_without_losing_input(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let path = dir.path().join(".rnote");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join("secret-check.age"),
        "-----BEGIN AGE ENCRYPTED FILE-----\nbroken\n-----END AGE ENCRYPTED FILE-----",
    )
    .unwrap();
    ws.update(cx, |w, cx| {
        w.vault
            .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
        w.new_secret(cx)
    });
    draw(win, cx);
    let mut vcx = gpui_kit::VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_input("Private");
    vcx.simulate_keystrokes("tab tab tab");
    vcx.simulate_input("first");
    vcx.simulate_keystrokes("enter");
    draw(win, cx);
    ws.read_with(cx, |w, _| assert!(w.secrets.form.as_ref().unwrap().setup));
}

use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};

#[gpui_kit::test]
fn secret_save_follows_a_move_even_after_lock(cx: &mut TestAppContext) {
    for lock in [false, true] {
        let d = dir_vault(&[(NOTE, "")], cx);
        let armor = seal("before", &"first".into()).unwrap();
        d.vault.update(cx, |v, _| v.took_save(NOTE, armor.clone()));
        fake_engine(&d, None, cx);
        d.ws.update(cx, |w, cx| w.open_note(NOTE, cx));
        draw(d.w, cx);
        let view = opened(d.w, &d.ws, cx);
        let next = format!("After/{NOTE}");
        std::fs::create_dir(d.root.join("After")).unwrap();
        std::fs::write(d.root.join(&next), armor).unwrap();
        view.update(cx, |e, cx| {
            e.insert("A", cx);
            e.flush(cx);
        });
        if lock {
            d.ws.update(cx, |w, cx| w.lock(cx));
        }
        d.vault.update(cx, |v, cx| {
            use crate::vault::tests::change;
            v.on_change(
                change(1, "move", NOTE, Some("Before/Diary.md.enc")),
                true,
                cx,
            );
            v.on_change(change(2, "move", "Before", Some("After")), true, cx);
            assert!(matches!(v.notes.get(&next), Some(NoteBody::Sealed(..))));
        });
        wait(&d, cx, "save after move", |cx| {
            !d.ws.read_with(cx, |w, cx| w.has_drafts(cx))
        });
        let saved = std::fs::read_to_string(d.root.join(&next)).unwrap();
        assert!(rnote_seal::open(&saved, &"first".into()).is_ok_and(|s| *s == "Abefore"));
        assert_eq!(d.ws.read_with(cx, |w, _| w.is_unlocked(&next)), !lock);
        d.vault.read_with(cx, |v, _| {
            assert_eq!(v.secrets.own.contains_key(&next), !lock);
            assert!(!v.secrets.own.contains_key(NOTE));
        });
        assert!(!d.root.join("Diary.md.recovered.enc").exists());
        assert!(!d.root.join("After/Diary.md.recovered.enc").exists());
    }
}

#[gpui_kit::test]
fn moving_a_secret_tab_waits_for_the_save_and_stops_on_failure(cx: &mut TestAppContext) {
    for succeeds in [false, true] {
        let d = dir_vault(&[(NOTE, "")], cx);
        let armor = seal("before", &"first".into()).unwrap();
        d.vault.update(cx, |v, _| v.took_save(NOTE, armor.clone()));
        if succeeds {
            std::fs::write(d.root.join(NOTE), armor).unwrap();
            fake_engine(&d, None, cx);
        }
        d.ws.update(cx, |w, cx| w.open_note(NOTE, cx));
        draw(d.w, cx);
        let ed = opened(d.w, &d.ws, cx);
        ed.update(cx, |e, cx| e.insert("A", cx));
        d.w.update(cx, |_, window, cx| {
            crate::shell::move_tab_to_window(d.ws.clone(), None, window, cx);
            assert!(ed.read(cx).secret_save().is_some());
        })
        .unwrap();
        wait(&d, cx, "tab save", |cx| {
            ed.read_with(cx, |e, cx| !e.is_dirty() || e.is_save_late(cx))
        });
        cx.executor().advance_clock(Duration::from_millis(100));
        draw(d.w, cx);
        assert_eq!(
            d.vault.read_with(cx, |v, _| v.windows().count()),
            if succeeds { 2 } else { 1 }
        );
        if succeeds {
            let bytes = std::fs::read_to_string(d.root.join(NOTE)).unwrap();
            assert!(rnote_seal::open(&bytes, &"first".into()).is_ok_and(|t| *t == "Abefore"));
        } else {
            d.ws.read_with(cx, |w, _| {
                assert!(w.is_unlocked(NOTE));
                assert_eq!(w.notice.as_deref(), Some(crate::shell::MOVE_UNSAVED));
            });
        }
    }
}

#[gpui_kit::test]
fn secret_links_and_cells_reach_the_target_note(cx: &mut TestAppContext) {
    let (_dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    external(&ws, "one\n\n## Section\n", "first", cx);
    ed.update(cx, |_, cx| {
        cx.emit(EditorEvent::OpenLink {
            target: "#Section".into(),
            split: false,
        })
    });
    assert_eq!(
        ed.read_with(cx, |e, _| e.selection_range().unwrap().start),
        5
    );
    ed.update(cx, |_, cx| {
        cx.emit(EditorEvent::OpenLink {
            target: "A".into(),
            split: true,
        })
    });
    draw(win, cx);
    let target = ws.read_with(cx, |w, _| {
        assert_eq!(w.layout.current(), Some("A.md"));
        w.focused_editor().unwrap()
    });
    target.update(cx, |e, cx| e.set_text("---\nyear: 2024\n---\n# A\n", cx));
    ed.update(cx, |_, cx| {
        cx.emit(EditorEvent::SetCell {
            path: "A.md".into(),
            column: "year".into(),
            was: "2024".into(),
            typed: "2025".into(),
        })
    });
    draw(win, cx);
    assert!(target.read_with(cx, |e, _| e.text().contains("year: 2025")));
    assert!(ed.read_with(cx, |e, _| !e.is_dirty()));
}

#[gpui_kit::test]
fn vault_windows_share_passwords_input_and_lock(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let (other, second) = window_at(dir.path().to_str().unwrap(), cx);
    MainPassword::setup(dir.path(), "first".into()).unwrap();
    let armor = seal("note", &"first".into()).unwrap();
    second.update(cx, |w, cx| {
        w.vault.update(cx, |v, _| {
            v.config.lock_after_ms = Some(60000);
            v.took_save("Other.enc", armor);
        });
        w.open_note("Other.enc", cx);
    });
    draw(other, cx);
    opened(win, &ws, cx);
    draw(other, cx);
    draw(other, cx);
    assert!(second.read_with(cx, |w, _| w.is_unlocked("Other.enc")));
    cx.executor().advance_clock(Duration::from_secs(45));
    second.update(cx, |w, cx| w.secret_input(cx));
    cx.executor().advance_clock(Duration::from_secs(30));
    draw(win, cx);
    assert!(ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));
    cx.executor().advance_clock(Duration::from_secs(31));
    draw(win, cx);
    draw(other, cx);
    assert!(!ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));
    assert!(!second.read_with(cx, |w, _| w.is_unlocked("Other.enc")));
}

#[gpui_kit::test]
fn restore_distinguishes_damage_and_uses_the_note_hint(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    crate::secret::set_hint(dir.path(), None, "main clue").unwrap();
    crate::secret::set_hint(dir.path(), Some(NOTE), "note clue").unwrap();
    let old = seal("old", &"before".into()).unwrap();
    for (armor, damaged) in [("broken".to_string(), true), (old, false)] {
        let key = ws.update(cx, |w, cx| {
            w.open_history(NOTE, None, cx);
            w.ask_restore(w.layout.focused, NOTE, armor.into(), cx);
            (w.layout.focused, history_view::history_path(NOTE))
        });
        draw(win, cx);
        ws.update(cx, |w, cx| {
            w.restore_secret(key.clone(), "wrong".into(), cx)
        });
        draw(win, cx);
        ws.read_with(cx, |w, _| {
            let prompt = &w.secrets.prompts[&key];
            if damaged {
                assert!(matches!(
                    prompt.state,
                    PromptState::Failed("rnote cannot open this version.")
                ));
            } else {
                assert!(
                    matches!(&prompt.state, PromptState::WrongPassword(Some(h)) if h == "note clue")
                );
            }
        });
    }
}

#[gpui_kit::test]
fn an_unreadable_outside_edit_locks_only_its_note(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    MainPassword::setup(dir.path(), "first".into()).unwrap();
    opened(win, &ws, cx);
    let other = seal("second", &"first".into()).unwrap();
    ws.update(cx, |w, cx| {
        w.vault.update(cx, |v, _| v.took_save("Other.enc", other));
        w.open_note("Other.enc", cx);
    });
    draw(win, cx);
    draw(win, cx);
    external(&ws, "changed", "other", cx);
    ws.read_with(cx, |w, cx| {
        assert!(!w.is_unlocked(NOTE));
        assert!(w.is_unlocked("Other.enc"));
        assert!(w.vault.read(cx).secrets.main.is_some());
    });
}

#[gpui_kit::test]
fn lock_command_works_after_the_last_secret_tab_closes(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    MainPassword::setup(dir.path(), "first".into()).unwrap();
    opened(win, &ws, cx);
    ws.update(cx, |w, cx| w.close_tab(cx));
    draw(win, cx);
    win.update(cx, |_, window, cx| {
        assert!(window.is_action_available(&crate::actions::LockSecretNotes, cx));
        window.dispatch_action(Box::new(crate::actions::LockSecretNotes), cx);
    })
    .unwrap();
    draw(win, cx);
    ws.read_with(cx, |w, cx| assert!(w.vault.read(cx).secrets.main.is_none()));
    win.update(cx, |_, window, cx| {
        assert!(!window.is_action_available(&crate::actions::LockSecretNotes, cx));
    })
    .unwrap();
}

#[gpui_kit::test]
fn new_secret_tab_never_enters_the_saved_session(cx: &mut TestAppContext) {
    let (_dir, _win, ws) = desk(cx);
    ws.update(cx, |w, cx| {
        w.vault
            .update(cx, |v, _| v.config.lock_after_ms = Some(60000));
        w.new_secret(cx);
        w.remember_current(cx);
        assert_eq!(w.layout.current(), Some(NEW));
        assert_eq!(w.session_layout().paths(), [NOTE]);
        let state = &w.vault.read(cx).state;
        assert_eq!(state.layout.paths(), [NOTE]);
        assert_ne!(state.last_note.as_deref(), Some(NEW));
    });
}

#[gpui_kit::test]
fn closing_one_window_keeps_the_lock_of_the_others(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    opened(win, &ws, cx);
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(win, cx);
    let (other, _second) = window_at(dir.path().to_str().unwrap(), cx);
    draw(other, cx);
    let mut closing = gpui_kit::VisualTestContext::from_window(other.into(), cx);
    assert!(closing.simulate_close());
    ws.read_with(cx, |w, cx| {
        assert!(w.is_unlocked(NOTE));
        assert!(w.vault.read(cx).secrets.idle.is_some());
    });
    cx.executor().advance_clock(Duration::from_secs(301));
    cx.run_until_parked();
    assert!(!ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));
}

#[gpui_kit::test]
fn a_slow_save_leaves_an_open_note_alone_until_it_closes(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let ed = opened(win, &ws, cx);
    let socket = dir.path().join("s");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let engine = Arc::new(crate::engine::Engine::connected_to(&socket));
    let vault = ws.read_with(cx, |w, _| w.vault.clone());
    vault.update(cx, |v, _| v.use_engine(engine));
    ed.update(cx, |e, cx| {
        e.insert("A", cx);
        e.flush(cx);
    });
    cx.executor().advance_clock(Duration::from_secs(9));
    draw(win, cx);
    ed.read_with(cx, |e, _| {
        assert!(
            e.secret_save()
                .is_some_and(|(text, _)| text.starts_with('A'))
        )
    });
    ws.update(cx, |w, cx| {
        assert!(w.notice.is_none());
        let key = (w.layout.focused, NOTE.to_string());
        assert!(w.secrets.is_late(&key) && !w.is_preview(key.0, NOTE));
        assert_eq!(w.tab_state(&key, cx), Some((true, true)));
        w.lock(cx);
        assert_eq!(w.tab_state(&key, cx), Some((true, false)));
    });
    draw(win, cx);
    unlock(win, &ws, "first", cx);
    let saving = |w: &Workspace| {
        let mut prompts = w.secrets.prompts.values();
        prompts.any(|p| matches!(p.state, PromptState::Saving))
    };
    assert!(ws.read_with(cx, |w, _| saving(w)));
    cx.executor().advance_clock(Duration::from_secs(3));
    draw(win, cx);
    recovered(dir.path(), "Aone\n\ntwo\n");
    draw(win, cx);
    assert!(!ws.read_with(cx, |w, _| saving(w)));
}

#[gpui_kit::test]
fn a_secret_save_waits_for_a_rename_to_land(cx: &mut TestAppContext) {
    for lock in [false, true] {
        let d = dir_vault(&[(NOTE, "")], cx);
        let armor = seal("before", &"first".into()).unwrap();
        d.vault.update(cx, |v, _| v.took_save(NOTE, armor.clone()));
        std::fs::write(d.root.join(NOTE), armor).unwrap();
        fake_engine(&d, None, cx);
        d.ws.update(cx, |w, cx| w.open_note(NOTE, cx));
        draw(d.w, cx);
        let view = opened(d.w, &d.ws, cx);
        let next = "Later.md.enc";
        d.vault.update(cx, |v, cx| {
            crate::vault::tests::sync(v);
            v.rename_note(NOTE, next, cx)
        });
        view.update(cx, |e, cx| {
            e.insert("A", cx);
            e.flush(cx);
        });
        if lock {
            d.ws.update(cx, |w, cx| w.lock(cx));
        }
        wait(&d, cx, "rename", |_| d.root.join(next).exists());
        cx.executor().advance_clock(Duration::from_secs(3));
        draw(d.w, cx);
        assert!(d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
        d.vault.update(cx, |v, cx| {
            let record = crate::vault::tests::change(1, "move", NOTE, Some(next));
            v.on_change(record, true, cx);
        });
        wait(&d, cx, "save after rename", |cx| {
            !d.ws.read_with(cx, |w, cx| w.has_drafts(cx))
        });
        let saved = std::fs::read_to_string(d.root.join(next)).unwrap();
        assert!(rnote_seal::open(&saved, &"first".into()).is_ok_and(|s| *s == "Abefore"));
        assert_eq!(d.ws.read_with(cx, |w, _| w.is_unlocked(next)), !lock);
        assert!(!d.root.join("Diary.md.recovered.enc").exists());
        assert!(!d.root.join("Later.md.recovered.enc").exists());
    }
}

#[gpui_kit::test]
fn a_failed_automatic_try_keeps_a_newer_own_password(cx: &mut TestAppContext) {
    let (dir, win, ws) = desk(cx);
    let main = MainPassword::setup(dir.path(), "main".into()).unwrap();
    let vault = ws.read_with(cx, |w, _| w.vault.clone());
    vault.update(cx, |v, _| v.secrets.main = Some(main));
    win.update(cx, |_, window, cx| {
        ws.update(cx, |w, cx| {
            let key = (w.layout.focused, NOTE.to_string());
            w.unlock(key, "main".into(), true, window, cx);
        });
        vault.update(cx, |v, _| v.secrets.own.insert(NOTE.into(), "first".into()));
    })
    .unwrap();
    draw(win, cx);
    draw(win, cx);
    draw(win, cx);
    assert!(ws.read_with(cx, |w, _| w.is_unlocked(NOTE)));

    vault.update(cx, |v, _| {
        v.secrets.forget_own(NOTE, &"main".into());
        assert!(v.secrets.own.contains_key(NOTE));
        v.secrets.forget_own(NOTE, &"first".into());
        assert!(!v.secrets.own.contains_key(NOTE));
    });
}
