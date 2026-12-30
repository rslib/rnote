use super::*;
#[cfg(target_os = "macos")]
use crate::secret::set_hint;

#[test]
fn a_suggestion_has_five_words_and_a_common_password_fails() {
    assert_ne!(score("passwordpasswordpassword"), zxcvbn::Score::Four);
    assert_eq!(score("cedar-orbit-biscuit-meadow"), zxcvbn::Score::Four);
    let phrase = suggest();
    assert_eq!(phrase.split('-').count(), 5);
    assert_eq!(score(&phrase), zxcvbn::Score::Four);
}

#[cfg(target_os = "macos")]
#[test]
fn secret_page_pictures() {
    use crate::{engine::Engine, shell::Shell, state::Saved, theme::Mode, vault::EngineHandle};
    let output = std::env::var_os("RNOTE_SECRET_SHOTS").map(PathBuf::from);
    for (theme, mode) in [("light", Mode::Light), ("dark", Mode::Dark)] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().to_string_lossy().into_owned();
        let mut cx = gpui_kit::HeadlessAppContext::with_platform(
            Arc::new(gpui_apple::AppleTextSystem::new()),
            Arc::new(gpui_kit::assets::Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        let vault = cx.update(|cx| {
            gpui_kit::init(cx);
            crate::fonts::register(cx);
            let mut values = rnote_client::script::theme::ThemeValues::default();
            values.mode = mode;
            crate::theme::set_theme(cx, path.clone().into(), 0, values);
            cx.set_global(Saved::load_from(root.path().into()));
            cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
            let vault = cx.new(|cx| {
                let mut v = Vault::bare(path.clone(), cx);
                v.config.lock_after_ms = Some(300000);
                v.files = Arc::new(
                    [
                        "Ideas.md",
                        "Reading list.md",
                        "Journal/April.md",
                        "Work/Plan.md",
                    ]
                    .iter()
                    .collect(),
                );
                v.took_save("Ideas.md", "Ideas".into());
                v
            });
            crate::vault::share(&vault, cx);
            vault
        });
        let win = cx
            .open_window(gpui_kit::size(px(1020.), px(740.)), |window, cx| {
                cx.new(|cx| Shell::new(Some(path), None, window, cx))
            })
            .unwrap();
        let ws = win
            .read_with(&cx, |s, _| s.workspace().unwrap().clone())
            .unwrap();
        let note = "Diary.md.enc";
        let pass = "cedar-orbit-biscuit-meadow";
        let armor=seal("Today was long, but good.\n\nI told nobody yet. I write it here first, because this page is only for me.",&pass.into()).unwrap();
        ws.update(&mut cx, |w, cx| {
            w.open_note("Ideas.md", cx);
            w.new_secret(cx)
        });
        for label in [
            "empty",
            "weak",
            "ready",
            "hint",
            "main",
            "own",
            "locked",
            "password-ask",
            "password-error",
            "ask-locked",
            "wrong",
            "other",
            "open",
            "ask-open",
            "allowed",
            "panel-secret",
            "panel-main",
            "panel-own",
            "change-empty",
            "change-ready",
            "change-working",
            "change-done",
        ] {
            cx.run_until_parked();
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
            win.update(&mut cx, |_, window, cx| {
                if label == "ask-locked" {
                    vault.update(cx, |v, _| {
                        v.config.password = None;
                        v.remember.reset_source();
                    });
                }
                if matches!(label, "ask-locked" | "ask-open") {
                    vault.update(cx, |v, cx| {
                        v.on_event(
                            rnote_client::proto::Event::SecretRead {
                                id: "picture".into(),
                                conn: 1,
                                agent: "claude".into(),
                                keyed: false,
                                path: note.into(),
                            },
                            cx,
                        )
                    });
                    return;
                }
                ws.update(cx, |w, cx| {
                    let set = |i: &Entity<InputState>,
                               value: &str,
                               window: &mut Window,
                               cx: &mut Context<Workspace>| {
                        i.update(cx, |i, cx| i.replace_all(value.to_owned(), window, cx))
                    };
                    match label {
                        "empty" | "weak" | "ready" | "hint" | "main" | "own" => {
                            if label == "main" {
                                w.vault.update(cx, |v, _| {
                                    v.secrets.main =
                                        Some(MainPassword::setup(root.path(), pass.into()).unwrap())
                                });
                                vault.update(cx, |v, cx| {
                                    v.files = Arc::new(v.files.with_inserted(note));
                                    v.tree_rev += 1;
                                    v.took_save(note, armor.clone());
                                    cx.notify()
                                });
                            }
                            let f = w.secrets.form.as_mut().unwrap();
                            f.setup = !matches!(label, "main" | "own");
                            f.own = label == "own";
                            f.hint_open = label == "hint";
                            set(
                                &f.name,
                                if f.setup { "Diary" } else { "Therapy" },
                                window,
                                cx,
                            );
                            set(
                                &f.pass,
                                match label {
                                    "weak" => "password",
                                    "ready" | "hint" => pass,
                                    _ => "",
                                },
                                window,
                                cx,
                            );
                            set(
                                &f.again,
                                if matches!(label, "ready" | "hint") {
                                    pass
                                } else {
                                    ""
                                },
                                window,
                                cx,
                            );
                            if f.hint_open {
                                set(&f.hint, "the street, the dog and two more", window, cx)
                            }
                        }
                        "locked" => {
                            w.close_tab(cx);
                            w.lock(cx);
                            w.open_note(note, cx);
                        }
                        "password-ask" => {
                            vault.update(cx, |v, _| {
                                v.config.password =
                                    Some(rnote_core::config::PasswordSource::Vault {
                                        program: "/bin/sh".into(),
                                        args: vec!["-c".into(), "exit 1".into()],
                                    })
                            });
                            w.retry_password(cx);
                        }
                        "password-error" => {
                            let ask = vault.read(cx).remember.source_ask().unwrap();
                            w.answer_password(&ask, true, cx);
                        }
                        "panel-secret" => {
                            vault.update(cx, |v, cx| v.agent_left(1, cx));
                            w.note_password(cx);
                        }
                        "panel-main" => {
                            w.dismiss_panel(cx);
                            w.open_note("Ideas.md", cx);
                            w.note_password(cx);
                        }
                        "panel-own" => {
                            let f = w.secrets.form.as_mut().unwrap();
                            f.own = true;
                        }
                        "change-empty" => w.change_main(cx),
                        "change-ready" => {
                            let f = w.secrets.form.as_mut().unwrap();
                            set(&f.old, "another", window, cx);
                            set(&f.pass, pass, window, cx);
                            set(&f.again, pass, window, cx);
                        }
                        "change-working" | "change-done" => {
                            let r = w.secrets.rotation.as_mut().unwrap();
                            r.finished = label == "change-done";
                            w.secrets.form.as_mut().unwrap().busy = !r.finished;
                            r.total = 12;
                            r.done = if r.finished { 12 } else { 3 };
                            if r.finished {
                                r.changed = 10;
                                r.skipped.push(("Ideas.md".into(), convert::PARTLY_CHANGED));
                                r.skipped.push((
                                    "Journal/April.md.enc".into(),
                                    crate::workspace::secret::convert::OTHER_PASSWORD,
                                ));
                            }
                        }
                        "allowed" => w.allow_reader("picture", cx),
                        "wrong" => {
                            vault.update(cx, |v, cx| v.agent_left(1, cx));
                            set_hint(root.path(), None, "the street, the dog and two more")
                                .unwrap();
                            let key = (w.layout.focused, note.into());
                            set(&w.secrets.prompts[&key].input, "wrongpassword", window, cx);
                            w.unlock(key, "wrongpassword".into(), false, window, cx);
                        }
                        "other" => {
                            let key = (w.layout.focused, note.into());
                            let prompt = w.secrets.prompts.get_mut(&key).unwrap();
                            set(&prompt.input, "", window, cx);
                            prompt.state = PromptState::Locked;
                            w.vault.update(cx, |v, _| {
                                v.secrets.main = Some(
                                    MainPassword::setup(root.path(), "another".into()).unwrap(),
                                )
                            });
                        }
                        "open" => w.unlock(
                            (w.layout.focused, note.into()),
                            pass.into(),
                            false,
                            window,
                            cx,
                        ),
                        _ => unreachable!(),
                    }
                    cx.notify();
                })
            })
            .unwrap();
            for _ in 0..2 {
                cx.run_until_parked();
                cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
            }
            let image = cx.capture_screenshot(win.into()).unwrap();
            assert!(image.width() > 0);
            if let Some(out) = &output {
                image
                    .save(out.join(format!("{theme}-{label}.png")))
                    .unwrap()
            }
        }
        assert!(ws.read_with(&cx, |w, _| w.is_unlocked(note)));
        let body = "The network\n\n```mermaid\nflowchart LR\nRouter --> Vault --> Backup\n```\n\n| Host | Port |\n| --- | --- |\n| Vault | 443 |\n| Backup | 22 |";
        let encoded = seal(body, &pass.into()).unwrap();
        let before = "This is how the network is wired.\n\n";
        let page = format!(
            "{before}{}\n\nKeep the backup offline.",
            super::super::make::fence(&encoded, "the street and the dog")
        );
        vault.update(&mut cx, |v, _| v.took_save("Ideas.md", page.clone()));
        ws.update(&mut cx, |w, cx| {
            w.close_tab(cx);
            w.open_note("Ideas.md", cx);
            w.follow_disk("Ideas.md", &page, &text_hash(&page), cx);
        });
        for label in ["closed", "asks", "wrong", "open", "make"] {
            for _ in 0..2 {
                cx.run_until_parked();
                cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
            }
            win.update(&mut cx, |_, window, cx| {
                ws.update(cx, |w, cx| {
                    let parent = w.focused_editor().unwrap();
                    match label {
                        "closed" => {}
                        "asks" => w.ask_part(parent, before.len(), window, cx),
                        "wrong" | "open" => {
                            let ask = w.secrets.part_prompt.as_ref().unwrap();
                            let value = if label == "wrong" { "wrong" } else { pass };
                            ask.prompt
                                .input
                                .update(cx, |i, cx| i.replace_all(value, window, cx));
                            w.unlock_part(window, cx);
                        }
                        "make" => {
                            assert!(w.secrets.part.is_some());
                            w.close_part(cx);
                            let text = format!("{before}{body}");
                            parent.update(cx, |e, cx| {
                                e.disk_changed(text.clone(), text_hash(&text), cx)
                            });
                            w.make_at(parent, before.len() + 20, window, cx);
                        }
                        _ => unreachable!(),
                    }
                })
            })
            .unwrap();
            for _ in 0..3 {
                cx.run_until_parked();
                cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
            }
            let image = cx.capture_screenshot(win.into()).unwrap();
            assert!(image.width() > 0);
            if let Some(out) = &output {
                image
                    .save(out.join(format!("{theme}-part-{label}.png")))
                    .unwrap();
            }
        }
    }
}

#[gpui_kit::test]
fn a_part_that_opens_behind_the_settings_waits_for_the_keyboard(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, wait};
    let sealed = seal("hidden", &"main".into()).unwrap();
    let text = format!("a\n\n{}\n", super::super::make::fence(&sealed, ""));
    let d = dir_vault(&[("A.md", &text)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    d.w.update(cx, |shell, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.ask_part(w.focused_editor().unwrap(), 3, window, cx);
            let ask = w.secrets.part_prompt.as_ref().unwrap();
            let input = ask.prompt.input.clone();
            input.update(cx, |i, cx| i.replace_all("main", window, cx));
            w.unlock_part(window, cx);
            assert!(w.secrets.part.is_none());
        });
        shell.toggle_settings(window, cx);
    })
    .unwrap();
    wait(&d, cx, "the part", |cx| {
        d.ws.read_with(cx, |w, _| w.secrets.part.is_some())
    });
    for has_keyboard in [false, true] {
        draw(d.w, cx);
        d.w.update(cx, |shell, window, cx| {
            let part = d.ws.read(cx).secrets.part.as_ref().unwrap();
            let part = part.note.view.focus_handle(cx);
            assert_eq!(part.is_focused(window), has_keyboard);
            if !has_keyboard {
                shell.toggle_settings(window, cx);
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn switching_back_from_a_suggestion_hides_the_main_password(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, press};
    let d = dir_vault(&[], cx);
    MainPassword::setup(&d.root, "main".into()).unwrap();
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    d.ws.update(cx, |w, cx| w.new_secret(cx));
    draw(d.w, cx);
    let mut view = gpui_kit::VisualTestContext::from_window(d.w.into(), cx);
    press("own", &mut view);
    press("suggest", &mut view);
    d.ws.read_with(&view, |w, cx| {
        let f = w.secrets.form.as_ref().unwrap();
        assert!(f.own && !f.pass.read(cx).value().is_empty());
    });
    press("main", &mut view);
    d.ws.read_with(cx, |w, cx| {
        let f = w.secrets.form.as_ref().unwrap();
        assert!(!f.own);
        for field in [&f.pass, &f.again] {
            assert!(field.read(cx).context_menu_capabilities().is_masked());
            assert!(field.read(cx).value().is_empty());
        }
    });
}

#[gpui_kit::test]
fn damaged_hints_allow_setup_and_creation_with_an_own_password(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};

    let d = dir_vault(&[], cx);
    fake_engine(&d, None, cx);
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    let hints = d.root.join(".rnote/secret-hints.json");
    std::fs::create_dir_all(hints.parent().unwrap()).unwrap();
    std::fs::write(&hints, "broken").unwrap();
    let main = "cedar-orbit-biscuit-meadow";
    for (name, password, own) in [
        ("First", main, false),
        ("Second", "nomad-cloud-amber-forest-bicycle", true),
    ] {
        d.ws.update(cx, |w, cx| w.new_secret(cx));
        draw(d.w, cx);
        d.w.update(cx, |_, window, cx| {
            d.ws.update(cx, |w, cx| {
                let form = w.secrets.form.as_mut().unwrap();
                assert_ne!(form.setup, own);
                form.own = own;
                form.hint_open = true;
                for (input, text) in [
                    (&form.name, name),
                    (&form.pass, password),
                    (&form.again, password),
                    (&form.hint, "a clue"),
                ] {
                    input.update(cx, |i, cx| i.replace_all(text.to_owned(), window, cx));
                }
            });
        })
        .unwrap();
        draw(d.w, cx);
        d.ws.update(cx, |w, cx| w.create_secret(cx));
        let path = format!("{name}.md.enc");
        wait(&d, cx, "new secret note", |cx| {
            d.ws.read_with(cx, |w, _| w.is_unlocked(&path))
        });
        let armor = std::fs::read_to_string(d.root.join(&path)).unwrap();
        assert!(rnote_seal::open(&armor, &password.into()).is_ok_and(|t| t.is_empty()));
        if own {
            assert!(rnote_seal::open(&armor, &main.into()).is_err());
        }
        assert!(d.ws.read_with(cx, |w, _| w.notice.as_deref()
            == Some("Could not save the hint.")));
        assert!(std::fs::read_to_string(&hints).is_ok_and(|s| s == "broken"));
    }
}

#[gpui_kit::test]
fn lock_panel_converts_a_loaded_note(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let d = dir_vault(&[("A.md", "first")], cx);
    std::fs::write(d.root.join("A.md"), "first").unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.note_password(cx);
        assert!(w.secrets.panel.is_none());
    });
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    d.ws.update(cx, |w, cx| w.note_password(cx));
    draw(d.w, cx);
    let pass = "cedar-orbit-biscuit-meadow";
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            let f = w.secrets.form.as_mut().unwrap();
            assert!(f.setup);
            for i in [&f.pass, &f.again] {
                i.update(cx, |i, cx| i.replace_all(pass, window, cx));
            }
        })
    })
    .unwrap();
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    wait(&d, cx, "conversion", |cx| {
        d.ws.read_with(cx, |w, _| w.is_unlocked("A.md.enc"))
    });
    let armor = std::fs::read_to_string(d.root.join("A.md.enc")).unwrap();
    assert!(rnote_seal::open(&armor, &pass.into()).is_ok_and(|t| *t == "first"));
    assert!(!d.root.join("A.md").exists());
}

