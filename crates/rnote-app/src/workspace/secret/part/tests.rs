use super::*;
use crate::workspace::{
    windows::draw,
    wiring_tests::{Dir, dir_vault, fake_engine, wait},
};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn part_saves_only_armor_and_survives_lock(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let config = tempfile::tempdir().unwrap();
    let fake = crate::vault::remember::store::Fake::default();
    cx.update(|cx| {
        cx.set_global(fake.clone());
        cx.set_global(crate::settings_view::OwnDir(config.path().into()));
    });
    let armor = seal("old", &"first".into()).unwrap();
    let note = format!("above\n```secret hint=\"home\"\n{}```\nbelow", armor);
    let d = dir_vault(&[("A.md", &note)], cx);
    let main = MainPassword::setup(&d.root, "first".into()).unwrap();
    d.vault.update(cx, |v, cx| v.save_password(Some(main), cx));
    std::fs::write(d.root.join("A.md"), &note).unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    for password in ["wrong", "first"] {
        d.w.update(cx, |_, window, cx| {
            d.ws.update(cx, |w, cx| {
                w.ask_part(parent.clone(), 6, window, cx);
                let ask = w.secrets.part_prompt.as_ref().unwrap();
                ask.prompt
                    .input
                    .update(cx, |i, cx| i.replace_all(password, window, cx));
                w.unlock_part(window, cx);
            })
        })
        .unwrap();
        draw(d.w, cx);
        if password == "wrong" {
            d.ws.read_with(cx, |w, _| {
                let prompt = &w.secrets.part_prompt.as_ref().unwrap().prompt;
                assert!(matches!(&prompt.state, PromptState::WrongPassword(Some(h)) if h=="home"));
            });
        }
    }
    assert_eq!(fake.0.borrow().reads, 0);
    assert_eq!(fake.0.borrow().writes, 1);
    let view = d.ws.read_with(cx, |w, _| {
        w.secrets.part.as_ref().unwrap().note.view.clone()
    });
    view.update(cx, |e, cx| e.set_text("quokka", cx));
    cx.executor().advance_clock(Duration::from_secs(3));
    view.update(cx, |e, cx| e.set_text("quokkalast", cx));
    d.ws.update(cx, |w, cx| w.lock(cx));
    wait(&d, cx, "part save", |cx| {
        !d.ws.read_with(cx, |w, cx| w.has_drafts(cx))
    });
    let disk = std::fs::read_to_string(d.root.join("A.md")).unwrap();
    assert!(!disk.contains("quokka"));
    assert!(!parent.read_with(cx, |e, _| e.text().contains("quokka")));
    let parts = rnote_core::secret_parts(&disk);
    assert_eq!(parts.len(), 1);
    assert!(rnote_seal::open(parts[0].armor, &"first".into()).is_ok_and(|t| *t == "quokkalast"));
}
#[test]
fn position_tracks_equal_armor_and_refuses_an_ambiguous_deletion() {
    let armor = include_str!("../../../../../rnote-seal/tests/armor_scrypt.txt");
    let fence = format!("```secret\n{armor}```");
    let pair = format!("{fence}\n{fence}");
    let second = Anchor::new(&pair, fence.len() + 1, armor).unwrap();
    let edited = format!("above\n{pair}\nbelow");
    assert_eq!(second.find(&edited).unwrap().range.start, fence.len() + 7);
    assert!(second.find(&fence).is_none());
    let single = Anchor::new(&fence, 0, armor).unwrap();
    assert_eq!(
        single.find(&format!("moved\n{fence}")).unwrap().range.start,
        6
    );
    assert!(single.find("").is_none());
    let mut spot = Spot::new(&fence, 0, armor, 0).unwrap();
    spot.saved_as(&second, &single);
    assert!(spot.find("").is_none());
    assert_eq!(spot.find(&fence), Some(0));
    assert!(single.find(&fence.replace("YWdl", "YWdk")).is_none());
}

#[gpui_kit::test]
fn make_secret_clears_both_undo_stacks(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "rareword")], cx);
    std::fs::write(d.root.join("A.md"), "rareword").unwrap();
    fake_engine(&d, None, cx);
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    d.vault.update(cx, |v, cx| {
        v.keep_folds("A.md", vec![(0, "rareword".into())], cx)
    });
    let previous = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.make_secret(window, cx);
            let form = w.secrets.make.as_mut().unwrap();
            form.own = true;
            for input in [&form.pass, &form.again] {
                input.update(cx, |i, cx| {
                    i.replace_all("cedar-orbit-biscuit-meadow", window, cx)
                });
            }
            w.submit_make(window, cx);
        })
    })
    .unwrap();
    wait(&d, cx, "purge and live part", |cx| {
        d.root.join("purged.json").exists() && d.ws.read_with(cx, |w, _| w.secrets.part.is_some())
    });
    assert!(previous.read_with(cx, |e, _| e.text().is_empty()));
    d.vault
        .read_with(cx, |v, _| assert!(v.state.folds.is_empty()));
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    d.w.update(cx, |_, window, cx| {
        window.focus(&parent.focus_handle(cx), cx)
    })
    .unwrap();
    let mut vcx = gpui_kit::VisualTestContext::from_window(d.w.into(), cx);
    for key in ["secondary-z", "secondary-shift-z"] {
        vcx.simulate_keystrokes(key);
        assert!(!parent.read_with(&vcx, |e, _| e.text().contains("rareword")));
    }
    assert!(
        !std::fs::read_to_string(d.root.join("A.md"))
            .unwrap()
            .contains("rareword")
    );
}

