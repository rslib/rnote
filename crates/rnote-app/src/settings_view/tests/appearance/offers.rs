//! The themes that agents suggest.

use std::io::{BufRead, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};

use rnote_client::proto::{Event, SettingsSuggestion};

use super::*;
use crate::engine::Engine;
use crate::vault::{NoteBody, text_hash};
use crate::workspace::layout::Axis;
use crate::workspace::windows::window_at;

const WARM: &str = "#fbf3e4";
const QUIET: Duration = Duration::from_secs(600);

fn offer(id: u64, agent: &str, changes: Value) -> SettingsSuggestion {
    let Value::Object(changes) = changes else {
        panic!("a map")
    };
    SettingsSuggestion {
        id,
        agent: agent.into(),
        keyed: true,
        name: format!("Theme {id}"),
        changes,
    }
}

fn warm(id: u64) -> SettingsSuggestion {
    offer(id, "claude", json!({ "theme.light.page": WARM }))
}

fn send(d: &Dir, cards: &[SettingsSuggestion], cx: &mut TestAppContext) {
    let cards = cards.to_vec();
    (d.vault).update(cx, |v, cx| v.on_event(Event::SettingsCards { cards }, cx));
    draw(d.w, cx);
}

/// Long enough that a click is meant for the card that shows.
fn settle(d: &Dir, cx: &mut TestAppContext) {
    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    draw(d.w, cx);
}

type Answers = Arc<Mutex<Vec<(u64, String)>>>;

/// An engine that keeps the answers of the owner, also those about a change of a note.
fn hear_answers(d: &Dir, cx: &mut TestAppContext) -> Answers {
    let answers = Answers::default();
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("s");
    let listener = UnixListener::bind(&sock).unwrap();
    let heard = answers.clone();
    std::thread::spawn(move || {
        let _dir = dir;
        for stream in listener.incoming() {
            let (stream, heard) = (stream.unwrap(), heard.clone());
            std::thread::spawn(move || hear(stream, &heard));
        }
    });
    let engine = Arc::new(Engine::connected_to(&sock));
    d.vault.update(cx, |v, _| v.use_engine(engine));
    answers
}

fn hear(stream: std::os::unix::net::UnixStream, heard: &Answers) {
    let mut out = stream.try_clone().unwrap();
    for line in std::io::BufReader::new(stream)
        .lines()
        .map_while(Result::ok)
    {
        let ask: Value = serde_json::from_str(&line).unwrap();
        let reply = if ask["op"] == "settings_answer" {
            let outcome = ask["outcome"].as_str().unwrap().to_string();
            let id = ask["suggestion"].as_u64().unwrap();
            heard.lock().unwrap().push((id, outcome));
            json!({ "id": ask["id"], "ok": {} })
        } else if let Some("reject_suggestion" | "accept_suggestion") = ask["op"].as_str() {
            let op = ask["op"].as_str().unwrap().into();
            let id = if op == "accept_suggestion" {
                ask["suggestion"].as_u64().unwrap()
            } else {
                0
            };
            heard.lock().unwrap().push((id, op));
            json!({ "id": ask["id"], "ok": {} })
        } else {
            json!({ "id": ask["id"], "error": { "kind": "bad", "message": "no" } })
        };
        writeln!(out, "{reply}").unwrap();
    }
}

fn answered(d: &Dir, answers: &Answers, want: &[(u64, &str)], cx: &mut TestAppContext) {
    wait(d, cx, "the answers", |_| {
        answers.lock().unwrap().len() >= want.len()
    });
    let got = answers.lock().unwrap().clone();
    let want: Vec<_> = want.iter().map(|(id, o)| (*id, o.to_string())).collect();
    assert_eq!(got, want);
}

/// The settings with the suggestion `id` in the sample, opened from the notes.
fn look(d: &Dir, id: u64, cx: &mut TestAppContext) -> Entity<SettingsView> {
    while pane(d.w, cx).is_some() {
        keys(d.w, "escape", cx);
    }
    settle(d, cx);
    click(d.w, "offer-look", cx);
    let view = pane(d.w, cx).expect("Look opens the settings");
    wait(d, cx, "the look", |cx| {
        view.read_with(cx, |v, _| v.settled && !v.reading)
    });
    assert_eq!(looks(&view, cx), Some((format!("Theme {id}"), true)));
    view
}