#[gpui_kit::test]
fn change_one_password_keeps_older_armor_by_default(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let path = "Diary.md.enc";
    let old = seal("first", &"old".into()).unwrap();
    let d = dir_vault(&[(path, &old)], cx);
    std::fs::write(d.root.join(path), &old).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        v.config.lock_after_ms = Some(300000);
        v.notes.insert(
            path.into(),
            NoteBody::Sealed(old.clone().into(), text_hash(&old).into()),
        );
        v.secrets.own.insert(path.into(), "old".into());
    });
    d.ws.update(cx, |w, cx| w.open_note(path, cx));
    wait(&d, cx, "open", |cx| {
        d.ws.read_with(cx, |w, _| w.is_unlocked(path))
    });
    d.ws.update(cx, |w, cx| w.note_password(cx));
    draw(d.w, cx);
    let pass = "cedar-orbit-biscuit-meadow";
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            let f = w.secrets.form.as_mut().unwrap();
            assert!(!f.purge);
            f.own = true;
            for i in [&f.pass, &f.again] {
                i.update(cx, |i, cx| i.replace_all(pass, window, cx));
            }
        })
    })
    .unwrap();
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    wait(&d, cx, "change password", |cx| {
        d.ws.read_with(cx, |w, _| w.secrets.panel.is_none() && w.is_unlocked(path))
    });
    let armor = std::fs::read_to_string(d.root.join(path)).unwrap();
    assert!(rnote_seal::open(&armor, &pass.into()).is_ok_and(|t| *t == "first"));
    assert!(rnote_seal::open(&armor, &"old".into()).is_err());
    assert!(rnote_seal::open(&old, &"old".into()).is_ok());
    assert!(!d.root.join("purged.json").exists());
}