#[gpui_kit::test]
fn slash_secret_asks_before_the_empty_part(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "")], cx);
    std::fs::write(d.root.join("A.md"), "").unwrap();
    fake_engine(&d, None, cx);
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    d.w.update(cx, |_, window, cx| {
        window.focus(&parent.focus_handle(cx), cx)
    })
    .unwrap();
    let mut vcx = gpui_kit::VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("/secret");
    vcx.simulate_keystrokes("enter");
    draw(d.w, cx);
    d.ws.read_with(cx, |w, _| {
        assert!(w.secrets.make.is_some() && w.secrets.part.is_none())
    });
    assert!(parent.read_with(cx, |e, _| e.text().is_empty()));
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            let form = w.secrets.make.as_mut().unwrap();
            form.own = true;
            for input in [&form.pass, &form.again] {
                input.update(cx, |i, cx| {
                    i.replace_all("cedar-orbit-biscuit-meadow", window, cx)
                });
            }
            w.submit_make(window, cx);
        })
    })
    .unwrap();
    wait(&d, cx, "empty part", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        d.ws.read_with(cx, |w, cx| {
            w.secrets
                .part
                .as_ref()
                .is_some_and(|p| p.note.view.read(cx).text().is_empty())
        })
    });
    let disk = std::fs::read_to_string(d.root.join("A.md")).unwrap();
    assert_eq!(rnote_core::secret_parts(&disk).len(), 1);
}

#[gpui_kit::test]
fn scripts_skip_the_open_part_and_agent_edits_leave_a_recovery_copy(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let armor = seal("one", &"first".into()).unwrap();
    let note = format!("above\n{}\nbelow", make::fence(&armor, "home"));
    let d = dir_vault(&[("A.md", &note)], cx);
    let file = d.root.join("A.md");
    std::fs::write(&file, &note).unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.open_part(
                parent.clone(),
                6,
                &armor,
                ("one", "first".into()),
                window,
                cx,
            );
            w.on_ext_command(ExtUiCommand::InsertText("unexpected".into()), cx);
        })
    })
    .unwrap();
    assert!(parent.read_with(cx, |e, _| e.text() == note));
    let view = d.ws.read_with(cx, |w, _| {
        w.secrets.part.as_ref().unwrap().note.view.clone()
    });
    view.update(cx, |e, cx| e.set_text("latest", cx));
    let other = seal("other", &"other".into()).unwrap();
    let outside = note.replace(&armor, &other);
    std::fs::write(&file, &outside).unwrap();
    parent.update(cx, |e, cx| {
        e.disk_changed(outside.clone(), text_hash(&outside), cx)
    });
    d.ws.update(cx, |w, cx| w.flush_all(cx));
    wait(&d, cx, "recovery", |cx| {
        !d.ws.read_with(cx, |w, cx| w.has_drafts(cx))
    });
    assert!(std::fs::read_to_string(file).unwrap() == outside);
    let copy = std::fs::read_to_string(d.root.join("A.md.recovered.enc")).unwrap();
    assert!(rnote_seal::open(&copy, &"first".into()).is_ok_and(|s| *s == "latest"));
}