fn page_of(look: &Look) -> String {
    look.palette.page.hex()
}

fn looks(view: &Entity<SettingsView>, cx: &TestAppContext) -> Option<(String, bool)> {
    view.read_with(cx, |v, _| v.look.offered())
}

#[gpui_kit::test]
fn a_look_is_only_in_the_sample_and_keep_is_one_write(cx: &mut TestAppContext) {
    let calls = "  yield* theme({ textSize: 18 });\n";
    let (d, _) = open_look(calls, "", cx);
    let answers = hear_answers(&d, cx);
    let before = config(&d);
    let global = cx.read(|cx| cx.global::<Look>().clone());
    keys(d.w, "escape", cx);
    assert!(!shows(d.w, "offer-strip", cx));
    let both = json!({ "theme.light.page": WARM, "theme.textSize": 20 });
    send(&d, &[offer(7, "claude", both)], cx);
    assert!(shows(d.w, "offer-strip", cx));
    click(d.w, "offer-look", cx);
    assert!(pane(d.w, cx).is_none(), "a click just after it came");

    let view = look(&d, 7, cx);
    assert!(view.read_with(cx, |v, _| {
        v.page == Page::Appearance && v.scope == ConfigScope::Vault
    }));
    assert_eq!(page_of(&sample(&view, cx)), WARM);
    assert_eq!(
        value(&view, "textSize", cx),
        Some(json!(18)),
        "not in the rows"
    );
    assert!(cx.read(|cx| *cx.global::<Look>() == global));
    assert_eq!(config(&d), before);

    view.update(cx, |_, cx| cx.notify());
    click(d.w, "offer-keep", cx);
    written(&d, &view, cx);
    assert_eq!(
        config(&d),
        before,
        "a click within half a second does nothing"
    );

    settle(&d, cx);
    click(d.w, "offer-keep", cx);
    written(&d, &view, cx);
    let after = config(&d);
    assert!(
        after.contains("textSize: 20") && after.contains(WARM),
        "{after}"
    );
    assert_eq!(writes(&view, cx), 1);
    answered(&d, &answers, &[(7, "kept")], cx);
    assert!(!shows(d.w, "offer", cx));
    assert_eq!(toast(&view, cx), Some(("Saved".into(), false)));

    click(d.w, "undo", cx);
    written(&d, &view, cx);
    assert_eq!(config(&d), before, "one step back");
}

#[gpui_kit::test]
fn hold_to_compare_shows_the_theme_of_now(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    send(&d, &[warm(1)], cx);
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), false)));
    assert_ne!(page_of(&sample(&view, cx)), WARM, "no look yet");
    assert!(!shows(d.w, "offer-keep", cx), "Keep needs a look");
    settle(&d, cx);
    click(d.w, "offer-look", cx);
    assert_eq!(page_of(&sample(&view, cx)), WARM);
    let at = bounds(d.w, "offer-compare", cx).center();
    mouse(&d, Hand::Down, at, cx);
    assert_ne!(page_of(&sample(&view, cx)), WARM);
    mouse(&d, Hand::Up, point(at.x, at.y + px(300.)), cx);
    assert_eq!(page_of(&sample(&view, cx)), WARM);
}

#[gpui_kit::test]
fn a_look_shows_the_colors_of_the_mode_that_changes(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let dark = json!({ "theme.dark.page": "#1b1712" });
    send(&d, &[offer(1, "claude", dark)], cx);
    assert!(!view.read_with(cx, |v, _| v.look.is_dark()));
    settle(&d, cx);
    click(d.w, "offer-look", cx);
    assert!(view.read_with(cx, |v, _| v.look.is_dark()));
    assert_eq!(page_of(&sample(&view, cx)), "#1b1712");
    click(d.w, "colors-light", cx);
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), true)));
    assert!(
        !view.read_with(cx, |v, _| v.look.is_dark()),
        "the owner can switch"
    );
}

