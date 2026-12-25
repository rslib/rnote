//! The window's root view: the sidebar and the panes of one vault, and the
//! window-wide actions.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AsyncApp, Bounds, Context, DisplayId, Entity, EntityId,
    FocusHandle, Focusable, FontWeight, Global, ModifiersChangedEvent, MouseButton,
    NavigationDirection, PathPromptOptions, Pixels, Point, Size, Subscription, Task,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowControlArea, WindowKind,
    WindowOptions, div, point, px, size,
};

use crate::actions::{
    self, AllowVaultCode, ApplyHeldEdit, CloseTab, CopyPaperPdf, FocusDown, FocusEditor, FocusLeft,
    FocusRight, FocusRightPanel, FocusSidebar, FocusUp, GoBack, GoForward, ImportBoard,
    InsertTemplate, MoveTabToWindow, NewBoard, NewNote, OpenDailyNote, OpenExtPane, OpenFinder,
    OpenGraph, OpenHistory, OpenRecent, OpenSearch, OpenTasks, OpenVault, OpenVaultConfig,
    RefreshPaperNotes, ReloadExtensions, RevokeVaultCode, RunExtCommand, SelectTab, SplitDown,
    SplitRight, ToggleBottomPanel, ToggleRightPanel, ToggleSettings, ToggleSidebar,
    ToggleSourceMode, ToggleVaultRail, TrustVaultNetwork, UntrustVaultNetwork,
};
use crate::finder::{Command, Finder, FinderEvent};
use crate::fonts::tabular;
use crate::graph_view::GRAPH_PATH;
use crate::panel::{PANEL_W, RightPanel, RightPanelEvent};
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::sidebar::Sidebar;
use crate::smoke;
use crate::state::{Saved, SavedWindow};
use crate::style::{
    BANNER_H, HEADER_H, MEDIUM, SIDEBAR_W, TAB_PAD, TRAFFIC_LIGHTS, UNDERLINE, first_tab_point,
    sidebar_docked,
};
use crate::theme::{self, Color, Look, Skin, fill, tint, window_font};
use crate::vault::{self, EngineHandle, Vault};
use crate::workspace::layout::{Axis, Dir, Layout, PANE_MIN_W};
use crate::workspace::{Draft, EdKey, Walk, Workspace, WorkspaceEvent, sidebar_beside};
use rnote_client::script::{PaneSpec, PanelSide, StatusAlign};

const DRAWER_H: f32 = 220.0;
const STATUS_H: f32 = 24.0;
const VAULT_RAIL_W: f32 = 36.0;
const TRAFFIC_TOP: f32 = HEADER_H;
const RAIL_BTN: f32 = 26.0;
const RAIL_PAD_B: f32 = 8.0;
const RAIL_GAP: f32 = 6.0;
const RAIL_BAR_W: f32 = 2.0;
const RAIL_BAR_INSET: f32 = 5.0;

struct Open {
    vault: Entity<Vault>,
    sidebar: Entity<Sidebar>,
    workspace: Entity<Workspace>,
    right_panel: Entity<RightPanel>,
    _subs: Vec<Subscription>,
}

pub struct Shell {
    open: Option<Open>,
    /// The Cmd+K box while it is open, and where the keyboard was before it.
    finder: Option<(Entity<Finder>, Subscription, Option<FocusHandle>)>,
    /// The settings while they show in place of the notes, and where the keyboard was.
    settings: Option<(Entity<SettingsView>, Subscription, Option<FocusHandle>)>,
    /// Settings that closed, until their last write is done.
    leaving: Vec<(Entity<SettingsView>, Subscription)>,
    /// Workspaces of vaults this window left, until their last edits are saved.
    closing: Vec<Entity<Workspace>>,
    /// The drafts the last close warned about, and a close is on its way.
    close: Attempt,
    focus: FocusHandle,
    marked: bool,
    /// The right panel shows beside the panes: closed until Cmd+Option+\ or Cmd+Option+3.
    right_panel_open: bool,
    /// The drawer of the bottom panels shows under the panes.
    bottom_panel_open: bool,
    /// The bottom panel picked in the drawer; with none, the first.
    bottom_tab: Option<String>,
    /// The sidebar shows over the page on a narrow window.
    overlay: bool,
    /// User override for the multi-vault rail; `None` auto-shows with 2+ vaults.
    vault_rail_override: Option<bool>,
    /// The note open when the overlay opened: picking another one closes it.
    overlay_note: Option<String>,
    /// The window's place on its display, kept for the next start.
    bounds: Bounds<Pixels>,
    /// The uuid of the window's display.
    display: Option<String>,
    _appearance: Subscription,
    _moved: Subscription,
    _moved_screen: Subscription,
    _active: Subscription,
}

/// How long a quit, a window close or a tab move waits for unsaved edits to reach the disk.
const SAVE_WAIT: Duration = Duration::from_secs(5);
const SAVE_POLL: Duration = Duration::from_millis(50);

/// What a tab move shows when the tab's edits cannot save first.
pub const MOVE_UNSAVED: &str = "Move the tab after its edits are saved.";

/// How far right and down a moved tab's window opens from the window it left, in px.
const MOVED_OFFSET: f32 = 32.0;

/// Set in a scripted run (`--smoke`, `--bench`, `--shot`): no window takes the keyboard.
pub struct Scripted;

impl Global for Scripted {}

/// The options of every window: `bounds` on `display` (else the main display), the
/// title bar under the window buttons, and the keyboard unless the run is scripted.
fn window_options(
    bounds: Bounds<Pixels>,
    display: Option<DisplayId>,
    scripted: bool,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display,
        titlebar: Some(TitlebarOptions {
            title: Some("rnote".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(TRAFFIC_LIGHTS.0), px(TRAFFIC_LIGHTS.1))),
        }),
        window_min_size: Some(size(px(MIN_W), px(MIN_H))),
        // A scripted run must not take the keyboard from whatever the user types in.
        focus: !scripted,
        // gpui stops drawing a covered window, and an unfocused one sits under
        // the user's windows; a pop-up floats above them without the keyboard.
        kind: if scripted {
            WindowKind::PopUp
        } else {
            WindowKind::Normal
        },
        ..Default::default()
    }
}

/// Opens a window at `bounds` on `display` with a shell on the vault at `vault`, and
/// `note` as its one tab. It takes the keyboard, except in a scripted run.
pub fn open_shell(
    bounds: Bounds<Pixels>,
    display: Option<DisplayId>,
    vault: Option<String>,
    note: Option<String>,
    cx: &mut App,
) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<Shell>)>> {
    let scripted = cx.has_global::<Scripted>();
    let options = window_options(bounds, display, scripted);
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| Shell::new(vault, note, window, cx))
    });
    if !scripted {
        cx.activate(true);
    }
    opening
}

/// Moves tab `tab` of `source`, or with none its focused pane's open tab, to a new
/// window on the same vault. The tab's edits save first; when they cannot, nothing
/// moves and the vault says so. The new window opens before the tab leaves, so the
/// app always has a window. A tab moves once at a time; a tab that closes or takes
/// another path on the way stays where it is, with no notice.
pub fn move_tab_to_window(
    source: Entity<Workspace>,
    tab: Option<EdKey>,
    window: &Window,
    cx: &mut App,
) {
    let display = window.display(cx);
    let bounds = moved_bounds(window.bounds(), display.as_ref().map(|d| d.bounds()));
    move_tab_into(source, tab, bounds, display.map(|d| d.id()), cx);
}

/// Moves tab `key` of `source` to a new window of `size` with its tab strip under
/// `at`, where a drag of the tab let go. `at` counts from the source window's
/// `display`, as gpui places windows; the new window opens on that display, moved in
/// to stay on it.
pub fn drop_tab_to_window(
    source: Entity<Workspace>,
    key: EdKey,
    at: Point<Pixels>,
    size: Size<Pixels>,
    display: Option<(DisplayId, Bounds<Pixels>)>,
    cx: &mut App,
) {
    let bounds = dropped_bounds(size, at, display.map(|d| d.1));
    move_tab_into(source, Some(key), bounds, display.map(|d| d.0), cx);
}

/// `move_tab_to_window` with the new window at `bounds` on `display`.
fn move_tab_into(
    source: Entity<Workspace>,
    tab: Option<EdKey>,
    bounds: Bounds<Pixels>,
    display: Option<DisplayId>,
    cx: &mut App,
) {
    let Some(key) = source.update(cx, |w, _| w.begin_move(tab)) else {
        return;
    };
    source.update(cx, |w, cx| w.flush_tab(&key, cx));
    let weak = source.downgrade();
    cx.spawn(async move |cx| {
        move_tab(cx, &weak, &key, bounds, display).await;
        if let Some(source) = weak.upgrade() {
            cx.update(|cx| source.update(cx, |w, _| w.end_move(&key)));
        }
    })
    .detach();
}