#[gpui_kit::test]
fn two_windows_keep_one_live_part_and_edits_on_both_sides(cx: &mut TestAppContext) {
    use crate::workspace::windows::window_at;
    cx.executor().allow_parking();
    let armor = seal("one", &"first".into()).unwrap();
    let fence = make::fence(&armor, "home");
    let note = format!("above\n\n{fence}\n\nbelow");
    let d = dir_vault(&[("A.md", &note)], cx);
    let file = d.root.join("A.md");
    std::fs::write(&file, &note).unwrap();
    fake_engine(&d, None, cx);
    let (win, ws) = window_at(d.root.to_str().unwrap(), cx);
    for (win, ws) in [(d.w, &d.ws), (win, &ws)] {
        ws.update(cx, |w, cx| w.open_note("A.md", cx));
        draw(win, cx);
        win.update(cx, |_, window, cx| {
            ws.update(cx, |w, cx| {
                let parent = w.focused_editor().unwrap();
                w.open_part(parent, 7, &armor, ("one", "first".into()), window, cx);
            })
        })
        .unwrap();
        draw(win, cx);
    }
    assert!(d.ws.read_with(cx, |w, _| w.secrets.part.is_none()));
    let (parent, view) = ws.read_with(cx, |w, _| {
        let part = w.secrets.part.as_ref().unwrap();
        (part.parent.clone(), part.note.view.clone())
    });
    let user = format!("user\n\n{fence}\n\nuser below");
    parent.update(cx, |e, cx| {
        e.set_text(&user, cx);
        e.flush(cx);
    });
    wait(&d, cx, "user edits", |cx| {
        !parent.read_with(cx, |e, _| e.is_dirty())
    });
    for who in ["agent", "outside"] {
        let change = format!("{who} above\n\n{fence}\n\n{who} below");
        std::fs::write(&file, &change).unwrap();
        parent.update(cx, |e, cx| {
            e.disk_changed(change.clone(), text_hash(&change), cx)
        });
        draw(win, cx);
        assert!(ws.read_with(cx, |w, _| w.secrets.part.is_some()));
    }
    view.update(cx, |e, cx| e.set_text("second", cx));
    ws.update(cx, |w, cx| w.close_tab(cx));
    wait(&d, cx, "close tab", |cx| {
        !ws.read_with(cx, |w, cx| w.has_drafts(cx))
    });
    let disk = std::fs::read_to_string(file).unwrap();
    assert!(disk.starts_with("outside above") && disk.ends_with("outside below"));
    assert!(
        rnote_seal::open(rnote_core::secret_parts(&disk)[0].armor, &"first".into())
            .is_ok_and(|t| *t == "second")
    );
}

#[gpui_kit::test]
fn deleting_the_fence_before_the_parent_saves_recovers_the_edit(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let armor = seal("one", &"first".into()).unwrap();
    let note = make::fence(&armor, "");
    let d = dir_vault(&[("A.md", &note)], cx);
    let file = d.root.join("A.md");
    std::fs::write(&file, &note).unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.open_part(
                parent.clone(),
                0,
                &armor,
                ("one", "first".into()),
                window,
                cx,
            );
            let view = w.secrets.part.as_ref().unwrap().note.view.clone();
            view.update(cx, |e, cx| e.set_text("latest", cx));
            parent.update(cx, |e, cx| e.set_text("removed", cx));
            w.sweep_parts(cx);
        })
    })
    .unwrap();
    wait(&d, cx, "part closed", |cx| {
        !d.ws.read_with(cx, |w, cx| w.secrets.dirty(cx))
    });
    assert!(std::fs::read_to_string(&file).is_ok_and(|s| s == note));
    let copy = std::fs::read_to_string(d.root.join("A.md.recovered.enc")).unwrap();
    assert!(rnote_seal::open(&copy, &"first".into()).is_ok_and(|s| *s == "latest"));
}

#[gpui_kit::test]
fn a_secret_note_asks_for_each_part_and_saves_both_layers(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let path = "Diary.md.enc";
    let first = seal("first", &"outer".into()).unwrap();
    let second = seal("second", &"own".into()).unwrap();
    let note = format!(
        "{}\n\n{}",
        make::fence(&first, ""),
        make::fence(&second, "")
    );
    let armor = seal(&note, &"outer".into()).unwrap();
    let d = dir_vault(&[(path, &armor)], cx);
    let file = d.root.join(path);
    std::fs::write(&file, &armor).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| {
        v.config.lock_after_ms = Some(300000);
        v.notes.insert(
            path.into(),
            NoteBody::Sealed(armor.clone().into(), text_hash(&armor).into()),
        );
        v.secrets.own.insert(path.into(), "outer".into());
    });
    d.ws.update(cx, |w, cx| w.open_note(path, cx));
    wait(&d, cx, "outer", |cx| {
        d.ws.read_with(cx, |w, _| w.is_unlocked(path))
    });
    let parent = d.ws.read_with(cx, |w, _| {
        w.secrets.open.values().next().unwrap().view.clone()
    });
    for (i, pass) in ["outer", "own"].into_iter().enumerate() {
        let text = parent.read_with(cx, |e, _| e.text());
        let at = rnote_core::secret_parts(&text)[i].range.start;
        d.w.update(cx, |_, window, cx| {
            d.ws.update(cx, |w, cx| {
                w.ask_part(parent.clone(), at, window, cx);
                assert!(w.secrets.part.is_none());
                let ask = w.secrets.part_prompt.as_ref().unwrap();
                ask.prompt
                    .input
                    .update(cx, |i, cx| i.replace_all(pass, window, cx));
                w.unlock_part(window, cx);
            })
        })
        .unwrap();
        wait(&d, cx, "inner", |cx| {
            d.ws.read_with(cx, |w, _| w.secrets.part.is_some())
        });
        d.ws.update(cx, |w, cx| {
            let view = w.secrets.part.as_ref().unwrap().note.view.clone();
            view.update(cx, |e, cx| e.set_text("edited", cx));
            w.close_part(cx);
        });
        wait(&d, cx, "saved part", |cx| {
            !d.ws.read_with(cx, |w, cx| w.secrets.dirty(cx))
        });
        let wire = std::fs::read_to_string(&file).unwrap();
        let text = rnote_seal::open(&wire, &"outer".into()).unwrap();
        assert!(!text.contains("edited"));
        assert!(
            rnote_seal::open(rnote_core::secret_parts(&text)[i].armor, &pass.into())
                .is_ok_and(|t| *t == "edited")
        );
    }
}