#[gpui_kit::test]
fn keep_writes_what_shows_and_not_the_newer_one(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    send(&d, &[warm(1)], cx);
    let view = look(&d, 1, cx);
    settle(&d, cx);
    send(
        &d,
        &[offer(
            2,
            "claude",
            json!({ "theme.light.page": "#111111", "theme.light.text": "#ffffff" }),
        )],
        cx,
    );
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), true)));
    assert_eq!(page_of(&sample(&view, cx)), WARM);
    assert!(shows(d.w, "offer-newer", cx));
    click(d.w, "offer-keep", cx);
    written(&d, &view, cx);
    let after = config(&d);
    assert!(
        after.contains(WARM) && !after.contains("#111111"),
        "{after}"
    );
    assert_eq!(looks(&view, cx), Some(("Theme 2".into(), false)));
    settle(&d, cx);
    click(d.w, "offer-discard", cx);
    answered(&d, &answers, &[(2, "discarded")], cx);
    assert_eq!(config(&d), after);
}

#[gpui_kit::test]
fn an_own_change_writes_only_itself_and_ends_the_look(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    send(&d, &[warm(1)], cx);
    let view = look(&d, 1, cx);
    type_hex(&d, &view, ColorName::Accent, "#1b6ca8", cx);
    written(&d, &view, cx);
    let after = config(&d);
    assert!(
        after.contains("#1b6ca8") && !after.contains(WARM),
        "{after}"
    );
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), false)));
    assert_ne!(page_of(&sample(&view, cx)), WARM);

    settle(&d, cx);
    click(d.w, "offer-look", cx);
    focus_pane(&d, &view, cx);
    keys(d.w, "secondary-z", cx);
    written(&d, &view, cx);
    assert!(!config(&d).contains("#1b6ca8") && !config(&d).contains(WARM));
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), false)), "an undo");

    settle(&d, cx);
    click(d.w, "offer-look", cx);
    let slider = view.read_with(cx, |v, cx| v.look.slider_focus("textSize", cx));
    d.w.update(cx, |_, window, cx| window.focus(&slider, cx))
        .unwrap();
    keys(d.w, "right", cx);
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), false)));
    let look = sample(&view, cx);
    assert_ne!(page_of(&look), WARM, "a move shows only itself");
    assert_eq!(look.sizes.text_size, 18.);
    key_up(&d, "right", cx);
    written(&d, &view, cx);
    assert!(!config(&d).contains(WARM));
    assert!(answers.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn keep_waits_for_no_other_change(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    send(&d, &[warm(1)], cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            // A read on its way holds the write.
            v.reading = true;
            v.set_part(Part::Mode, "dark".into(), window, cx);
            v.look_at(1, window, cx);
        })
    })
    .unwrap();
    settle(&d, cx);
    click(d.w, "offer-keep", cx);
    assert_eq!(view.read_with(cx, |v, _| v.edits.len()), 1);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.reading = false;
            v.write_next(window, cx);
        })
    })
    .unwrap();
    written(&d, &view, cx);
    let after = config(&d);
    assert!(
        after.contains("mode: \"dark\"") && !after.contains(WARM),
        "{after}"
    );
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), true)));
}

#[gpui_kit::test]
fn leaving_ends_the_look_and_not_the_suggestion(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    send(&d, &[warm(1)], cx);
    let view = look(&d, 1, cx);
    keys(d.w, "escape", cx);
    assert!(pane(d.w, cx).is_some(), "the first Escape ends the look");
    assert_eq!(looks(&view, cx), Some(("Theme 1".into(), false)));
    assert_ne!(page_of(&sample(&view, cx)), WARM);
    for (leave, back) in [
        ("settings-All vaults", "settings-This vault"),
        ("nav-Agents", "nav-Appearance"),
    ] {
        settle(&d, cx);
        click(d.w, "offer-look", cx);
        assert_eq!(looks(&view, cx), Some(("Theme 1".into(), true)));
        click(d.w, leave, cx);
        assert_ne!(looks(&view, cx), Some(("Theme 1".into(), true)));
        click(d.w, back, cx);
        assert_eq!(looks(&view, cx), Some(("Theme 1".into(), false)));
    }
    settle(&d, cx);
    click(d.w, "offer-look", cx);
    click(d.w, "nav-Back to notes", cx);
    assert!(pane(d.w, cx).is_none());
    assert!(shows(d.w, "offer-strip", cx));

    let gone = Event::Agents { agents: Vec::new() };
    d.vault.update(cx, |v, cx| {
        v.on_event(gone, cx);
        v.on_event(Event::AgentLeft { conn: 1 }, cx);
    });
    assert!(shows(d.w, "offer-strip", cx), "the agent left");
    assert!(answers.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn an_answer_shows_in_each_window(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    let (other, _) = window_at(d.root.to_str().unwrap(), cx);
    send(
        &d,
        &[warm(1), offer(2, "codex", json!({ "theme.textSize": 20 }))],
        cx,
    );
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.look_at(1, window, cx))
    })
    .unwrap();
    assert_eq!(page_of(&sample(&view, cx)), WARM);
    assert!(shows(other, "offer-strip", cx));
    settle(&d, cx);
    draw(other, cx);
    click(other, "offer-discard", cx);
    click(other, "offer-discard", cx);
    assert_eq!(
        looks(&view, cx),
        Some(("Theme 2".into(), false)),
        "the second click was for the first card"
    );
    assert_ne!(page_of(&sample(&view, cx)), WARM);
    settle(&d, cx);
    click(d.w, "offer-discard", cx);
    assert!(!shows(other, "offer-strip", cx) && !shows(d.w, "offer", cx));
    answered(&d, &answers, &[(1, "discarded"), (2, "discarded")], cx);
}