/// The steps of `move_tab_to_window` after the first flush.
async fn move_tab(
    cx: &mut AsyncApp,
    source: &WeakEntity<Workspace>,
    key: &EdKey,
    bounds: Bounds<Pixels>,
    display: Option<DisplayId>,
) {
    let Some(saved) = settle_tab(cx, source, key).await else {
        return;
    };
    let Some(vault) = cx.update(|cx| Some(source.upgrade()?.read(cx).vault().clone())) else {
        return;
    };
    let notice = |msg: String, cx: &mut AsyncApp| {
        source.update(cx, |w, cx| w.set_notice(msg, cx)).ok();
    };
    if !saved {
        notice(MOVE_UNSAVED.into(), cx);
        return;
    }
    let opening = cx.update(|cx| {
        if let Some(text) = source
            .upgrade()
            .and_then(|w| w.read(cx).saved_text(key, cx))
        {
            vault.update(cx, |v, _| v.took_save(&key.1, text));
        }
        let folder = vault.read(cx).path.clone();
        open_shell(bounds, display, Some(folder), Some(key.1.clone()), cx)
    });
    if let Err(e) = opening.await {
        notice(format!("Cannot open a new window: {e}"), cx);
        return;
    }
    source.update(cx, |w, _| w.handed_over(key)).ok();
    // Edits typed while the window opened save before the tab leaves; the new
    // window's editor takes them from the disk.
    if cx
        .update(|cx| source.update(cx, |w, cx| w.flush_tab(key, cx)))
        .is_err()
    {
        return;
    }
    match settle_tab(cx, source, key).await {
        Some(true) => {
            cx.update(|cx| source.update(cx, |w, cx| w.moved_out(key, cx)))
                .ok();
        }
        Some(false) => notice(MOVE_UNSAVED.into(), cx),
        None => {}
    }
}

/// Waits for tab `key` of `source` to save, as `settle` does. None when the window
/// or the tab is gone.
async fn settle_tab(
    cx: &mut AsyncApp,
    source: &WeakEntity<Workspace>,
    key: &EdKey,
) -> Option<bool> {
    let state = |cx: &App| source.upgrade()?.read(cx).tab_state(key, cx);
    let saved = settle(cx, |cx| state(cx).unwrap_or_default()).await;
    cx.update(|cx| state(cx)).map(|_| saved)
}

/// Where a moved tab's window opens: `MOVED_OFFSET` down and right of the window
/// `at`, or on top of it when the offset leaves `display`.
fn moved_bounds(at: Bounds<Pixels>, display: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let moved = Bounds::new(
        at.origin + point(px(MOVED_OFFSET), px(MOVED_OFFSET)),
        at.size,
    );
    let fits = display.is_none_or(|d| {
        d.contains(&moved.origin) && moved.right() <= d.right() && moved.bottom() <= d.bottom()
    });
    if fits { moved } else { at }
}

/// The window of a dropped tab: `size`, with the pointer `at` over its one tab,
/// moved in to stay on `display`.
fn dropped_bounds(
    size: Size<Pixels>,
    at: Point<Pixels>,
    display: Option<Bounds<Pixels>>,
) -> Bounds<Pixels> {
    let (x, y) = first_tab_point(size.width.as_f32());
    let mut origin = at - point(px(x), px(y));
    if let Some(d) = display {
        origin.x = origin.x.min(d.right() - size.width).max(d.left());
        origin.y = origin.y.min(d.bottom() - size.height).max(d.top());
    }
    Bounds::new(origin, size)
}

/// The search query that lists the notes with `tag`.
fn tag_query(tag: &str) -> String {
    if tag.chars().any(char::is_whitespace) {
        format!("tag:\"{tag}\"")
    } else {
        format!("tag:{tag}")
    }
}

/// Every window's shell, so a quit can save all of them.
#[derive(Default)]
struct Shells(Vec<WeakEntity<Shell>>);

impl Global for Shells {}

/// One window the start opens: on `vault`, at `bounds`, with `restore`'s panes and
/// sidebar in place of the vault's own.
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub vault: Option<String>,
    pub bounds: Bounds<Pixels>,
    /// The display's id, or None for the main display.
    pub display: Option<u64>,
    pub restore: Option<(Layout, bool)>,
}

/// A display a start can open a window on.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub uuid: Option<String>,
    pub id: u64,
    pub bounds: Bounds<Pixels>,
}

/// The uuid of the display `window` is on.
fn display_uuid(window: &Window, cx: &App) -> Option<String> {
    Some(window.display(cx)?.uuid().ok()?.to_string())
}

/// The displays of this machine, the main one first.
pub fn screens(cx: &App) -> Vec<Screen> {
    let main = cx.primary_display().map(|d| d.id());
    let mut all: Vec<Screen> = cx
        .displays()
        .into_iter()
        .map(|d| Screen {
            uuid: d.uuid().ok().map(|u| u.to_string()),
            id: d.id().into(),
            bounds: d.bounds(),
        })
        .collect();
    all.sort_by_key(|s| Some(DisplayId::new(s.id)) != main);
    all
}

/// How often the running app saves its windows, so a crash loses little.
const SESSION_EVERY: Duration = Duration::from_secs(10);

/// Saves the session every `SESSION_EVERY` while the app runs. A save writes only
/// when a window changed. A scripted run never starts it, so it keeps the user's.
fn keep_session(cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(SESSION_EVERY).await;
            cx.update(|cx| save_session(None, cx));
        }
    })
}

/// The smallest window, as `window_options` sets it.
const MIN_W: f32 = 640.0;
const MIN_H: f32 = 400.0;

/// The windows a start opens. A vault folder named on the command line opens alone.
/// Else the saved windows whose folders still exist open. A saved window opens on its
/// own display of `screens` when that is there, else on the first one, and moves to
/// fit on it; with nothing to restore, the newest vault opens at `fresh`.
pub fn plan_start(
    asked: Option<String>,
    saved: &Saved,
    screens: &[Screen],
    fresh: Bounds<Pixels>,
) -> Vec<Opening> {
    if let Some(p) = asked {
        return vec![Opening {
            vault: Some(vault::folder_key(&p)),
            bounds: fresh,
            display: None,
            restore: None,
        }];
    }
    let main = screens.first().map_or(fresh, |s| s.bounds);
    let back: Vec<Opening> = saved
        .app
        .windows
        .iter()
        .filter_map(|w| {
            let own = screens
                .iter()
                .find(|s| s.uuid.is_some() && s.uuid == w.display);
            Some(Opening {
                vault: Some(vault::real_path(&w.vault)?),
                bounds: fit(w.bounds, own.map_or(main, |s| s.bounds)),
                display: own.map(|s| s.id),
                restore: Some((w.layout.clone(), w.sidebar_hidden)),
            })
        })
        .collect();
    if back.is_empty() {
        vec![Opening {
            vault: saved.app.recent.iter().find_map(|p| vault::real_path(p)),
            bounds: fresh,
            display: None,
            restore: None,
        }]
    } else {
        back
    }
}

/// Opens the windows of `plan` one at a time, so the first window on a vault is its
/// main one, and shows each saved window's panes. A window that cannot open is named
/// in the notice line of the first one that did. Then the session saves now and then.
pub fn open_planned(plan: Vec<Opening>, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        let (mut first, mut failed) = (None, 0);
        let restored = plan.iter().filter(|o| o.restore.is_some()).count();
        for o in plan {
            let display = o.display.map(DisplayId::new);
            let opening = cx.update(|cx| open_shell(o.bounds, display, o.vault, None, cx));
            match opening.await {
                Ok((_, shell)) => {
                    if let Some((layout, hidden)) = o.restore {
                        cx.update(|cx| shell.update(cx, |s, cx| s.restore(layout, hidden, cx)));
                    }
                    first.get_or_insert(shell);
                }
                Err(e) => {
                    eprintln!("rnote: cannot open a window: {e}");
                    failed += 1;
                }
            }
        }
        if let Some(shell) = first {
            cx.update(|cx| tell_failed(&shell, failed, cx));
        }
        if cx.update(|cx| smoke::restoring(cx)) {
            cx.update(|cx| {
                print_windows(cx);
                if failed > 0 {
                    smoke::fail(cx, &format!("{failed} windows did not open"));
                } else if restored == 0 {
                    smoke::fail(cx, "no saved window to open");
                } else {
                    smoke::mark(cx, "windows");
                }
            });
            return;
        }
        // Saving before every window is open would drop the ones still to come.
        if !cx.update(|cx| cx.has_global::<Scripted>()) {
            cx.update(|cx| keep_session(cx).detach());
        }
    })
}

/// Prints each display and where each window is, for `--smoke-restore`.
fn print_windows(cx: &mut App) {
    for s in screens(cx) {
        let (w, h) = (s.bounds.size.width.as_f32(), s.bounds.size.height.as_f32());
        println!("screen {} {w:.0}x{h:.0}", s.uuid.unwrap_or_default());
    }
    for handle in cx.windows() {
        let Ok((uuid, b)) = handle.update(cx, |_, window, cx| {
            (display_uuid(window, cx), window.bounds())
        }) else {
            continue;
        };
        let [x, y, w, h] =
            [b.origin.x, b.origin.y, b.size.width, b.size.height].map(|v| v.as_f32());
        println!(
            "window {} {x:.0} {y:.0} {w:.0} {h:.0}",
            uuid.unwrap_or_default()
        );
    }
}