#[gpui_kit::test]
fn without_encryption_no_way_to_make_a_part_shows(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "text")], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| w.make_secret(window, cx));
        window.focus(&parent.focus_handle(cx), cx)
    })
    .unwrap();
    let mut vcx = gpui_kit::VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_keystrokes("enter");
    vcx.simulate_input("/secret");
    vcx.simulate_keystrokes("enter");
    draw(d.w, cx);
    d.ws.read_with(cx, |w, _| assert!(w.secrets.make.is_none()));
    assert!(parent.read_with(cx, |e, _| e.text().contains("/secret")));
}

const FENCE: &str = "```secret";

/// A window on `path` with `note` open and a fake engine.
fn opened(path: &str, note: &str, cx: &mut TestAppContext) -> (Dir, Entity<EditorView>) {
    cx.executor().allow_parking();
    let d = dir_vault(&[(path, note)], cx);
    std::fs::write(d.root.join(path), note).unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note(path, cx));
    draw(d.w, cx);
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    (d, parent)
}

fn ask(d: &Dir, parent: &Entity<EditorView>, nth: usize, cx: &mut TestAppContext) {
    d.w.update(cx, |_, window, cx| {
        let text = parent.read(cx).text();
        let at = rnote_core::secret_parts(&text)[nth].range.start;
        d.ws.update(cx, |w, cx| w.ask_part(parent.clone(), at, window, cx));
    })
    .unwrap();
    draw(d.w, cx);
}

#[gpui_kit::test]
fn idle_drops_each_part_password_form(cx: &mut TestAppContext) {
    let armor = include_str!("../../../../../rnote-seal/tests/armor_scrypt.txt");
    let (d, parent) = opened("A.md", &format!("text\n{FENCE}\n{armor}```"), cx);
    ask(&d, &parent, 0, cx);
    assert!(d.ws.read_with(cx, |w, _| w.secrets.part_prompt.is_some()));
    cx.executor().advance_clock(Duration::from_secs(301));
    draw(d.w, cx);
    assert!(d.ws.read_with(cx, |w, _| w.secrets.part_prompt.is_none()));
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| w.begin_make(parent, 0..4, window, cx))
    })
    .unwrap();
    assert!(d.ws.read_with(cx, |w, _| w.secrets.make.is_some()));
    cx.executor().advance_clock(Duration::from_secs(301));
    draw(d.w, cx);
    assert!(d.ws.read_with(cx, |w, _| w.secrets.make.is_none()));
}

fn keys(d: &Dir, typed: &str, press: &str, cx: &mut TestAppContext) {
    let mut vcx = gpui_kit::VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input(typed);
    vcx.simulate_keystrokes(press);
    draw(d.w, cx);
}

fn live(d: &Dir, cx: &mut TestAppContext) -> Entity<EditorView> {
    wait(d, cx, "live part", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        d.ws.read_with(cx, |w, _| w.secrets.part.is_some())
    });
    draw(d.w, cx);
    d.ws.read_with(cx, |w, _| {
        w.secrets.part.as_ref().unwrap().note.view.clone()
    })
}

fn all_saved(d: &Dir, parent: &Entity<EditorView>, cx: &mut TestAppContext) {
    wait(d, cx, "saves", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        !d.ws.read_with(cx, |w, cx| w.secrets.dirty(cx))
            && !parent.read_with(cx, |e, _| e.is_dirty())
    });
}

fn inside(disk: &str, nth: usize) -> String {
    let parts = rnote_core::secret_parts(disk);
    let text = rnote_seal::open(parts[nth].armor, &"first".into()).unwrap();
    text.to_string()
}

fn part(text: &str) -> String {
    make::fence(&seal(text, &"first".into()).unwrap(), "")
}

fn read(d: &Dir, path: &str) -> String {
    std::fs::read_to_string(d.root.join(path)).unwrap()
}

