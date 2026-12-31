//! Looks for a newer rnote and puts it in the place of this one. The engine program does all
//! that needs the network.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::{App, BorrowAppContext, Global, SharedString};
use rnote_client::install::{Lock, Place};
use rnote_client::release::{Channel, Release};
use serde::{Deserialize, Serialize};

use crate::state::Saved;

/// The start of the app has other work.
const FIRST: Duration = Duration::from_secs(30);
/// How often the app sees if a look is due. A look that failed runs again then.
const EACH: Duration = Duration::from_secs(60 * 60);
const DAY: u64 = 24 * 60 * 60;
/// How long the user can stop a restart.
pub const COUNTDOWN: Duration = Duration::from_secs(5);

/// What the app keeps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Looks each day and gets what is newer.
    pub automatic: bool,
    /// The one that the user picked. Else it is the channel of this package.
    pub channel: Option<Channel>,
    pub answer: Option<Answer>,
    pub failed: Option<Broken>,
}

/// A release that could not take the place of this one. rnote gets it again only when the user
/// asks, because the next time ends the same way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Broken {
    pub time: u64,
    pub why: String,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            automatic: true,
            channel: None,
            answer: None,
            failed: None,
        }
    }
}

/// The last answer of GitHub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub channel: Channel,
    /// In seconds.
    pub time: u64,
    /// The newest release, if the channel has one.
    pub latest: Option<Release>,
}

#[derive(Default)]
pub enum Now {
    #[default]
    Idle,
    Asking,
    Failed,
    /// Downloads the newest package.
    Getting,
    /// Why the last update did not work.
    NotUpdated(SharedString),
    /// rnote starts again at this time.
    Restarting(Instant),
}

pub struct Updates {
    /// The package that runs. `None` for a build from the source, which cannot look.
    pub this: Option<Release>,
    pub now: Now,
    /// The data folder of rnote.
    data: PathBuf,
    /// Where this copy is, when a newer one can take its place.
    pub place: Option<Place>,
    /// The package that waits on the disk.
    pub ready: Option<Release>,
    /// When the last download began.
    pub tried: Option<Instant>,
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
    Getting,
    NotUpdated(SharedString),
    /// It waits for a restart.
    Ready(Release),
    Restarting,
    /// This one is the newest, or newer than that.
    Current {
        is_ahead: bool,
    },
}

pub fn install(this: Option<Release>, data: PathBuf, cx: &mut App) {
    cx.set_global(Updates {
        this,
        now: Now::Idle,
        data,
        place: None,
        ready: None,
        tried: None,
    });
}

/// Looks once a day from now on, while the user wants that.
pub fn watch(cx: &mut App) {
    let Some(this) = this(cx).cloned() else {
        return;
    };
    let data = cx.global::<Updates>().data.clone();
    let found = cx
        .background_executor()
        .spawn(async move { find(Place::here(), &this, &data) });
    cx.spawn(async move |cx| {
        let (place, ready) = found.await;
        cx.update(|cx| set_place(place, ready, cx));
        cx.background_executor().timer(FIRST).await;
        loop {
            cx.update(check_if_due);
            cx.background_executor().timer(EACH).await;
        }
    })
    .detach();
}

/// Where this copy is and what waits beside it. Removes what the last update left.
fn find(place: Option<Place>, this: &Release, data: &Path) -> (Option<Place>, Option<Release>) {
    let Some(place) = place else {
        return (None, None);
    };
    let ready = place.ready().filter(|ready| ready.time > this.time);
    if ready.is_none()
        && let Ok(Some(lock)) = Lock::take(data)
        && let Err(e) = place.clear(&lock)
    {
        eprintln!("rnote: cannot remove the old version: {e}");
    }
    (Some(place), ready)
}

