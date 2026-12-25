use super::*;
use crate::workspace::{
    windows::draw,
    wiring_tests::{dir_vault, fake_engine, wait},
};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn part_saves_only_armor_and_survives_lock(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let armor = seal("old", &"first".into()).unwrap();
    let note = format!("above\n```secret hint=\"home\"\n{}```\nbelow", armor);
    let d = dir_vault(&[("A.md", &note)], cx);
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