fn fill_change(
    d: &crate::workspace::wiring_tests::Dir,
    old: &str,
    new: &str,
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::workspace::windows::draw;
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            let f = w.secrets.form.as_mut().unwrap();
            for (i, s) in [(&f.old, old), (&f.pass, new), (&f.again, new)] {
                i.update(cx, |i, cx| i.replace_all(s, window, cx));
            }
        })
    })
    .unwrap();
    draw(d.w, cx);
}

fn submit_change(
    d: &crate::workspace::wiring_tests::Dir,
    old: &str,
    new: &str,
    cx: &mut gpui_kit::TestAppContext,
) {
    fill_change(d, old, new, cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    crate::workspace::wiring_tests::wait(d, cx, "main password", |cx| {
        d.ws.read_with(cx, |w, _| !w.secrets.form.as_ref().unwrap().busy)
    });
}

#[gpui_kit::test]
fn an_oversized_note_stops_the_password_change_before_install(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    let d = dir_vault(&[("big.md", "")], cx);
    std::fs::File::create(d.root.join("big.md"))
        .unwrap()
        .set_len((64 << 20) + 1)
        .unwrap();
    let old = MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    submit_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    assert!(old.current(&d.root).is_some());
    let error =
        d.ws.read_with(cx, |w, _| w.secrets.form.as_ref().unwrap().error.clone());
    let error = error.unwrap();
    assert!(
        error.contains("too large") && error.contains("big.md"),
        "{error}"
    );
    let sealed = d.root.join("sealed.md.enc");
    std::fs::write(&sealed, seal("note", &"old".into()).unwrap()).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&sealed)
        .unwrap()
        .set_len((24 << 20) + 1)
        .unwrap();
    d.vault.update(cx, |v, _| {
        v.files = std::sync::Arc::new(["sealed.md.enc"].into_iter().collect())
    });
    submit_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    let error = d.ws.read_with(cx, |w, _| {
        w.secrets.form.as_ref().unwrap().error.clone().unwrap()
    });
    assert!(
        error.contains("too large") && error.contains("sealed.md.enc"),
        "{error}"
    );
    assert!(old.current(&d.root).is_some());
}