fn set_place(place: Option<Place>, ready: Option<Release>, cx: &mut App) {
    cx.update_global::<Updates, _>(|updates, _| {
        updates.place = place;
        updates.ready = ready;
    });
    cx.refresh_windows();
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

/// The last answer for the channel of now. A package of the other channel can have
/// left one.
fn answer(cx: &App) -> Option<&Answer> {
    let answer = kept(cx).answer.as_ref();
    answer.filter(|answer| answer.channel == channel(cx))
}

/// The release that the user can get.
pub fn newer(cx: &App) -> Option<&Release> {
    let this = this(cx)?;
    let latest = answer(cx)?.latest.as_ref();
    latest.filter(|new| new.time > this.time)
}

/// The release that a restart brings. There is none while a newer one takes its files.
pub fn ready(cx: &App) -> Option<&Release> {
    let updates = cx.try_global::<Updates>()?;
    let ready = updates.ready.as_ref()?;
    let is_newer = this(cx).is_some_and(|this| ready.time > this.time);
    let is_good = is_newer && ready.channel == channel(cx) && !matches!(updates.now, Now::Getting);
    is_good.then_some(ready)
}

/// True when a newer release waits for the user, and not only for its download.
pub fn has_news(cx: &App) -> bool {
    let comes_alone = kept(cx).automatic && can_update(cx);
    let did_fail = matches!(said(cx), Said::NotUpdated(_));
    ready(cx).is_some() || did_fail || newer(cx).is_some() && !comes_alone
}

/// Why the newest release could not take the place of this one.
fn broken(cx: &App) -> Option<&str> {
    let failed = kept(cx).failed.as_ref()?;
    (failed.time == newer(cx)?.time).then_some(&failed.why)
}

/// True when rnote can put a newer one in its place.
pub fn can_update(cx: &App) -> bool {
    (cx.try_global::<Updates>()).is_some_and(|updates| updates.place.is_some())
}

/// The part of the time before a restart that is left, from 1 to 0, and in seconds.
pub fn countdown(cx: &App) -> Option<(f32, u64)> {
    let Now::Restarting(end) = cx.try_global::<Updates>()?.now else {
        return None;
    };
    let left = end.saturating_duration_since(cx.background_executor().now());
    let seconds = left.as_secs_f32();
    Some((
        seconds / COUNTDOWN.as_secs_f32(),
        (seconds.ceil() as u64).max(1),
    ))
}

pub fn said(cx: &App) -> Said {
    let now = cx.try_global::<Updates>().map(|updates| &updates.now);
    match now {
        Some(Now::Asking) => return Said::Asking,
        Some(Now::Getting) => return Said::Getting,
        Some(Now::NotUpdated(why)) => return Said::NotUpdated(why.clone()),
        Some(Now::Restarting(_)) => return Said::Restarting,
        _ => {}
    }
    if let Some(ready) = ready(cx) {
        return Said::Ready(ready.clone());
    }
    if let Some(why) = broken(cx) {
        return Said::NotUpdated(why.to_string().into());
    }
    if let Some(newer) = newer(cx) {
        return Said::Newer(newer.clone());
    }
    if let Some(Now::Failed) = now {
        return Said::Failed;
    }
    match answer(cx).map(|answer| &answer.latest) {
        None => Said::NotAsked,
        Some(None) => Said::NoneYet,
        Some(Some(latest)) => Said::Current {
            is_ahead: this(cx).is_some_and(|this| this.time > latest.time),
        },
    }
}

pub fn set_automatic(on: bool, cx: &mut App) {
    keep(cx, |kept| kept.automatic = on);
    check_if_due(cx);
}

pub fn set_channel(channel: Channel, cx: &mut App) {
    keep(cx, |kept| kept.channel = Some(channel));
    if !is_busy(cx) {
        set_now(Now::Idle, cx);
    }
    check_if_due(cx);
}

/// True while a change of the files of an update must not begin.
fn is_busy(cx: &App) -> bool {
    let now = cx.try_global::<Updates>().map(|updates| &updates.now);
    matches!(now, Some(Now::Getting)) || is_restarting(cx)
}

/// False after the user stopped the countdown to `end`, also when another one began.
pub fn restarts_at(end: Instant, cx: &App) -> bool {
    matches!(cx.global::<Updates>().now, Now::Restarting(now) if now == end)
}

pub fn is_restarting(cx: &App) -> bool {
    let now = cx.try_global::<Updates>().map(|updates| &updates.now);
    matches!(now, Some(Now::Restarting(_)))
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
    } else {
        get_if_due(cx);
    }
}

/// Gets what is newer, and tries again a day after an error.
fn get_if_due(cx: &mut App) {
    let tried = cx.global::<Updates>().tried;
    let now = cx.background_executor().now();
    let is_old = |tried: Instant| now.duration_since(tried).as_secs() >= DAY;
    if kept(cx).automatic && broken(cx).is_none() && tried.is_none_or(is_old) {
        get(cx);
    }
}

