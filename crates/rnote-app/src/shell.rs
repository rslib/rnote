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
    SplitRight, ToggleBottomPanel, ToggleRightPanel, ToggleSidebar, ToggleSourceMode,
    ToggleVaultRail, TrustVaultNetwork, UntrustVaultNetwork,
};
use crate::finder::{Command, Finder, FinderEvent};
use crate::fonts::{UI, tabular};
use crate::graph_view::GRAPH_PATH;
use crate::panel::{PANEL_W, RightPanel, RightPanelEvent};
use crate::sidebar::Sidebar;
use crate::smoke;
use crate::state::{Saved, SavedWindow};
use crate::style::{
    BANNER_H, HEADER_H, MEDIUM, RADIUS, SIDEBAR_W, SMALL_PX, TAB_PAD, TRAFFIC_LIGHTS, UI_PX,
    UNDERLINE, first_tab_point, sidebar_docked,
};
use crate::theme::{self, Color, Look, Palette, fill, tint};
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
        let saved = settle(cx, |cx| edits_in(&shells, cx)).await;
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
            shell.update(cx, |s, cx| s.with_workspace(cx, Workspace::lock_window));
            if !shell.read(cx).has_drafts(cx) {
                save_closing(&shell, cx);
                return true;
            }
            if shell.read(cx).close.busy {
                return false;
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
        self.workspaces().any(|w| w.read(cx).has_drafts(cx))
    }

    /// True while some edit can still reach the disk without the user.
    fn saving(&self, cx: &App) -> bool {
        self.workspaces().any(|w| w.read(cx).saving(cx))
    }

    fn drafts(&self, cx: &App) -> Vec<Draft> {
        self.workspaces()
            .flat_map(|w| w.read(cx).drafts(cx))
            .collect()
    }

    /// Names the notes with unsaved edits in this window's notice line.
    fn warn_unsaved(&mut self, then: &str, cx: &mut Context<Self>) {
        let mut names: Vec<String> = self.drafts(cx).into_iter().map(|d| d.name).collect();
        if names.is_empty() {
            return;
        }
        names.sort();
        names.dedup();
        let msg = format!("Edits in {} are not saved. {then}", names.join(", "));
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
        self.sync_panel_state(window, cx);
        cx.notify();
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

    fn vault_rail(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                    .rounded(px(RADIUS))
                    .text_size(px(SMALL_PX))
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .when(is_active, |d| {
                        d.bg(fill(p.paper))
                            .border_1()
                            .border_color(fill(p.hairline))
                            .text_color(fill(p.ink))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!is_active, |d| {
                        d.text_color(fill(p.muted))
                            .hover(move |s| s.bg(fill(p.paper)).text_color(fill(p.ink)))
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
                                .bg(fill(p.ink)),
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
            .rounded(px(RADIUS))
            .cursor_pointer()
            .text_color(fill(p.muted))
            .hover(move |s| s.bg(fill(p.paper)).text_color(fill(p.ink)))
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
                .bg(fill(p.desk))
                .border_r_1()
                .border_color(fill(p.hair_side))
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
        self.close_finder(window, cx);
        self.reveal_sidebar(window, cx);
        if let Some(o) = &self.open {
            o.sidebar
                .update(cx, |s, cx| s.open_search(None, window, cx));
        }
    }

    fn on_focus_sidebar(&mut self, _: &FocusSidebar, window: &mut Window, cx: &mut Context<Self>) {
        self.close_finder(window, cx);
        self.reveal_sidebar(window, cx);
        if let Some(o) = &self.open {
            o.sidebar.update(cx, |s, cx| s.focus_sidebar(window, cx));
        }
    }

    fn on_focus_editor(&mut self, _: &FocusEditor, window: &mut Window, cx: &mut Context<Self>) {
        self.close_finder(window, cx);
        self.restore_focus(window, cx);
    }

    fn on_focus_right_panel(
        &mut self,
        _: &FocusRightPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_finder(window, cx);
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
    fn bottom_drawer(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                    fill(p.ink)
                } else {
                    fill(p.muted)
                })
                .when(i == shown, |d| {
                    d.font_weight(MEDIUM)
                        .border_b(px(UNDERLINE))
                        .border_color(fill(p.ink))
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
            .hover(move |s| s.text_color(fill(p.ink)))
            .on_click(cx.listener(|this, _, window, cx| this.set_bottom_panel(false, window, cx)))
            .child("\u{d7}");
        Some(
            v_flex()
                .debug_selector(|| "bottom-drawer".into())
                .w_full()
                .h(px(DRAWER_H))
                .flex_none()
                .bg(fill(p.paper))
                .border_t_1()
                .border_color(fill(p.hairline))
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
    fn status_bar(&self, p: Palette, cx: &App) -> Option<AnyElement> {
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
                .border_color(fill(p.hairline))
                .bg(fill(p.paper))
                .text_size(px(SMALL_PX))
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
        self.close_finder(window, cx);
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
        self.close_finder(window, cx);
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
                self.close_finder(window, cx);
                let (path, line, page, split) = (path.clone(), *line, *page, *split);
                self.with_workspace(cx, |w, cx| w.open_hit(&path, line, page, split, cx));
            }
            FinderEvent::InsertLink { path } => {
                self.close_finder(window, cx);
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
                self.close_finder(window, cx);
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
        self.close_finder(window, cx);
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
        self.close_finder(window, cx);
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
        self.close_finder(window, cx);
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
    list.push(c("Open Config", "Cmd+,", Box::new(OpenVaultConfig)));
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
        let look = cx.global::<Look>();
        let p = look.palette;
        let rail = self.vault_rail(p, cx);
        let rail_w = if rail.is_some() { VAULT_RAIL_W } else { 0.0 };
        let avail_w = window.viewport_size().width.as_f32() - rail_w;
        let docked = sidebar_beside(avail_w, self.sidebar_hidden(cx));
        if docked {
            self.overlay = false;
        }
        let room = avail_w - if docked { SIDEBAR_W } else { 0.0 };
        let panel_beside = self.right_panel_open && room - PANEL_W >= PANE_MIN_W;
        let panel_over = self.right_panel_open && !panel_beside;
        let drawer = self.bottom_drawer(p, cx);
        let status = self.status_bar(p, cx);
        if let Some(o) = &self.open {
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
            .bg(fill(p.paper))
            .text_color(fill(p.ink))
            .font_family(UI)
            .font_features(tabular())
            .text_size(px(UI_PX))
            .on_action(cx.listener(Self::on_open_vault))
            .on_action(cx.listener(Self::on_open_recent))
            .on_action(cx.listener(|this, _: &NewNote, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.new_note(cx));
            }))
            .on_action(
                cx.listener(|this, _: &actions::ChangeMainPassword, window, cx| {
                    this.close_finder(window, cx);
                    this.with_workspace(cx, Workspace::change_main);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::MakeSecret, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.make_secret(window, cx));
            }))
            .on_action(cx.listener(|this, _: &actions::NotePassword, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, Workspace::note_password);
            }))
            .on_action(cx.listener(|this, _: &actions::NewSecretNote, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, Workspace::new_secret);
            }))
            .when(
                self.open
                    .as_ref()
                    .is_some_and(|o| o.vault.read(cx).can_lock(cx)),
                |root| {
                    root.on_action(
                        cx.listener(|this, _: &actions::LockSecretNotes, window, cx| {
                            this.close_finder(window, cx);
                            this.with_workspace(cx, Workspace::lock_windows);
                        }),
                    )
                },
            )
            .on_action(cx.listener(|this, _: &NewBoard, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.new_board(cx));
            }))
            .on_action(cx.listener(Self::on_import_board))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.close_tab(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                this.close_finder(window, cx);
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
                this.close_finder(window, cx);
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
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.split(Axis::Row, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.split(Axis::Column, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &FocusLeft, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Left, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusRight, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Right, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusUp, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Up, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusDown, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.move_focus(Dir::Down, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, a: &SelectTab, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.select_tab(a.0, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(Self::on_move_tab))
            .on_action(cx.listener(|this, _: &OpenFinder, window, cx| {
                this.open_finder(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenTasks, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| {
                    w.open_note(crate::tasks_view::TasksKind::Today.path(), cx);
                });
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenGraph, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.open_note(GRAPH_PATH, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenHistory, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.open_current_history(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ApplyHeldEdit, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.apply_held_suggestion(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.close_finder(window, cx);
                this.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleVaultRail, window, cx| {
                this.close_finder(window, cx);
                this.vault_rail_override = Some(!this.vault_rail_visible(cx));
                this.sync_panel_state(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleSourceMode, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.toggle_source_mode(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenDailyNote, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.open_daily_note(window, cx));
            }))
            .on_action(cx.listener(Self::on_insert_template))
            .on_action(cx.listener(Self::on_open_search))
            .on_action(cx.listener(|this, _: &ToggleRightPanel, window, cx| {
                this.close_finder(window, cx);
                this.right_panel_open = !this.right_panel_open;
                if !this.right_panel_open {
                    this.restore_focus(window, cx);
                }
                this.sync_panel_state(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleBottomPanel, window, cx| {
                this.close_finder(window, cx);
                let open = !this.bottom_panel_open;
                this.set_bottom_panel(open, window, cx);
            }))
            .on_action(cx.listener(|this, a: &OpenExtPane, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.open_ext_pane(&a.0, None, cx));
            }))
            .on_action(cx.listener(Self::on_focus_sidebar))
            .on_action(cx.listener(Self::on_focus_editor))
            .on_action(cx.listener(Self::on_focus_right_panel))
            .on_action(cx.listener(|this, _: &OpenVaultConfig, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.open_vault_config(cx));
            }))
            .on_action(cx.listener(|this, _: &RefreshPaperNotes, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.refresh_paper_notes(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyPaperPdf, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.copy_paper_pdf(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadExtensions, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.reload_extensions(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &TrustVaultNetwork, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.trust_vault_network(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &UntrustVaultNetwork, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.untrust_vault_network(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AllowVaultCode, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.allow_vault_code(true, cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RevokeVaultCode, window, cx| {
                this.close_finder(window, cx);
                this.with_workspace(cx, |w, cx| w.revoke_vault_code(cx));
                this.restore_focus(window, cx);
            }))
            .on_action(cx.listener(|this, a: &RunExtCommand, window, cx| {
                this.close_finder(window, cx);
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
                    if ev.keystroke.key != "escape" {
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
                        .bg(fill(p.side))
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
            Some(o) if panel_beside => row.child(o.right_panel.clone()),
            _ => row,
        };
        let root = root.child(row).children(status).children(overlay);
        let root = match &self.open {
            Some(o) if panel_over => root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .w(px(PANEL_W))
                    .bg(fill(p.paper))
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
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui_kit::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, px, size};

    use super::*;
    use crate::vault::{NoteBody, PathChange, VaultEvent, text_hash};
    use crate::workspace::windows::{draw, setup, window};

    const C: &str = "# C\n\ngamma\n";

    /// A window `w` by 820 px on the test vault, showing `Docs/C.md`, after a frame.
    fn window_at(w: f32, cx: &mut TestAppContext) -> (WindowHandle<Shell>, Entity<Workspace>) {
        let vault = setup(cx);
        vault.update(cx, |v, _| {
            v.files = Arc::new(["A.md", "B.md", "Docs/C.md"].iter().collect());
            v.notes.insert(
                "Docs/C.md".into(),
                NoteBody::Text(C.into(), text_hash(C).into()),
            );
        });
        let (win, ws) = window(cx);
        cx.simulate_window_resize(win.into(), size(px(w), px(820.)));
        ws.update(cx, |w, cx| w.open_note("Docs/C.md", cx));
        draw(win, cx);
        (win, ws)
    }

    /// A click on `Docs` in the path above the title of `win`.
    fn click_crumb(win: WindowHandle<Shell>, cx: &mut TestAppContext) {
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let at = vcx.debug_bounds("crumb-Docs").expect("the crumb").center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();
        draw(win, cx);
    }

    /// Clicks `count` times on the tree row `row`, such as `row-A.md`, in `win`.
    fn click_row(
        win: WindowHandle<Shell>,
        row: &'static str,
        count: usize,
        cx: &mut TestAppContext,
    ) {
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let at = vcx.debug_bounds(row).expect("the row").center();
        for click_count in 1..=count {
            vcx.simulate_event(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            vcx.simulate_event(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count,
            });
        }
        vcx.run_until_parked();
        draw(win, cx);
    }

    #[gpui_kit::test]
    fn a_rest_on_a_tree_row_shows_the_card_of_its_note(cx: &mut TestAppContext) {
        let (win, _ws) = window_at(1280.0, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let at = vcx.debug_bounds("row-B.md").expect("the row").center();
        vcx.simulate_mouse_move(at, None, Modifiers::none());
        let early = Duration::from_millis(100);
        vcx.executor().advance_clock(crate::peek::LIST_PEEK - early);
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("peek-B.md").is_none(),
            "not before the rest"
        );
        vcx.executor().advance_clock(early);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("peek-B.md").is_some(), "after a rest");
    }

    #[gpui_kit::test]
    fn a_row_click_opens_a_preview_that_a_double_click_keeps(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        let pane = |cx: &mut TestAppContext| {
            let p = ws.read_with(cx, |w, _| w.layout().focused_pane().clone());
            (p.tabs, p.preview)
        };
        click_row(win, "row-A.md", 1, cx);
        assert_eq!(
            pane(cx),
            (vec!["Docs/C.md".into(), "A.md".into()], Some("A.md".into()))
        );
        click_row(win, "row-B.md", 1, cx);
        assert_eq!(
            pane(cx),
            (vec!["Docs/C.md".into(), "B.md".into()], Some("B.md".into())),
            "B takes the preview's place"
        );
        click_row(win, "row-B.md", 2, cx);
        assert_eq!(
            pane(cx),
            (vec!["Docs/C.md".into(), "B.md".into()], None),
            "kept"
        );
        click_row(win, "row-A.md", 1, cx);
        assert_eq!(pane(cx).0, ["Docs/C.md", "B.md", "A.md"]);
    }

    fn overlay(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
        win.read_with(cx, |s, _| s.overlay).unwrap()
    }

    #[gpui_kit::test]
    fn a_folder_click_shows_a_hidden_sidebar_beside_a_wide_page(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        ws.update(cx, |w, cx| w.set_sidebar_hidden(true, cx));
        draw(win, cx);
        click_crumb(win, cx);
        assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
        assert!(!overlay(win, cx));
        assert!(
            !ws.read_with(cx, |w, _| w.focus_note),
            "the tree takes the keyboard"
        );
        click_crumb(win, cx);
        assert!(
            !ws.read_with(cx, |w, _| w.sidebar_hidden()),
            "a second click keeps it"
        );
    }

    #[gpui_kit::test]
    fn a_folder_click_on_a_narrow_window_shows_the_sidebar_over_the_page(cx: &mut TestAppContext) {
        let (win, ws) = window_at(800.0, cx);
        assert!(!overlay(win, cx));
        click_crumb(win, cx);
        assert!(overlay(win, cx));
        assert!(
            !ws.read_with(cx, |w, _| w.focus_note),
            "the tree takes the keyboard"
        );
        // The sidebar now covers the crumb, so the second reveal comes as the click sends it.
        ws.update(cx, |_, cx| {
            cx.emit(WorkspaceEvent::RevealFolder("Docs".into()))
        });
        cx.run_until_parked();
        assert!(overlay(win, cx), "a second click keeps it");
    }

    fn draft(id: u64, rev: u64) -> Draft {
        Draft {
            id: (EntityId::from(id), rev),
            name: format!("{id}.md"),
        }
    }

    #[test]
    fn a_dropped_tab_opens_its_window_under_the_pointer_and_on_the_display() {
        let win = size(px(800.), px(600.));
        let display = Some(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1920.), px(1080.)),
        ));
        let at = |x: f32, y: f32| dropped_bounds(win, point(px(x), px(y)), display).origin;
        assert_eq!(crate::style::first_tab_point(800.), (199., 20.), "narrow");
        assert_eq!(crate::style::first_tab_point(1280.), (298., 20.), "docked");
        let grip = point(px(199.), px(20.));
        assert_eq!(at(500., 300.), point(px(500.), px(300.)) - grip);
        assert_eq!(
            at(1900., 1070.),
            point(px(1120.), px(480.)),
            "moved in from the far corner"
        );
        assert_eq!(
            at(10., 5.),
            point(px(0.), px(0.)),
            "moved in from the near corner"
        );
        assert_eq!(
            at(500., -80.).y,
            px(0.),
            "a drop above the display stays on it"
        );
        let free = dropped_bounds(win, point(px(-300.), px(50.)), None);
        assert_eq!(free.origin, point(px(-300.), px(50.)) - grip);
    }

    #[test]
    fn a_moved_window_opens_offset_only_while_it_stays_on_the_display() {
        let b =
            |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let display = b(0.0, 0.0, 1000.0, 800.0);
        let at = b(100.0, 100.0, 600.0, 400.0);
        let off = b(132.0, 132.0, 600.0, 400.0);
        assert_eq!(moved_bounds(at, Some(display)), off);
        assert_eq!(moved_bounds(at, None), off);
        let right = b(390.0, 100.0, 600.0, 400.0);
        assert_eq!(moved_bounds(right, Some(display)), right);
        let low = b(100.0, 390.0, 600.0, 400.0);
        assert_eq!(moved_bounds(low, Some(display)), low);
        let edge = b(368.0, 368.0, 600.0, 400.0);
        assert_eq!(
            moved_bounds(edge, Some(display)),
            b(400.0, 400.0, 600.0, 400.0),
            "it may touch the display's edge"
        );
    }

    #[test]
    fn cmd_k_lists_the_move_only_with_a_tab_to_move() {
        let names = |has_tab| -> Vec<String> {
            commands(has_tab, &[])
                .iter()
                .map(|c| c.name.to_string())
                .collect()
        };
        assert!(names(true).iter().any(|n| n == "Move tab to new window"));
        assert!(!names(false).iter().any(|n| n == "Move tab to new window"));
    }

    #[test]
    fn cmd_k_lists_source_mode_daily_note_template_and_config() {
        let names: Vec<String> = commands(false, &[])
            .iter()
            .map(|c| c.name.to_string())
            .collect();
        for n in [
            "Toggle Source Mode",
            "Open Daily Note",
            "Insert Template",
            "Open Config",
        ] {
            assert!(names.iter().any(|x| x == n), "{n} is missing");
        }
    }

    #[test]
    fn cmd_k_lists_search_in_vault_and_toggle_right_panel() {
        let list = commands(false, &[]);
        let key = |n: &str| {
            list.iter()
                .find(|c| c.name == n)
                .map(|c| c.key_hint.to_string())
        };
        assert_eq!(key("Search in Vault").as_deref(), Some("Cmd+Shift+F"));
        assert_eq!(key("Toggle Right Panel").as_deref(), Some("Cmd+Option+\\"));
    }

    #[test]
    fn cmd_k_lists_the_board_commands() {
        let names: Vec<String> = commands(false, &[])
            .iter()
            .map(|c| c.name.to_string())
            .collect();
        for n in ["New Board", "Import Canvas or Excalidraw"] {
            assert!(names.iter().any(|x| x == n), "{n} is missing");
        }
    }

    #[test]
    fn cmd_k_lists_open_graph_view() {
        let list = commands(false, &[]);
        let graph = list.iter().find(|c| c.name == "Open Graph View");
        assert_eq!(
            graph.map(|c| c.key_hint.to_string()).as_deref(),
            Some("Cmd+Option+G")
        );
    }

    #[gpui_kit::test]
    fn open_graph_view_shows_the_tab_and_never_reads_its_path(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        dispatch(win, crate::actions::OpenGraph, cx);
        assert_eq!(
            ws.read_with(cx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("@graph")
        );
        let vault = win
            .read_with(cx, |s, _| s.open.as_ref().unwrap().vault.clone())
            .unwrap();
        vault.update(cx, |v, cx| {
            assert!(!v.notes.contains_key("@graph"));
            assert_ne!(v.state.last_note.as_deref(), Some("@graph"));
            assert!(v.backlinks("@graph", cx).is_empty());
        });
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        assert!(vcx.debug_bounds("graph-canvas").is_some(), "the pane draws");
    }

    #[gpui_kit::test]
    fn the_local_graph_links_to_the_full_graph(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        right_panel(win, cx).update(cx, |p, cx| p.set_tab(crate::panel::PanelTab::Graph, cx));
        draw(win, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let at = vcx
            .debug_bounds("open-full-graph")
            .expect("the link")
            .center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(
            ws.read_with(cx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("@graph")
        );
    }

    #[test]
    fn cmd_k_lists_open_note_history() {
        let names: Vec<String> = commands(false, &[])
            .iter()
            .map(|c| c.name.to_string())
            .collect();
        assert!(names.iter().any(|n| n == "Open Note History"));
    }

    #[gpui_kit::test]
    fn open_note_history_shows_the_tab_and_never_reads_its_path(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        dispatch(win, crate::actions::OpenHistory, cx);
        let current =
            |cx: &mut TestAppContext| ws.read_with(cx, |w, _| w.current().map(str::to_string));
        assert_eq!(current(cx).as_deref(), Some("@history/Docs/C.md"));
        dispatch(win, crate::actions::OpenHistory, cx);
        assert_eq!(current(cx).as_deref(), Some("@history/Docs/C.md"));
        let vault = win
            .read_with(cx, |s, _| s.open.as_ref().unwrap().vault.clone())
            .unwrap();
        vault.read_with(cx, |v, _| {
            assert!(!v.notes.keys().any(|p| p.starts_with("@history/")));
        });
        vault.update(cx, |_, cx| {
            cx.emit(VaultEvent::Path(PathChange::Moved(
                "Docs/C.md".into(),
                "Docs/D.md".into(),
            )));
        });
        cx.run_until_parked();
        assert_eq!(current(cx).as_deref(), Some("@history/Docs/D.md"));
    }

    #[gpui_kit::test]
    fn diff_on_a_recent_row_opens_the_history_with_that_change(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        let vault = win
            .read_with(cx, |s, _| s.open.as_ref().unwrap().vault.clone())
            .unwrap();
        let record = |id: i64, parent: &str, new: &str| rnote_client::proto::ChangeRecord {
            id,
            group: None,
            kind: "write".into(),
            path: "Docs/C.md".into(),
            path2: None,
            parent: Some(text_hash(parent)),
            new: Some(text_hash(new)),
            writer: "agent:x".into(),
            reason: Some("tidy".into()),
            time_ms: id,
            state: "done".into(),
            seq: Some(id),
        };
        let rows = vec![record(8, C, "# C\n"), record(7, "old\n", C)];
        vault.update(cx, |v, cx| {
            v.took_save("Docs/C.md", "old\n".into());
            v.took_save("Docs/C.md", C.into());
            v.recent = rows
                .iter()
                .filter_map(crate::sidebar::recent::entry)
                .collect();
            v.set_history("Docs/C.md", rows.clone());
            cx.notify();
        });
        sidebar_of(win, cx).update(cx, |s, cx| {
            s.show_recent(cx);
        });
        draw(win, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let at = vcx.debug_bounds("diff-7").expect("the Diff link").center();
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();
        draw(win, cx);
        assert_eq!(
            ws.read_with(cx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("@history/Docs/C.md"),
            "the row under the link does not open the note"
        );
        assert_eq!(
            ws.read_with(cx, |w, _| w.history_pick("Docs/C.md")),
            Some(7)
        );
        for (width, side_by_side) in [(1280.0, true), (700.0, false)] {
            cx.simulate_window_resize(win.into(), size(px(width), px(820.)));
            draw(win, cx);
            let mut vcx = VisualTestContext::from_window(win.into(), cx);
            let list = vcx.debug_bounds("history-list").expect("the list");
            let detail = vcx.debug_bounds("history-detail").expect("the diff");
            assert!(detail.size.height > px(300.), "{width}: {detail:?}");
            assert!(detail.size.width > px(300.), "{width}: {detail:?}");
            assert!(list.size.height > px(50.), "{width}: {list:?}");
            assert_eq!(
                list.right() <= detail.left(),
                side_by_side,
                "{width}: {list:?} {detail:?}"
            );
        }
    }

    fn right_panel(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> Entity<RightPanel> {
        win.read_with(cx, |s, _| s.open.as_ref().unwrap().right_panel.clone())
            .unwrap()
    }

    fn panel_open(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
        win.read_with(cx, |s, _| s.right_panel_open).unwrap()
    }

    fn dispatch(win: WindowHandle<Shell>, action: impl gpui_kit::Action, cx: &mut TestAppContext) {
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.dispatch_action(action);
        vcx.run_until_parked();
        draw(win, cx);
    }

    #[gpui_kit::test]
    fn the_right_panel_starts_closed_and_toggles_and_takes_the_keyboard(cx: &mut TestAppContext) {
        let (win, _) = window_at(1280.0, cx);
        assert!(!panel_open(win, cx));
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert!(panel_open(win, cx));
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert!(!panel_open(win, cx));
        dispatch(win, crate::actions::FocusRightPanel, cx);
        assert!(panel_open(win, cx), "the focus opens it");
        let panel = right_panel(win, cx);
        let focused = win
            .update(cx, |_, window, cx| {
                panel.read(cx).focus_handle(cx).is_focused(window)
            })
            .unwrap();
        assert!(focused);
    }

    #[gpui_kit::test]
    fn the_right_panel_takes_room_beside_a_wide_page_and_floats_over_a_narrow_one(
        cx: &mut TestAppContext,
    ) {
        let (win, ws) = window_at(1280.0, cx);
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert_eq!(ws.read_with(cx, |w, _| w.right_inset()), PANEL_W);
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert_eq!(ws.read_with(cx, |w, _| w.right_inset()), 0.0);

        let (win, ws) = window_at(700.0, cx);
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert!(panel_open(win, cx));
        assert_eq!(
            ws.read_with(cx, |w, _| w.right_inset()),
            0.0,
            "no room beside the panes: the panel floats"
        );
    }

    fn sidebar_of(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> Entity<Sidebar> {
        win.read_with(cx, |s, _| s.open.as_ref().unwrap().sidebar.clone())
            .unwrap()
    }

    fn hide_sidebar(win: WindowHandle<Shell>, ws: &Entity<Workspace>, cx: &mut TestAppContext) {
        ws.update(cx, |w, cx| w.set_sidebar_hidden(true, cx));
        draw(win, cx);
    }

    fn editor_focused(
        win: WindowHandle<Shell>,
        ws: &Entity<Workspace>,
        cx: &mut TestAppContext,
    ) -> bool {
        let ed = ws.read_with(cx, |w, _| w.focused_editor()).unwrap();
        win.update(cx, |_, window, cx| ed.focus_handle(cx).is_focused(window))
            .unwrap()
    }

    #[gpui_kit::test]
    fn open_search_shows_a_hidden_sidebar_on_the_search_tab(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        hide_sidebar(win, &ws, cx);
        dispatch(win, crate::actions::OpenSearch, cx);
        assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
        let sidebar = sidebar_of(win, cx);
        assert_eq!(
            sidebar.read_with(cx, |s, cx| s.search_query(cx)),
            Some(String::new())
        );
    }

    #[gpui_kit::test]
    fn focus_sidebar_shows_a_hidden_sidebar_and_focus_editor_returns_to_the_note(
        cx: &mut TestAppContext,
    ) {
        let (win, ws) = window_at(1280.0, cx);
        hide_sidebar(win, &ws, cx);
        dispatch(win, crate::actions::FocusSidebar, cx);
        assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
        assert!(!ws.read_with(cx, |w, _| w.focus_note));
        assert!(!editor_focused(win, &ws, cx));
        dispatch(win, crate::actions::FocusEditor, cx);
        assert!(editor_focused(win, &ws, cx), "the note has the keyboard");
    }

    fn shell_focused(win: WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
        win.update(cx, |s, window, cx| s.focus.contains_focused(window, cx))
            .unwrap()
    }

    fn close_every_tab(win: WindowHandle<Shell>, ws: &Entity<Workspace>, cx: &mut TestAppContext) {
        ws.update(cx, |w, cx| w.close_tab(cx));
        draw(win, cx);
        assert!(ws.read_with(cx, |w, _| w.focused_editor().is_none()));
        win.update(cx, |s, window, cx| window.focus(&s.focus, cx))
            .unwrap();
        draw(win, cx);
    }

    #[test]
    fn a_tag_with_a_space_is_quoted_in_its_search() {
        assert_eq!(tag_query("rust"), "tag:rust");
        assert_eq!(tag_query("to do"), "tag:\"to do\"");
    }

    #[gpui_kit::test]
    fn shortcuts_survive_a_closed_right_panel_with_no_open_note(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        close_every_tab(win, &ws, cx);
        dispatch(win, crate::actions::FocusRightPanel, cx);
        assert!(panel_open(win, cx));
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert!(!panel_open(win, cx));
        assert!(shell_focused(win, cx), "the shell keeps the keyboard");
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert!(panel_open(win, cx), "the shortcut still works");
    }

    #[gpui_kit::test]
    fn shortcuts_survive_a_hidden_sidebar_with_no_open_note(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        close_every_tab(win, &ws, cx);
        dispatch(win, crate::actions::OpenSearch, cx);
        assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
        dispatch(win, crate::actions::ToggleSidebar, cx);
        assert!(ws.read_with(cx, |w, _| w.sidebar_hidden()));
        assert!(shell_focused(win, cx), "the shell keeps the keyboard");
        dispatch(win, crate::actions::ToggleSidebar, cx);
        assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()), "reopens");
    }

    #[gpui_kit::test]
    fn hiding_the_sidebar_or_the_right_panel_returns_the_keyboard_to_the_note(
        cx: &mut TestAppContext,
    ) {
        let (win, ws) = window_at(1280.0, cx);
        dispatch(win, crate::actions::FocusSidebar, cx);
        assert!(!editor_focused(win, &ws, cx));
        dispatch(win, crate::actions::ToggleSidebar, cx);
        assert!(ws.read_with(cx, |w, _| w.sidebar_hidden()));
        assert!(editor_focused(win, &ws, cx));
        dispatch(win, crate::actions::FocusRightPanel, cx);
        assert!(!editor_focused(win, &ws, cx));
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert!(!panel_open(win, cx));
        assert!(editor_focused(win, &ws, cx));
    }

    #[gpui_kit::test]
    fn the_outline_follows_typing_in_the_active_editor(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        assert!(vcx.debug_bounds("outline-item-0").is_some());
        assert!(vcx.debug_bounds("outline-item-1").is_none());
        let panel = right_panel(win, cx);
        let before = panel.read_with(cx, |p, _| p.parsed_key()).expect("parsed");

        let notified = Rc::new(RefCell::new(0));
        let count = notified.clone();
        let _sub = cx.update(|cx| cx.observe(&panel, move |_, _| *count.borrow_mut() += 1));
        let view = ws.read_with(cx, |w, _| w.focused_editor()).unwrap();
        view.update(cx, |e, cx| e.insert_at(0, "## New\n", cx));
        cx.run_until_parked();
        assert!(*notified.borrow() > 0, "the panel hears the edit itself");
        draw(win, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        assert!(
            vcx.debug_bounds("outline-item-1").is_some(),
            "the heading shows with no other change"
        );
        assert_ne!(panel.read_with(cx, |p, _| p.parsed_key()).unwrap(), before);

        // The second edit comes while the parse of the first one runs.
        for _ in 0..2 {
            view.update(cx, |e, cx| e.insert_at(0, "## More\n", cx));
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
        cx.run_until_parked();
        draw(win, cx);
        let stamp = view.read_with(cx, |e, _| e.edit_gen());
        assert_eq!(panel.read_with(cx, |p, _| p.parsed_key()).unwrap().1, stamp);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        assert!(vcx.debug_bounds("outline-item-3").is_some());

        // With no outline to show, the panel holds none and no parse runs.
        let parsed = |cx: &TestAppContext| panel.read_with(cx, |p, _| p.parsed_key());
        let edit = |cx: &mut TestAppContext| {
            view.update(cx, |e, cx| e.insert_at(0, "## Unread\n", cx));
            draw(win, cx);
            cx.run_until_parked();
        };
        panel.update(cx, |p, cx| p.set_tab(crate::panel::PanelTab::Tags, cx));
        edit(cx);
        assert_eq!(parsed(cx), None);
        panel.update(cx, |p, cx| p.set_tab(crate::panel::PanelTab::Outline, cx));
        draw(win, cx);
        assert_eq!(parsed(cx).unwrap().1, stamp + 1);
        dispatch(win, crate::actions::ToggleRightPanel, cx);
        assert!(!panel_open(win, cx));
        edit(cx);
        assert_eq!(parsed(cx), None);
    }

    #[gpui_kit::test]
    fn escape_closes_a_floating_right_panel_and_returns_the_keyboard(cx: &mut TestAppContext) {
        let (win, ws) = window_at(700.0, cx);
        dispatch(win, crate::actions::FocusRightPanel, cx);
        assert!(panel_open(win, cx));
        assert!(!editor_focused(win, &ws, cx));
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!panel_open(win, cx));
        assert!(editor_focused(win, &ws, cx));
    }

    #[gpui_kit::test]
    fn escape_closes_a_floating_right_panel_with_no_open_note(cx: &mut TestAppContext) {
        let (win, ws) = window_at(700.0, cx);
        close_every_tab(win, &ws, cx);
        dispatch(win, crate::actions::FocusRightPanel, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!panel_open(win, cx));
        assert!(shell_focused(win, cx));
    }

    #[gpui_kit::test]
    fn escape_leaves_a_docked_right_panel_open(cx: &mut TestAppContext) {
        let (win, _) = window_at(1280.0, cx);
        dispatch(win, crate::actions::FocusRightPanel, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(panel_open(win, cx));
    }

    #[gpui_kit::test]
    fn escape_closes_the_sidebar_overlay_and_returns_the_keyboard(cx: &mut TestAppContext) {
        let (win, ws) = window_at(800.0, cx);
        dispatch(win, crate::actions::FocusSidebar, cx);
        assert!(overlay(win, cx));
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!overlay(win, cx));
        assert!(editor_focused(win, &ws, cx));
    }

    #[gpui_kit::test]
    fn right_panel_events_reach_the_sidebar_and_the_workspace(cx: &mut TestAppContext) {
        let (win, ws) = window_at(1280.0, cx);
        let panel = right_panel(win, cx);
        let sidebar = sidebar_of(win, cx);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        let call: crate::finder::EngineCall = Rc::new(move |op| {
            log.borrow_mut().push(format!("{op:?}"));
            Box::pin(async { Ok(serde_json::json!([])) })
        });
        win.update(cx, |_, window, cx| {
            sidebar.update(cx, |s, cx| s.use_search_call(call, window, cx));
        })
        .unwrap();

        hide_sidebar(win, &ws, cx);
        panel.update(cx, |_, cx| {
            cx.emit(RightPanelEvent::SearchTag("rust".into()))
        });
        draw(win, cx);
        assert!(!ws.read_with(cx, |w, _| w.sidebar_hidden()));
        assert_eq!(
            sidebar.read_with(cx, |s, cx| s.search_query(cx)).as_deref(),
            Some("tag:rust")
        );
        assert_eq!(asked.borrow().len(), 1, "one search for the tag");

        panel.update(cx, |_, cx| cx.emit(RightPanelEvent::JumpToLine(2)));
        draw(win, cx);
        let ed = ws.read_with(cx, |w, _| w.focused_editor()).unwrap();
        assert_eq!(
            ed.read_with(cx, |e, _| e.selection_range().unwrap().start),
            C.find("gamma").unwrap()
        );
        assert!(
            editor_focused(win, &ws, cx),
            "the jump gives the note the keyboard"
        );

        panel.update(cx, |_, cx| cx.emit(RightPanelEvent::OpenLink("B".into())));
        draw(win, cx);
        assert_eq!(
            ws.read_with(cx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("B.md")
        );
    }

    #[test]
    fn a_second_quit_goes_ahead_only_for_the_drafts_it_warned_about() {
        let w = vec![draft(1, 10).id, draft(2, 20).id];
        assert!(!warned_of(&[draft(1, 10)], None), "no warning yet");
        assert!(warned_of(&[draft(1, 10)], Some(&w)));
        assert!(warned_of(&[], Some(&w)));
        assert!(
            !warned_of(&[draft(3, 30)], Some(&w)),
            "another editor's draft"
        );
        assert!(
            !warned_of(&[draft(1, 11)], Some(&w)),
            "the same editor typed since"
        );
    }

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn screen(uuid: Option<&str>, id: u64, bounds: Bounds<Pixels>) -> Screen {
        Screen {
            uuid: uuid.map(String::from),
            id,
            bounds,
        }
    }

    /// Saved state in a fresh data folder with real vault folders `one` and `two`.
    fn saved_with(windows: &[(&str, [f32; 4])]) -> (tempfile::TempDir, Saved, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = Saved::load_from(dir.path().join("data"));
        let [one, two] = ["one", "two"].map(|n| {
            std::fs::create_dir(dir.path().join(n)).unwrap();
            vault::folder_key(&dir.path().join(n).to_string_lossy())
        });
        saved.app.recent = vec![two.clone(), one.clone()];
        for (name, bounds) in windows {
            let vault = match *name {
                "one" => one.clone(),
                "two" => two.clone(),
                gone => gone.to_string(),
            };
            let mut layout = Layout::default();
            layout.open("A.md");
            saved.app.windows.push(SavedWindow {
                vault,
                bounds: *bounds,
                layout,
                sidebar_hidden: true,
                display: None,
            });
        }
        (dir, saved, one, two)
    }

    #[test]
    fn a_start_restores_the_saved_windows_whose_folders_still_exist() {
        let display = [screen(None, 1, b(0., 0., 1440., 900.))];
        let fresh = b(80., 40., 1280., 820.);
        let (_dir, saved, one, two) = saved_with(&[
            ("one", [100., 50., 900., 700.]),
            ("/no/such/vault", [0., 0., 900., 700.]),
            ("two", [1300., 850., 3000., 200.]),
        ]);
        let plan = plan_start(None, &saved, &display, fresh);
        assert_eq!(plan.len(), 2, "the window on a gone folder stays closed");
        assert_eq!(plan[0].vault.as_deref(), Some(&*one));
        assert_eq!(plan[0].bounds, b(100., 50., 900., 700.));
        let (layout, hidden) = plan[0].restore.clone().unwrap();
        assert_eq!(layout.paths(), ["A.md"]);
        assert!(hidden);
        assert_eq!(plan[1].vault.as_deref(), Some(&*two));
        assert_eq!(
            plan[1].bounds,
            b(0., 500., 1440., 400.),
            "cut to the display and moved onto it"
        );
        // A folder named on the command line opens alone, as before.
        let asked = plan_start(Some(one.clone()), &saved, &display, fresh);
        assert_eq!(
            asked,
            [Opening {
                vault: Some(one),
                bounds: fresh,
                display: None,
                restore: None
            }]
        );
    }

    #[test]
    fn a_saved_window_opens_on_its_own_display_when_it_is_there() {
        let fresh = b(80., 40., 1280., 820.);
        let (_dir, mut saved, ..) = saved_with(&[
            ("one", [100., 50., 2000., 700.]),
            ("two", [100., 50., 2000., 700.]),
        ]);
        saved.app.windows[0].display = Some("side".into());
        saved.app.windows[1].display = Some("gone".into());
        let screens = [
            screen(Some("main"), 1, b(0., 0., 1440., 900.)),
            screen(Some("side"), 2, b(0., 0., 2560., 1440.)),
        ];
        let plan = plan_start(None, &saved, &screens, fresh);
        assert_eq!(plan[0].display, Some(2));
        assert_eq!(
            plan[0].bounds,
            b(100., 50., 2000., 700.),
            "fits the side display"
        );
        assert_eq!(plan[1].display, None, "a gone display gives the main one");
        assert_eq!(plan[1].bounds, b(0., 50., 1440., 700.));
    }

    #[test]
    fn a_start_plan_with_nothing_saved_names_the_newest_vault_once() {
        let display = [screen(None, 1, b(0., 0., 1440., 900.))];
        let fresh = b(80., 40., 1280., 820.);
        let (_dir, saved, _one, two) = saved_with(&[]);
        let plan = plan_start(None, &saved, &display, fresh);
        assert_eq!(
            plan,
            [Opening {
                vault: Some(two.clone()),
                bounds: fresh,
                display: None,
                restore: None
            }]
        );
    }

    #[gpui_kit::test]
    fn the_session_saves_each_open_window_and_a_restore_shows_it(cx: &mut TestAppContext) {
        let _vault = setup(cx);
        let (wa, a) = window(cx);
        let (_wb, b) = window(cx);
        a.update(cx, |w, cx| w.open_note("A.md", cx));
        b.update(cx, |w, cx| {
            w.open_note("B.md", cx);
            w.set_sidebar_hidden(true, cx);
        });
        cx.update(|cx| save_session(None, cx));
        let windows = cx.update(|cx| cx.global::<Saved>().app.windows.clone());
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].layout.paths(), ["A.md"]);
        assert_eq!(windows[1].layout.paths(), ["A.md", "B.md"]);
        assert!(windows[1].sidebar_hidden);
        assert!(
            windows[0].display.is_some(),
            "the display goes in the session"
        );
        let shell_a = wa.update(cx, |_, _, cx| cx.entity_id()).unwrap();
        cx.update(|cx| save_session(Some(shell_a), cx));
        let windows = cx.update(|cx| cx.global::<Saved>().app.windows.clone());
        assert_eq!(windows.len(), 1, "a closed window leaves the session");
        // A restore shows the saved panes and sidebar in a window.
        let saved = windows[0].clone();
        wa.update(cx, |s, _, cx| {
            s.restore(saved.layout, saved.sidebar_hidden, cx)
        })
        .unwrap();
        let paths = a.read_with(cx, |w, _| w.layout().paths().join(","));
        assert_eq!(paths, "A.md,B.md");
        assert!(a.read_with(cx, |w, _| w.sidebar_hidden()));
    }

    #[gpui_kit::test]
    fn the_planned_windows_open_in_order_with_their_panes(cx: &mut TestAppContext) {
        let _vault = setup(cx);
        let mut two = Layout::default();
        two.open("B.md");
        let at = b(0., 0., 900., 700.);
        let plan = vec![
            Opening {
                vault: Some(crate::workspace::windows::VAULT.into()),
                bounds: at,
                display: None,
                restore: None,
            },
            Opening {
                vault: Some(crate::workspace::windows::VAULT.into()),
                bounds: at,
                display: None,
                restore: Some((two, true)),
            },
        ];
        let before = cx.update(|cx| cx.windows().len());
        let task = cx.update(|cx| open_planned(plan, cx));
        cx.run_until_parked();
        drop(task);
        let shells: Vec<Entity<Shell>> = cx.update(|cx| {
            cx.global::<Shells>()
                .0
                .iter()
                .filter_map(WeakEntity::upgrade)
                .collect()
        });
        assert_eq!(cx.update(|cx| cx.windows().len()), before + 2);
        let ws = |s: &Entity<Shell>, cx: &mut TestAppContext| {
            s.read_with(cx, |s, _| s.workspace().cloned()).unwrap()
        };
        let second = ws(&shells[1], cx);
        let paths = second.read_with(cx, |w, _| w.layout().paths().join(","));
        assert_eq!(paths, "B.md", "the saved panes, not the vault's first note");
        assert!(second.read_with(cx, |w, _| w.sidebar_hidden()));
        assert!(
            ws(&shells[0], cx).read_with(cx, |w, cx| w.is_main(cx)),
            "the first is the main one"
        );
    }

    #[gpui_kit::test]
    fn a_closed_window_leaves_the_session_but_the_last_one_stays(cx: &mut TestAppContext) {
        let _vault = setup(cx);
        let (wa, _a) = window(cx);
        let (wb, _b) = window(cx);
        let saved =
            |cx: &mut TestAppContext| cx.update(|cx| cx.global::<Saved>().app.windows.len());
        cx.update(|cx| save_session(None, cx));
        assert_eq!(saved(cx), 2);
        let close = |w: WindowHandle<Shell>, cx: &mut TestAppContext| {
            assert!(VisualTestContext::from_window(w.into(), cx).simulate_close());
            // The test window only asks; the app removes a window that may close.
            w.update(cx, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
        };
        close(wa, cx);
        assert_eq!(saved(cx), 1, "the closed window goes");
        // A window on no vault does not count as another window.
        let empty = cx.add_window(|window, cx| Shell::new(None, None, window, cx));
        close(wb, cx);
        assert_eq!(
            saved(cx),
            1,
            "the last vault window stays for the next start"
        );
        cx.update(|cx| save_session(None, cx));
        assert_eq!(
            saved(cx),
            1,
            "a quit with no vault window keeps the session"
        );
        close(empty, cx);
        assert_eq!(saved(cx), 1, "a window on no vault keeps the session");
    }

    #[gpui_kit::test]
    fn the_running_app_saves_its_windows_now_and_then(cx: &mut TestAppContext) {
        let _vault = setup(cx);
        let (_w, ws) = window(cx);
        ws.update(cx, |w, cx| w.open_note("A.md", cx));
        let _keep = cx.update(keep_session);
        let paths = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                cx.global::<Saved>()
                    .app
                    .windows
                    .iter()
                    .map(|w| w.layout.paths().join(","))
                    .collect::<Vec<_>>()
            })
        };
        assert!(paths(cx).is_empty());
        cx.executor().advance_clock(SESSION_EVERY);
        cx.run_until_parked();
        assert_eq!(paths(cx), ["A.md"]);
        ws.update(cx, |w, cx| w.open_note("B.md", cx));
        cx.executor().advance_clock(SESSION_EVERY);
        cx.run_until_parked();
        assert_eq!(paths(cx), ["A.md,B.md"], "a change saves at the next tick");
    }

    #[gpui_kit::test]
    fn only_a_run_that_is_not_scripted_saves_its_windows_now_and_then(cx: &mut TestAppContext) {
        let _vault = setup(cx);
        let opening = || Opening {
            vault: Some(crate::workspace::windows::VAULT.into()),
            bounds: b(0., 0., 900., 700.),
            display: None,
            restore: None,
        };
        let saved =
            |cx: &mut TestAppContext| cx.update(|cx| cx.global::<Saved>().app.windows.len());
        cx.update(|cx| cx.set_global(Scripted));
        let _first = cx.update(|cx| open_planned(vec![opening()], cx));
        cx.run_until_parked();
        cx.executor().advance_clock(SESSION_EVERY);
        cx.run_until_parked();
        assert_eq!(saved(cx), 0, "a scripted run keeps the user's session");
        cx.update(|cx| save_session(None, cx));
        assert_eq!(saved(cx), 0, "also at its quit");
        cx.update(|cx| cx.remove_global::<Scripted>());
        let _second = cx.update(|cx| open_planned(vec![opening()], cx));
        cx.run_until_parked();
        cx.executor().advance_clock(SESSION_EVERY);
        cx.run_until_parked();
        assert_eq!(saved(cx), 2);
    }

    #[gpui_kit::test]
    fn a_window_that_did_not_open_is_named_in_the_first_one(cx: &mut TestAppContext) {
        let _vault = setup(cx);
        let (w, ws) = window(cx);
        let shell = w.update(cx, |_, _, cx| cx.entity()).unwrap();
        let notice = |cx: &mut TestAppContext| ws.read_with(cx, |w, cx| w.notice(cx).map(|n| n.0));
        cx.update(|cx| tell_failed(&shell, 0, cx));
        assert_eq!(notice(cx), None);
        cx.update(|cx| tell_failed(&shell, 2, cx));
        assert_eq!(
            notice(cx).as_deref(),
            Some("2 windows of the last session did not open.")
        );
    }

    #[gpui_kit::test]
    fn a_close_that_waits_on_an_edit_keeps_the_session(cx: &mut TestAppContext) {
        let _vault = setup(cx);
        let (_wa, _a) = window(cx);
        let (wb, b) = window(cx);
        crate::workspace::windows::draw(wb, cx);
        crate::workspace::windows::type_in(&b, "x", cx);
        cx.update(|cx| save_session(None, cx));
        assert!(!VisualTestContext::from_window(wb.into(), cx).simulate_close());
        assert_eq!(
            cx.update(|cx| cx.global::<Saved>().app.windows.len()),
            2,
            "a close that may yet be cancelled saves nothing"
        );
    }

    #[gpui_kit::test]
    fn cmd_1_2_3_switches_tabs_across_tasks_and_notes_without_losing_focus(
        cx: &mut TestAppContext,
    ) {
        let _vault = setup(cx);
        let (win, ws) = window(cx);
        cx.update(crate::actions::bind_keys);
        ws.update(cx, |w, cx| {
            w.open_note("A.md", cx);
            w.open_note(crate::tasks_view::TasksKind::Today.path(), cx);
            w.open_note("B.md", cx);
            w.select_tab(1, cx);
        });
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("A.md")
        );

        vcx.simulate_keystrokes("cmd-2");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some(crate::tasks_view::TasksKind::Today.path())
        );

        vcx.simulate_keystrokes("cmd-3");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("B.md"),
            "cmd-3 must still work after switching onto a Tasks tab"
        );

        vcx.simulate_keystrokes("cmd-1");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            ws.read_with(&vcx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("A.md"),
            "cmd-1 must switch back to tab 1"
        );
    }

    #[test]
    fn vault_monogram_formats_multi_word_and_single_word_names() {
        assert_eq!(vault_monogram(std::path::Path::new("rnote-ext-demo")), "RE");
        assert_eq!(vault_monogram(std::path::Path::new("notes")), "NO");
        assert_eq!(vault_monogram(std::path::Path::new("")), "V");
    }

    #[gpui_kit::test]
    fn vault_rail_auto_shows_with_two_vaults_and_toggles_via_action(cx: &mut TestAppContext) {
        let (win, _ws) = window_at(1280.0, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        assert!(
            vcx.debug_bounds("vault-rail").is_none(),
            "hidden with 1 vault"
        );

        vcx.update(|window, cx| {
            cx.global_mut::<Saved>().app.recent =
                vec!["/vault".into(), "/tmp/rnote-ext-demo".into()];
            window.draw(cx).clear(cx);
        });
        assert!(
            vcx.debug_bounds("vault-rail").is_some(),
            "visible with 2 vaults"
        );

        vcx.dispatch_action(crate::actions::ToggleVaultRail);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            vcx.debug_bounds("vault-rail").is_none(),
            "ToggleVaultRail hides it"
        );

        vcx.dispatch_action(crate::actions::ToggleVaultRail);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            vcx.debug_bounds("vault-rail").is_some(),
            "ToggleVaultRail shows it again"
        );
    }
}
