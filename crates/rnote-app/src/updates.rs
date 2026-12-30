//! Looks for a newer rnote. The engine program asks GitHub, and nothing is installed.

use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::{App, BorrowAppContext, Global};
use rnote_client::release::{Channel, Release};
use serde::{Deserialize, Serialize};

use crate::state::Saved;

/// The start of the app has other work.
const FIRST: Duration = Duration::from_secs(30);
/// How often the app sees if a look is due. A look that failed runs again then.
const EACH: Duration = Duration::from_secs(60 * 60);
const DAY: u64 = 24 * 60 * 60;

/// What the app keeps.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Looks each day.
    pub daily: bool,
    /// The one that the user picked. Else it is the channel of this package.
    pub channel: Option<Channel>,
    /// The time of the last answer, in seconds.
    pub checked: Option<u64>,
    /// The newest release at that time.
    pub latest: Option<Release>,
}

#[derive(Default)]
pub enum Now {
    #[default]
    Idle,
    Asking,
    Failed,
}

pub struct Updates {
    /// The package that runs. `None` for a build from the source, which cannot look.
    pub this: Option<Release>,
    pub now: Now,
}

impl Global for Updates {}

/// What the page says about newer versions.
#[derive(Debug, PartialEq)]
pub enum Said {
    NotAsked,
    Asking,
    Failed,
    /// The channel has no release.
    NoneYet,
    Newer(Release),
    /// This one is the newest, or newer than that.
    Current {
        is_ahead: bool,
    },
}

pub fn install(this: Option<Release>, cx: &mut App) {
    cx.set_global(Updates {
        this,
        now: Now::Idle,
    });
}

/// Looks once a day from now on, while the user wants that.
pub fn watch(cx: &mut App) {
    if this(cx).is_none() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST).await;
        loop {
            cx.update(check_if_due);
            cx.background_executor().timer(EACH).await;
        }
    })
    .detach();
}

pub fn this(cx: &App) -> Option<&Release> {
    cx.try_global::<Updates>()?.this.as_ref()
}

pub fn kept(cx: &App) -> &Kept {
    &cx.global::<Saved>().app.updates
}

pub fn channel(cx: &App) -> Channel {
    let own = this(cx).map_or(Channel::Stable, |this| this.channel);
    kept(cx).channel.unwrap_or(own)
}

/// The release that the user can get.
pub fn newer(cx: &App) -> Option<&Release> {
    let this = this(cx)?;
    kept(cx).latest.as_ref().filter(|new| new.time > this.time)
}

pub fn said(cx: &App) -> Said {
    match cx.try_global::<Updates>().map(|updates| &updates.now) {
        Some(Now::Asking) => return Said::Asking,
        Some(Now::Failed) => return Said::Failed,
        _ => {}
    }
    if let Some(newer) = newer(cx) {
        return Said::Newer(newer.clone());
    }
    match (kept(cx).checked, &kept(cx).latest) {
        (None, _) => Said::NotAsked,
        (Some(_), None) => Said::NoneYet,
        (Some(_), Some(latest)) => Said::Current {
            is_ahead: this(cx).is_some_and(|this| this.time > latest.time),
        },
    }
}

pub fn set_daily(on: bool, cx: &mut App) {
    keep(cx, |kept| kept.daily = on);
    check_if_due(cx);
}

pub fn set_channel(channel: Channel, cx: &mut App) {
    keep(cx, |kept| {
        *kept = Kept {
            daily: kept.daily,
            channel: Some(channel),
            ..Kept::default()
        };
    });
    set_now(Now::Idle, cx);
    check_if_due(cx);
}

fn keep(cx: &mut App, f: impl FnOnce(&mut Kept)) {
    let saved = cx.global_mut::<Saved>();
    f(&mut saved.app.updates);
    saved.save_app();
    // The settings listen to this one.
    cx.update_global::<Updates, _>(|_, _| ());
}

/// The settings and the gear show it again.
fn set_now(now: Now, cx: &mut App) {
    cx.update_global::<Updates, _>(|updates, _| updates.now = now);
    cx.refresh_windows();
}

fn check_if_due(cx: &mut App) {
    if due(cx) {
        check(cx);
    }
}

fn due(cx: &App) -> bool {
    let kept = kept(cx);
    // A clock that went back must not stop the looks.
    let is_old = |checked: u64| seconds().abs_diff(checked) >= DAY;
    kept.daily && kept.checked.is_none_or(is_old)
}

pub fn check(cx: &mut App) {
    check_with(ask, cx);
}