fn due(cx: &App) -> bool {
    // A clock that went back must not stop the looks.
    let is_old = |answer: &Answer| seconds().abs_diff(answer.time) >= DAY;
    kept(cx).automatic && answer(cx).is_none_or(is_old)
}

pub fn check(cx: &mut App) {
    check_with(ask, cx);
}

fn check_with(ask: impl FnOnce(Channel) -> Option<Option<Release>> + Send + 'static, cx: &mut App) {
    if this(cx).is_none() || is_busy(cx) || matches!(cx.global::<Updates>().now, Now::Asking) {
        return;
    }
    set_now(Now::Asking, cx);
    let of = channel(cx);
    let asked = cx.background_executor().spawn(async move { ask(of) });
    cx.spawn(async move |cx| {
        let asked = asked.await;
        cx.update(|cx| {
            // The user picked the other channel in the meantime.
            if channel(cx) != of {
                return;
            }
            // A countdown can have begun, and this must not stop it.
            let waits = matches!(cx.global::<Updates>().now, Now::Asking);
            let Some(latest) = asked else {
                if waits {
                    set_now(Now::Failed, cx);
                }
                return;
            };
            // The file is away for a moment while a new nightly goes up.
            let latest = latest.or_else(|| answer(cx)?.latest.clone());
            keep_answer(latest, cx);
            if waits {
                set_now(Now::Idle, cx);
                get_if_automatic(cx);
            }
        });
    })
    .detach();
}

fn get_if_automatic(cx: &mut App) {
    if kept(cx).automatic && broken(cx).is_none() {
        get(cx);
    }
}

/// Downloads the release that is newer than this one and than the one that waits.
pub fn get(cx: &mut App) {
    let time = this(cx).map_or(0, |this| this.time);
    get_with(
        move |channel| {
            let text = engine(&["update", channel.name(), &time.to_string()])?;
            Release::read(&text).ok_or_else(|| "it gave no answer".into())
        },
        cx,
    );
}

fn get_with(get: impl FnOnce(Channel) -> Result<Release, String> + Send + 'static, cx: &mut App) {
    let has = ready(cx).map_or(0, |ready| ready.time);
    let is_newer = newer(cx).is_some_and(|new| new.time > has);
    if !is_newer || !can_update(cx) || is_busy(cx) {
        return;
    }
    let of = channel(cx);
    if kept(cx).failed.is_some() {
        keep(cx, |kept| kept.failed = None);
    }
    cx.global_mut::<Updates>().tried = Some(cx.background_executor().now());
    set_now(Now::Getting, cx);
    let got = cx.background_executor().spawn(async move { get(of) });
    cx.spawn(async move |cx| {
        let got = got.await;
        cx.update(|cx| {
            let updates = cx.global_mut::<Updates>();
            // An error can have removed what waited there.
            let place = updates.place.as_ref();
            updates.ready = got.as_ref().ok().cloned().or_else(|| place?.ready());
            let now = match got {
                Ok(_) => Now::Idle,
                Err(why) => {
                    eprintln!("rnote: cannot get the newer version: {why}");
                    Now::NotUpdated(why.into())
                }
            };
            set_now(now, cx);
        });
    })
    .detach();
}

/// Starts rnote again as the release that waits, after the time to stop it.
pub fn restart(cx: &mut App) {
    if ready(cx).is_none() || is_busy(cx) {
        return;
    }
    let end = cx.background_executor().now() + COUNTDOWN;
    set_now(Now::Restarting(end), cx);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(COUNTDOWN).await;
        cx.update(|cx| {
            if restarts_at(end, cx) {
                crate::shell::quit_to_update(end, cx);
            }
        });
    })
    .detach();
}

pub fn stop_restart(cx: &mut App) {
    if is_restarting(cx) {
        set_now(Now::Idle, cx);
    }
}