#[gpui_kit::test]
fn the_caret_of_a_long_open_part_stays_in_view(cx: &mut TestAppContext) {
    let long = vec!["a line"; 120].join("\n");
    let note = format!("above\n\n{}\n\nbelow", part(&long));
    let (d, parent) = opened("A.md", &note, cx);
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    let view = live(&d, cx);
    let height = |cx: &mut TestAppContext| {
        d.w.update(cx, |_, window, _| window.viewport_size().height)
            .unwrap()
    };
    let shown = |cx: &mut TestAppContext| {
        let caret = view.read_with(cx, |e, _| {
            e.caret_bounds(e.selection_range().unwrap().start).unwrap()
        });
        let high = height(cx);
        assert!(caret.top() >= px(0.) && caret.bottom() <= high, "{caret:?}");
        caret.top()
    };
    let start = shown(cx);
    for _ in 0..119 {
        keys(&d, "", "down", cx);
        shown(cx);
    }
    keys(&d, "typed", "enter", cx);
    assert!(shown(cx) > start);
    assert!(view.read_with(cx, |e, _| e.text().contains("typed\n")));
    for _ in 0..120 {
        keys(&d, "", "up", cx);
        shown(cx);
    }
}

#[gpui_kit::test]
fn a_part_saves_beside_a_change_of_its_note_on_disk(cx: &mut TestAppContext) {
    let note = format!("above\n\n{}\n\nbelow\n", part("one"));
    let (d, parent) = opened("once.md", &note, cx);
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    live(&d, cx);
    keys(&d, "typed ", "right", cx);
    d.ws.update(cx, |w, cx| w.close_part(cx));
    all_saved(&d, &parent, cx);
    let disk = read(&d, "once.md");
    assert_eq!(inside(&disk, 0), "typed one");
    assert!(disk.ends_with("below\nmeanwhile\n"));
    assert!(!d.root.join("once.md.recovered.enc").exists());
}

#[gpui_kit::test]
fn a_paragraph_under_a_saving_part_and_its_new_text_both_stay(cx: &mut TestAppContext) {
    let note = format!("above\n\n{}\n", part("one"));
    let (d, parent) = opened("held.md", &note, cx);
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    let view = live(&d, cx);
    keys(&d, "typed ", "right", cx);
    view.update(cx, |e, cx| e.flush_secret(cx));
    cx.run_until_parked();
    d.w.update(cx, |_, window, cx| {
        parent.update(cx, |e, cx| {
            let end = e.text().matches('\n').count();
            e.go_to_line(end, cx);
        });
        window.focus(&parent.focus_handle(cx), cx)
    })
    .unwrap();
    keys(&d, "next", "enter", cx);
    parent.update(cx, |e, cx| e.flush(cx));
    std::fs::write(d.root.join("go-held.md"), "").unwrap();
    all_saved(&d, &parent, cx);
    let disk = read(&d, "held.md");
    assert_eq!(disk.matches(FENCE).count(), 1, "{disk}");
    assert_eq!(inside(&disk, 0), "typed one");
    assert!(disk.starts_with("above") && disk.contains("next"));
    assert!(disk == parent.read_with(cx, |e, _| e.text()));
}

#[gpui_kit::test]
fn a_prompt_stays_and_opens_the_newest_text_while_a_part_saves(cx: &mut TestAppContext) {
    for nth in [0, 1] {
        let note = format!("{}\n\n{}\n", part("one"), part("two"));
        let (d, parent) = opened("held.md", &note, cx);
        ask(&d, &parent, 0, cx);
        keys(&d, "first", "enter", cx);
        live(&d, cx);
        keys(&d, "typed ", "right", cx);
        ask(&d, &parent, nth, cx);
        keys(&d, "first", "enter", cx);
        std::fs::write(d.root.join("go-held.md"), "").unwrap();
        let view = live(&d, cx);
        all_saved(&d, &parent, cx);
        let want = ["typed one", "two"][nth];
        assert_eq!(view.read_with(cx, |e, _| e.text()), want);
        let disk = read(&d, "held.md");
        assert_eq!(
            (inside(&disk, 0), inside(&disk, 1)),
            ("typed one".into(), "two".into())
        );
    }
}

#[gpui_kit::test]
fn a_part_save_follows_a_rename_of_its_note(cx: &mut TestAppContext) {
    let (d, parent) = opened("held.md", &format!("{}\n", part("one")), cx);
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    let view = live(&d, cx);
    keys(&d, "typed ", "right", cx);
    view.update(cx, |e, cx| e.flush_secret(cx));
    cx.run_until_parked();
    d.vault.update(cx, |v, cx| {
        crate::vault::tests::sync(v);
        v.rename_note("held.md", "B.md", cx);
        assert!(v.holds_saves("held.md"));
    });
    std::fs::write(d.root.join("go-held.md"), "").unwrap();
    wait(&d, cx, "rename", |_| d.root.join("B.md").exists());
    d.vault.update(cx, |v, cx| {
        let record = crate::vault::tests::change(1, "move", "held.md", Some("B.md"));
        v.on_change(record, true, cx);
    });
    all_saved(&d, &parent, cx);
    assert_eq!(inside(&read(&d, "B.md"), 0), "typed one");
    assert!(!d.root.join("held.md").exists());
    assert!(d.ws.read_with(cx, |w, _| w.secrets.part.is_some()));
}