#[gpui_kit::test]
fn a_refused_write_is_told_as_failed(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    send(&d, &[warm(1)], cx);
    let view = look(&d, 1, cx);
    settle(&d, cx);
    let theirs = format!("{}\n", config(&d));
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| {
            std::fs::write(d.root.join(".rnote/config.ts"), &theirs).unwrap();
            v.keep_offer(window, cx);
        })
    })
    .unwrap();
    written(&d, &view, cx);
    answered(&d, &answers, &[(1, "failed")], cx);
    assert!(toast(&view, cx).unwrap().1, "the page says why");
    assert_eq!(config(&d), theirs);
    assert!(!shows(d.w, "offer", cx));
}

#[gpui_kit::test]
fn after_a_discard_the_notes_are_quiet_for_that_agent(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    keys(d.w, "escape", cx);
    send(&d, &[warm(1)], cx);
    settle(&d, cx);
    click(d.w, "offer-discard", cx);
    send(&d, &[warm(2)], cx);
    assert!(!shows(d.w, "offer-strip", cx));
    send(
        &d,
        &[warm(2), offer(3, "codex", json!({ "theme.radius": 2 }))],
        cx,
    );
    assert!(shows(d.w, "offer-strip", cx), "another agent");
    send(&d, &[warm(2)], cx);
    let view = open_pane(d.w, cx);
    wait(&d, cx, "the files", |cx| {
        view.read_with(cx, |v, _| v.settled)
    });
    assert_eq!(
        looks(&view, cx),
        Some(("Theme 2".into(), false)),
        "the page shows it"
    );
    keys(d.w, "escape", cx);
    cx.executor().advance_clock(QUIET);
    assert!(shows(d.w, "offer-strip", cx));
}

#[gpui_kit::test]
fn a_value_of_code_leaves_only_discard(cx: &mut TestAppContext) {
    let calls = "  const page = \"#ffffff\";\n  yield* theme({ light: { page } });\n";
    let (d, view) = open_look(calls, "", cx);
    send(&d, &[warm(1)], cx);
    assert!(shows(d.w, "offer-discard", cx));
    assert!(!shows(d.w, "offer-look", cx) && !shows(d.w, "offer-keep", cx));
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.look_at(1, window, cx))
    })
    .unwrap();
    assert!(!shows(d.w, "offer-keep", cx));
    assert_ne!(page_of(&sample(&view, cx)), WARM);
}

#[test]
fn a_card_names_the_agent_and_no_hidden_letters() {
    let mut card = warm(1);
    card.name = "Warm\u{202e} evening ".into();
    let title = crate::vault::offer_title;
    assert_eq!(title(&card), "claude suggests \"Warm evening\"");
    card.keyed = false;
    assert_eq!(title(&card), "claude (no key) suggests \"Warm evening\"");
}

#[gpui_kit::test]
fn a_flood_of_one_agent_does_not_stop_a_discard(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    let flood = |ids: std::ops::Range<u64>, cx: &mut TestAppContext| {
        for id in ids {
            send(&d, &[warm(id)], cx);
            cx.executor().advance_clock(Duration::from_millis(300));
            draw(d.w, cx);
        }
    };
    flood(1..5, cx);
    click(d.w, "offer-look", cx);
    assert_eq!(looks(&view, cx), Some(("Theme 4".into(), false)), "too new");
    click(d.w, "offer-discard", cx);
    answered(&d, &answers, &[(4, "discarded")], cx);

    keys(d.w, "escape", cx);
    send(&d, &[], cx);
    cx.executor().advance_clock(QUIET);
    flood(5..9, cx);
    click(d.w, "offer-discard", cx);
    answered(&d, &answers, &[(4, "discarded"), (8, "discarded")], cx);
}