/// Puts the release that waits in the place of this one. Gives the program to start.
pub fn change(cx: &mut App) -> Result<PathBuf, String> {
    let ready = ready(cx).cloned().ok_or("no new version is ready")?;
    let updates = cx.global_mut::<Updates>();
    let place = updates.place.clone().ok_or("this copy cannot change")?;
    let lock = Lock::take(&updates.data).map_err(|e| e.to_string())?;
    let lock = lock.ok_or("another rnote does it now")?;
    // Its files are used up, also after an error.
    updates.ready = None;
    if place.ready().as_ref() != Some(&ready) {
        return Err("the new version is not there any more".into());
    }
    if let Err(e) = place.change_to(&ready, &lock) {
        let (time, why) = (ready.time, e.to_string());
        let failed = Some(Broken {
            time,
            why: why.clone(),
        });
        keep(cx, |kept| kept.failed = failed);
        return Err(why);
    }
    Ok(place.program())
}

/// The next start is the new version, also when the user quits by hand.
pub fn before_quit(cx: &mut App) {
    let waits = ready(cx).is_some() && kept(cx).automatic;
    if waits && let Err(why) = change(cx) {
        eprintln!("rnote: cannot put the new version in place: {why}");
    }
}

pub fn not_updated(why: String, cx: &mut App) {
    set_now(Now::NotUpdated(why.into()), cx);
}

fn keep_answer(latest: Option<Release>, cx: &mut App) {
    let answer = Answer {
        channel: channel(cx),
        time: seconds(),
        latest,
    };
    keep(cx, |kept| kept.answer = Some(answer));
}

/// `None` when there is no answer, and `Some(None)` when the channel has no release.
fn ask(channel: Channel) -> Option<Option<Release>> {
    match engine(&["latest", channel.name()]) {
        Ok(text) if text.is_empty() => Some(None),
        Ok(text) => Release::read(&text).map(Some),
        Err(why) => {
            eprintln!("rnote: cannot look for a newer version: {why}");
            None
        }
    }
}

/// What the engine program says to `args`, or why it failed.
fn engine(args: &[&str]) -> Result<String, String> {
    let said = Command::new(rnote_client::client::engine_exe())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("rnote-engine: {e}"))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    match said.status.success() {
        true => Ok(text(&said.stdout)),
        false => Err(text(&said.stderr)),
    }
}