/// Names in `shell`'s notice line the `failed` windows of the last session that did
/// not open.
fn tell_failed(shell: &Entity<Shell>, failed: usize, cx: &mut App) {
    let Some(ws) = shell.read(cx).workspace().cloned() else {
        return;
    };
    let msg = match failed {
        0 => return,
        1 => "A window of the last session did not open.".to_string(),
        n => format!("{n} windows of the last session did not open."),
    };
    ws.update(cx, |w, cx| w.set_notice(msg, cx));
}

/// Saved bounds `[x, y, w, h]` moved and cut to lie on `display`.
fn fit(b: [f32; 4], display: Bounds<Pixels>) -> Bounds<Pixels> {
    let (dw, dh) = (display.size.width.as_f32(), display.size.height.as_f32());
    let w = b[2].clamp(MIN_W.min(dw), dw);
    let h = b[3].clamp(MIN_H.min(dh), dh);
    let x = b[0].clamp(0.0, dw - w);
    let y = b[1].clamp(0.0, dh - h);
    Bounds::new(display.origin + point(px(x), px(y)), size(px(w), px(h)))
}

/// Window `closing` goes: the session keeps the other vault windows, or this one when
/// it is the last, so the next start opens it again.
fn save_closing(closing: &Entity<Shell>, cx: &mut App) {
    let closing = closing.entity_id();
    let others = cx
        .global::<Shells>()
        .0
        .iter()
        .filter_map(WeakEntity::upgrade)
        .any(|s| s.entity_id() != closing && s.read(cx).workspace().is_some());
    save_session(others.then_some(closing), cx);
}

/// Loads the scripts of all open vaults again, after a change of the config of all vaults.
pub fn reload_scripts(cx: &mut App) {
    let mut seen = HashSet::new();
    for shell in cx.default_global::<Shells>().0.clone() {
        let open = shell.upgrade().and_then(|s| {
            let workspace = s.read(cx).workspace()?.clone();
            Some((workspace.read(cx).vault().entity_id(), workspace))
        });
        if let Some((vault, workspace)) = open
            && seen.insert(vault)
        {
            workspace.update(cx, |w, cx| w.reload_extensions(cx));
        }
    }
}

/// Saves the open windows but `skip` as the session the next start opens. With no
/// vault window left, or in a scripted run, the saved session stays as it was.
pub fn save_session(skip: Option<EntityId>, cx: &mut App) {
    if cx.has_global::<Scripted>() {
        return;
    }
    let shells: Vec<Entity<Shell>> = cx
        .global::<Shells>()
        .0
        .iter()
        .filter_map(WeakEntity::upgrade)
        .filter(|s| Some(s.entity_id()) != skip)
        .collect();
    let windows = shells
        .iter()
        .filter_map(|s| {
            let s = s.read(cx);
            let w = s.workspace()?.read(cx);
            let b = s.bounds;
            Some(SavedWindow {
                vault: w.vault().read(cx).path.clone(),
                bounds: [b.origin.x, b.origin.y, b.size.width, b.size.height].map(|v| v.as_f32()),
                layout: w.session_layout(),
                sidebar_hidden: w.sidebar_hidden(),
                display: s.display.clone(),
            })
        })
        .collect::<Vec<_>>();
    if windows.is_empty() {
        return;
    }
    let saved = cx.global_mut::<Saved>();
    if saved.app.windows != windows {
        saved.app.windows = windows;
        saved.save_app();
    }
}

/// A quit or a window close: the drafts its last warning named, and whether one is
/// waiting for saves now. A press while one waits does nothing, so a press is always
/// judged by the warning the user saw before it.
#[derive(Default)]
struct Attempt {
    warned: Option<Vec<DraftId>>,
    busy: bool,
}

type DraftId = (EntityId, u64);

#[derive(Default)]
struct QuitAttempt(Attempt);

impl Global for QuitAttempt {}

/// True when every draft left is one the warning named, with the same text.
fn warned_of(left: &[Draft], warned: Option<&Vec<DraftId>>) -> bool {
    warned.is_some_and(|w| left.iter().all(|d| w.contains(&d.id)))
}

/// Cmd+Q: saves every unsaved edit first, then quits. Edits that cannot save (a conflict,
/// no engine) stop the quit with a notice that names their notes; a second Cmd+Q saves
/// what it can and quits when only those notes are left.
pub fn quit(cx: &mut App) {
    let attempt = &mut cx.default_global::<QuitAttempt>().0;
    if attempt.busy {
        return;
    }
    attempt.busy = true;
    let warned = attempt.warned.clone();
    let shells: Vec<WeakEntity<Shell>> = cx.default_global::<Shells>().0.clone();
    for s in &shells {
        s.update(cx, |s, cx| {
            s.with_workspace(cx, Workspace::lock_windows);
            s.flush(cx)
        })
        .ok();
    }
    cx.spawn(async move |cx| {
        cx.update(|cx| {
            for handle in cx.windows() {
                let save = |_, window: &mut Window, cx: &mut App| {
                    if let Some(shell) = window.root::<Shell>().flatten() {
                        shell.update(cx, |s, cx| s.save_settings(window, cx));
                    }
                };
                handle.update(cx, save).ok();
            }
        });
        let saved = settle(cx, |cx| edits_in(&shells, cx)).await;
        let refused = cx.update(|cx| {
            let refused = shells.iter().filter_map(|s| s.upgrade());
            let refused = refused.into_iter().any(|s| s.read(cx).was_refused(cx));
            if refused {
                cx.default_global::<QuitAttempt>().0.busy = false;
            }
            refused
        });
        if refused {
            return;
        }
        let left = cx.update(|cx| drafts_in(&shells, cx));
        if saved || warned_of(&left, warned.as_ref()) {
            cx.update(|cx| {
                save_session(None, cx);
                if smoke::armed(cx) {
                    smoke::mark(cx, "quit");
                } else {
                    cx.quit();
                }
            });
            return;
        }
        cx.update(|cx| {
            let attempt = &mut cx.default_global::<QuitAttempt>().0;
            attempt.warned = Some(left.iter().map(|d| d.id).collect());
            attempt.busy = false;
            for s in &shells {
                s.update(cx, |s, cx| {
                    s.warn_unsaved("Press Cmd+Q again to quit without them.", cx)
                })
                .ok();
            }
        });
    })
    .detach();
}

/// The drafts of `shells`.
fn drafts_in(shells: &[WeakEntity<Shell>], cx: &App) -> Vec<Draft> {
    shells
        .iter()
        .filter_map(|s| s.upgrade())
        .flat_map(|s| s.read(cx).drafts(cx))
        .collect()
}

/// Whether `shells` have edits not on disk, and whether some can still reach it
/// without the user.
fn edits_in(shells: &[WeakEntity<Shell>], cx: &App) -> (bool, bool) {
    let live: Vec<Entity<Shell>> = shells.iter().filter_map(|s| s.upgrade()).collect();
    (
        live.iter().any(|s| s.read(cx).has_drafts(cx)),
        live.iter().any(|s| s.read(cx).saving(cx)),
    )
}