/// An agent asks to change the note `path`.
fn ask(d: &Dir, id: u64, path: &str, cx: &mut TestAppContext) {
    let asks = rnote_client::proto::Suggestion {
        id,
        act: rnote_client::proto::SuggestedAct::Delete,
        why: Vec::new(),
        path: path.into(),
        base: String::new(),
        text: String::new(),
        agent: "claude".into(),
        reason: None,
        time_ms: 0,
        held: false,
    };
    let event = Event::Suggestions {
        path: path.into(),
        suggestions: vec![asks],
    };
    d.vault.update(cx, |v, cx| v.on_event(event, cx));
    draw(d.w, cx);
}

fn workspace(d: &Dir, cx: &TestAppContext) -> Entity<crate::workspace::Workspace> {
    d.w.read_with(cx, |s, _| s.workspace().unwrap().clone())
        .unwrap()
}

#[gpui_kit::test]
fn the_key_accepts_only_the_change_shown_for_half_a_second(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    keys(d.w, "escape", cx);
    let ws = workspace(&d, cx);
    std::fs::write(d.root.join("Open.md"), "open\n").unwrap();
    d.vault.update(cx, |v, _| {
        let body = NoteBody::Text("open\n".into(), text_hash("open\n").into());
        v.notes.insert("Open.md".into(), body);
    });
    ws.update(cx, |w, cx| w.open_note("Open.md", cx));
    ask(&d, 1, "Open.md", cx);
    settle(&d, cx);
    ask(&d, 2, "Open.md", cx);
    cx.executor().advance_clock(Duration::from_millis(499));
    ws.update(cx, |w, cx| w.apply_held_suggestion(cx));
    assert!(ws.read_with(cx, |w, cx| {
        w.notice(cx).is_some_and(|n| n.0.contains("Wait"))
    }));
    ask(&d, 3, "Open.md", cx);
    settle(&d, cx);
    ws.update(cx, |w, cx| w.apply_held_suggestion(cx));
    answered(&d, &answers, &[(3, "accept_suggestion")], cx);
}

#[gpui_kit::test]
fn a_flood_of_note_changes_does_not_stop_a_dismiss(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    keys(d.w, "escape", cx);
    std::fs::write(d.root.join("Open.md"), "open\n").unwrap();
    d.vault.update(cx, |v, _| {
        let body = NoteBody::Text("open\n".into(), text_hash("open\n").into());
        v.notes.insert("Open.md".into(), body);
    });
    workspace(&d, cx).update(cx, |w, cx| w.open_note("Open.md", cx));
    ask(&d, 1, "Open.md", cx);
    for id in 2..7 {
        let path = ["Other.md", "Third.md"][id as usize % 2];
        ask(&d, id, path, cx);
        cx.executor().advance_clock(Duration::from_millis(300));
        draw(d.w, cx);
    }
    click(d.w, "Accept-true", cx);
    click(d.w, "Dismiss-true", cx);
    answered(&d, &answers, &[(0, "reject_suggestion")], cx);
    click(d.w, "Dismiss-false", cx);
    answered(
        &d,
        &answers,
        &[(0, "reject_suggestion"), (0, "reject_suggestion")],
        cx,
    );
}

#[gpui_kit::test]
fn a_line_that_comes_under_the_pointer_takes_no_second_click(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    keys(d.w, "escape", cx);
    send(&d, &[warm(1)], cx);
    settle(&d, cx);
    let ws = workspace(&d, cx);
    ws.update(cx, |w, cx| w.split(Axis::Row, cx));
    click(d.w, "offer-discard", cx);
    assert!(
        answers.lock().unwrap().is_empty(),
        "it came to another pane"
    );
    settle(&d, cx);
    ws.update(cx, |w, cx| w.set_notice("A line over it.".into(), cx));
    click(d.w, "offer-discard", cx);
    assert!(answers.lock().unwrap().is_empty(), "it moved");
    settle(&d, cx);
    let run = rnote_client::script::CommandAsk {
        program: "/bin/echo".into(),
        args: Vec::new(),
        folder: "/".into(),
        by_user: false,
    };
    ws.update(cx, |w, cx| w.take_command(Some(run), cx));
    click(d.w, "offer-discard", cx);
    let none = answers.lock().unwrap().is_empty();
    assert!(none, "a command asks over it");
    settle(&d, cx);
    click(d.w, "offer-discard", cx);
    answered(&d, &answers, &[(1, "discarded")], cx);
}