/// The hours since the last answer.
pub fn age(cx: &App) -> u64 {
    let time = answer(cx).map_or(0, |answer| answer.time);
    seconds().saturating_sub(time) / 3600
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
        install(this, crate::test_dir(), cx);
        by_hand(cx);
    }

    /// As in a package that can change itself, with `ready` beside it. Gives its folder.
    pub(crate) fn place(ready: Option<Release>, cx: &mut App) -> PathBuf {
        let root = crate::test_dir();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/rnote"), "old").unwrap();
        let place = Place::Tree(root.clone());
        if let Some(ready) = &ready {
            wait_beside(&place, ready, cx);
        }
        set_place(Some(place), ready, cx);
        root
    }

    fn wait_beside(place: &Place, ready: &Release, cx: &App) {
        let lock = Lock::take(&cx.global::<Updates>().data).unwrap().unwrap();
        place.begin(&lock).unwrap();
        std::fs::create_dir_all(place.next().join("bin")).unwrap();
        std::fs::write(place.next().join("bin/rnote"), "new").unwrap();
        place.finish(ready, &lock).unwrap();
    }

    pub(crate) fn got(answer: Result<Release, String>, cx: &mut TestAppContext) {
        cx.update(|cx| get_with(move |_| answer, cx));
        cx.run_until_parked();
    }

    /// As after an answer of now.
    pub(crate) fn know(latest: Option<Release>, cx: &mut App) {
        keep_answer(latest, cx);
        cx.refresh_windows();
    }

    /// A new `Saved` turns it on, and then a look asks GitHub.
    pub(crate) fn by_hand(cx: &mut App) {
        keep(cx, |kept| kept.automatic = false);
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
        for nothing in [None, Some(None)] {
            answer(nothing, cx);
            assert_eq!(cx.update(|cx| said(cx)), Said::Newer(new.clone()));
        }
        cx.update(|cx| begin(Some(new), cx));
        answer(None, cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::Failed);
    }

    #[gpui_kit::test]
    fn a_package_of_the_other_channel_does_not_use_the_answer(cx: &mut TestAppContext) {
        cx.update(|cx| begin(Some(release(Channel::Nightly, 20)), cx));
        answer(Some(Some(release(Channel::Nightly, 25))), cx);
        cx.update(|cx| {
            begin(Some(release(Channel::Stable, 22)), cx);
            assert_eq!(newer(cx), None);
            assert_eq!(said(cx), Said::NotAsked);
        });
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
            set_automatic(true, cx);
            assert_eq!(said(cx), Said::NotAsked);
        });
        cx.update(|cx| {
            let day_ago = seconds() - DAY;
            let is_due = |automatic, time: Option<u64>, cx: &mut App| {
                let answer = time.map(|time| Answer {
                    channel: Channel::Stable,
                    time,
                    latest: None,
                });
                keep(cx, |kept| {
                    (kept.automatic, kept.answer) = (automatic, answer)
                });
                due(cx)
            };
            assert!(!is_due(false, None, cx));
            assert!(is_due(true, None, cx));
            assert!(is_due(true, Some(day_ago), cx));
            assert!(!is_due(true, Some(day_ago + 60), cx));
            assert!(is_due(true, Some(seconds() + 2 * DAY), cx));
        });
    }

    #[gpui_kit::test]
    fn a_newer_package_waits_for_a_restart(cx: &mut TestAppContext) {
        let [old, new, newest] = [20, 21, 22].map(|time| release(Channel::Nightly, time));
        cx.update(|cx| begin(Some(old), cx));
        answer(Some(Some(new.clone())), cx);
        got(Ok(new.clone()), cx);
        assert_eq!(
            cx.update(|cx| said(cx)),
            Said::Newer(new.clone()),
            "no place"
        );

        cx.update(|cx| place(None, cx));
        got(Err("it broke".into()), cx);
        assert_eq!(
            cx.update(|cx| said(cx)),
            Said::NotUpdated("it broke".into())
        );
        cx.update(|cx| {
            get_with(|_| Ok(release(Channel::Nightly, 21)), cx);
            assert_eq!(said(cx), Said::Getting);
            restart(cx);
            assert_eq!(said(cx), Said::Getting, "nothing waits yet");
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| said(cx)), Said::Ready(new.clone()));
        got(Err("it does not run".into()), cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::Ready(new));

        // One that is newer still takes its place.
        answer(Some(Some(newest.clone())), cx);
        cx.update(|cx| {
            get_with(|_| Ok(release(Channel::Nightly, 22)), cx);
            assert_eq!(ready(cx), None);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| said(cx)), Said::Ready(newest));
        cx.update(|cx| set_channel(Channel::Stable, cx));
        assert_eq!(cx.update(|cx| ready(cx).cloned()), None);
    }

    #[gpui_kit::test]
    fn a_restart_can_be_stopped(cx: &mut TestAppContext) {
        let new = release(Channel::Nightly, 21);
        cx.update(|cx| {
            begin(Some(release(Channel::Nightly, 20)), cx);
            place(Some(new.clone()), cx);
            restart(cx);
            assert_eq!(countdown(cx), Some((1.0, 5)));
        });
        cx.executor().advance_clock(Duration::from_millis(1500));
        assert_eq!(cx.update(|cx| countdown(cx)), Some((0.7, 4)));
        cx.update(stop_restart);
        assert_eq!(cx.update(|cx| said(cx)), Said::Ready(new.clone()));
        // The clock of the first one does not end the second one.
        cx.update(restart);
        cx.executor().advance_clock(Duration::from_millis(4000));
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| countdown(cx)).unwrap().1, 1);
    }

    #[gpui_kit::test]
    fn an_answer_does_not_stop_a_restart(cx: &mut TestAppContext) {
        let [old, new, newest] = [20, 21, 22].map(|time| release(Channel::Nightly, time));
        for said_now in [None, Some(Some(newest))] {
            cx.update(|cx| {
                begin(Some(old.clone()), cx);
                place(Some(new.clone()), cx);
                check_with(move |_| said_now, cx);
                restart(cx);
            });
            cx.run_until_parked();
            assert_eq!(cx.update(|cx| said(cx)), Said::Restarting);
            assert!(cx.update(|cx| ready(cx).is_some()));
            cx.update(stop_restart);
        }
    }

    #[gpui_kit::test]
    fn a_package_that_cannot_change_is_not_got_again(cx: &mut TestAppContext) {
        let new = release(Channel::Nightly, 21);
        let start = |cx: &mut App| {
            begin(Some(release(Channel::Nightly, 20)), cx);
            place(None, cx)
        };
        cx.update(|cx| {
            let root = start(cx);
            let place = Place::Tree(root.clone());
            wait_beside(&place, &new, cx);
            // A file has the name of a folder that the new version needs.
            std::fs::write(root.join("share"), "mine").unwrap();
            std::fs::create_dir(place.next().join("share")).unwrap();
            std::fs::write(place.next().join("share/icon"), "new").unwrap();
            set_place(Some(place), Some(new.clone()), cx);
            know(Some(new.clone()), cx);
            keep(cx, |kept| kept.automatic = true);
            before_quit(cx);
            assert_eq!(
                std::fs::read_to_string(root.join("bin/rnote")).unwrap(),
                "old"
            );
            // The next start still knows it.
            start(cx);
            keep(cx, |kept| kept.automatic = true);
            get_if_due(cx);
            assert!(matches!(said(cx), Said::NotUpdated(_)) && has_news(cx));
            assert!(kept(cx).failed.is_some());
        });
        // The user can still ask for it.
        got(Ok(new.clone()), cx);
        assert_eq!(cx.update(|cx| said(cx)), Said::Ready(new.clone()));
        cx.update(by_hand);
        let newest = release(Channel::Nightly, 22);
        cx.update(|cx| {
            keep(cx, |kept| {
                kept.failed = Some(Broken {
                    time: 21,
                    why: "old".into(),
                })
            });
            set_place(None, None, cx);
            know(Some(newest.clone()), cx);
            assert_eq!(said(cx), Said::Newer(newest));
        });
    }

    #[gpui_kit::test]
    fn an_older_package_is_never_ready(cx: &mut TestAppContext) {
        cx.update(|cx| {
            begin(Some(release(Channel::Nightly, 20)), cx);
            place(Some(release(Channel::Nightly, 19)), cx);
            assert_eq!(ready(cx), None);
            assert!(change(cx).is_err());
        });
    }

    #[gpui_kit::test]
    fn a_busy_lock_keeps_what_waits(cx: &mut TestAppContext) {
        let new = release(Channel::Nightly, 21);
        cx.update(|cx| {
            begin(Some(release(Channel::Nightly, 20)), cx);
            place(Some(new.clone()), cx);
            let lock = Lock::take(&cx.global::<Updates>().data).unwrap();
            assert!(change(cx).is_err());
            assert_eq!(ready(cx), Some(&new));
            drop(lock);
            assert!(change(cx).is_ok());
        });
    }

    #[gpui_kit::test]
    fn a_change_puts_the_new_files_in_place(cx: &mut TestAppContext) {
        let (this, new) = (release(Channel::Nightly, 20), release(Channel::Nightly, 21));
        let root = cx.update(|cx| {
            begin(Some(this.clone()), cx);
            place(Some(new.clone()), cx)
        });
        let rnote = root.join("bin/rnote");
        let text = || std::fs::read_to_string(&rnote).unwrap();
        cx.update(before_quit);
        assert_eq!(text(), "old", "the user updates by hand");
        assert_eq!(cx.update(change), Ok(rnote.clone()));
        assert_eq!(text(), "new");
        assert!(cx.update(change).is_err());

        // The next start removes the old files, and keeps an update that waits.
        let place = Place::Tree(root.clone());
        let data = cx.update(|cx| cx.global::<Updates>().data.clone());
        assert!(place.next().exists());
        let found = find(Some(place.clone()), &new, &data);
        assert_eq!(found, (Some(place.clone()), None));
        assert!(!place.next().exists());
        cx.update(|cx| wait_beside(&place, &new, cx));
        assert_eq!(find(Some(place), &this, &data).1, Some(new));
    }

    #[gpui_kit::test]
    fn a_quit_changes_to_the_new_version_too(cx: &mut TestAppContext) {
        let root = cx.update(|cx| {
            begin(Some(release(Channel::Nightly, 20)), cx);
            keep(cx, |kept| kept.automatic = true);
            let root = place(Some(release(Channel::Nightly, 21)), cx);
            before_quit(cx);
            root
        });
        assert_eq!(
            std::fs::read_to_string(root.join("bin/rnote")).unwrap(),
            "new"
        );
    }
}