#[gpui_kit::test]
fn a_part_that_cannot_save_leaves_a_copy_when_it_closes(cx: &mut TestAppContext) {
    for path in ["held.md", "raced.md"] {
        let (d, parent) = opened(path, &format!("{}\n", part("one")), cx);
        ask(&d, &parent, 0, cx);
        keys(&d, "first", "enter", cx);
        live(&d, cx);
        keys(&d, "typed ", "right", cx);
        d.ws.update(cx, |w, cx| w.close_part(cx));
        // The two waits of a save, well inside the 5 s that a quit gives it.
        for _ in 0..3 {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(1));
        }
        wait(&d, cx, "copy", |cx| {
            !d.ws.read_with(cx, |w, cx| w.secrets.dirty(cx))
        });
        let copy = read(&d, &format!("{path}.recovered.enc"));
        assert!(rnote_seal::open(&copy, &"first".into()).is_ok_and(|t| *t == "typed one"));
        assert_eq!(inside(&read(&d, path), 0), "one");
    }
}

#[gpui_kit::test]
fn a_part_opens_with_the_last_text_of_another_window(cx: &mut TestAppContext) {
    let (d, parent) = opened("held.md", &format!("{}\n", part("one")), cx);
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    live(&d, cx);
    keys(&d, "typed ", "right", cx);
    let (two, other) = second_window(&d, "held.md", cx);
    ask(&two, &other, 0, cx);
    keys(&two, "first", "enter", cx);
    std::fs::write(d.root.join("go-held.md"), "").unwrap();
    let view = live(&two, cx);
    assert_eq!(view.read_with(cx, |e, _| e.text()), "typed one");
    keys(&two, "more ", "right", cx);
    two.ws.update(cx, |w, cx| w.close_part(cx));
    all_saved(&two, &other, cx);
    let text = inside(&read(&d, "held.md"), 0);
    assert!(text.contains("more ") && text.contains("typed "), "{text}");
    assert!(!d.root.join("held.md.recovered.enc").exists());
}

#[gpui_kit::test]
fn make_secret_waits_for_the_last_edit_of_an_open_part(cx: &mut TestAppContext) {
    for hidden in ["hide this", ""] {
        let note = format!("{}\n\n{hidden}\n", part("one"));
        let (d, parent) = opened("A.md", &note, cx);
        d.vault
            .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
        ask(&d, &parent, 0, cx);
        keys(&d, "first", "enter", cx);
        live(&d, cx);
        let long = "typed ".repeat(80);
        keys(&d, &long, "right", cx);
        submit(&d, &parent, hidden.len(), cx);
        live(&d, cx);
        let disk = read(&d, "A.md");
        assert!(!disk.contains("hide"));
        assert_eq!(rnote_core::secret_parts(&disk).len(), 2);
        assert_eq!(inside(&disk, 0), format!("{long}one"));
    }
}

#[gpui_kit::test]
fn typing_in_an_open_part_out_of_view_scrolls_back_to_it(cx: &mut TestAppContext) {
    let note = format!("{}\n{}", part("one"), "\na line\n".repeat(200));
    let (d, parent) = opened("A.md", &note, cx);
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    let view = live(&d, cx);
    parent.update(cx, |e, cx| e.scroll_to_line(300, cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let shown = |cx: &mut TestAppContext| {
        let caret = view.read_with(cx, |e, _| {
            e.caret_bounds(e.selection_range().unwrap().start).unwrap()
        });
        let high =
            d.w.update(cx, |_, window, _| window.viewport_size().height)
                .unwrap();
        caret.top() >= px(0.) && caret.bottom() <= high
    };
    assert!(!shown(cx));
    keys(&d, "typed ", "right", cx);
    draw(d.w, cx);
    assert!(view.read_with(cx, |e, _| e.text().starts_with("typed ")));
    assert!(shown(cx));
}

#[gpui_kit::test]
fn a_prompt_stops_when_its_note_never_takes_the_saved_part(cx: &mut TestAppContext) {
    let (d, parent) = opened("A.md", &format!("{}\n", part("one")), cx);
    ask(&d, &parent, 0, cx);
    let gone = seal("gone", &"first".into()).unwrap();
    d.ws.update(cx, |w, _| {
        w.secrets.part_prompt.as_mut().unwrap().spot.anchor.armor = gone;
    });
    keys(&d, "first", "enter", cx);
    wait(&d, cx, "stop", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        d.ws.read_with(cx, |w, _| {
            w.secrets
                .part_prompt
                .as_ref()
                .is_some_and(|a| matches!(a.prompt.state, PromptState::Locked))
        })
    });
}

fn second_window(d: &Dir, path: &str, cx: &mut TestAppContext) -> (Dir, Entity<EditorView>) {
    d.vault.update(cx, |v, _| crate::vault::tests::sync(v));
    let (w, ws) = crate::workspace::windows::window_at(d.root.to_str().unwrap(), cx);
    let two = Dir {
        vault: d.vault.clone(),
        root: d.root.clone(),
        w,
        ws,
    };
    two.ws.update(cx, |w, cx| w.open_note(path, cx));
    draw(two.w, cx);
    let parent = two.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    (two, parent)
}

#[gpui_kit::test]
fn make_secret_waits_for_a_part_of_another_window(cx: &mut TestAppContext) {
    let (d, parent) = opened("A.md", &format!("{}\n\na\n", part("one")), cx);
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    live(&d, cx);
    let long = "typed ".repeat(80);
    keys(&d, &long, "right", cx);
    let (two, other) = second_window(&d, "A.md", cx);
    submit(&two, &other, 1, cx);
    live(&two, cx);
    let disk = read(&d, "A.md");
    assert!(!disk.contains("\na\n"));
    assert_eq!(rnote_core::secret_parts(&disk).len(), 2);
    assert_eq!(inside(&disk, 0), format!("{long}one"));
}

/// Makes the last `len` bytes of the last line secret, with a password of its own.
fn submit(d: &Dir, parent: &Entity<EditorView>, len: usize, cx: &mut TestAppContext) {
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            let end = parent.read(cx).text().len() - 1;
            w.begin_make(parent.clone(), end - len..end, window, cx);
            let form = w.secrets.make.as_mut().unwrap();
            form.own = true;
            for input in [&form.pass, &form.again] {
                input.update(cx, |i, cx| {
                    i.replace_all("cedar-orbit-biscuit-meadow", window, cx)
                });
            }
            w.submit_make(window, cx);
        })
    })
    .unwrap();
}

