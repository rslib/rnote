use super::*;
use crate::updates::{Said, kept, tests as updates};
use rnote_client::release::Channel::{self, *};

/// The settings on the About page of a package.
fn about(cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>) {
    cx.update(|cx| {
        updates::begin(Some(updates::release(Nightly, 20)), cx);
        cx.set_global(LastPage(Page::About));
    });
    let opened = open("", "", cx);
    // An answer of now, so a switch does not ask GitHub.
    cx.update(|cx| {
        updates::by_hand(cx);
        updates::know(Some(updates::release(Nightly, 20)), cx);
    });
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
    assert_eq!(name(&view, cx), "There is a newer nightly version");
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
    assert_eq!(says(&view, "updates-automatic", cx), "off");
    click(d.w, "control-updates-automatic", cx);
    assert_eq!(says(&view, "updates-automatic", cx), "on");
    click(d.w, "control-updates-automatic", cx);

    assert_eq!(says(&view, "updates-channel", cx), "Nightly");
    click(d.w, "control-updates-channel", cx);
    click(d.w, "value-Stable", cx);
    assert_eq!(says(&view, "updates-channel", cx), "Stable");
    let is = |cx: &mut TestAppContext| cx.update(|cx| kept(cx).clone());
    let now = is(cx);
    assert_eq!((now.channel, now.automatic), (Some(Channel::Stable), false));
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
    assert_eq!(says(&view, "updates-automatic", cx), "no row");
}

#[gpui_kit::test]
fn the_arrow_counts_down_and_can_be_stopped(cx: &mut TestAppContext) {
    let (d, view) = about(cx);
    updates::answer(Some(Some(updates::release(Nightly, 21))), cx);
    cx.update(|cx| updates::place(None, cx));
    cx.run_until_parked();
    assert_eq!(says(&view, "updates", cx), "Update*");
    updates::got(Ok(updates::release(Nightly, 21)), cx);
    assert_eq!(says(&view, "updates", cx), "Restart to update*");
    click(d.w, "control-updates", cx);
    assert_eq!(name(&view, cx), "Restarting to update");
    assert_eq!(says(&view, "updates", cx), "Cancel*");
    click(d.w, "control-updates", cx);
    assert_eq!(name(&view, cx), "A new version is ready");

    keys(d.w, "escape", cx);
    assert!(shows(d.w, "update", cx) && !shows(d.w, "news", cx));
    click(d.w, "update", cx);
    assert!(shows(d.w, "stop-restart", cx) && !shows(d.w, "update", cx));
    click(d.w, "stop-restart", cx);
    assert!(shows(d.w, "update", cx));
    updates::answer(Some(None), cx);
    assert!(shows(d.w, "update", cx), "it still waits on the disk");
}

/// The settings of a package with a newer one beside it, and the folder of the package.
fn ready(cx: &mut TestAppContext) -> (Dir, Entity<SettingsView>, std::path::PathBuf) {
    let (d, view) = about(cx);
    let root = cx.update(|cx| updates::place(Some(updates::release(Nightly, 21)), cx));
    cx.run_until_parked();
    (d, view, root)
}

/// Types the folder of the daily notes on its page.
fn type_folder(d: &Dir, view: &Entity<SettingsView>, text: &str, cx: &mut TestAppContext) {
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |view, cx| view.go_to(Page::Notes, window, cx))
    })
    .unwrap();
    draw(d.w, cx);
    input(d.w, view, DAILY_DIR, text, cx);
}

fn program(root: &std::path::Path) -> String {
    std::fs::read_to_string(root.join("bin/rnote")).unwrap()
}