fn check_with(ask: impl FnOnce(Channel) -> Option<Option<Release>> + Send + 'static, cx: &mut App) {
    if this(cx).is_none() || matches!(cx.global::<Updates>().now, Now::Asking) {
        return;
    }
    set_now(Now::Asking, cx);
    let of = channel(cx);
    let asked = cx.background_executor().spawn(async move { ask(of) });
    cx.spawn(async move |cx| {
        let answer = asked.await;
        cx.update(|cx| {
            // The user picked the other channel in the meantime.
            if channel(cx) != of {
                return;
            }
            let Some(latest) = answer else {
                return set_now(Now::Failed, cx);
            };
            keep(cx, |kept| {
                kept.checked = Some(seconds());
                kept.latest = latest;
            });
            set_now(Now::Idle, cx);
        });
    })
    .detach();
}

/// `None` when there is no answer, and `Some(None)` when the channel has no release.
fn ask(channel: Channel) -> Option<Option<Release>> {
    let asked = Command::new(rnote_client::client::engine_exe())
        .args(["latest", channel.name()])
        .stdin(Stdio::null())
        .output();
    let out = match asked {
        Ok(out) if out.status.success() => out.stdout,
        Ok(out) => {
            let why = String::from_utf8_lossy(&out.stderr);
            eprintln!("rnote: cannot look for a newer version: {}", why.trim());
            return None;
        }
        Err(e) => {
            eprintln!("rnote: rnote-engine: {e}");
            return None;
        }
    };
    let text = std::str::from_utf8(&out).ok()?.trim();
    if text.is_empty() {
        return Some(None);
    }
    Release::read(text).map(Some)
}

/// The hours since the last answer.
pub fn age(cx: &App) -> u64 {
    let checked = kept(cx).checked.unwrap_or_default();
    seconds().saturating_sub(checked) / 3600
}

fn seconds() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |time| time.as_secs())
}

#[cfg(test)]
pub(crate) mod tests {
    use gpui_kit::TestAppContext;

    use super::*;

    pub(crate) fn release(channel: Channel, time: u64) -> Release {
        Release {
            channel,
            version: "0.1.0".into(),
            commit: "abc1234".into(),
            date: format!("2026-12-{time}"),
            time,
        }
    }

    pub(crate) fn begin(this: Option<Release>, cx: &mut App) {
        if !cx.has_global::<Saved>() {
            cx.set_global(Saved::load_from(crate::test_dir()));
        }
        install(this, cx);
    }

    /// As after an answer of now.
    pub(crate) fn know(latest: Option<Release>, cx: &mut App) {
        keep(cx, |kept| {
            kept.checked = Some(seconds());
            kept.latest = latest;
        });
        set_now(Now::Idle, cx);
    }

    pub(crate) fn answer(answer: Option<Option<Release>>, cx: &mut TestAppContext) {
        cx.update(|cx| check_with(move |_| answer, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_release_is_newer_by_its_time(cx: &mut TestAppContext) {
        use Channel::*;
        cx.update(|cx| begin(Some(release(Nightly, 20)), cx));
        assert_eq!(cx.update(|cx| said(cx)), Said::NotAsked);
        answer(Some(Some(release(Nightly, 20))), cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::Current { is_ahead: false });
        let new = release(Nightly, 21);
        answer(Some(Some(new.clone())), cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::Newer(new));

        cx.update(|cx| set_channel(Stable, cx));
        assert_eq!(cx.update(|cx| said(cx)), Said::NotAsked);
        assert_eq!(cx.update(|cx| newer(cx).cloned()), None);
        answer(Some(None), cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::NoneYet);
        answer(Some(Some(release(Stable, 19))), cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::Current { is_ahead: true });
    }

    #[gpui_kit::test]
    fn no_answer_keeps_what_was_known(cx: &mut TestAppContext) {
        cx.update(|cx| begin(Some(release(Channel::Nightly, 20)), cx));
        let new = release(Channel::Nightly, 21);
        answer(Some(Some(new.clone())), cx);
        answer(None, cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::Failed);
        assert_eq!(cx.update(|cx| newer(cx).cloned()), Some(new));
    }

    #[gpui_kit::test]
    fn an_answer_for_the_other_channel_is_dropped(cx: &mut TestAppContext) {
        cx.update(|cx| {
            begin(Some(release(Channel::Nightly, 20)), cx);
            check_with(|of| Some(Some(release(of, 21))), cx);
            set_channel(Channel::Stable, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| said(cx)), Said::NotAsked);
    }

    #[gpui_kit::test]
    fn a_look_is_due_once_a_day_when_the_user_wants_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            // A build from the source, so nothing starts the engine program in this test.
            begin(None, cx);
            set_daily(true, cx);
            assert_eq!(said(cx), Said::NotAsked);
        });
        cx.update(|cx| {
            let day_ago = seconds() - DAY;
            let is_due = |daily, checked, cx: &mut App| {
                keep(cx, |kept| (kept.daily, kept.checked) = (daily, checked));
                due(cx)
            };
            assert!(!is_due(false, None, cx));
            assert!(is_due(true, None, cx));
            assert!(is_due(true, Some(day_ago), cx));
            assert!(!is_due(true, Some(day_ago + 60), cx));
            assert!(is_due(true, Some(seconds() + 2 * DAY), cx));
        });
    }
}