#[test]
fn the_form_closes_on_an_edit_at_its_edge() {
    let at = |new: &str, range| make::moved("ab pin cd", new, &range);
    assert_eq!(at("ab pin cd", 3..6), Some(3..6));
    assert_eq!(at("abc pin cd", 3..6), Some(4..7));
    assert_eq!(at("ab pin d", 3..6), Some(3..6));
    for new in ["ab 1pin cd", "ab pin1 cd", "ab pn cd"] {
        assert_eq!(at(new, 3..6), None);
    }
    assert_eq!(at("ab 1pin cd", 3..3), None);
    for new in ["a\n\npin\nx\nb", "a\nx\npin\n\nb"] {
        assert_eq!(make::moved("a\n\npin\n\nb", new, &(3..6)), None);
    }
}

#[gpui_kit::test]
fn a_table_in_a_part_fills_and_follows_the_vault(cx: &mut TestAppContext) {
    let query = "top\n\n```query\nprop:status=open\ncolumns: title\n```\n\nend";
    let note = format!("{}\n\nend\n", part(query));
    let (d, parent) = opened("A.md", &note, cx);
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    let view = live(&d, cx);
    let save = |path: &str, cx: &mut TestAppContext| {
        d.vault.update(cx, |v, cx| {
            let files: Vec<String> = v.files.iter().map(str::to_string).collect();
            v.files = Arc::new(files.iter().map(String::as_str).chain([path]).collect());
            v.tree_rev += 1;
            v.took_save(path, "---\nstatus: open\n---\n".into());
            cx.notify();
        });
    };
    let rows = |cx: &mut TestAppContext| {
        for _ in 0..4 {
            draw(d.w, cx);
        }
        view.read_with(cx, |e, _| e.query_table_in_view().unwrap_or_default().len())
    };
    save("One.md", cx);
    assert_eq!(rows(cx), 1);
    save("Two.md", cx);
    assert_eq!(rows(cx), 2);

    let before = d.ws.read_with(cx, |w, _| w.query.rev);
    d.ws.update(cx, |w, _| w.query.reset());
    assert_eq!(rows(cx), 2);
    assert!(
        d.ws.read_with(cx, |w, _| w.query.rev) > before,
        "a drawn table never comes back"
    );

    d.ws.update(cx, |w, cx| w.open_note("One.md", cx));
    draw(d.w, cx);
    let table = |cx: &mut TestAppContext| view.read_with(cx, |e, _| e.query_table_in_view());
    assert!(table(cx).is_some());
    d.vault.update(cx, |v, cx| {
        v.finish_conversion("Two.md", "armor".into(), cx)
    });
    draw(d.w, cx);
    assert!(table(cx).is_none(), "a hidden part keeps the old table");
}