#[test]
fn a_large_backup_is_not_a_secret_note() {
    let d = tempfile::tempdir().unwrap();
    let name = "backup.tar.enc";
    std::fs::File::create(d.path().join(name))
        .unwrap()
        .set_len(30 << 20)
        .unwrap();
    let files = [name].into_iter().collect();
    for check_only in [true, false] {
        assert_eq!(
            rotate::with_secrets(d.path(), &files, check_only),
            (vec![], vec![])
        );
    }
}

#[gpui_kit::test]
fn change_main_includes_files_synced_during_install(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let d = dir_vault(&[], cx);
    let old = MainPassword::setup(&d.root, "old".into()).unwrap();
    let pass = "cedar-orbit-biscuit-meadow";
    let file = d.root.join("new.md.enc");
    std::fs::write(&file, seal("new", &"old".into()).unwrap()).unwrap();
    std::fs::File::create(d.root.join("big.md"))
        .unwrap()
        .set_len((64 << 20) + 1)
        .unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    fill_change(&d, "old", pass, cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    while old.current(&d.root).is_some() {
        assert!(cx.executor().tick());
    }
    d.vault.update(cx, |v, _| {
        v.files = std::sync::Arc::new(["big.md", "new.md.enc"].into_iter().collect())
    });
    wait(&d, cx, "the second scan", |cx| {
        d.ws.read_with(cx, |w, _| !w.secrets.form.as_ref().unwrap().busy)
    });
    let text = std::fs::read_to_string(file).unwrap();
    assert_eq!(*rnote_seal::open(&text, &pass.into()).unwrap(), "new");
    d.ws.read_with(cx, |w, _| {
        let r = w.secrets.rotation.as_ref().unwrap();
        assert_eq!((r.total, r.done, r.changed), (2, 2, 1));
        assert!(matches!(&r.skipped[..], [(name, reason)] if name == "big.md" && reason.contains("too large")));
    });
    assert!(!d.root.join("purged.json").exists());
}

#[gpui_kit::test]
fn change_main_purges_once_beside_a_note_with_its_own_password(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    let first = seal("first", &"old".into()).unwrap();
    let own = seal("private", &"own".into()).unwrap();
    let notes = [
        ("a.md.enc", first.as_str()),
        ("b.md.enc", first.as_str()),
        ("c.md.enc", own.as_str()),
    ];
    let d = dir_vault(&notes, cx);
    for (name, armor) in notes {
        std::fs::write(d.root.join(name), armor).unwrap();
    }
    MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    d.vault.update(cx, |v, _| v.live = false);
    submit_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    assert!(MainPassword::verify(&d.root, "old".into()).is_some());
    d.vault.update(cx, |v, _| v.live = true);
    submit_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    let sent = std::fs::read_to_string(d.root.join("purged.json")).unwrap();
    let sent: Vec<(String, String)> = serde_json::from_str(&sent).unwrap();
    let paths: Vec<_> = sent.iter().map(|n| n.0.as_str()).collect();
    assert_eq!(paths, ["a.md.enc", "b.md.enc"]);
    d.ws.read_with(cx, |w, _| {
        let skipped = &w.secrets.rotation.as_ref().unwrap().skipped;
        assert!(matches!(&skipped[..], [(p, _)] if p == "c.md.enc"));
    });
}

#[gpui_kit::test]
fn change_main_checks_old_and_reports_each_skip(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    let first = seal("first", &"old".into()).unwrap();
    let own = seal("private", &"own".into()).unwrap();
    let notes = [
        ("a.md.enc", first.as_str()),
        ("b.md.enc", "damaged"),
        ("c.md.enc", own.as_str()),
        ("raced.md.enc", first.as_str()),
    ];
    let d = dir_vault(&notes, cx);
    for (name, armor) in notes {
        std::fs::write(d.root.join(name), armor).unwrap();
    }
    let old = MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    let pass = "cedar-orbit-biscuit-meadow";
    for current in ["wrong", "old"] {
        submit_change(&d, current, pass, cx);
        if current == "wrong" {
            assert!(old.current(&d.root).is_some());
            for (name, armor) in notes {
                assert!(std::fs::read_to_string(d.root.join(name)).is_ok_and(|a| a == armor));
            }
        }
    }
    assert!(MainPassword::verify(&d.root, pass.into()).is_some());
    let armor = std::fs::read_to_string(d.root.join("a.md.enc")).unwrap();
    assert!(rnote_seal::open(&armor, &pass.into()).is_ok_and(|t| *t == "first"));
    assert!(std::fs::read_to_string(d.root.join("c.md.enc")).is_ok_and(|a| a == own));
    assert!(
        std::fs::read_to_string(d.root.join("raced.md.enc"))
            .is_ok_and(|a| a.ends_with("meanwhile\n"))
    );
    d.ws.read_with(cx, |w, _| {
        let r = w.secrets.rotation.as_ref().unwrap();
        assert_eq!(r.done, 4);
        assert_eq!(r.skipped.len(), 3);
    });
    assert!(!d.root.join("purged.json").exists());
}

#[gpui_kit::test]
fn a_change_holds_the_idle_lock_off_and_a_lock_tells_that_it_stopped(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let armor = seal("first", &"old".into()).unwrap();
    let names = ["held1.md.enc", "held2.md.enc", "last.md.enc"];
    let notes = names.map(|n| (n, armor.as_str()));
    let d = dir_vault(&notes, cx);
    for name in names {
        std::fs::write(d.root.join(name), &armor).unwrap();
    }
    MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    fill_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    let at = |cx: &mut gpui_kit::TestAppContext| {
        d.ws.read_with(cx, |w, _| {
            w.secrets
                .rotation
                .as_ref()
                .map_or((0, 0), |r| (r.done, r.total))
        })
    };
    wait(&d, cx, "the first note", |cx| at(cx) == (0, 3));
    let old = std::time::SystemTime::now() - Duration::from_secs(200);
    d.vault
        .update(cx, |v, _| v.secrets.idle.as_mut().unwrap().wall = old);
    std::fs::write(d.root.join("go-held1.md.enc"), "").unwrap();
    wait(&d, cx, "the second note", |cx| at(cx) == (1, 3));
    d.vault.read_with(cx, |v, _| {
        assert!(v.secrets.idle.as_ref().unwrap().wall > old)
    });
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    std::fs::write(d.root.join("go-held2.md.enc"), "").unwrap();
    wait(&d, cx, "notice", |cx| {
        d.ws.read_with(cx, |w, cx| {
            w.notice(cx)
                .is_some_and(|n| n.0.contains("The change stopped"))
        })
    });
    let last = std::fs::read_to_string(d.root.join("last.md.enc")).unwrap();
    assert_eq!(last, armor);
}

#[gpui_kit::test]
fn stop_and_continue_between_parts_write_only_the_complete_note(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let armor = seal("inside", &"old".into()).unwrap();
    let note = format!("```secret\n{armor}```\n").repeat(2);
    let d = dir_vault(&[("A.md", &note)], cx);
    let path = d.root.join("A.md");
    std::fs::write(&path, &note).unwrap();
    fake_engine(&d, None, cx);
    for changed in [true, false] {
        let main = MainPassword::setup(&d.root, "new".into()).unwrap();
        let (pause, paused) = watch::channel(false);
        let change = d.vault.update(cx, |v, cx| {
            v.secrets.pause_after_part = Some(pause.clone());
            v.rekey_file(
                "A.md".into(),
                "old".into(),
                "new".into(),
                Some(main),
                Some(paused),
                cx,
            )
        });
        for part in 0..2 {
            wait(&d, cx, "Stop after one part", |_| *pause.borrow());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), note);
            if changed && part == 1 {
                MainPassword::setup(&d.root, "elsewhere".into()).unwrap();
            }
            pause.send_replace(false);
        }
        let result = cx.foreground_executor().block_test(change);
        if changed {
            assert_eq!(result, Err("The main password changed."));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), note);
            continue;
        }
        assert!(matches!(result, Ok((Some(_), true))));
    }
    let saved = std::fs::read_to_string(path).unwrap();
    let parts = rnote_core::secret_parts(&saved);
    assert_eq!(parts.len(), 2);
    for part in parts {
        assert!(rnote_seal::open(part.armor, &"new".into()).is_ok_and(|t| *t == "inside"));
    }
}