/// Waits until `edits` gives no edit off the disk, up to `SAVE_WAIT`. `edits` gives
/// whether some edit is not on disk and whether some can still reach it. True when
/// every edit is saved; false when some wait on a conflict or did not save in time.
async fn settle(cx: &mut AsyncApp, edits: impl Fn(&App) -> (bool, bool)) -> bool {
    let start = Instant::now();
    loop {
        let (drafts, saving) = cx.update(|cx| edits(cx));
        if !drafts {
            return true;
        }
        if !saving || start.elapsed() >= SAVE_WAIT {
            return false;
        }
        cx.background_executor().timer(SAVE_POLL).await;
    }
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    pub fn new(
        vault: Option<String>,
        note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Shell {
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            theme::window_appearance_changed(window.appearance(), cx);
        });
        theme::window_appearance_changed(window.appearance(), cx);
        let moved = cx.observe_window_bounds(window, |this, window, cx| {
            this.bounds = window.bounds();
            this.display = display_uuid(window, cx);
        });
        // macOS tells of a new display apart from the move, in either order.
        let moved_screen = cx.observe_window_display(window, |this, window, cx| {
            this.display = display_uuid(window, cx);
        });
        // A Cmd that goes up in another app never reaches this window.
        let active = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let vault = this.vault_root(cx);
                theme::bring_to_front(cx, vault);
                this.with_workspace(cx, Workspace::secret_focus);
                let enabled = this
                    .open
                    .as_ref()
                    .is_some_and(|o| o.vault.read(cx).config.lock_after_ms.is_some());
                actions::set_menus(&cx.global::<Saved>().app.clone(), enabled, cx);
            }
            if !window.is_window_active()
                && let Some(ws) = this.workspace().cloned()
            {
                ws.update(cx, |w, cx| w.drop_peek(cx));
            }
        });
        let me = cx.entity().downgrade();
        let shells = &mut cx.default_global::<Shells>().0;
        shells.retain(|s| s.upgrade().is_some());
        shells.push(me.clone());
        window.on_window_should_close(cx, move |window, cx| {
            let Some(shell) = me.upgrade() else {
                return true;
            };
            if shell.read(cx).close.busy {
                return false;
            }
            shell.update(cx, |s, cx| s.save_settings(window, cx));
            if shell.read(cx).was_refused(cx) {
                return false;
            }
            shell.update(cx, |s, cx| s.with_workspace(cx, Workspace::lock_window));
            if !shell.read(cx).has_drafts(cx) {
                save_closing(&shell, cx);
                return true;
            }
            let warned = shell.update(cx, |s, cx| {
                s.close.busy = true;
                s.flush(cx);
                s.close.warned.clone()
            });
            let win = window.window_handle();
            let me = me.clone();
            cx.spawn(async move |cx| {
                let saved = settle(cx, |cx| edits_in(std::slice::from_ref(&me), cx)).await;
                let left = cx.update(|cx| drafts_in(std::slice::from_ref(&me), cx));
                let refused = me.update(cx, |s, cx| {
                    let refused = s.was_refused(cx);
                    s.close.busy &= !refused;
                    refused
                });
                if refused.unwrap_or(false) {
                    return;
                }
                if saved || warned_of(&left, warned.as_ref()) {
                    cx.update(|cx| {
                        if let Some(s) = me.upgrade() {
                            save_closing(&s, cx);
                        }
                    });
                    win.update(cx, |_, window, _| window.remove_window()).ok();
                } else {
                    me.update(cx, |s, cx| {
                        s.close = Attempt {
                            warned: Some(left.iter().map(|d| d.id).collect()),
                            busy: false,
                        };
                        s.warn_unsaved("Close the window again to close without them.", cx);
                    })
                    .ok();
                }
            })
            .detach();
            false
        });
        let mut shell = Shell {
            open: None,
            finder: None,
            settings: None,
            leaving: Vec::new(),
            closing: Vec::new(),
            close: Attempt::default(),
            focus: cx.focus_handle(),
            marked: false,
            right_panel_open: false,
            bottom_panel_open: false,
            bottom_tab: None,
            overlay: false,
            vault_rail_override: None,
            overlay_note: None,
            bounds: window.bounds(),
            display: display_uuid(window, cx),
            _appearance: appearance,
            _moved: moved,
            _moved_screen: moved_screen,
            _active: active,
        };
        if let Some(path) = vault {
            shell.open_vault(path, note, window, cx);
        } else {
            window.set_window_title("rnote");
            if window.is_window_active() {
                theme::bring_to_front(cx, None);
            }
        }
        window.focus(&shell.focus, cx);
        shell
    }

    /// Shows a saved window's panes and sidebar. A window with no tab then opens
    /// the vault's first note.
    pub fn restore(&mut self, layout: Layout, sidebar_hidden: bool, cx: &mut Context<Self>) {
        if let Some(w) = self.workspace().cloned() {
            w.update(cx, |w, cx| {
                w.restore(layout, cx);
                w.set_sidebar_hidden(sidebar_hidden, cx);
                w.open_first(cx);
            });
        }
    }

    /// The panes of the vault this window shows.
    pub fn workspace(&self) -> Option<&Entity<Workspace>> {
        self.open.as_ref().map(|o| &o.workspace)
    }

    #[cfg(test)]
    pub fn settings(&self) -> Option<&Entity<SettingsView>> {
        self.settings.as_ref().map(|s| &s.0)
    }

    /// The workspaces with edits of this window: the open one and the ones it left.
    fn workspaces(&self) -> impl Iterator<Item = &Entity<Workspace>> {
        self.open.iter().map(|o| &o.workspace).chain(&self.closing)
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        let all: Vec<Entity<Workspace>> = self.workspaces().cloned().collect();
        for w in all {
            w.update(cx, |w, cx| w.flush_all(cx));
        }
    }

    fn has_drafts(&self, cx: &App) -> bool {
        self.saves_settings(cx) || self.workspaces().any(|w| w.read(cx).has_drafts(cx))
    }

    fn panes(&self) -> impl Iterator<Item = &Entity<SettingsView>> {
        self.settings
            .iter()
            .map(|s| &s.0)
            .chain(self.leaving.iter().map(|s| &s.0))
    }

    fn saves_settings(&self, cx: &App) -> bool {
        self.panes().any(|pane| pane.read(cx).is_saving())
    }

    /// Starts to write what is typed in the settings, before the window goes.
    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leaving.retain(|(pane, _)| pane.read(cx).is_saving());
        if let Some((view, ..)) = &self.settings {
            view.update(cx, |view, cx| view.commit_all(window, cx));
        }
    }

    /// A setting was refused after `save_settings`, and the window says why.
    fn was_refused(&self, cx: &App) -> bool {
        self.panes().any(|pane| pane.read(cx).has_failed())
    }

    /// True while some edit can still reach the disk without the user.
    fn saving(&self, cx: &App) -> bool {
        self.saves_settings(cx) || self.workspaces().any(|w| w.read(cx).saving(cx))
    }

    fn drafts(&self, cx: &App) -> Vec<Draft> {
        let notes = self.workspaces().flat_map(|w| w.read(cx).drafts(cx));
        let settings = self.panes().filter_map(|pane| {
            let left = pane.read(cx).edits_left() as u64;
            (left > 0).then(|| Draft {
                id: (pane.entity_id(), left),
                name: "the settings".into(),
            })
        });
        notes.chain(settings).collect()
    }

    /// Names what has unsaved edits in this window's notice line.
    pub(crate) fn warn_unsaved(&mut self, then: &str, cx: &mut Context<Self>) {
        let mut names: Vec<String> = self.drafts(cx).into_iter().map(|d| d.name).collect();
        names.sort();
        names.dedup();
        if names.is_empty() {
            return;
        }
        let msg = format!("Edits in {} are not saved. {then}", names.join(", "));
        self.tell(msg, cx);
    }

    /// Shows a problem over what the window shows.
    fn tell(&mut self, msg: String, cx: &mut Context<Self>) {
        if let Some((view, ..)) = &self.settings {
            view.update(cx, |view, cx| {
                view.say(msg.clone(), true, cx);
                view.mark_seen();
            });
        }
        self.with_workspace(cx, |w, cx| w.set_notice(msg, cx));
    }

    /// Shows the vault at `path` in this window: the vault another window shows on
    /// that folder, else a new one. A new window shows `note` as its one tab, else
    /// the vault's first note when another window is the main one.
    pub fn open_vault(
        &mut self,
        path: String,
        note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(window, cx);
        let mut hidden = false;
        if let Some(old) = self.open.take() {
            hidden = old.workspace.read(cx).sidebar_hidden();
            old.workspace.update(cx, |w, cx| {
                w.flush_all(cx);
                w.leave(cx);
            });
            if old.workspace.read(cx).has_drafts(cx) {
                self.closing.push(old.workspace);
            }
        }
        let left = self.closing.iter().position(|w| {
            vault::folder_key(&w.read(cx).vault().read(cx).path) == vault::folder_key(&path)
        });
        let workspace = match left {
            Some(i) => {
                let w = self.closing.remove(i);
                w.update(cx, |w, cx| w.join(cx));
                w
            }
            None => {
                let vault = vault::open(path, cx);
                let w = cx.new(|cx| Workspace::new(vault, cx));
                // The vault's first tree came before this window; the main one keeps its layout.
                w.update(cx, |w, cx| match note {
                    Some(note) => w.open_note(&note, cx),
                    None if !w.is_main(cx) => w.open_first(cx),
                    None => {}
                });
                w
            }
        };
        workspace.update(cx, |w, cx| w.set_sidebar_hidden(hidden, cx));
        let vault = workspace.read(cx).vault().clone();
        vault.update(cx, |v, cx| v.touch_recent(cx));
        let sidebar = cx.new(|cx| Sidebar::new(vault.clone(), workspace.clone(), cx));
        let mut enabled = vault.read(cx).config.lock_after_ms.is_some();
        let title = cx.observe_in(&vault, window, move |_, v, window, cx| {
            let now = v.read(cx).config.lock_after_ms.is_some();
            if now != enabled && window.is_window_active() {
                actions::set_menus(&cx.global::<Saved>().app.clone(), now, cx);
            }
            enabled = now;
            window.set_window_title(&v.read(cx).title());
        });
        let note = cx.observe_in(&workspace, window, |this, w, _, cx| {
            let now = w.read(cx).current().map(str::to_string);
            if this.overlay && now != this.overlay_note {
                this.overlay = false;
                cx.notify();
            }
        });
        let reveal = cx.subscribe_in(&workspace, window, Self::on_workspace_event);
        let right_panel = cx.new(|cx| RightPanel::new(vault.clone(), workspace.clone(), cx));
        let panel_events = cx.subscribe_in(&right_panel, window, Self::on_panel_event);
        window.set_window_title(&vault.read(cx).title());
        let app = cx.global::<Saved>().app.clone();
        actions::set_menus(&app, enabled, cx);
        crate::shot::start(vault.clone(), workspace.clone(), cx);
        self.open = Some(Open {
            vault,
            sidebar,
            workspace,
            right_panel,
            _subs: vec![title, note, reveal, panel_events],
        });
        if window.is_window_active() || theme::no_front(cx) {
            let vault = self.vault_root(cx);
            theme::bring_to_front(cx, vault);
        }
        self.sync_panel_state(window, cx);
        cx.notify();
    }

    fn vault_root(&self, cx: &App) -> Option<PathBuf> {
        let open = self.open.as_ref()?;
        Some(PathBuf::from(&open.vault.read(cx).path))
    }

    fn rail_vaults(&self, cx: &App) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        let mut vaults = Vec::new();
        if let Some(saved) = cx.try_global::<Saved>() {
            for p in &saved.app.recent {
                if seen.insert(vault::folder_key(p)) {
                    vaults.push(PathBuf::from(p));
                }
            }
        }
        if let Some(o) = &self.open {
            let active = o.vault.read(cx).path.clone();
            if seen.insert(vault::folder_key(&active)) {
                vaults.push(PathBuf::from(active));
            }
        }
        vaults
    }

    fn vault_rail_visible(&self, cx: &App) -> bool {
        self.vault_rail_override
            .unwrap_or_else(|| self.rail_vaults(cx).len() >= 2)
    }

    fn vault_rail_width(&self, cx: &App) -> f32 {
        if self.vault_rail_visible(cx) {
            VAULT_RAIL_W
        } else {
            0.0
        }
    }

    fn vault_rail(&self, p: Skin, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.vault_rail_visible(cx) {
            return None;
        }
        let active_key = self
            .open
            .as_ref()
            .map(|o| vault::folder_key(&o.vault.read(cx).path));
        let items = self
            .rail_vaults(cx)
            .into_iter()
            .enumerate()
            .map(|(i, path)| {
                let raw = path.to_string_lossy().into_owned();
                let is_active = active_key.as_deref() == Some(vault::folder_key(&raw).as_str());
                let label = vault_monogram(&path);
                let tip = raw.clone();
                let btn = div()
                    .id(("vault-rail-item", i))
                    .debug_selector(move || format!("vault-rail-item-{i}"))
                    .w(px(RAIL_BTN))
                    .h(px(RAIL_BTN))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(p.sizes.radius))
                    .text_size(px(p.sizes.small()))
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .when(is_active, |d| {
                        d.bg(fill(p.page))
                            .border_1()
                            .border_color(fill(p.line))
                            .text_color(fill(p.text))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!is_active, |d| {
                        d.text_color(fill(p.muted))
                            .hover(move |s| s.bg(fill(p.page)).text_color(fill(p.text)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_vault(raw.clone(), None, window, cx);
                            }))
                    })
                    .child(label);
                h_flex()
                    .relative()
                    .w_full()
                    .justify_center()
                    .when(is_active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(RAIL_BAR_INSET))
                                .bottom(px(RAIL_BAR_INSET))
                                .w(px(RAIL_BAR_W))
                                .bg(fill(p.text)),
                        )
                    })
                    .child(btn)
            });
        let add = div()
            .id("vault-rail-add")
            .debug_selector(|| "vault-rail-add".into())
            .w(px(RAIL_BTN))
            .h(px(RAIL_BTN))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(p.sizes.radius))
            .cursor_pointer()
            .text_color(fill(p.muted))
            .hover(move |s| s.bg(fill(p.page)).text_color(fill(p.text)))
            .tooltip(|window, cx| Tooltip::new("Open vault").build(window, cx))
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(OpenVault), cx);
            })
            .child("+");
        Some(
            v_flex()
                .debug_selector(|| "vault-rail".into())
                .w(px(VAULT_RAIL_W))
                .h_full()
                .flex_none()
                .bg(fill(p.popup))
                .border_r_1()
                .border_color(fill(p.line))
                .pt(px(TRAFFIC_TOP))
                .pb(px(RAIL_PAD_B))
                .items_center()
                .gap(px(RAIL_GAP))
                .child(
                    v_flex()
                        .id("vault-rail-list")
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .items_center()
                        .gap(px(RAIL_GAP))
                        .children(items),
                )
                .child(add)
                .into_any_element(),
        )
    }

    fn sync_panel_state(&self, window: &Window, cx: &mut Context<Self>) {
        if let Some(o) = &self.open {
            let avail_w = window.viewport_size().width.as_f32() - self.vault_rail_width(cx);
            let docked = sidebar_beside(avail_w, o.workspace.read(cx).sidebar_hidden());
            let sidebar_open = docked || self.overlay;
            let right_panel_open = self.right_panel_open;
            o.workspace.update(cx, |w, _| {
                w.set_panel_state(sidebar_open, right_panel_open);
            });
        }
    }

    /// True when the user hid the sidebar of this window on a wide window.
    fn sidebar_hidden(&self, cx: &App) -> bool {
        self.open
            .as_ref()
            .is_some_and(|o| o.workspace.read(cx).sidebar_hidden())
    }

    /// Cmd+Shift+S or the sidebar button: hides or shows the sidebar beside the page on a
    /// wide window, opens or closes it over the page on a narrow one.
    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let avail_w = window.viewport_size().width.as_f32() - self.vault_rail_width(cx);
        if sidebar_docked(avail_w) {
            let hide = !self.sidebar_hidden(cx);
            self.with_workspace(cx, |w, cx| w.set_sidebar_hidden(hide, cx));
            if hide {
                self.restore_focus(window, cx);
            }
            self.sync_panel_state(window, cx);
            cx.notify();
            return;
        }
        self.overlay = !self.overlay;
        self.with_workspace(cx, |w, cx| w.drop_peek(cx));
        self.overlay_note = self
            .open
            .as_ref()
            .and_then(|o| o.workspace.read(cx).current().map(str::to_string));
        if !self.overlay {
            self.restore_focus(window, cx);
        }
        self.sync_panel_state(window, cx);
        cx.notify();
    }

    /// Gives the keyboard back to the note, or to the shell when no note is open, so a
    /// hidden panel never leaves the window without a focus for its shortcuts.
    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return;
        }
        let focused = match &self.open {
            Some(o) => o
                .workspace
                .update(cx, |w, cx| w.focus_active_editor(window, cx)),
            None => false,
        };
        if !focused {
            window.focus(&self.focus, cx);
        }
    }

    /// Shows the sidebar if it is hidden: beside the page on a wide window, over it on a
    /// narrow one.
    fn show_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.sidebar_hidden(cx);
        let avail_w = window.viewport_size().width.as_f32() - self.vault_rail_width(cx);
        if !sidebar_beside(avail_w, hidden) && !self.overlay {
            self.toggle_sidebar(window, cx);
        }
    }

    /// Shows the sidebar beside the page when the user hid it; on a narrow window it opens
    /// over the page.
    fn reveal_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_hidden(cx) {
            self.with_workspace(cx, |w, cx| w.set_sidebar_hidden(false, cx));
        }
        self.show_sidebar(window, cx);
    }

    fn on_panel_event(
        &mut self,
        _: &Entity<RightPanel>,
        ev: &RightPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(o) = &self.open else {
            return;
        };
        let (sidebar, workspace) = (o.sidebar.clone(), o.workspace.clone());
        match ev {
            RightPanelEvent::SearchTag(tag) => {
                self.reveal_sidebar(window, cx);
                sidebar.update(cx, |s, cx| s.open_search(Some(&tag_query(tag)), window, cx));
            }
            RightPanelEvent::JumpToLine(line) => workspace.update(cx, |w, cx| {
                w.jump_active_line(*line, cx);
                w.focus_active_editor(window, cx);
            }),
            RightPanelEvent::OpenLink(target) => {
                workspace.update(cx, |w, cx| w.open_link_target(target, false, cx))
            }
        }
    }

    /// Cmd+Shift+F: the Search tab with the keyboard in its field.
    fn on_open_search(&mut self, _: &OpenSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        self.reveal_sidebar(window, cx);
        if let Some(o) = &self.open {
            o.sidebar
                .update(cx, |s, cx| s.open_search(None, window, cx));
        }
    }

    fn on_focus_sidebar(&mut self, _: &FocusSidebar, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        self.reveal_sidebar(window, cx);
        if let Some(o) = &self.open {
            o.sidebar.update(cx, |s, cx| s.focus_sidebar(window, cx));
        }
    }

    fn on_focus_editor(&mut self, _: &FocusEditor, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        self.restore_focus(window, cx);
    }

    fn on_focus_right_panel(
        &mut self,
        _: &FocusRightPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_notes(window, cx);
        let Some(o) = &self.open else {
            return;
        };
        self.right_panel_open = true;
        self.sync_panel_state(window, cx);
        window.focus(&o.right_panel.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn on_workspace_event(
        &mut self,
        _: &Entity<Workspace>,
        ev: &WorkspaceEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            WorkspaceEvent::Scripts { .. } | WorkspaceEvent::Theme => {}
            WorkspaceEvent::RevealFolder(folder) => {
                self.show_sidebar(window, cx);
                if let Some(o) = &self.open {
                    o.sidebar.update(cx, |s, cx| s.reveal(folder, window, cx));
                }
            }
            WorkspaceEvent::SetSidebar(open) => {
                let avail_w = window.viewport_size().width.as_f32() - self.vault_rail_width(cx);
                let currently_open = if sidebar_docked(avail_w) {
                    !self.sidebar_hidden(cx)
                } else {
                    self.overlay
                };
                let target = open.unwrap_or(!currently_open);
                if target != currently_open {
                    self.toggle_sidebar(window, cx);
                } else {
                    self.sync_panel_state(window, cx);
                }
            }
            WorkspaceEvent::SetBottomPanel(open) => {
                let target = open.unwrap_or(!self.bottom_panel_open);
                self.set_bottom_panel(target, window, cx);
            }
            WorkspaceEvent::SetRightPanel(open) => {
                let target = open.unwrap_or(!self.right_panel_open);
                if self.right_panel_open != target {
                    self.right_panel_open = target;
                    if !self.right_panel_open {
                        self.restore_focus(window, cx);
                    }
                    self.sync_panel_state(window, cx);
                    cx.notify();
                } else {
                    self.sync_panel_state(window, cx);
                }
            }
        }
    }

    fn set_bottom_panel(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom_panel_open != open {
            self.bottom_panel_open = open;
            if !open {
                self.restore_focus(window, cx);
            }
            cx.notify();
        }
    }

    /// The drawer under the panes, when it is open and has a panel.
    fn bottom_drawer(&self, p: Skin, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = self.open.as_ref().filter(|_| self.bottom_panel_open)?;
        let panels = o.workspace.read(cx).ext_panels(PanelSide::Bottom);
        let shown = panels
            .iter()
            .position(|(s, _)| Some(&s.id) == self.bottom_tab.as_ref())
            .unwrap_or(0);
        let view = panels.get(shown)?.1.clone();
        let tabs = panels.iter().enumerate().map(|(i, (spec, _))| {
            let id = spec.id.clone();
            div()
                .id(("drawer-tab", i))
                .h_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(if i == shown {
                    fill(p.text)
                } else {
                    fill(p.muted)
                })
                .when(i == shown, |d| {
                    d.font_weight(MEDIUM)
                        .border_b(px(UNDERLINE))
                        .border_color(fill(p.text))
                })
                .child(spec.title.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bottom_tab = Some(id.clone());
                    cx.notify();
                }))
        });
        let close = div()
            .id("drawer-close")
            .debug_selector(|| "drawer-close".into())
            .cursor_pointer()
            .text_color(fill(p.muted))
            .hover(move |s| s.text_color(fill(p.text)))
            .on_click(cx.listener(|this, _, window, cx| this.set_bottom_panel(false, window, cx)))
            .child("\u{d7}");
        Some(
            v_flex()
                .debug_selector(|| "bottom-drawer".into())
                .w_full()
                .h(px(DRAWER_H))
                .flex_none()
                .bg(fill(p.page))
                .border_t_1()
                .border_color(fill(p.line))
                .child(
                    h_flex()
                        .h(px(BANNER_H))
                        .flex_none()
                        .px(px(TAB_PAD))
                        .gap(px(TAB_PAD))
                        .items_stretch()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(TAB_PAD))
                                .items_stretch()
                                .children(tabs),
                        )
                        .child(h_flex().flex_none().items_center().child(close)),
                )
                .child(
                    div()
                        .id("drawer-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .px(px(TAB_PAD))
                        .py(px(8.0))
                        .child(view),
                )
                .into_any_element(),
        )
    }

    /// The bar of the `status` items; none when there are none.
    fn status_bar(&self, p: Skin, cx: &App) -> Option<AnyElement> {
        let items = self.workspace()?.read(cx).ext_statuses();
        if items.is_empty() {
            return None;
        }
        let side = |align: StatusAlign| {
            h_flex().gap(px(TAB_PAD)).items_center().children(
                items
                    .iter()
                    .filter(move |(s, _)| s.align == align)
                    .map(|i| i.1.clone()),
            )
        };
        Some(
            h_flex()
                .debug_selector(|| "status-bar".into())
                .w_full()
                .h(px(STATUS_H))
                .flex_none()
                .overflow_hidden()
                .px(px(TAB_PAD))
                .justify_between()
                .border_t_1()
                .border_color(fill(p.line))
                .bg(fill(p.page))
                .text_size(px(p.sizes.small()))
                .child(side(StatusAlign::Left))
                .child(side(StatusAlign::Right))
                .into_any_element(),
        )
    }

    fn with_workspace(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Workspace, &mut Context<Workspace>),
    ) {
        if let Some(o) = &self.open {
            o.workspace.update(cx, f);
        }
    }

    /// Cmd+K's Move tab to new window: moves the focused pane's open tab.
    fn on_move_tab(&mut self, _: &MoveTabToWindow, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        if let Some(w) = self.workspace().cloned() {
            move_tab_to_window(w, None, window, cx);
        }
    }

    /// Cmd+K: the finder over this window's vault.
    fn open_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = &self.open else {
            return;
        };
        if let Some((f, _, _)) = &self.finder {
            window.focus(&f.focus_handle(cx), cx);
            return;
        }
        let v = o.vault.read(cx);
        let paths = std::sync::Arc::new(v.files.without_folder(&v.config.attachments_dir));
        let call = self.engine_call(cx);
        let ws = o.workspace.read(cx);
        let mut commands = commands(ws.current().is_some(), ws.ext_commands());
        if self.settings.is_some() {
            commands.retain(|c| !c.action.partial_eq(&ToggleSettings));
        }
        if v.config.lock_after_ms.is_some() {
            commands.push(Command {
                name: "Change main password".into(),
                key_hint: "".into(),
                action: Box::new(actions::ChangeMainPassword),
            });
            commands.insert(
                1,
                Command {
                    name: "New secret note".into(),
                    key_hint: "".into(),
                    action: Box::new(actions::NewSecretNote),
                },
            );
        }
        if v.config.lock_after_ms.is_some()
            && ws
                .current()
                .is_some_and(|p| crate::workspace::is_note_path(p) || ws.is_unlocked(p))
        {
            commands.push(Command {
                name: "Make secret".into(),
                key_hint: "".into(),
                action: Box::new(actions::MakeSecret),
            });
            commands.push(Command {
                name: if ws.current().is_some_and(rnote_core::is_sealed_path) {
                    "Change note password"
                } else {
                    "Encrypt note"
                }
                .into(),
                key_hint: "".into(),
                action: Box::new(actions::NotePassword),
            });
        }
        if v.can_lock(cx) {
            commands.push(Command {
                name: "Lock secret notes".into(),
                key_hint: "".into(),
                action: Box::new(actions::LockSecretNotes),
            });
        }
        commands.extend(surface_commands(
            ws.ext_pane_specs(),
            !ws.ext_panels(PanelSide::Bottom).is_empty(),
        ));
        let finder = cx.new(|cx| Finder::new(paths, commands, call, window, cx));
        self.show_finder(finder, window, cx);
    }

    /// Insert Template: the finder over the template files, then the pick goes into
    /// the focused note.
    fn on_insert_template(
        &mut self,
        _: &InsertTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_notes(window, cx);
        let Some(o) = &self.open else {
            return;
        };
        let Some(files) = o.workspace.update(cx, |w, cx| w.template_choices(cx)) else {
            return;
        };
        let paths: std::sync::Arc<crate::paths::Paths> =
            std::sync::Arc::new(files.iter().collect());
        let call = self.engine_call(cx);
        let finder = cx.new(|cx| Finder::templates(paths, call, window, cx));
        self.show_finder(finder, window, cx);
    }

    fn engine_call(&self, cx: &App) -> crate::finder::EngineCall {
        let name = self
            .open
            .as_ref()
            .and_then(|o| o.vault.read(cx).name.clone());
        let engine = cx.global::<EngineHandle>().0.clone();
        std::rc::Rc::new(move |op| Box::pin(engine.call::<serde_json::Value>(name.as_deref(), op)))
    }

    fn show_finder(&mut self, finder: Entity<Finder>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(&finder, window, Self::on_finder_event);
        let before = window.focused(cx);
        window.focus(&finder.focus_handle(cx), cx);
        self.finder = Some((finder, sub, before));
        cx.notify();
    }

    fn close_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, _, before)) = self.finder.take() {
            let to = before.unwrap_or_else(|| self.focus.clone());
            window.focus(&to, cx);
            cx.notify();
        }
    }

    /// Shows the settings in place of the notes, or the notes again.
    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_finder(window, cx);
        if self.settings.is_some() {
            return self.leave_settings(window, cx);
        }
        self.with_workspace(cx, |w, cx| w.drop_peek(cx));
        let before = window.focused(cx);
        let open = self.open.as_ref();
        let open = open.map(|o| (o.vault.clone(), o.workspace.clone()));
        let view = cx.new(|cx| SettingsView::new(open, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev, window, cx| match ev {
            SettingsEvent::Close => this.leave_settings(window, cx),
            SettingsEvent::Review => this.close_settings(window, cx),
            SettingsEvent::ChangePassword => {
                this.close_settings(window, cx);
                this.with_workspace(cx, Workspace::change_main);
            }
            SettingsEvent::Refused(why) => {
                // With no vault only the settings can say it.
                if this.open.is_none() && this.settings.is_none() {
                    this.toggle_settings(window, cx);
                }
                this.tell(why.clone(), cx);
            }
        });
        window.focus(&view.focus_handle(cx), cx);
        self.settings = Some((view, sub, before));
        cx.notify();
    }

    /// Closes the settings, unless they refuse a typed text.
    fn leave_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_settings(window, cx);
        match &self.settings {
            Some((view, ..)) if view.read(cx).has_failed() => {
                view.update(cx, |view, _| view.mark_seen());
            }
            _ => self.close_settings(window, cx),
        }
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, events, before)) = self.settings.take() else {
            return;
        };
        view.update(cx, |view, cx| view.leave(window, cx));
        self.leaving.push((view, events));
        match before {
            Some(before) => window.focus(&before, cx),
            None => self.restore_focus(window, cx),
        }
        cx.notify();
    }

    /// Closes what is over the notes, for an action that works on them.
    fn show_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_finder(window, cx);
        self.close_settings(window, cx);
    }

    fn on_finder_event(
        &mut self,
        finder: &Entity<Finder>,
        ev: &FinderEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FinderEvent::Open {
                path,
                line,
                page,
                split,
            } => {
                self.show_notes(window, cx);
                let (path, line, page, split) = (path.clone(), *line, *page, *split);
                self.with_workspace(cx, |w, cx| w.open_hit(&path, line, page, split, cx));
            }
            FinderEvent::InsertLink { path } => {
                self.show_notes(window, cx);
                if let Some(o) = &self.open {
                    o.workspace
                        .update(cx, |w, cx| w.insert_link(path, window, cx));
                }
            }
            FinderEvent::Run(ix) => {
                let action = finder.read(cx).command(*ix).map(|c| c.action.boxed_clone());
                self.close_finder(window, cx);
                if let Some(a) = action {
                    window.dispatch_action(a, cx);
                }
            }
            FinderEvent::PickTemplate { path } => {
                self.show_notes(window, cx);
                if let Some(o) = &self.open {
                    o.workspace
                        .update(cx, |w, cx| w.insert_template(path, window, cx));
                }
            }
            FinderEvent::Dismiss => self.close_finder(window, cx),
            FinderEvent::FocusLost => {
                if self.finder.take().is_some() {
                    cx.notify();
                }
            }
        }
    }

    fn on_open_vault(&mut self, _: &OpenVault, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(p) = paths.first()
            {
                let path = p.to_string_lossy().into_owned();
                this.update_in(cx, |this, window, cx| {
                    this.open_vault(path, None, window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    fn on_import_board(&mut self, _: &ImportBoard, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        if self.open.is_none() {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(file) = paths.into_iter().next()
            {
                this.update(cx, |this, cx| {
                    this.with_workspace(cx, |w, cx| w.import_board(file, cx))
                })
                .ok();
            }
        })
        .detach();
    }

    fn on_open_recent(&mut self, a: &OpenRecent, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        if let Some(p) = cx.global::<Saved>().app.recent.get(a.0).cloned() {
            self.open_vault(p, None, window, cx);
        }
    }
}

/// The commands Cmd+K lists, with the keys `actions::bind_keys` gives them. Move tab
/// to new window shows only when the focused pane has a tab.
pub(crate) fn commands(has_tab: bool, ext: &[String]) -> Vec<Command> {
    let c = |name: &'static str, key: &'static str, action: Box<dyn gpui_kit::Action>| Command {
        name: name.into(),
        key_hint: key.into(),
        action,
    };
    let mut list = vec![
        c("New note", "Cmd+N", Box::new(NewNote)),
        c("New Board", "", Box::new(NewBoard)),
        c("Import Canvas or Excalidraw", "", Box::new(ImportBoard)),
        c("Split right", "Cmd+\\", Box::new(SplitRight)),
        c("Split down", "Cmd+Shift+\\", Box::new(SplitDown)),
        c("Close tab", "Cmd+W", Box::new(CloseTab)),
        c("Back", "Cmd+[", Box::new(GoBack)),
        c("Forward", "Cmd+]", Box::new(GoForward)),
    ];
    if has_tab {
        list.push(c("Move tab to new window", "", Box::new(MoveTabToWindow)));
    }
    list.push(c(
        "Toggle Source Mode",
        "Cmd+Shift+E",
        Box::new(ToggleSourceMode),
    ));
    list.push(c(
        "Open Daily Note",
        "Cmd+Option+T",
        Box::new(OpenDailyNote),
    ));
    list.push(c("Search in Vault", "Cmd+Shift+F", Box::new(OpenSearch)));
    list.push(c("Open Graph View", "Cmd+Option+G", Box::new(OpenGraph)));
    list.push(c(
        "Toggle Right Panel",
        "Cmd+Option+\\",
        Box::new(ToggleRightPanel),
    ));
    list.push(c("Open Note History", "", Box::new(OpenHistory)));
    list.push(c(
        "Apply Agent Suggestion",
        "Cmd+Option+J",
        Box::new(ApplyHeldEdit),
    ));
    list.push(c("Insert Template", "", Box::new(InsertTemplate)));
    list.push(c("Refresh paper notes", "", Box::new(RefreshPaperNotes)));
    list.push(c(
        "Copy paper's PDF into the vault",
        "",
        Box::new(CopyPaperPdf),
    ));
    list.push(c("Open vault", "Cmd+O", Box::new(OpenVault)));
    list.push(c("Toggle Vault Rail", "", Box::new(ToggleVaultRail)));
    list.push(c("Settings", "Cmd+,", Box::new(ToggleSettings)));
    list.push(c("Open Config", "", Box::new(OpenVaultConfig)));
    list.push(c("Reload extensions", "", Box::new(ReloadExtensions)));
    list.push(c(
        "Trust vault for network (Http)",
        "",
        Box::new(TrustVaultNetwork),
    ));
    list.push(c(
        "Revoke vault network trust",
        "",
        Box::new(UntrustVaultNetwork),
    ));
    list.push(c(
        "Always allow this vault's scripts",
        "",
        Box::new(AllowVaultCode),
    ));
    list.push(c(
        "Stop trusting this vault's scripts",
        "",
        Box::new(RevokeVaultCode),
    ));
    list.extend(ext.iter().map(|name| Command {
        name: name.clone().into(),
        key_hint: "".into(),
        action: Box::new(RunExtCommand(name.clone())),
    }));
    list
}

/// The Cmd+K entries of the extension panes and of the bottom drawer.
fn surface_commands(panes: &[PaneSpec], drawer: bool) -> Vec<Command> {
    let toggle = drawer.then(|| Command {
        name: "Toggle Bottom Panel".into(),
        key_hint: "".into(),
        action: Box::new(ToggleBottomPanel),
    });
    let open = panes.iter().map(|p| Command {
        name: format!("Open pane: {}", p.title).into(),
        key_hint: "".into(),
        action: Box::new(OpenExtPane(p.id.clone())),
    });
    toggle.into_iter().chain(open).collect()
}

fn vault_monogram(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let words: Vec<&str> = name
        .split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .collect();
    let out: String = if words.len() >= 2 {
        words
            .iter()
            .take(2)
            .filter_map(|w| w.chars().next())
            .flat_map(char::to_uppercase)
            .collect()
    } else {
        words
            .first()
            .copied()
            .unwrap_or_default()
            .chars()
            .take(2)
            .flat_map(char::to_uppercase)
            .collect()
    };
    if out.is_empty() { "V".into() } else { out }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.closing.retain(|w| w.read(cx).has_drafts(cx));
        // A close or a quit that waits must still see that a pane was refused.
        let quits = cx.try_global::<QuitAttempt>().is_some_and(|q| q.0.busy);
        let waits = self.close.busy || quits;
        self.leaving.retain(|(pane, _)| {
            let pane = pane.read(cx);
            pane.is_saving() || (waits && pane.has_failed())
        });
        let look = cx.global::<Look>();
        let p = look.skin();
        let settings = self.settings.as_ref().map(|s| s.0.clone());
        let notes = settings.is_none();
        let rail = self.vault_rail(p, cx).filter(|_| notes);
        let rail_w = if rail.is_some() { VAULT_RAIL_W } else { 0.0 };
        let avail_w = window.viewport_size().width.as_f32() - rail_w;
        let docked = sidebar_beside(avail_w, self.sidebar_hidden(cx));
        if docked {
            self.overlay = false;
        }
        let room = avail_w - if docked { SIDEBAR_W } else { 0.0 };
        let panel_beside = self.right_panel_open && room - PANEL_W >= PANE_MIN_W;
        let panel_over = self.right_panel_open && !panel_beside;
        let drawer = self.bottom_drawer(p, cx).filter(|_| notes);
        let status = self.status_bar(p, cx).filter(|_| notes);
        if let Some(o) = self.open.as_ref().filter(|_| notes) {
            let below = drawer.as_ref().map_or(0.0, |_| DRAWER_H)
                + status.as_ref().map_or(0.0, |_| STATUS_H);
            o.workspace.update(cx, |w, cx| {
                w.set_left_inset(rail_w, cx);
                w.set_bottom_inset(below, cx);
            });
            let inset = if panel_beside { PANEL_W } else { 0.0 };
            let sidebar_open = docked || self.overlay;
            let right_panel_open = self.right_panel_open;
            if !right_panel_open {
                o.right_panel.update(cx, |p, _| p.forget_note());
            }
            o.workspace.update(cx, |w, cx| {
                w.set_panel_state(sidebar_open, right_panel_open);
                if w.right_inset() != inset {
                    w.set_right_inset(inset, cx);
                }
            });
        }
        if !self.marked {
            self.marked = true;
            window.on_next_frame(|_, cx| smoke::mark(cx, "window"));
        }
        let root = v_flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            // Cmd goes up to the focused editor alone; the card may be over another pane.
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, _, cx| {
                if !e.modifiers.platform
                    && let Some(ws) = this.workspace().cloned()
                {
                    ws.update(cx, |w, cx| w.drop_peek(cx));
                }
            }))
            .size_full()
            .bg(fill(p.page))
            .text_color(fill(p.text))
            .font_family(window_font(cx))
            .font_features(tabular())
            .text_size(px(p.sizes.ui_size))
            .on_action(cx.listener(Self::on_open_vault))
            .on_action(cx.listener(Self::on_open_recent))
            .on_action(cx.listener(|this, _: &NewNote, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.new_note(cx));
            }))
            .on_action(
                cx.listener(|this, _: &actions::ChangeMainPassword, window, cx| {
                    this.show_notes(window, cx);
                    this.with_workspace(cx, Workspace::change_main);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::MakeSecret, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.make_secret(window, cx));
            }))
            .on_action(cx.listener(|this, _: &actions::NotePassword, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, Workspace::note_password);
            }))
            .on_action(cx.listener(|this, _: &actions::NewSecretNote, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, Workspace::new_secret);
            }))
            .when(
                self.open
                    .as_ref()
                    .is_some_and(|o| o.vault.read(cx).can_lock(cx)),
                |root| {
                    root.on_action(
                        cx.listener(|this, _: &actions::LockSecretNotes, window, cx| {
                            this.show_notes(window, cx);
                            this.with_workspace(cx, Workspace::lock_windows);
                        }),
                    )
                },
            )
            .on_action(cx.listener(|this, _: &NewBoard, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.new_board(cx));
            }))
            .on_action(cx.listener(Self::on_import_board))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if this.settings.is_some() {
                    this.close_finder(window, cx);
                    return this.leave_settings(window, cx);
                }
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.close_tab(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                this.show_notes(window, cx);
                let mut moved = false;
                this.with_workspace(cx, |w, cx| {
                    w.walk(Walk::Back, cx);
                    moved = w.focus_note;
                });
                if moved {
                    this.restore_focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| {
                this.show_notes(window, cx);
                let mut moved = false;
                this.with_workspace(cx, |w, cx| {
                    w.walk(Walk::Forward, cx);
                    moved = w.focus_note;
                });
                if moved {
                    this.restore_focus(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                |_, window, cx| window.dispatch_action(Box::new(GoBack), cx),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                |_, window, cx| window.dispatch_action(Box::new(GoForward), cx),
            )
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.split(Axis::Row, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.split(Axis::Column, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &FocusLeft, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Left, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusRight, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Right, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusUp, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Up, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusDown, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Down, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, a: &SelectTab, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.select_tab(a.0, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(Self::on_move_tab))
            .on_action(cx.listener(|this, _: &OpenFinder, window, cx| {
                this.open_finder(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenTasks, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.open_note(crate::tasks_view::TasksKind::Today.path(), cx);
                });
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenGraph, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.open_note(GRAPH_PATH, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenHistory, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.open_current_history(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ApplyHeldEdit, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.apply_held_suggestion(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.show_notes(window, cx);
                this.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleVaultRail, window, cx| {
                this.show_notes(window, cx);
                this.vault_rail_override = Some(!this.vault_rail_visible(cx));
                this.sync_panel_state(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleSourceMode, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.toggle_source_mode(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenDailyNote, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.open_daily_note(window, cx));
            }))
            .on_action(cx.listener(Self::on_insert_template))
            .on_action(cx.listener(Self::on_open_search))
            .on_action(cx.listener(|this, _: &ToggleRightPanel, window, cx| {
                this.show_notes(window, cx);
                this.right_panel_open = !this.right_panel_open;
                if !this.right_panel_open {
                    this.restore_focus(window, cx);
                }
                this.sync_panel_state(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleBottomPanel, window, cx| {
                this.show_notes(window, cx);
                let open = !this.bottom_panel_open;
                this.set_bottom_panel(open, window, cx);
            }))
            .on_action(cx.listener(|this, a: &OpenExtPane, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.open_ext_pane(&a.0, None, cx));
            }))
            .on_action(cx.listener(Self::on_focus_sidebar))
            .on_action(cx.listener(Self::on_focus_editor))
            .on_action(cx.listener(Self::on_focus_right_panel))
            .on_action(cx.listener(|this, _: &OpenVaultConfig, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.open_vault_config(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleSettings, window, cx| {
                this.toggle_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RefreshPaperNotes, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.refresh_paper_notes(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyPaperPdf, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.copy_paper_pdf(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadExtensions, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.reload_extensions(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &TrustVaultNetwork, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.trust_vault_network(cx);
                });
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &UntrustVaultNetwork, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.untrust_vault_network(cx);
                });
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AllowVaultCode, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.allow_vault_code(true, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RevokeVaultCode, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.revoke_vault_code(cx);
                });
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, a: &RunExtCommand, window, cx| {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.run_ext_command(a.0.clone(), cx));
                this.restore_focus(window, cx);
            }))
            .capture_any_mouse_down(
                cx.listener(|this, _, _, cx| this.with_workspace(cx, Workspace::secret_input)),
            )
            .on_scroll(
                cx.listener(|this, _, _, cx| this.with_workspace(cx, Workspace::secret_input)),
            )
            .capture_key_down(
                cx.listener(move |this, ev: &gpui_kit::KeyDownEvent, window, cx| {
                    this.with_workspace(cx, Workspace::secret_input);
                    if ev.keystroke.key != "escape" || this.settings.is_some() {
                        return;
                    }
                    if this.overlay {
                        this.overlay = false;
                    } else if panel_over {
                        this.right_panel_open = false;
                    } else {
                        return;
                    }
                    this.sync_panel_state(window, cx);
                    this.restore_focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .relative();
        let main = |o: &Open| match drawer {
            Some(drawer) => v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(div().flex().flex_1().min_h_0().child(o.workspace.clone()))
                .child(drawer)
                .into_any_element(),
            None => o.workspace.clone().into_any_element(),
        };
        let row = h_flex().flex_1().w_full().min_h_0().children(rail);
        let mut overlay = None;
        let row = match &self.open {
            _ if !notes => row.children(settings),
            Some(o) if docked => row
                .child(div().h_full().flex_none().child(o.sidebar.clone()))
                .child(main(o)),
            Some(o) => {
                overlay = self.overlay.then(|| {
                    div()
                        .absolute()
                        .top_0()
                        .left(px(rail_w))
                        .h_full()
                        .w(px(SIDEBAR_W))
                        .bg(fill(p.sidebar))
                        .occlude()
                        .shadow(vec![gpui_kit::BoxShadow {
                            color: tint(Color(0x000000), 0.18),
                            offset: gpui_kit::point(px(0.0), px(0.0)),
                            blur_radius: px(24.0),
                            spread_radius: px(0.0),
                            inset: false,
                        }])
                        .child(o.sidebar.clone())
                });
                row.child(main(o))
            }
            None => row.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .h(px(HEADER_H))
                            .w_full()
                            .flex_none()
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .child(crate::note_view::welcome(p)),
            ),
        };
        let row = match &self.open {
            Some(o) if notes && panel_beside => row.child(o.right_panel.clone()),
            _ => row,
        };
        let root = root.child(row).children(status).children(overlay);
        let root = match &self.open {
            Some(o) if notes && panel_over => root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .w(px(PANEL_W))
                    .bg(fill(p.page))
                    .occlude()
                    .shadow(vec![gpui_kit::BoxShadow {
                        color: tint(Color(0x000000), 0.18),
                        offset: gpui_kit::point(px(0.0), px(0.0)),
                        blur_radius: px(24.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .child(o.right_panel.clone()),
            ),
            _ => root,
        };
        root.when_some(self.finder.as_ref(), |d, (f, _, _)| d.child(f.clone()))
    }
}

#[cfg(test)]
mod tests;