#[gpui_kit::test]
fn the_end_of_the_countdown_starts_the_new_version(cx: &mut TestAppContext) {
    let (d, view, root) = ready(cx);
    let mut restarted = cx.expect_restart();
    type_folder(&d, &view, "Journal", cx);
    cx.update(crate::updates::restart);
    cx.run_until_parked();
    assert_eq!(program(&root), "old");
    cx.executor().advance_clock(crate::updates::COUNTDOWN);
    let mut started = None;
    wait(&d, cx, "the restart", |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(5));
        started = restarted.try_recv().unwrap();
        started.is_some()
    });
    assert_eq!(started.unwrap().0, Some(root.join("bin/rnote")));
    assert_eq!(program(&root), "new");
    assert!(config(&d).contains("\"Journal\""), "it saves first");
}

#[gpui_kit::test]
fn a_text_that_cannot_be_saved_stops_the_update(cx: &mut TestAppContext) {
    let (d, view, root) = ready(cx);
    let mut restarted = cx.expect_restart();
    type_folder(&d, &view, "../out", cx);
    cx.update(crate::updates::restart);
    cx.executor().advance_clock(crate::updates::COUNTDOWN);
    cx.run_until_parked();
    assert!(toast(&view, cx).is_some_and(|(_, refused)| refused));
    let said = cx.update(|cx| crate::updates::said(cx));
    assert_eq!(said, Said::Ready(updates::release(Nightly, 21)));
    assert_eq!(program(&root), "old");
    assert!(restarted.try_recv().unwrap().is_none());
}

#[gpui_kit::test]
fn the_x_works_while_the_notes_are_saved(cx: &mut TestAppContext) {
    let (d, view, root) = ready(cx);
    let mut restarted = cx.expect_restart();
    type_folder(&d, &view, "Journal", cx);
    cx.update(|cx| {
        crate::updates::restart(cx);
        let end = cx.background_executor().now() + crate::updates::COUNTDOWN;
        crate::shell::quit_to_update(end, cx);
        crate::updates::stop_restart(cx);
    });
    // One that ends in that time does not stay at its last second.
    cx.update(|cx| {
        crate::updates::restart(cx);
        crate::shell::quit_to_update(cx.background_executor().now(), cx);
        assert!(!crate::updates::is_restarting(cx));
    });
    // A second countdown takes its own time.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1));
    cx.update(crate::updates::restart);
    wait(&d, cx, "the write", |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(5));
        config(&d).contains("\"Journal\"")
    });
    cx.run_until_parked();
    assert_eq!(program(&root), "old");
    assert!(restarted.try_recv().unwrap().is_none());
    cx.update(crate::updates::stop_restart);
    cx.executor().advance_clock(crate::updates::COUNTDOWN);
    cx.run_until_parked();
    assert_eq!(program(&root), "old");
}

#[gpui_kit::test]
fn try_again_restarts_when_the_files_still_wait(cx: &mut TestAppContext) {
    let (d, view, root) = ready(cx);
    cx.update(|cx| crate::updates::not_updated("another rnote does it now".into(), cx));
    cx.run_until_parked();
    assert_eq!(says(&view, "updates", cx), "Try again*");
    click(d.w, "control-updates", cx);
    assert_eq!(name(&view, cx), "Restarting to update");
    assert_eq!(program(&root), "old");
}

#[gpui_kit::test]
fn an_update_that_fails_leaves_the_app_open(cx: &mut TestAppContext) {
    let (d, view, root) = ready(cx);
    let mut restarted = cx.expect_restart();
    std::fs::remove_dir_all(root.join(".rnote-update/next")).unwrap();
    cx.update(crate::updates::restart);
    cx.executor().advance_clock(crate::updates::COUNTDOWN);
    wait(&d, cx, "the reason", |cx| {
        name(&view, cx) == "rnote was not updated"
    });
    assert_eq!(program(&root), "old");
    assert!(restarted.try_recv().unwrap().is_none());
    // A quit still works after it.
    type_folder(&d, &view, "Journal", cx);
    cx.update(crate::shell::quit);
    wait(&d, cx, "the write", |_| config(&d).contains("\"Journal\""));
}