#[gpui_kit::test]
fn a_new_password_of_a_note_deletes_no_history_when_a_part_did_not_open(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    for (part, purges) in [("old", true), ("other", false)] {
        let inside = seal("inside", &part.into()).unwrap();
        let note = seal(&format!("```secret\n{inside}```\n"), &"old".into()).unwrap();
        let d = dir_vault(&[("A.md.enc", &note)], cx);
        std::fs::write(d.root.join("A.md.enc"), &note).unwrap();
        fake_engine(&d, None, cx);
        let change = d.vault.update(cx, |v, cx| {
            let path = "A.md.enc".into();
            v.change_one(path, "old".into(), "new".into(), None, true, cx)
        });
        assert_eq!(cx.foreground_executor().block_test(change), Ok(()));
        assert_eq!(d.root.join("purged.json").exists(), purges);
        let notice = d.vault.read_with(cx, |v, _| v.notice.clone());
        let is_told = notice.is_some_and(|n| n.contains("kept older versions"));
        assert_eq!(is_told, !purges);
    }
}

#[gpui_kit::test]
fn closing_a_change_during_a_note_leaves_all_its_parts_alone(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let armor = seal("inside", &"old".into()).unwrap();
    let note = format!("```secret\n{armor}```\n").repeat(2);
    let d = dir_vault(&[("held.md", &note)], cx);
    let path = d.root.join("held.md");
    std::fs::write(&path, &note).unwrap();
    MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    fill_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    wait(&d, cx, "the note starts", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.secrets.rotation.as_ref().is_some_and(|r| r.total == 1)
        })
    });
    d.ws.update(cx, |w, cx| w.close_tab(cx));
    std::fs::write(d.root.join("go-held.md"), "").unwrap();
    wait(&d, cx, "the change stops", |cx| {
        !d.vault.read_with(cx, |v, _| v.secrets.changing)
    });
    assert_eq!(std::fs::read_to_string(path).unwrap(), note);
    assert!(!d.root.join("purged.json").exists());
}

