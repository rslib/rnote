//! The question about a command of a script and its two answers.

use rnote_client::script::CommandAsk;

use super::*;

const TWO: &str = r#"yield* command("a", function* () { yield* cmd("/bin/echo", "one"); });
yield* command("b", function* () { yield* cmd("/bin/echo", "two"); });
yield* command("c", function* () { yield* (yield* Ui).notice(yield* cmd("/bin/echo", "one")); });"#;

fn asked(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> Option<CommandAsk> {
    ws.read_with(cx, |w, _| w.ext.command.clone())
}

/// Runs the command `name` and gives the question that comes.
fn ask(d: &Dir, name: &str, cx: &mut TestAppContext) -> CommandAsk {
    d.ws.update(cx, |w, cx| w.run_ext_command(name.into(), cx));
    wait(d, cx, "the question", |cx| asked(&d.ws, cx).is_some());
    asked(&d.ws, cx).unwrap()
}

fn may_run(d: &Dir, ask: &CommandAsk, cx: &mut TestAppContext) -> bool {
    let trust = cx.update(|cx| in_process::program(&d.root, cx).commands.clone());
    trust.allows(&d.root, &ask.key())
}

#[gpui_kit::test]
fn a_command_runs_after_a_yes_until_the_trust_is_taken_back(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "x")], TWO, cx);
    let (_w2, ws2) = window_at(d.root.to_str().unwrap(), cx);
    let one = ask(&d, "a", cx);
    assert_eq!((one.program.as_str(), one.by_user), ("/bin/echo", true));
    assert_eq!(one.args, ["one"]);
    wait(&d, cx, "the question in both windows", |cx| {
        asked(&ws2, cx).is_some()
    });
    assert!(!may_run(&d, &one, cx));

    ws2.update(cx, |w, cx| w.allow_command(&one, cx));
    assert!(may_run(&d, &one, cx));
    assert_eq!(asked(&d.ws, cx), None);
    let told = cx.read(|cx| ws2.read(cx).notice(cx).map(|n| n.0));
    assert_eq!(told.as_deref(), Some("Allowed. Run it again."));
    d.ws.update(cx, |w, cx| w.run_ext_command("c".into(), cx));
    wait(&d, cx, "the text of the command", |cx| {
        notice(&d, cx).as_deref() == Some("one")
    });

    ask(&d, "b", cx);
    d.ws.update(cx, |w, cx| w.revoke_vault_code(cx));
    assert!(!may_run(&d, &one, cx));
    wait(&d, cx, "no question", |cx| asked(&d.ws, cx).is_none());
}

#[gpui_kit::test]
fn a_refused_command_stays_silent_also_when_the_scripts_crash(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "x")], TWO, cx);
    let one = ask(&d, "a", cx);
    d.ws.update(cx, |w, cx| w.refuse_command(&one, cx));
    assert_eq!(asked(&d.ws, cx), None);
    assert!(!may_run(&d, &one, cx));

    let before = d.ws.read_with(cx, |w, _| w.ext_gen);
    cx.update(|cx| in_process::program(&d.root, cx).crash());
    wait(&d, cx, "the scripts again", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.ext_gen > before && !w.ext_commands().is_empty()
        })
    });
    d.ws.update(cx, |w, cx| {
        w.set_notice("before".into(), cx);
        w.run_ext_command("a".into(), cx);
    });
    wait(&d, cx, "the error", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("needs your answer"))
    });
    // The oldest question comes first, so the refused one would be here.
    assert_eq!(ask(&d, "b", cx).args, ["two"]);
}

#[gpui_kit::test]
fn a_yes_to_a_command_of_the_load_loads_the_scripts(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "x")], cx);
    write_ext_config(
        &d.root,
        r#"yield* command(yield* cmd("/bin/echo", "made"), () => {});"#,
    );
    wait(&d, cx, "the question", |cx| asked(&d.ws, cx).is_some());
    let one = asked(&d.ws, cx).unwrap();
    assert!(!one.by_user);
    d.ws.update(cx, |w, cx| w.allow_command(&one, cx));
    assert_eq!(notice(&d, cx).as_deref(), Some("Allowed."));
    wait(&d, cx, "the scripts", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_commands() == ["made"])
    });
}

#[gpui_kit::test]
fn the_card_takes_a_click_only_after_it_showed_for_a_moment(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "x")], TWO, cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    let one = ask(&d, "a", cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    let click = |button: &'static str, vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        let at = vcx.debug_bounds(button).expect("the card").center();
        vcx.simulate_click(at, gpui_kit::Modifiers::none());
    };
    let moment = Duration::from_millis(600);
    click("command-allow", vcx);
    assert!(!may_run(&d, &one, vcx), "it is too new");
    vcx.executor().advance_clock(moment);
    vcx.simulate_keystrokes("enter space");
    assert!(!may_run(&d, &one, vcx), "no key answers it");
    d.ws.update(vcx, |w, cx| w.split(Axis::Row, cx));
    click("command-allow", vcx);
    assert!(!may_run(&d, &one, vcx), "it just moved");
    vcx.executor().advance_clock(moment);
    for _ in 0..2 {
        d.w.update(vcx, |shell, window, cx| shell.toggle_settings(window, cx))
            .unwrap();
        draw(d.w, vcx);
    }
    click("command-allow", vcx);
    assert!(!may_run(&d, &one, vcx), "the settings were over it");
    vcx.executor().advance_clock(moment);
    click("command-allow", vcx);
    assert!(may_run(&d, &one, vcx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("command-allow").is_none());

    let two = ask(&d, "b", vcx);
    click("command-refuse", vcx);
    assert_eq!(asked(&d.ws, vcx).as_ref(), Some(&two), "it is too new");
    vcx.executor().advance_clock(moment);
    click("command-refuse", vcx);
    assert_eq!(asked(&d.ws, vcx), None);
    assert!(!may_run(&d, &two, vcx));
}

#[gpui_kit::test]
fn an_agent_starts_no_program_that_crashed_too_often(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "x")], cx);
    let mut reload = |by_agent| {
        d.ws.update(cx, |w, cx| {
            w.on_ui_action(UiAction::ReloadExtensions { by_agent }, cx);
            w.ext.link.is_some()
        })
    };
    assert!(!reload(true));
    assert!(reload(false));
}
