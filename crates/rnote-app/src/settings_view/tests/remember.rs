use super::*;
use crate::secret::MainPassword;
use crate::vault::remember::store::Fake;

#[gpui_kit::test]
fn remember_switch_is_local_and_never_reads(cx: &mut TestAppContext) {
    let fake = Fake::default();
    cx.update(|cx| cx.set_global(fake.clone()));
    let (d, view) = open("  yield* encryption()\n", "", cx);
    let before = config(&d);
    click(d.w, "nav-Secret notes", cx);
    assert_eq!(says(&view, "remember", cx), "off");
    assert!(row(&view, "remember", cx, |r| r.help.contains("Set up")).unwrap());
    click(d.w, "control-remember", cx);
    assert!(!shows(d.w, "control-remember-input", cx));
    MainPassword::setup(&d.root, "first".into()).unwrap();
    cx.executor().advance_clock(READ_EVERY);
    draw(d.w, cx);
    fake.0.borrow_mut().unavailable = true;
    click(d.w, "control-remember", cx);
    assert!(!shows(d.w, "control-remember-input", cx));
    assert!(toast(&view, cx).unwrap().1);
    fake.0.borrow_mut().unavailable = false;
    click(d.w, "control-remember", cx);
    assert!(shows(d.w, "control-remember-input", cx));
    VisualTestContext::from_window(d.w.into(), cx).simulate_input("unfinished");
    cx.executor().advance_clock(Duration::from_secs(301));
    draw(d.w, cx);
    assert!(!shows(d.w, "control-remember-input", cx));
    click(d.w, "control-remember", cx);
    assert!(shows(d.w, "control-remember-input", cx));
    assert_eq!(fake.0.borrow().writes, 0);
    let type_password = |value: &str, cx: &mut TestAppContext| {
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        vcx.simulate_input(value);
        keys(d.w, "enter", cx);
    };
    type_password("wrong", cx);
    assert_eq!(fake.0.borrow().writes, 0);
    type_password("first", cx);
    draw(d.w, cx);
    assert_eq!(says(&view, "remember", cx), "on");
    assert_eq!(fake.0.borrow().writes, 1);
    assert_eq!(config(&d), before);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.set_scope(ConfigScope::Global, window, cx))
    })
    .unwrap();
    assert_eq!(says(&view, "remember", cx), "no row");
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.set_scope(ConfigScope::Vault, window, cx))
    })
    .unwrap();
    std::fs::remove_file(d.root.join(".rnote/secret-check.age")).unwrap();
    click(d.w, "control-encryption", cx);
    written(&d, &view, cx);
    cx.executor().advance_clock(READ_EVERY);
    draw(d.w, cx);
    fake.0.borrow_mut().fail_delete = true;
    click(d.w, "control-remember", cx);
    assert!(
        row(&view, "remember", cx, |r| r
            .help
            .contains("Could not remove it. Try again."))
        .unwrap()
    );
    fake.0.borrow_mut().fail_delete = false;
    click(d.w, "control-remember", cx);
    assert_eq!(says(&view, "remember", cx), "off");
    assert_eq!(fake.0.borrow().deletes, 2);
    assert_eq!(fake.0.borrow().reads, 0);
    let path = cx.read(|cx| cx.global::<OwnDir>().0.join("remembered.json"));
    std::fs::write(&path, "broken").unwrap();
    cx.executor().advance_clock(READ_EVERY);
    draw(d.w, cx);
    assert!(
        row(&view, "remember", cx, |r| r
            .help
            .contains("Cannot read remembered.json")
            && r.help.contains(path.to_str().unwrap()))
        .unwrap()
    );
    assert_eq!(fake.0.borrow().reads, 0);
}

#[gpui_kit::test]
fn configured_password_names_its_program_and_disables_saving(cx: &mut TestAppContext) {
    let fake = Fake::default();
    cx.update(|cx| cx.set_global(fake.clone()));
    let (d, view) = open(
        "",
        "  yield* encryption({password: cmd('op','read','path')});\n",
        cx,
    );
    click(d.w, "nav-Secret notes", cx);
    assert_eq!(says(&view, "encryption.password", cx), "Open config.ts");
    assert!(
        row(&view, "encryption.password", cx, |r| r.help.as_str()
            == "Comes from op, set in config.ts")
        .unwrap()
    );
    assert!(
        row(&view, "remember", cx, |r| r.help.as_str()
            == "Not needed. A command gives the password.")
        .unwrap()
    );
    click(d.w, "control-remember", cx);
    assert!(!shows(d.w, "control-remember-input", cx));
    assert_eq!(fake.0.borrow().reads, 0);
    assert_eq!(fake.0.borrow().writes, 0);
}

#[gpui_kit::test]
fn a_saved_password_can_go_when_the_config_gives_one(cx: &mut TestAppContext) {
    let fake = Fake::default();
    cx.update(|cx| cx.set_global(fake.clone()));
    let (d, view) = open("  yield* encryption()\n", "", cx);
    MainPassword::setup(&d.root, "first".into()).unwrap();
    click(d.w, "nav-Secret notes", cx);
    cx.executor().advance_clock(READ_EVERY);
    draw(d.w, cx);
    click(d.w, "control-remember", cx);
    VisualTestContext::from_window(d.w.into(), cx).simulate_input("first");
    keys(d.w, "enter", cx);
    draw(d.w, cx);
    assert_eq!(says(&view, "remember", cx), "on");
    let source = "  yield* encryption({ password: cmd('op') })\n";
    write_config(&d.root.join(".rnote"), source);
    wait(&d, cx, "the password of the config", |cx| {
        d.ws.read_with(cx, |w, cx| w.script_facts(cx).config.password.is_some())
    });
    cx.executor().advance_clock(READ_EVERY);
    draw(d.w, cx);
    assert_eq!(says(&view, "encryption.password", cx), "Open config.ts");
    assert_eq!(says(&view, "remember", cx), "on");
    fake.0.borrow_mut().fail_delete = true;
    click(d.w, "control-remember", cx);
    assert!(row(&view, "remember", cx, |r| r.help.contains("Try again.")).unwrap());
    fake.0.borrow_mut().fail_delete = false;
    click(d.w, "control-remember", cx);
    assert_eq!(says(&view, "remember", cx), "off");
    click(d.w, "control-remember", cx);
    assert_eq!(says(&view, "remember", cx), "off");
    assert!(!shows(d.w, "control-remember-input", cx));
    assert_eq!((fake.0.borrow().reads, fake.0.borrow().writes), (0, 1));
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.set_scope(ConfigScope::Global, window, cx))
    })
    .unwrap();
    assert_eq!(says(&view, "encryption.password", cx), "no row");
}