#[gpui_kit::test]
fn a_lock_during_the_only_note_tells_that_the_change_stopped(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let armor = seal("first", &"old".into()).unwrap();
    let d = dir_vault(&[("held.md.enc", &armor)], cx);
    std::fs::write(d.root.join("held.md.enc"), &armor).unwrap();
    MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    fill_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    wait(&d, cx, "the note starts", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.secrets.rotation.as_ref().is_some_and(|r| r.total == 1)
        })
    });
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    std::fs::write(d.root.join("go-held.md.enc"), "").unwrap();
    wait(&d, cx, "notice", |cx| {
        d.ws.read_with(cx, |w, cx| {
            w.notice(cx)
                .is_some_and(|n| n.0.contains("The change stopped"))
        })
    });
}

#[gpui_kit::test]
fn move_everything_after_interrupted_password_change(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let config = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        cx.set_global(crate::settings_view::OwnDir(config.path().into()));
        cx.set_global(crate::vault::remember::store::Fake::default());
    });
    let old = seal("before", &"old".into()).unwrap();
    let new = seal("after", &"new".into()).unwrap();
    let path = "before.md.enc";
    let d = dir_vault(&[(path, &old), ("after.md.enc", &new)], cx);
    std::fs::write(d.root.join(path), &old).unwrap();
    std::fs::write(d.root.join("after.md.enc"), &new).unwrap();
    let check = MainPassword::setup(&d.root, "new".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
        v.notes.insert(
            path.into(),
            NoteBody::Sealed(old.clone().into(), text_hash(&old).into()),
        );
    });
    d.vault
        .update(cx, |v, cx| v.save_password(Some(check.clone()), cx));
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    let marked = || {
        let text = std::fs::read_to_string(config.path().join("remembered.json")).unwrap();
        text.contains("\"locked\":true")
    };
    wait(&d, cx, "the mark", |_| marked());
    d.ws.update(cx, |w, cx| w.open_note(path, cx));
    draw(d.w, cx);
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.unlock(
                (w.layout.focused, path.into()),
                "old".into(),
                false,
                window,
                cx,
            )
        })
    })
    .unwrap();
    wait(&d, cx, "offer", |cx| {
        d.ws.read_with(cx, |w, _| w.secrets.offer.is_some())
    });
    d.ws.update(cx, |w, cx| w.move_everything(cx));
    draw(d.w, cx);
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            let f = w.secrets.form.as_mut().unwrap();
            f.old.update(cx, |i, cx| i.replace_all("new", window, cx));
        })
    })
    .unwrap();
    d.ws.update(cx, |w, cx| w.run_change(cx));
    wait(&d, cx, "move", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.secrets.rotation.as_ref().is_some_and(|r| r.finished)
        })
    });
    d.ws.read_with(cx, |w, _| {
        let skipped = &w.secrets.rotation.as_ref().unwrap().skipped;
        let reason = crate::workspace::secret::convert::SAME_PASSWORD;
        assert_eq!(skipped[..], [("after.md.enc".to_string(), reason)]);
    });
    assert!(!marked(), "the user typed the main password");
    assert!(check.current(&d.root).is_some());
    assert!(std::fs::read_to_string(d.root.join("after.md.enc")).is_ok_and(|a| a == new));
    let moved = std::fs::read_to_string(d.root.join(path)).unwrap();
    assert!(rnote_seal::open(&moved, &"new".into()).is_ok_and(|t| *t == "before"));
}

