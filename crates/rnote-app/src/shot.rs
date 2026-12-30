//! `--shot <one|end|tasks|menu|split|split3|moved|pages|start> <vault>`: opens the vault in a
//! window that never takes the keyboard and sets a layout for a screenshot. `one` opens
//! the first note of `RNOTE_SHOT_NOTES` (a comma list of vault paths) with its folders
//! open, `end` scrolls it to its last lines, `tasks` to its `## Plan` heading and `menu`
//! opens its tab's right-click menu. `split` splits and opens the second note in the new
//! pane, `split3` does that again for the third, `moved` moves the second note's tab to a
//! new window, and `start` leaves one pane with no note.
//! `RNOTE_SHOT_SIDEBAR=open` also opens the sidebar over the page, as on a narrow window.
//! `RNOTE_SHOT_POINTER=x,y` holds the pointer there, and `x,y,click` clicks there first.
//! A `;` is between two points.
//! The window is past the corner of the screen, where `screencapture -o -l <window number>`
//! still gets all of it. `RNOTE_SHOW_WINDOW=1` shows the window of any scripted run.
//! When the notes are drawn it prints `ready`, then it stays open until `LIMIT` passes or
//! a SIGTERM comes. Either way it stops its private engine before it exits, unless
//! `RNOTE_SHOT_KEEP_ENGINE=1` keeps it for the next shot.

use std::io::Write;
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::engine::stop_and_exit;
use gpui_kit::{
    App, Entity, Global, Modifiers, MouseButton, MouseMoveEvent, PlatformInput, point, px,
};

use crate::sidebar::tree;
use crate::style::first_tab_point;
use crate::vault::{EngineHandle, NoteBody, Vault};
use crate::workspace::layout::{Axis, Dir};
use crate::workspace::{Workspace, click};

/// The longest a shot window stays open.
const LIMIT: Duration = Duration::from_secs(15);
/// How long the notes and their backlinks get to draw before `ready`.
const SETTLE: Duration = Duration::from_millis(1200);
/// The lines that `end` leaves in view above the backlinks.
const END_LINES: usize = 14;
/// The heading that `tasks` puts near the top, and the lines it keeps above it.
const TASKS_AT: &str = "## Plan";
const TASKS_ABOVE: usize = 3;
/// The link that `peek` shows the card of, and where the pointer rests.
const PEEK_LINK: &str = "DFTracer";
const PEEK_AT: (f32, f32) = (640.0, 200.0);
const POLL: Duration = Duration::from_millis(50);

/// The layout of a shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    One,
    End,
    Tasks,
    Menu,
    /// A kept tab and a preview tab beside it, as after a single click in the sidebar.
    Preview,
    Split,
    Split3,
    /// Two notes saved side by side, as a restore on a narrower window shows them.
    Narrow,
    /// The card of a linked note, as after a Cmd+hover on the link.
    Peek,
    Moved,
    /// The note with its pages next to it.
    Pages,
    Start,
}

