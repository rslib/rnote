use super::*;
use crate::updates::{kept, tests as updates};
use rnote_client::release::Channel::{self, *};

/// The settings on the About page of a package.
fn about(cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>) {
    cx.update(|cx| {
        updates::begin(Some(updates::release(Nightly, 20)), cx);
        cx.set_global(LastPage(Page::About));
    });
    let opened = open("", "", cx);
    // An answer of now, so a switch does not ask GitHub.
    cx.update(|cx| updates::know(Some(updates::release(Nightly, 20)), cx));
    cx.run_until_parked();
    opened
}

fn name(view: &Entity<SettingsView>, cx: &TestAppContext) -> String {
    row(view, "updates", cx, |row| row.name.to_string()).unwrap()
}

#[gpui_kit::test]
fn the_page_says_when_a_newer_version_is_ready(cx: &mut TestAppContext) {
    let (d, view) = about(cx);
    assert_eq!(name(&view, cx), "rnote is up to date");
    assert_eq!(says(&view, "updates", cx), "Check now");
    assert!(!shows(d.w, "news", cx));

    updates::answer(Some(Some(updates::release(Nightly, 21))), cx);
    assert_eq!(name(&view, cx), "A newer nightly version is ready");
    assert_eq!(says(&view, "updates", cx), "Get it*");
    let help = row(&view, "updates", cx, |row| row.help.to_string()).unwrap();
    assert!(
        help.contains("2026-12-21") && help.contains("2026-12-20"),
        "{help}"
    );
    assert!(shows(d.w, "news", cx), "the dot beside About");
    keys(d.w, "escape", cx);
    assert!(shows(d.w, "news", cx), "the dot on the gear");
}

#[gpui_kit::test]
fn the_look_and_the_channel_are_kept(cx: &mut TestAppContext) {
    let (d, view) = about(cx);
    assert_eq!(says(&view, "updates-daily", cx), "off");
    click(d.w, "control-updates-daily", cx);
    assert_eq!(says(&view, "updates-daily", cx), "on");
    click(d.w, "control-updates-daily", cx);

    assert_eq!(says(&view, "updates-channel", cx), "Nightly");
    click(d.w, "control-updates-channel", cx);
    click(d.w, "value-Stable", cx);
    assert_eq!(says(&view, "updates-channel", cx), "Stable");
    let is = |cx: &mut TestAppContext| cx.update(|cx| kept(cx).clone());
    let now = is(cx);
    assert_eq!((now.channel, now.daily), (Some(Channel::Stable), false));
    assert_eq!((now.latest, now.checked), (None, None));
    assert_eq!(name(&view, cx), "Newer versions");
}

#[gpui_kit::test]
fn a_build_from_the_source_has_no_switch(cx: &mut TestAppContext) {
    cx.update(|cx| {
        updates::begin(None, cx);
        cx.set_global(LastPage(Page::Notes));
    });
    let (d, view) = open("", "", cx);
    d.w.update(cx, |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::CheckUpdates), cx)
    })
    .unwrap();
    draw(d.w, cx);
    assert!(view.read_with(cx, |v, _| v.page == Page::About));
    assert_eq!(says(&view, "updates", cx), "See the packages");
    assert_eq!(says(&view, "updates-daily", cx), "no row");
}
