//! `--shot <one|split|start> <vault>`: opens the vault in a window that never takes the
//! keyboard and sets a layout for a screenshot. `one` opens the first note of
//! `RNOTE_SHOT_NOTES` (a comma list of vault paths) with its folders open, `split` puts
//! the second note in a pane to the right, `start` leaves one pane with no note.
//! `RNOTE_SHOT_SIDEBAR=open` also opens the sidebar over the page, as on a narrow window.
//! When the notes are drawn it prints `ready`, then it stays open until `LIMIT` passes or
//! a SIGTERM comes. Either way it stops its private engine before it exits.

use std::io::Write;
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{App, Entity, Global};
use rnote_client::proto::Op;

use crate::vault::{EngineHandle, NoteBody, Vault};
use crate::workspace::layout::Axis;

/// The longest a shot window stays open.
const LIMIT: Duration = Duration::from_secs(15);
/// How long the notes and their backlinks get to draw before `ready`.
const SETTLE: Duration = Duration::from_millis(1200);
const POLL: Duration = Duration::from_millis(50);

/// The layout of a shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    One,
    Split,
    Start,
}

impl Layout {
    pub fn parse(s: &str) -> Option<Layout> {
        match s {
            "one" => Some(Layout::One),
            "split" => Some(Layout::Split),
            "start" => Some(Layout::Start),
            _ => None,
        }
    }
}

struct Shot {
    layout: Layout,
    notes: Vec<String>,
    started: bool,
}

impl Global for Shot {}

/// The window size of a shot from `RNOTE_SHOT_SIZE`, such as `1280x820`.
pub fn size_from(s: Option<&str>) -> Option<(f32, f32)> {
    let (w, h) = s?.trim().split_once('x')?;
    let (w, h) = (w.parse::<f32>().ok()?, h.parse::<f32>().ok()?);
    (w >= 1.0 && h >= 1.0).then_some((w, h))
}

/// Set by SIGTERM; the shot's timer task sees it and stops.
static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: libc::c_int) {
    TERM.store(true, Ordering::SeqCst);
}

/// Starts the 15 s limit and the SIGTERM watch; the layout waits for the vault (`start`).
pub fn arm(layout: Layout, cx: &mut App) {
    // SAFETY: the handler only stores to an atomic, which is signal safe.
    unsafe {
        libc::signal(libc::SIGTERM, on_term as *const () as libc::sighandler_t);
    }
    let notes = std::env::var("RNOTE_SHOT_NOTES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    cx.set_global(Shot {
        layout,
        notes,
        started: false,
    });
    let start = Instant::now();
    cx.spawn(async move |cx| {
        while start.elapsed() < LIMIT && !TERM.load(Ordering::SeqCst) {
            cx.background_executor().timer(POLL).await;
        }
        cx.update(stop);
    })
    .detach();
}

/// Stops the shot's private engine and exits.
fn stop(cx: &mut App) {
    let stop = cx
        .global::<EngineHandle>()
        .0
        .call::<serde_json::Value>(None, Op::Shutdown);
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(2));
        exit(0);
    });
    cx.spawn(async move |_| {
        let _ = stop.await;
        exit(0);
    })
    .detach();
}

/// Sets the shot's layout once the vault's tree is in, then prints `ready` when its
/// notes are drawn. Does nothing outside a shot run or after the first call.
pub fn start(vault: Entity<Vault>, cx: &mut App) {
    let Some(shot) = cx.try_global::<Shot>() else {
        return;
    };
    if shot.started {
        return;
    }
    let (layout, notes) = (shot.layout, shot.notes.clone());
    cx.global_mut::<Shot>().started = true;
    cx.spawn(async move |cx| {
        let exec = cx.background_executor().clone();
        let wait = || exec.timer(POLL);
        while cx.update(|cx| vault.read(cx).files.is_empty()) {
            wait().await;
        }
        let shown: Vec<String> = match layout {
            Layout::One => notes.into_iter().take(1).collect(),
            Layout::Split => notes.into_iter().take(2).collect(),
            Layout::Start => Vec::new(),
        };
        cx.update(|cx| {
            vault.update(cx, |v, cx| {
                // The vault opens its first note on a first start; a shot shows only its own.
                for _ in 0..64 {
                    if v.state.layout.current().is_none() {
                        break;
                    }
                    v.close_tab(cx);
                }
                for (i, note) in shown.iter().enumerate() {
                    let mut dir = note.as_str();
                    while let Some((parent, _)) = dir.rsplit_once('/') {
                        v.set_folder_open(parent, true, cx);
                        dir = parent;
                    }
                    if i > 0 {
                        v.split(Axis::Row, cx);
                    }
                    v.open_note(note, cx);
                }
                // A split keeps the focus in the left pane, as a user who reads there.
                if shown.len() > 1 {
                    v.move_focus(crate::workspace::layout::Dir::Left, cx);
                }
            });
        });
        while cx.update(|cx| {
            let v = vault.read(cx);
            shown
                .iter()
                .any(|n| !matches!(v.notes.get(n), Some(NoteBody::Text(..))))
        }) {
            wait().await;
        }
        if std::env::var("RNOTE_SHOT_SIDEBAR").is_ok_and(|v| v == "open") {
            cx.update(|cx| {
                for w in cx.windows() {
                    w.update(cx, |_, window, cx| {
                        window.dispatch_action(Box::new(crate::actions::ToggleSidebar), cx)
                    })
                    .ok();
                }
            });
        }
        exec.timer(SETTLE).await;
        println!("ready");
        let _ = std::io::stdout().flush();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_and_sizes_parse() {
        assert_eq!(Layout::parse("one"), Some(Layout::One));
        assert_eq!(Layout::parse("split"), Some(Layout::Split));
        assert_eq!(Layout::parse("start"), Some(Layout::Start));
        assert_eq!(Layout::parse("two"), None);
        assert_eq!(size_from(Some("1280x820")), Some((1280.0, 820.0)));
        assert_eq!(size_from(Some(" 800x820 ")), Some((800.0, 820.0)));
        assert_eq!(size_from(Some("800")), None);
        assert_eq!(size_from(Some("0x820")), None);
        assert_eq!(size_from(None), None);
    }
}