#[gpui_kit::test]
fn lock_panel_saves_edits_and_reopens_with_an_own_password(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::{draw, type_in};
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, wait};
    let d = dir_vault(&[("A.md", "first")], cx);
    std::fs::write(d.root.join("A.md"), "first").unwrap();
    fake_engine(&d, None, cx);
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    type_in(&d.ws, "last ", cx);
    d.ws.update(cx, |w, cx| w.note_password(cx));
    draw(d.w, cx);
    let pass = "cedar-orbit-biscuit-meadow";
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            let f = w.secrets.form.as_mut().unwrap();
            f.own = true;
            for i in [&f.pass, &f.again] {
                i.update(cx, |i, cx| i.replace_all(pass, window, cx));
            }
        })
    })
    .unwrap();
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    wait(&d, cx, "lock dirty note", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        d.ws.read_with(cx, |w, _| {
            assert!(
                w.secrets.form.as_ref().is_none_or(|f| f.error.is_none()),
                "{:?}",
                w.secrets.form.as_ref().and_then(|f| f.error.clone())
            );
            w.is_unlocked("A.md.enc")
        })
    });
    let armor = std::fs::read_to_string(d.root.join("A.md.enc")).unwrap();
    assert!(rnote_seal::open(&armor, &pass.into()).is_ok_and(|t| *t == "last first"));
}

#[gpui_kit::test]
fn change_main_keeps_history_and_reports_a_damaged_part(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    let good = seal("one", &"old".into()).unwrap();
    let bad = "-----BEGIN AGE ENCRYPTED FILE-----\nAAAA\n-----END AGE ENCRYPTED FILE-----\n";
    let note = format!("```secret\n{good}```\n\n```secret\n{bad}```");
    assert_eq!(rnote_core::secret_parts(&note).len(), 2);
    let nested = seal(&note, &"old".into()).unwrap();
    let notes = [("a.md", note.as_str()), ("b.md.enc", nested.as_str())];
    let d = dir_vault(&notes, cx);
    for (path, text) in notes {
        std::fs::write(d.root.join(path), text).unwrap();
    }
    MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    submit_change(&d, "old", "cedar-orbit-biscuit-meadow", cx);
    assert!(!d.root.join("purged.json").exists());
    for (path, text) in notes {
        assert_eq!(std::fs::read_to_string(d.root.join(path)).unwrap(), text);
        d.ws.read_with(cx, |w, _| {
            let report = w.secrets.rotation.as_ref().unwrap();
            assert!(report.finished);
            assert!(report.skipped.iter().any(|(name, why)| name == path
                && why.contains("damaged")
                && why.contains("part")));
        });
    }
}

#[gpui_kit::test]
fn change_main_includes_clear_and_nested_parts(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    let pass = "cedar-orbit-biscuit-meadow";
    let first = seal("one", &"old".into()).unwrap();
    let own = seal("two", &"own".into()).unwrap();
    let note = format!("```secret\n{first}```\n\n```secret\n{own}```");
    let sealed = seal(&note, &"old".into()).unwrap();
    let moved = seal(&note, &pass.into()).unwrap();
    let notes = [
        ("a.md", note.as_str()),
        ("b.md.enc", sealed.as_str()),
        ("c.md.enc", moved.as_str()),
    ];
    let d = dir_vault(&notes, cx);
    for (name, text) in notes {
        std::fs::write(d.root.join(name), text).unwrap();
    }
    MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
        v.notes.clear();
    });
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    submit_change(&d, "old", pass, cx);
    assert!(!d.root.join("purged.json").exists());
    d.ws.read_with(cx, |w, _| {
        let report = w.secrets.rotation.as_ref().unwrap();
        assert_eq!(report.changed, 0);
        assert_eq!(report.skipped.len(), notes.len());
        for (_, reason) in &report.skipped {
            assert_eq!(
                *reason,
                "Partly changed. A part did not open. rnote kept older versions."
            );
        }
    });
    for (name, _) in notes {
        let disk = std::fs::read_to_string(d.root.join(name)).unwrap();
        let clear = if name.ends_with(".enc") {
            rnote_seal::open(&disk, &pass.into()).unwrap().to_string()
        } else {
            disk
        };
        let parts = rnote_core::secret_parts(&clear);
        assert_eq!(parts.len(), 2);
        assert!(rnote_seal::open(parts[0].armor, &pass.into()).is_ok_and(|s| *s == "one"));
        assert!(parts[1].armor == own);
        d.ws.read_with(cx, |w, _| {
            assert!(
                w.secrets
                    .rotation
                    .as_ref()
                    .unwrap()
                    .skipped
                    .iter()
                    .any(|(path, _)| path == name)
            )
        });
    }
}

#[test]
fn a_change_counts_only_notes_with_something_secret() {
    let d = tempfile::tempdir().unwrap();
    let armor = seal("text", &"old".into()).unwrap();
    std::fs::write(d.path().join("plain.md"), "```secret\nnot armor\n```").unwrap();
    std::fs::write(d.path().join("part.md"), format!("```secret\n{armor}```")).unwrap();
    let all = ["plain.md", "part.md", "whole.md.enc", "gone.md"]
        .into_iter()
        .collect();
    let (found, large) = rotate::with_secrets(d.path(), &all, false);
    assert!(large.is_empty());
    assert_eq!(found, ["part.md", "whole.md.enc", "gone.md"]);
}