impl Layout {
    pub fn parse(s: &str) -> Option<Layout> {
        match s {
            "one" => Some(Layout::One),
            "end" => Some(Layout::End),
            "tasks" => Some(Layout::Tasks),
            "menu" => Some(Layout::Menu),
            "preview" => Some(Layout::Preview),
            "moved" => Some(Layout::Moved),
            "split" => Some(Layout::Split),
            "split3" => Some(Layout::Split3),
            "narrow" => Some(Layout::Narrow),
            "peek" => Some(Layout::Peek),
            "pages" => Some(Layout::Pages),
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
    if std::env::var("RNOTE_SHOT_KEEP_ENGINE").is_ok_and(|v| v == "1") {
        exit(0);
    }
    let engine = cx.global::<EngineHandle>().0.clone();
    stop_and_exit(&engine, 0, cx);
}

/// Sets the shot's layout once the vault's tree is in, then prints `ready` when its
/// notes are drawn. Does nothing outside a shot run or after the first call.
pub fn start(vault: Entity<Vault>, workspace: Entity<Workspace>, cx: &mut App) {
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
        // The split rule needs the pane area, which the first frame sets.
        while cx.update(|cx| vault.read(cx).files.is_empty() || workspace.read(cx).area().is_none())
        {
            wait().await;
        }
        let shown: Vec<String> = match layout {
            Layout::One
            | Layout::End
            | Layout::Tasks
            | Layout::Menu
            | Layout::Peek
            | Layout::Pages => notes.into_iter().take(1).collect(),
            Layout::Split | Layout::Moved | Layout::Preview | Layout::Narrow => {
                notes.into_iter().take(2).collect()
            }
            Layout::Split3 => notes.into_iter().take(3).collect(),
            Layout::Start => Vec::new(),
        };
        cx.update(|cx| {
            workspace.update(cx, |w, cx| {
                // The vault opens its first note on a first start; a shot shows only its own.
                for _ in 0..64 {
                    if w.current().is_none() {
                        break;
                    }
                    w.close_tab(cx);
                }
                for (i, note) in shown.iter().enumerate() {
                    if let Some((dir, _)) = note.rsplit_once('/') {
                        vault.update(cx, |v, cx| v.open_folders(tree::folders_to(dir), cx));
                    }
                    if i > 0 && layout == Layout::Preview {
                        w.preview_note(note, cx);
                        continue;
                    }
                    if layout == Layout::Narrow {
                        continue;
                    }
                    if i > 0 {
                        w.split(Axis::Row, cx);
                    }
                    w.open_note(note, cx);
                }
                if layout == Layout::Narrow {
                    let mut saved = crate::workspace::layout::Layout::default();
                    for (i, note) in shown.iter().enumerate() {
                        if i > 0 {
                            saved.split(Axis::Row);
                        }
                        saved.open(note);
                    }
                    w.restore(saved, cx);
                }
                // A split keeps the focus in the left pane, as a user who reads there.
                if layout == Layout::Split {
                    w.move_focus(Dir::Left, cx);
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
        match layout {
            Layout::Peek => cx.update(|cx| {
                let at = point(px(PEEK_AT.0), px(PEEK_AT.1));
                workspace.update(cx, |w, cx| w.hover_link(Some((PEEK_LINK.into(), at)), cx));
            }),
            Layout::Pages => {
                cx.update(|cx| workspace.update(cx, |w, cx| w.open_current_pages(cx)));
            }
            Layout::End => {
                cx.update(|cx| workspace.update(cx, |w, cx| w.scroll_near_end(END_LINES, cx)));
            }
            Layout::Tasks => cx.update(|cx| {
                let note = shown.first().and_then(|n| vault.read(cx).notes.get(n));
                let line = match note {
                    Some(NoteBody::Text(text, _)) => text.lines().position(|l| l == TASKS_AT),
                    _ => None,
                };
                let top = line.unwrap_or(0).saturating_sub(TASKS_ABOVE);
                workspace.update(cx, |w, cx| w.scroll_to_top(top, cx));
            }),
            Layout::Menu => cx.update(|cx| {
                for w in cx.windows() {
                    w.update(cx, |_, window, cx| {
                        let inside = crate::frame::inside(window);
                        let (x, y) = first_tab_point(
                            crate::style::sidebar_docked(inside.size.width.as_f32()),
                            crate::frame::room(window, cx).left,
                        );
                        let at = inside.origin + point(px(x), px(y));
                        click(window, at, MouseButton::Right, Modifiers::default(), cx)
                    })
                    .ok();
                }
            }),
            Layout::Moved if shown.len() == 2 => {
                cx.update(|cx| {
                    if let Some(w) = cx.windows().first().copied() {
                        let ws = workspace.clone();
                        w.update(cx, |_, window, cx| {
                            crate::shell::move_tab_to_window(ws, None, window, cx)
                        })
                        .ok();
                    }
                });
                while cx.update(|cx| cx.windows().len() < 2) {
                    wait().await;
                }
            }
            _ => {}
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
        let points = std::env::var("RNOTE_SHOT_POINTER").unwrap_or_default();
        for (x, y, clicks) in points.split(';').filter_map(pointer_from) {
            let at = point(px(x), px(y));
            cx.update(|cx| {
                for w in cx.windows() {
                    w.update(cx, |_, window, cx| {
                        let moved = MouseMoveEvent {
                            position: at,
                            ..MouseMoveEvent::default()
                        };
                        window.dispatch_event(PlatformInput::MouseMove(moved), cx);
                        if clicks {
                            click(window, at, MouseButton::Left, Modifiers::default(), cx);
                        }
                    })
                    .ok();
                }
            });
            exec.timer(SETTLE).await;
        }
        println!("ready");
        let _ = std::io::stdout().flush();
    })
    .detach();
}

/// The point of `x,y`, and whether `click` follows it.
fn pointer_from(text: &str) -> Option<(f32, f32, bool)> {
    let mut parts = text.split(',').map(str::trim);
    let (x, y) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    Some((x, y, parts.next() == Some("click")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_and_sizes_parse() {
        assert_eq!(Layout::parse("one"), Some(Layout::One));
        assert_eq!(Layout::parse("end"), Some(Layout::End));
        assert_eq!(Layout::parse("split3"), Some(Layout::Split3));
        assert_eq!(Layout::parse("split"), Some(Layout::Split));
        assert_eq!(Layout::parse("tasks"), Some(Layout::Tasks));
        assert_eq!(Layout::parse("menu"), Some(Layout::Menu));
        assert_eq!(Layout::parse("preview"), Some(Layout::Preview));
        assert_eq!(Layout::parse("moved"), Some(Layout::Moved));
        assert_eq!(Layout::parse("start"), Some(Layout::Start));
        assert_eq!(Layout::parse("narrow"), Some(Layout::Narrow));
        assert_eq!(Layout::parse("pages"), Some(Layout::Pages));
        assert_eq!(Layout::parse("peek"), Some(Layout::Peek));
        assert_eq!(Layout::parse("two"), None);
        assert_eq!(size_from(Some("1280x820")), Some((1280.0, 820.0)));
        assert_eq!(size_from(Some(" 800x820 ")), Some((800.0, 820.0)));
        assert_eq!(size_from(Some("800")), None);
        assert_eq!(size_from(Some("0x820")), None);
        assert_eq!(size_from(None), None);
        assert_eq!(pointer_from("10, 20"), Some((10.0, 20.0, false)));
        assert_eq!(pointer_from("10,20,click"), Some((10.0, 20.0, true)));
        assert_eq!(pointer_from("10"), None);
    }
}
