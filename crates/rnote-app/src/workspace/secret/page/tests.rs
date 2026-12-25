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
    use crate::{
        engine::Engine,
        shell::Shell,
        state::Saved,
        theme::{Mode, ThemeConfig},
        vault::EngineHandle,
    };
    let output = std::env::var_os("RNOTE_SECRET_SHOTS").map(PathBuf::from);
    for (theme, mode, palette) in [
        ("light", Mode::Light, Palette::LIGHT),
        ("dark", Mode::Dark, Palette::DARK),
    ] {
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
            cx.set_global(Look {
                config: ThemeConfig {
                    mode,
                    ..Default::default()
                },
                dark_window: false,
                palette,
            });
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
            "ask-locked",
            "wrong",
            "other",
            "open",
            "ask-open",
            "allowed",
        ] {
            cx.run_until_parked();
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
            win.update(&mut cx, |_, window, cx| {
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
    }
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