#[gpui_kit::test]
fn a_part_in_a_plain_note_can_resume_an_interrupted_password_change(cx: &mut TestAppContext) {
    let (d, parent) = opened("A.md", &part("before"), cx);
    let main = MainPassword::setup(&d.root, "new".into()).unwrap();
    d.vault.update(cx, |v, _| {
        (v.fresh, v.live) = (true, true);
        v.config.lock_after_ms = Some(300000);
    });
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    live(&d, cx);
    let offered =
        |d: &Dir, cx: &mut TestAppContext| d.ws.read_with(cx, |w, _| w.secrets.offer.is_some());
    assert!(offered(&d, cx));
    let reopen = |cx: &mut TestAppContext| {
        d.ws.update(cx, |w, cx| w.close_part(cx));
        draw(d.w, cx);
        ask(&d, &parent, 0, cx);
        keys(&d, "first", "enter", cx);
        live(&d, cx);
    };
    crate::workspace::wiring_tests::press(
        "dismiss",
        &mut gpui_kit::VisualTestContext::from_window(d.w.into(), cx),
    );
    reopen(cx);
    assert!(!offered(&d, cx), "the user dismissed it");
    d.ws.update(cx, |w, cx| w.close_part(cx));
    assert!(d.vault.read_with(cx, |v, cx| v.can_lock(cx)));
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    draw(d.w, cx);
    reopen(cx);
    assert!(offered(&d, cx), "a lock asks again");
    crate::workspace::wiring_tests::press(
        "move-all",
        &mut gpui_kit::VisualTestContext::from_window(d.w.into(), cx),
    );
    draw(d.w, cx);
    assert!(d.ws.read_with(cx, |w, _| w.current() == Some(CHANGE)));
    keys(&d, "new", "enter", cx);
    wait(&d, cx, "the part to move", |_| {
        d.root.join("purged.json").exists()
    });
    assert!(main.current(&d.root).is_some());
    let disk = read(&d, "A.md");
    let parts = rnote_core::secret_parts(&disk);
    assert_eq!(parts.len(), 1);
    assert!(rnote_seal::open(parts[0].armor, &main.password).is_ok_and(|s| *s == "before"));
}

#[gpui_kit::test]
fn the_main_password_typed_for_a_part_ends_a_lock_now(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let config = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        cx.set_global(crate::settings_view::OwnDir(config.path().into()));
        cx.set_global(crate::vault::remember::store::Fake::default());
    });
    let d = dir_vault(&[("A.md", "rareword")], cx);
    std::fs::write(d.root.join("A.md"), "rareword").unwrap();
    let main = MainPassword::setup(&d.root, "first".into()).unwrap();
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, cx| {
        v.config.lock_after_ms = Some(300000);
        v.save_password(Some(main), cx);
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    let marked = || {
        std::fs::read_to_string(config.path().join("remembered.json"))
            .is_ok_and(|t| t.contains("\"locked\":true"))
    };
    wait(&d, cx, "the mark", |_| marked());
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.make_secret(window, cx);
            let form = w.secrets.make.as_mut().unwrap();
            form.pass
                .update(cx, |i, cx| i.replace_all("first", window, cx));
            w.submit_make(window, cx);
        })
    })
    .unwrap();
    wait(&d, cx, "the secret part", |cx| {
        d.ws.read_with(cx, |w, _| w.secrets.part.is_some())
    });
    wait(&d, cx, "the end of the mark", |_| !marked());
    d.ws.update(cx, |w, cx| w.lock_windows(cx));
    wait(&d, cx, "the second mark", |_| marked());
    draw(d.w, cx);
    let parent = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
    ask(&d, &parent, 0, cx);
    keys(&d, "first", "enter", cx);
    live(&d, cx);
    assert!(d.ws.read_with(cx, |w, _| w.secrets.offer.is_none()));
    wait(&d, cx, "the end of the second mark", |_| !marked());
}

#[gpui_kit::test]
fn a_right_click_in_a_password_field_leaves_the_keyboard_there(cx: &mut TestAppContext) {
    let armor = include_str!("../../../../../rnote-seal/tests/armor_scrypt.txt");
    let (d, parent) = opened("A.md", &format!("text\n{FENCE}\n{armor}```"), cx);
    ask(&d, &parent, 0, cx);
    d.ws.update(cx, |w, cx| {
        w.vault.update(cx, |v, cx| {
            v.config.lock_after_ms = Some(300_000);
            cx.notify();
        });
        cx.refresh_windows();
    });
    draw(d.w, cx);
    let mut vcx = gpui_kit::VisualTestContext::from_window(d.w.into(), cx);
    let button = vcx.debug_bounds("part-open").expect("the button");
    let field = gpui_kit::point(button.left() - px(60.), button.center().y);
    vcx.simulate_click(field, gpui_kit::Modifiers::none());
    let right = gpui_kit::MouseButton::Right;
    vcx.simulate_mouse_down(field, right, gpui_kit::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("context-menu").is_some());
    keys(&d, "", "escape", cx);
    keys(&d, "hush", "", cx);
    assert!(!parent.read_with(cx, |e, _| e.text().contains("hush")));
    let typed = d.ws.read_with(cx, |w, cx| {
        let prompt = w.secrets.part_prompt.as_ref().expect("the form");
        prompt.prompt.input.read(cx).value().to_string()
    });
    assert_eq!(typed, "hush");
}