#[gpui_kit::test]
fn a_double_click_answers_no_change_of_a_note(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let answers = hear_answers(&d, cx);
    keys(d.w, "escape", cx);
    ask(&d, 9, "Other.md", cx);
    send(&d, &[warm(1)], cx);
    settle(&d, cx);
    click(d.w, "offer-discard", cx);
    assert!(!shows(d.w, "offer-strip", cx));
    click(d.w, "Dismiss-true", cx);
    answered(&d, &answers, &[(1, "discarded")], cx);
    settle(&d, cx);
    click(d.w, "Dismiss-true", cx);
    answered(
        &d,
        &answers,
        &[(1, "discarded"), (0, "reject_suggestion")],
        cx,
    );
}

#[gpui_kit::test]
fn keep_does_nothing_while_the_sample_shows_the_theme_of_now(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    send(&d, &[warm(1)], cx);
    let view = look(&d, 1, cx);
    let before = config(&d);
    settle(&d, cx);
    let at = bounds(d.w, "offer-compare", cx).center();
    mouse(&d, Hand::Down, at, cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.keep_offer(window, cx))
    })
    .unwrap();
    written(&d, &view, cx);
    assert_eq!(config(&d), before);
    assert_eq!(page_of(&sample(&view, cx)), WARM, "it shows again");
    click(d.w, "offer-keep", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains(WARM));
}

#[gpui_kit::test]
fn a_look_tells_about_the_mode_that_does_not_show(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    let both = json!({ "theme.light.page": WARM, "theme.dark.page": "#1b1712" });
    send(&d, &[offer(1, "claude", both)], cx);
    look(&d, 1, cx);
    assert!(shows(d.w, "offer-modes", cx));
    send(&d, &[], cx);
    send(&d, &[warm(2)], cx);
    look(&d, 2, cx);
    assert!(!shows(d.w, "offer-modes", cx));
}

#[gpui_kit::test]
fn a_discard_of_an_agent_without_a_key_quiets_all_of_them(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    keys(d.w, "escape", cx);
    let keyless = |id, agent| SettingsSuggestion {
        keyed: false,
        ..offer(id, agent, json!({ "theme.radius": 2 }))
    };
    send(&d, &[keyless(1, "a1")], cx);
    settle(&d, cx);
    click(d.w, "offer-discard", cx);
    send(&d, &[keyless(2, "a2")], cx);
    assert!(!shows(d.w, "offer-strip", cx));
    send(&d, &[keyless(2, "a2"), warm(3)], cx);
    assert!(shows(d.w, "offer-strip", cx), "one with a key");
}

#[gpui_kit::test]
fn a_discard_of_an_older_one_quiets_the_newer_one_at_once(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let _answers = hear_answers(&d, cx);
    let (other, _) = window_at(d.root.to_str().unwrap(), cx);
    send(&d, &[warm(1)], cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.look_at(1, window, cx))
    })
    .unwrap();
    send(&d, &[warm(2)], cx);
    settle(&d, cx);
    assert!(shows(other, "offer-strip", cx));
    let told = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = told.clone();
    let watch = cx.update(|cx| cx.observe(&d.vault, move |_, _| seen.set(true)));
    click(d.w, "offer-discard", cx);
    drop(watch);
    assert!(told.get() && !shows(other, "offer-strip", cx));
}

#[gpui_kit::test]
fn another_vault_ends_the_look(cx: &mut TestAppContext) {
    let (d, _) = open_look("", "", cx);
    send(&d, &[warm(1)], cx);
    look(&d, 1, cx);
    let before = config(&d);
    let other = tempfile::tempdir().unwrap();
    let path = other.path().to_string_lossy().into_owned();
    d.w.update(cx, |s, window, cx| s.open_vault(path, None, window, cx))
        .unwrap();
    assert!(pane(d.w, cx).is_none() && !shows(d.w, "offer-strip", cx));
    assert_eq!(config(&d), before);
}