#[gpui_kit::test]
fn change_main_keeps_the_unsaved_text_of_a_clear_note_with_a_part(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::workspace::windows::{draw, type_in};
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    let pass = "cedar-orbit-biscuit-meadow";
    let armor = seal("one", &"old".into()).unwrap();
    let note = format!("above\n\n```secret\n{armor}```\n");
    let d = dir_vault(&[("A.md", &note)], cx);
    std::fs::write(d.root.join("A.md"), &note).unwrap();
    MainPassword::setup(&d.root, "old".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let view = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    type_in(&d.ws, "last ", cx);
    d.ws.update(cx, |w, cx| w.change_main(cx));
    draw(d.w, cx);
    fill_change(&d, "old", pass, cx);
    d.ws.update(cx, |w, cx| w.create_secret(cx));
    crate::workspace::wiring_tests::wait(&d, cx, "main password", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        !view.read_with(cx, |e, _| e.is_dirty())
            && d.ws
                .read_with(cx, |w, _| !w.secrets.form.as_ref().unwrap().busy)
    });
    let disk = std::fs::read_to_string(d.root.join("A.md")).unwrap();
    assert!(disk.starts_with("last above"), "{disk}");
    let parts = rnote_core::secret_parts(&disk);
    assert_eq!(parts.len(), 1);
    assert!(rnote_seal::open(parts[0].armor, &pass.into()).is_ok_and(|s| *s == "one"));
    let again = d.vault.update(cx, |v, cx| {
        v.rekey_file("A.md".into(), "old".into(), pass.into(), None, None, cx)
    });
    let again = cx.foreground_executor().block_test(again);
    assert_eq!(again.err(), Some(convert::SAME_PASSWORD));

    let own = seal("two", &"own".into()).unwrap();
    std::fs::write(
        d.root.join("A.md"),
        format!("{disk}\n```secret\n{own}```\n"),
    )
    .unwrap();
    let mixed = d.vault.update(cx, |v, cx| {
        v.rekey_file("A.md".into(), "old".into(), pass.into(), None, None, cx)
    });
    let mixed = cx.foreground_executor().block_test(mixed);
    assert_eq!(mixed, Ok((None, false)));
}

#[gpui_kit::test]
fn remember_after_change_even_when_the_store_fails(cx: &mut gpui_kit::TestAppContext) {
    use crate::vault::remember::store::Fake;
    use crate::workspace::windows::draw;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine};
    for fail in [false, true] {
        let config = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        cx.update(|cx| {
            cx.set_global(crate::settings_view::OwnDir(config.path().into()));
            cx.set_global(fake.clone());
        });
        let d = dir_vault(&[("a.md", "plain")], cx);
        let main = MainPassword::setup(&d.root, "old".into()).unwrap();
        fake_engine(&d, None, cx);
        d.vault.update(cx, |v, cx| {
            (v.fresh, v.live) = (true, true);
            v.config.lock_after_ms = Some(300000);
            v.save_password(Some(main), cx);
        });
        draw(d.w, cx);
        fake.0.borrow_mut().fail_write = fail;
        d.ws.update(cx, |w, cx| w.change_main(cx));
        draw(d.w, cx);
        let pass = "cedar-orbit-biscuit-meadow";
        submit_change(&d, "old", pass, cx);
        draw(d.w, cx);
        assert!(MainPassword::verify(&d.root, pass.into()).is_some());
        let calls = fake.0.borrow();
        assert_eq!(calls.reads, 0);
        assert_eq!(calls.writes, 2);
        if fail {
            assert!(calls.entries.is_empty());
            assert!(
                d.vault
                    .read_with(cx, |v, _| !v.remember.on() && v.notice.is_some())
            );
        } else {
            assert!(
                calls.entries.len() == 1
                    && calls
                        .entries
                        .values()
                        .all(|p| p.as_slice() == pass.as_bytes())
            );
        }
    }
}

#[gpui_kit::test]
fn typing_a_secret_name_checks_the_file_list_once_per_revision(cx: &mut gpui_kit::TestAppContext) {
    use crate::workspace::windows::draw;
    let d = crate::workspace::wiring_tests::dir_vault(&[], cx);
    d.vault.update(cx, |v, _| {
        v.config.lock_after_ms = Some(300000);
        v.files = Arc::new((0..50_000).map(|i| format!("n{i:05}.md")).collect());
    });
    SEALED_CHECKS.set(0);
    d.ws.update(cx, |w, cx| w.new_secret(cx));
    draw(d.w, cx);
    assert!(d.ws.read_with(cx, |w, _| w.secrets.form.as_ref().unwrap().setup));
    gpui_kit::VisualTestContext::from_window(d.w.into(), cx).simulate_input("a");
    draw(d.w, cx);
    assert_eq!(SEALED_CHECKS.get(), 50_000);
    d.vault.update(cx, |v, cx| v.toggle_folder("P", false, cx));
    draw(d.w, cx);
    assert_eq!(SEALED_CHECKS.get(), 50_000, "only the folder changed");
    d.vault.update(cx, |v, cx| {
        v.files = Arc::new(["a.md.enc", "b.md"].iter().collect());
        v.tree_rev += 1;
        cx.notify();
    });
    draw(d.w, cx);
    assert_eq!(SEALED_CHECKS.get(), 50_001);
    d.vault.update(cx, |v, cx| {
        v.files = Arc::new(["b.md"].iter().collect());
        cx.notify();
    });
    draw(d.w, cx);
    assert_eq!(SEALED_CHECKS.get(), 50_002);
}
