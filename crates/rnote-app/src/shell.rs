//! The window's root view: the sidebar and the panes of one vault, and the
//! window-wide actions.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, AnyWindowHandle, App, AsyncApp, Bounds, Context, DisplayId, Div, Entity,
    EntityId, FocusHandle, Focusable, FontWeight, Global, ModifiersChangedEvent, MouseButton,
    NavigationDirection, PathPromptOptions, Pixels, Point, SharedString, Size, Subscription, Task,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, div, point, px,
    size,
};

use crate::actions::{
    self, FocusEditor, FocusRightPanel, FocusSidebar, ImportBoard, InsertTemplate, MoveTabToWindow,
    NewNote, OpenExtPane, OpenFinder, OpenRecent, OpenSearch, OpenVault, RunExtCommand,
    ToggleSettings,
};
use crate::commands::{self, When};
use crate::context_menu::ContextMenu;
use crate::drawn::{Painter, Part, SkinOpens};
use crate::dress::hint;
use crate::editor::flame::{FlameEvent, FlamePlot};
use crate::finder::{Command, Finder, FinderEvent};
use crate::fonts::tabular;
use crate::frame;
use crate::graph_view::GRAPH_PATH;
use crate::panel::{PANEL_W, RightPanel, RightPanelEvent};
use crate::settings_view::{self, SettingsEvent, SettingsView, kept_texts, vault_of};
use crate::sidebar::{Bare, Sidebar};
use crate::smoke;
use crate::state::{Saved, SavedWindow};
use crate::style::{
    BANNER_H, HEADER_H, LIGHTS_END, MEDIUM, ROW_INSET, SIDEBAR_W, TAB_PAD, TRAFFIC_LIGHTS,
    UNDERLINE, sidebar_docked,
};
use crate::theme::{self, Color, Look, Skin, fill, tint, window_font};
use crate::updates;
use crate::vault::{self, EngineHandle, Vault};
use crate::workspace::layout::{Axis, Dir, Layout, PANE_MIN_W};
use crate::workspace::{Draft, EdKey, SkinLayout, Walk, Workspace, WorkspaceEvent, sidebar_beside};
use rnote_client::script::theme::{NodeStyle, SkinNode};
use rnote_client::script::{CommandKeys, PaneSpec, PanelSide, StatusAlign, ToScript};

mod run;
mod vaults;

pub use run::on_actions;
use run::templates;

const DRAWER_H: f32 = 220.0;
const STATUS_H: f32 = 24.0;
const VAULT_RAIL_W: f32 = 36.0;
/// Under this width a skin hears that the window is narrow.
const NARROW: f32 = 900.0;
pub const WIDE: f32 = 1200.0;
const RAIL_BTN: f32 = 26.0;
const RAIL_PAD_B: f32 = 8.0;
const RAIL_GAP: f32 = 6.0;
/// The corner of the content beside the vault bar. It ends before the boxes of the sidebar.
const RAIL_ROUND: f32 = ROW_INSET + 1.0;

/// The most agents that a skin gets.
const MAX_PARTY: usize = 8;

struct Open {
    vault: Entity<Vault>,
    sidebar: Entity<Sidebar>,
    workspace: Entity<Workspace>,
    right_panel: Entity<RightPanel>,
    /// The flamegraph over the whole window, with the tab that it is from.
    flame: Option<(Entity<FlamePlot>, Subscription, Option<String>)>,
    _subs: Vec<Subscription>,
}

pub struct Shell {
    window: AnyWindowHandle,
    open: Option<Open>,
    /// The Cmd+K box while it is open, and where the keyboard was before it.
    finder: Option<(Entity<Finder>, Subscription, Option<FocusHandle>)>,
    /// The menu of a vault in the bar.
    menu: Option<(Entity<ContextMenu>, Subscription)>,
    /// The settings while they show over the notes, and where the keyboard was.
    settings: Option<(Entity<SettingsView>, Subscription, Option<FocusHandle>)>,
    /// Settings that closed, until their last write is done.
    leaving: Vec<(Entity<SettingsView>, Subscription)>,
    /// Workspaces of vaults this window left, until their last edits are saved.
    closing: Vec<(Entity<Workspace>, Subscription)>,
    /// The drafts the last close warned about, and a close is on its way.
    close: Attempt,
    focus: FocusHandle,
    marked: bool,
    /// The right panel shows beside the panes: closed until Cmd+Option+\ or Cmd+Option+3.
    right_panel_open: bool,
    /// A skin draws the buttons of the window itself.
    hides_lights: bool,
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
    /// The template files of the vault, for the File menu.
    templates: Vec<String>,
    /// The window's place on its display, kept for the next start.
    bounds: Bounds<Pixels>,
    /// The uuid of the window's display.
    display: Option<String>,
    _appearance: Subscription,
    _moved: Subscription,
    _moved_screen: Subscription,
    _active: Subscription,
    _focus_lost: Subscription,
    _buttons: Subscription,
}

/// How long a quit, a window close or a tab move waits for unsaved edits to reach the disk.
const SAVE_WAIT: Duration = Duration::from_secs(5);
const SAVE_POLL: Duration = Duration::from_millis(50);
const SAVE_POLLS: u128 = SAVE_WAIT.as_millis() / SAVE_POLL.as_millis();

/// What a tab move shows when the tab's edits cannot save first.
pub const MOVE_UNSAVED: &str = "Move the tab after its edits are saved.";

/// How far right and down a moved tab's window opens from the window it left, in px.
const MOVED_OFFSET: f32 = 32.0;

/// Set in a scripted run (`--smoke`, `--bench`, `--shot`): no window takes the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scripted {
    /// See-through on macOS, so the user does not notice it.
    Clear,
    /// Past the corner of the screen on macOS, where `screencapture -l` still gets a picture.
    Corner,
    /// Above the other windows, for a user who wants to look.
    Shown,
}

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
        // Else macOS keeps the clicks in the header, to move the window.
        app_owns_titlebar_drag: true,
        window_min_size: Some(size(px(MIN_W), px(MIN_H))),
        // A scripted run must not take the keyboard from whatever the user types in.
        focus: !scripted,
        show: !(scripted && cfg!(target_os = "macos")),
        // gpui stops drawing a covered window, and an unfocused one sits under
        // the user's windows; a pop-up floats above them without the keyboard.
        kind: if scripted {
            WindowKind::PopUp
        } else {
            WindowKind::Normal
        },
        // The desktop finds the icon by the file `packaging/linux/<this name>.desktop`.
        app_id: Some("io.github.rslib.rnote".into()),
        ..Default::default()
    }
}

/// The size of a window that no other one gives a size.
pub const FRESH_SIZE: (f32, f32) = (1280.0, 820.0);

/// A window of `size` in the middle of the main display.
pub fn fresh_bounds((w, h): (f32, f32), cx: &App) -> Bounds<Pixels> {
    Bounds::centered(None, size(px(w), px(h)), cx)
}

/// Asks for the folder of a vault. None when the user cancels.
fn ask_vault(cx: &App) -> impl Future<Output = Option<String>> + use<> {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Open".into()),
    });
    async move {
        let paths = picked.await.ok()?.ok()??;
        Some(paths.first()?.to_string_lossy().into_owned())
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
    let run = cx.try_global::<Scripted>().copied();
    let scripted = run.is_some();
    let options = window_options(bounds, display, scripted);
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        // The mouse of the user would make it draw at rest.
        if scripted {
            window.set_input_region(Some(&[]));
        }
        #[cfg(target_os = "macos")]
        if let Some(run) = run.filter(|_| !crate::preview::is_on(cx)) {
            crate::quiet::show(window, run, cx);
        }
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
/// `at`, where a drag of the tab let go. `grip` is a point on that tab in the new
/// window. `at` counts from the source window's `display`, as gpui places windows; the new
/// window opens on that display, moved in to stay on it.
pub fn drop_tab_to_window(
    source: Entity<Workspace>,
    key: EdKey,
    at: Point<Pixels>,
    grip: Point<Pixels>,
    size: Size<Pixels>,
    display: Option<(DisplayId, Bounds<Pixels>)>,
    cx: &mut App,
) {
    let bounds = dropped_bounds(size, at, grip, display.map(|d| d.1));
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

/// The window of a dropped tab: `size`, with the pointer `at` over the `grip` of its tab,
/// moved in to stay on `display`.
fn dropped_bounds(
    size: Size<Pixels>,
    at: Point<Pixels>,
    grip: Point<Pixels>,
    display: Option<Bounds<Pixels>>,
) -> Bounds<Pixels> {
    let mut origin = at - grip;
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

/// Loads the scripts of all open vaults after a change of the config of all vaults.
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
            workspace.update(cx, |w, cx| {
                w.load_scripts(ToScript::ConfigWritten, true, cx)
            });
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
    leave(None, cx);
}

/// As [`quit`], and then rnote starts as the version that waits. A note that cannot save
/// keeps this one open. `end` is the end of its countdown.
pub fn quit_to_update(end: Instant, cx: &mut App) {
    leave(Some(end), cx);
}

fn leave(to_update: Option<Instant>, cx: &mut App) {
    let attempt = &mut cx.default_global::<QuitAttempt>().0;
    if attempt.busy {
        // Its countdown is over, and the arrow can start a new one.
        if to_update.is_some() {
            updates::stop_restart(cx);
        }
        return;
    }
    attempt.busy = true;
    let warned = attempt.warned.clone();
    let shells: Vec<WeakEntity<Shell>> = cx.default_global::<Shells>().0.clone();
    for shell in shells.iter().filter_map(|s| s.upgrade()) {
        shell.update(cx, |s, cx| {
            if !s.close.busy {
                s.clear_pdf_refusals(cx);
            }
        });
    }
    lock_for_quit(&shells, cx);
    cx.spawn(async move |cx| {
        let mut shells = shells;
        cx.update(|cx| save_all_settings(&shells, cx));
        let mut saved = settle(cx, |cx| edits_in(&shells, cx)).await;
        if cx.update(|cx| crate::vault::remember::writes_pending(cx)) {
            finish_passwords(cx).await;
            // The user can have typed or opened a window since.
            cx.update(|cx| {
                shells = cx.default_global::<Shells>().0.clone();
                lock_for_quit(&shells, cx);
                save_all_settings(&shells, cx);
            });
            saved = settle(cx, |cx| edits_in(&shells, cx)).await;
        }
        let refused = cx.update(|cx| {
            let refused = shells.iter().filter_map(|s| s.upgrade());
            let refused = refused.into_iter().any(|s| s.read(cx).was_refused(cx));
            if refused {
                cx.default_global::<QuitAttempt>().0.busy = false;
                updates::stop_restart(cx);
            }
            refused
        });
        if refused {
            return;
        }
        let left = cx.update(|cx| drafts_in(&shells, cx));
        if saved || to_update.is_none() && warned_of(&left, warned.as_ref()) {
            cx.update(|cx| {
                save_session(None, cx);
                if smoke::armed(cx) {
                    smoke::mark(cx, "quit");
                } else if to_update.is_some_and(|end| !updates::restarts_at(end, cx)) {
                    // The user stopped it while the notes were saved.
                    cx.default_global::<QuitAttempt>().0.busy = false;
                } else if to_update.is_some() {
                    match updates::change(cx) {
                        Ok(program) => {
                            cx.set_restart_path(program);
                            cx.restart();
                        }
                        Err(why) => {
                            cx.default_global::<QuitAttempt>().0.busy = false;
                            updates::not_updated(why, cx);
                        }
                    }
                } else {
                    updates::before_quit(cx);
                    cx.quit();
                }
            });
            return;
        }
        cx.update(|cx| {
            updates::stop_restart(cx);
            let attempt = &mut cx.default_global::<QuitAttempt>().0;
            let then = if to_update.is_some() {
                "Save them, then update rnote again.".to_string()
            } else {
                attempt.warned = Some(left.iter().map(|d| d.id).collect());
                let keys = commands::spell("secondary-q", cx);
                format!("Press {keys} again to quit without them.")
            };
            for s in &shells {
                s.update(cx, |s, cx| s.warn_unsaved(&then, cx)).ok();
            }
            cx.default_global::<QuitAttempt>().0.busy = false;
        });
    })
    .detach();
}

fn save_all_settings(shells: &[WeakEntity<Shell>], cx: &mut App) {
    for shell in shells.iter().filter_map(|s| s.upgrade()) {
        let window = shell.read(cx).window;
        let save = |_, window: &mut Window, cx: &mut App| {
            shell.update(cx, |s, cx| s.save_settings(window, cx));
        };
        window.update(cx, save).ok();
    }
}

fn lock_for_quit(shells: &[WeakEntity<Shell>], cx: &mut App) {
    for s in shells {
        s.update(cx, |s, cx| {
            s.with_workspace(cx, Workspace::lock_for_quit);
            s.flush(cx)
        })
        .ok();
    }
}

/// Gives the Keychain up to `SAVE_WAIT`, as its question can stay open for good. The next
/// start removes what is half done.
async fn finish_passwords(cx: &mut AsyncApp) {
    for _ in 0..SAVE_POLLS {
        if !cx.update(|cx| crate::vault::remember::writes_pending(cx)) {
            return;
        }
        cx.background_executor().timer(SAVE_POLL).await;
    }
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
    for _ in 0..SAVE_POLLS {
        let (drafts, saving) = cx.update(|cx| edits(cx));
        if !drafts || !saving {
            return !drafts;
        }
        cx.background_executor().timer(SAVE_POLL).await;
    }
    !cx.update(|cx| edits(cx)).0
}

/// True when the window can close now. Else its edits save first, and then it closes.
fn may_close(me: &WeakEntity<Shell>, window: &mut Window, cx: &mut App) -> bool {
    let Some(shell) = me.upgrade() else {
        return true;
    };
    if shell.read(cx).close.busy {
        return false;
    }
    shell.update(cx, |s, cx| {
        if !cx.try_global::<QuitAttempt>().is_some_and(|q| q.0.busy) {
            s.clear_pdf_refusals(cx);
        }
        s.save_settings(window, cx);
    });
    if shell.read(cx).was_refused(cx) {
        return false;
    }
    shell.update(cx, |s, cx| s.with_workspace(cx, Workspace::lock_window));
    let waits = |cx: &App| cx.windows().len() <= 1 && crate::vault::remember::writes_pending(cx);
    if !(shell.read(cx).has_drafts(cx) || waits(cx)) {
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
        let edits = |cx: &App| edits_in(std::slice::from_ref(&me), cx);
        let mut saved = settle(cx, edits).await;
        // Read after that wait, as another window can have closed since.
        if cx.update(|cx| waits(cx)) {
            finish_passwords(cx).await;
            let save = |_, window: &mut Window, cx: &mut App| {
                let save = |s: &mut Shell, cx: &mut Context<Shell>| {
                    s.save_settings(window, cx);
                    s.with_workspace(cx, Workspace::lock_window);
                    s.flush(cx);
                };
                me.update(cx, save).ok();
            };
            win.update(cx, save).ok();
            saved = settle(cx, edits).await;
        }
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
        let mut shown = None;
        let moved = cx.observe_window_bounds(window, move |this, window, cx| {
            this.bounds = window.bounds();
            this.display = display_uuid(window, cx);
            let now = Some((window.is_fullscreen(), this.shows_sidebar(window, cx)));
            if shown != now {
                shown = now;
                this.sync_menus(window, cx);
            }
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
                this.sync_menus(window, cx);
            }
            if !window.is_window_active()
                && let Some(ws) = this.workspace().cloned()
            {
                ws.update(cx, |w, cx| w.drop_peek(cx));
            }
        });
        // A skin can take away the part that has the keyboard, and no shortcut works without a focus.
        let focus_lost = cx.on_focus_lost(window, |this, window, cx| {
            let drawn = this.workspace().map(|w| w.read(cx).drawn.clone());
            if drawn.is_some_and(|drawn| drawn.read(cx).has_any(cx)) {
                this.restore_focus(window, cx);
                // The window draws now, and a new focus asks for no frame then.
                window.defer(cx, |window, _| window.refresh());
            }
        });
        let me = cx.entity().downgrade();
        let shells = &mut cx.default_global::<Shells>().0;
        shells.retain(|s| s.upgrade().is_some());
        shells.push(me.clone());
        let buttons = cx.observe_button_layout_changed(window, |_, window, _| window.refresh());
        window.on_window_should_close(cx, move |window, cx| may_close(&me, window, cx));
        let mut shell = Shell {
            window: window.window_handle(),
            open: None,
            finder: None,
            menu: None,
            settings: None,
            leaving: Vec::new(),
            closing: Vec::new(),
            close: Attempt::default(),
            focus: cx.focus_handle(),
            marked: false,
            right_panel_open: false,
            hides_lights: false,
            bottom_panel_open: false,
            bottom_tab: None,
            overlay: false,
            vault_rail_override: None,
            overlay_note: None,
            templates: Vec::new(),
            bounds: window.bounds(),
            display: display_uuid(window, cx),
            _appearance: appearance,
            _moved: moved,
            _moved_screen: moved_screen,
            _active: active,
            _focus_lost: focus_lost,
            _buttons: buttons,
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
        self.open
            .iter()
            .map(|o| &o.workspace)
            .chain(self.closing.iter().map(|(w, _)| w))
    }

    fn clear_pdf_refusals(&self, cx: &mut App) {
        for w in self.workspaces() {
            w.update(cx, |w, _| w.pdf_refusal = None);
        }
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        let all: Vec<Entity<Workspace>> = self.workspaces().cloned().collect();
        for w in all {
            w.update(cx, |w, cx| w.flush_all(cx));
        }
    }

    fn has_drafts(&self, cx: &App) -> bool {
        self.saves_settings(cx)
            || self.unsaved_code(cx).next().is_some()
            || self.workspaces().any(|w| w.read(cx).has_drafts(cx))
    }

    fn panes(&self) -> impl Iterator<Item = &Entity<SettingsView>> {
        self.settings
            .iter()
            .map(|s| &s.0)
            .chain(self.leaving.iter().map(|s| &s.0))
    }

    /// The texts of `config.ts` that are typed and not in their file. The end of the app loses
    /// the kept ones of all vaults too, and it comes with a quit or with the last window.
    fn unsaved_code(&self, cx: &App) -> impl Iterator<Item = Draft> {
        let quits = cx.try_global::<QuitAttempt>().is_some_and(|q| q.0.busy);
        let ends = quits || cx.windows().len() <= 1;
        let kept = kept_texts(cx).filter(move |_| ends);
        let kept = kept.map(|(path, id)| Draft {
            id,
            name: vault_of(path).map_or("config.ts".into(), |v| format!("config.ts of {v}")),
        });
        kept.chain(self.typed_code(cx))
    }

    /// The texts of `config.ts` in the settings of this window that are not in their file.
    fn typed_code(&self, cx: &App) -> impl Iterator<Item = Draft> {
        let typed = self.panes().flat_map(|pane| pane.read(cx).unsaved_code());
        typed.map(|id| Draft {
            id,
            name: "config.ts".into(),
        })
    }

    fn saves_settings(&self, cx: &App) -> bool {
        self.panes().any(|pane| pane.read(cx).is_saving())
    }

    /// Starts to write what is typed in the settings, before the window goes.
    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leaving.retain(|(pane, _)| pane.read(cx).is_saving());
        if let Some((view, ..)) = &self.settings {
            view.update(cx, |view, cx| view.save_all(window, cx));
        }
    }

    fn was_refused(&self, cx: &App) -> bool {
        self.panes().any(|pane| pane.read(cx).has_failed())
            || self.workspaces().any(|w| w.read(cx).pdf_refusal.is_some())
    }

    /// True while some edit can still reach the disk without the user.
    fn saving(&self, cx: &App) -> bool {
        self.saves_settings(cx) || self.workspaces().any(|w| w.read(cx).saving(cx))
    }

    fn drafts(&self, cx: &App) -> Vec<Draft> {
        let notes = self.workspaces().flat_map(|w| w.read(cx).drafts(cx));
        let settings = self.settings_drafts(cx);
        notes.chain(settings).chain(self.unsaved_code(cx)).collect()
    }

    fn settings_drafts(&self, cx: &App) -> impl Iterator<Item = Draft> {
        self.panes().filter_map(|pane| {
            let left = pane.read(cx).edits_left() as u64;
            (left > 0).then(|| Draft {
                id: (pane.entity_id(), left),
                name: "the settings".into(),
            })
        })
    }

    /// Names what has unsaved edits in this window's notice line.
    pub(crate) fn warn_unsaved(&mut self, then: &str, cx: &mut Context<Self>) {
        self.tell_unsaved(self.drafts(cx), then, cx);
    }

    fn tell_unsaved(&mut self, drafts: Vec<Draft>, then: &str, cx: &mut Context<Self>) {
        let mut names: Vec<String> = drafts.into_iter().map(|d| d.name).collect();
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

    /// Takes the open vault from the window. Its edits still save behind it. Returns whether its
    /// sidebar was hidden, and why a PDF refused an edit.
    fn leave_open(&mut self, cx: &mut Context<Self>) -> (Option<bool>, Option<String>) {
        let mut hidden = None;
        let mut refusal = None;
        if let Some(old) = self.open.take() {
            hidden = Some(old.workspace.read(cx).sidebar_hidden());
            old.workspace.update(cx, |w, cx| {
                if !self.close.busy && !cx.try_global::<QuitAttempt>().is_some_and(|q| q.0.busy) {
                    w.pdf_refusal = None;
                }
                w.flush_all(cx);
                w.leave(cx);
            });
            refusal = old.workspace.read(cx).pdf_refusal.clone();
            if old.workspace.read(cx).has_drafts(cx) || refusal.is_some() {
                let mut told = refusal.clone();
                let sub = cx.observe(&old.workspace, move |s, w, cx| {
                    if !w.read(cx).has_drafts(cx) {
                        cx.notify();
                    }
                    if let Some(msg) = &w.read(cx).pdf_refusal
                        && told.as_ref() != Some(msg)
                    {
                        told = Some(msg.clone());
                        s.tell(msg.clone(), cx);
                    }
                });
                self.closing.push((old.workspace, sub));
            }
        }
        (hidden, refusal)
    }

    /// Shows the vault at `path` in this window: the vault another window shows on
    /// that folder, else a new one. A new window shows `note` as its one tab with the
    /// sidebar hidden, else the vault's first note when another window is the main one.
    pub fn open_vault(
        &mut self,
        path: String,
        note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(window, cx);
        let (hidden, refusal) = self.leave_open(cx);
        let hidden = hidden.unwrap_or(note.is_some());
        let left = self.closing.iter().position(|(w, _)| {
            vault::folder_key(&w.read(cx).vault().read(cx).path) == vault::folder_key(&path)
        });
        let workspace = match left {
            Some(i) => {
                let (w, _) = self.closing.remove(i);
                w.update(cx, |w, cx| {
                    w.join(cx);
                    w.focus_note = true;
                });
                w
            }
            None => {
                let vault = vault::open(path, cx);
                let w = cx.new(|cx| Workspace::new(vault, cx));
                // The vault's first tree came before this window; the main one keeps its layout.
                w.update(cx, |w, cx| match note {
                    Some(note) => w.open_note(&note, cx),
                    None if !w.is_main(cx) => w.open_first_plain(cx),
                    None => {}
                });
                w
            }
        };
        workspace.update(cx, |w, cx| w.set_sidebar_hidden(hidden, cx));
        let vault = workspace.read(cx).vault().clone();
        vault.update(cx, |v, cx| v.touch_recent(cx));
        let sidebar = cx.new(|cx| Sidebar::new(vault.clone(), workspace.clone(), cx));
        let mut files = None;
        let title = cx.observe_in(&vault, window, move |this, v, window, cx| {
            let now = v.read(cx);
            window.set_window_title(&now.title());
            let dir = &now.config.templates_dir;
            if files
                .as_ref()
                .is_none_or(|(rev, was)| *rev != now.tree_rev || was != dir)
            {
                files = Some((now.tree_rev, dir.clone()));
                this.templates = templates(now);
                this.sync_menus(window, cx);
            }
        });
        let (mut shown, mut pane) = (None, workspace.read(cx).focused_pane());
        let note = cx.observe_in(&workspace, window, move |this, w, window, cx| {
            let w = w.read(cx);
            let now = w.current();
            if now == shown.as_deref() && w.focused_pane() == pane {
                return;
            }
            (shown, pane) = (now.map(str::to_string), w.focused_pane());
            if this.overlay && shown != this.overlay_note {
                this.overlay = false;
                cx.notify();
            }
            this.sync_menus(window, cx);
        });
        let reveal = cx.subscribe_in(&workspace, window, Self::on_workspace_event);
        let right_panel = cx.new(|cx| RightPanel::new(vault.clone(), workspace.clone(), cx));
        let panel_events = cx.subscribe_in(&right_panel, window, Self::on_panel_event);
        let drawn = workspace.read(cx).drawn.clone();
        let opens = cx.subscribe_in(&drawn, window, |this, _, open: &SkinOpens, window, cx| {
            // The file can be gone since the last frame.
            let vault = this.open.as_ref().map(|o| o.vault.read(cx));
            if vault.is_some_and(|v| v.has_note(&open.0)) {
                this.show_notes(window, cx);
                this.with_workspace(cx, |w, cx| w.open_note(&open.0, cx));
            }
        });
        window.set_window_title(&vault.read(cx).title());
        self.templates = templates(vault.read(cx));
        crate::shot::start(vault.clone(), workspace.clone(), cx);
        crate::preview::start(vault.clone(), workspace.clone(), window, cx);
        self.open = Some(Open {
            vault,
            sidebar,
            workspace,
            right_panel,
            flame: None,
            _subs: vec![title, note, reveal, panel_events, opens],
        });
        if let Some(msg) = refusal {
            self.tell(msg, cx);
        }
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
            for p in saved.app.rail() {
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

    fn vault_rail(
        &self,
        is_skinned: bool,
        p: Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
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
                let (tip, menu_of) = (raw.clone(), raw.clone());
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
                    .tooltip(move |window, cx| hint(tip.clone(), window, cx))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            this.vault_menu(menu_of.clone(), press, window, cx);
                        }),
                    )
                    .when(is_active, |d| {
                        d.bg(tint(p.text, 0.06)).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!is_active, |d| {
                        d.text_color(fill(p.muted))
                            .hover(move |s| s.bg(tint(p.text, 0.04)).text_color(fill(p.text)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_vault(raw.clone(), None, window, cx);
                            }))
                    })
                    .child(label);
                h_flex().w_full().justify_center().child(btn)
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
            .hover(move |s| s.bg(tint(p.text, 0.04)).text_color(fill(p.text)))
            .tooltip(|window, cx| hint("Open vault", window, cx))
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(OpenVault), cx);
            })
            .child("+");
        let line = |d: Div| d.border_r_1().border_color(fill(p.line));
        // The buttons of the window are wider than the bar, so the line starts under them.
        let is_wider = LIGHTS_END.max(frame::room(window, cx).left) > VAULT_RAIL_W;
        let is_under = is_wider && !self.hides_lights && !window.is_fullscreen();
        // Without a skin the line comes from `rail_corner`.
        Some(
            v_flex()
                .debug_selector(|| "vault-rail".into())
                .w(px(VAULT_RAIL_W))
                .h_full()
                .flex_none()
                .bg(fill(p.page))
                .map(|d| frame::round(d, self.at_left(cx), window, cx))
                .child(frame::drag_row(
                    div()
                        .w_full()
                        .flex_none()
                        .h(px(HEADER_H))
                        .when(is_skinned && !is_under, line),
                    window,
                ))
                .child(
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .when(is_skinned, line)
                        .when(is_skinned && is_under, |d| d.border_t_1())
                        .pt(px(RAIL_GAP))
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
                        .child(add),
                )
                .into_any_element(),
        )
    }

    /// The line around the content, from the vault bar to the line under the header, with a
    /// corner `round` px round over `ground`.
    fn rail_corner(round: f32, p: Skin, ground: Color) -> Div {
        div()
            .absolute()
            .left(px(VAULT_RAIL_W - 1.0))
            .top(px(HEADER_H - 1.0))
            .bottom_0()
            .w(px(RAIL_ROUND))
            .when(round > 0.0, |d| {
                d.child(
                    div().size(px(round)).bg(fill(p.page)).child(
                        div()
                            .size_full()
                            .bg(fill(ground))
                            .border_t_1()
                            .border_l_1()
                            .border_color(fill(p.line))
                            .rounded_tl(px(round)),
                    ),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(round))
                    .bottom_0()
                    .left_0()
                    .w(px(1.0))
                    .bg(fill(p.line)),
            )
    }

    fn sync_panel_state(&self, window: &Window, cx: &mut Context<Self>) {
        if let Some(o) = &self.open {
            let sidebar_open = self.shows_sidebar(window, cx);
            let right_panel_open = self.right_panel_open;
            o.workspace.update(cx, |w, _| {
                w.set_panel_state(sidebar_open, right_panel_open);
            });
        }
        self.sync_menus(window, cx);
    }

    fn shows_sidebar(&self, window: &Window, cx: &App) -> bool {
        let avail_w = frame::inside(window).size.width.as_f32() - self.vault_rail_width(cx);
        self.overlay || sidebar_beside(avail_w, self.sidebar_hidden(cx))
    }

    /// True when the user hid the sidebar of this window on a wide window.
    fn sidebar_hidden(&self, cx: &App) -> bool {
        self.open
            .as_ref()
            .is_some_and(|o| o.workspace.read(cx).sidebar_hidden())
    }

    /// Cmd+Shift+S or the sidebar button: hides or shows the sidebar beside the page on a
    /// wide window, opens or closes it over the page on a narrow one.
    pub(crate) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let avail_w = frame::inside(window).size.width.as_f32() - self.vault_rail_width(cx);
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
        let avail_w = frame::inside(window).size.width.as_f32() - self.vault_rail_width(cx);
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
            WorkspaceEvent::Sealed => {
                self.close_finder(window, cx);
                if let Some(open) = &self.open {
                    open.sidebar.update(cx, Sidebar::clear_search_results);
                }
            }
            WorkspaceEvent::Scripts { .. } => {}
            WorkspaceEvent::Theme => {
                // A skin can come while it is off, which changes a command and no color.
                self.sync_menus(window, cx);
                cx.notify();
            }
            WorkspaceEvent::FullFlame(flame) => {
                self.close_flame(window, cx);
                if let Some(flame) = flame {
                    self.show_flame(flame, window, cx);
                }
            }
            WorkspaceEvent::LookAtOffer(id) => {
                self.show_settings(window, cx, |view, window, cx| {
                    view.look_at(*id, window, cx);
                });
            }
            WorkspaceEvent::RevealFolder(folder) => {
                self.show_sidebar(window, cx);
                if let Some(o) = &self.open {
                    o.sidebar.update(cx, |s, cx| s.reveal(folder, window, cx));
                }
            }
            WorkspaceEvent::SetSidebar(open) => {
                let avail_w = frame::inside(window).size.width.as_f32() - self.vault_rail_width(cx);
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
    fn bottom_drawer(
        &self,
        p: Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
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
                .map(|d| frame::round(d, frame::BOTTOM, window, cx))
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

    /// The `status` items at the left and the right; none when there are none.
    fn status_items(&self, p: Skin, cx: &App) -> Option<Div> {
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
                .overflow_hidden()
                .justify_between()
                .text_size(px(p.sizes.small()))
                .child(side(StatusAlign::Left))
                .child(side(StatusAlign::Right)),
        )
    }

    /// The corners at the left of what is over the status bar.
    fn at_left(&self, cx: &App) -> frame::At {
        let has_status = |w: &Entity<Workspace>| !w.read(cx).ext_statuses().is_empty();
        [
            true,
            false,
            false,
            !self.workspace().is_some_and(has_status),
        ]
    }

    fn status_bar(&self, p: Skin, window: &Window, cx: &App) -> Option<AnyElement> {
        let bar = self.status_items(p, cx)?.w_full().h(px(STATUS_H));
        Some(
            bar.flex_none()
                .px(px(TAB_PAD))
                .border_t_1()
                .border_color(fill(p.line))
                .bg(fill(p.page))
                .map(|d| frame::round(d, frame::BOTTOM, window, cx))
                .into_any_element(),
        )
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn hides_lights(&self) -> bool {
        self.hides_lights
    }

    /// Hides the window buttons while a skin draws its own.
    fn sync_lights(&mut self, skin: Option<&SkinNode>, window: &Window, cx: &App) {
        let page = (self.settings.as_ref()).filter(|_| settings_view::fills(window));
        let front = match page {
            Some((settings, ..)) => settings.read(cx).front(cx),
            None => skin,
        };
        let asks = |o: &Open| o.workspace.read(cx).drawn.read(cx).has_question;
        // The sidebar of rnote lies over the skin in a narrow window.
        let has_files = skin.is_some_and(|tree| tree.has_piece("files"));
        let is_over = self.overlay && page.is_none() && !has_files;
        let is_covered = self.flame().is_some() || is_over || self.open.as_ref().is_some_and(asks);
        let has_own = front.is_some_and(|tree| tree.has_command("close-window"));
        let hides = has_own && !is_covered && !window.is_fullscreen();
        #[cfg(target_os = "macos")]
        if self.hides_lights != hides {
            let x = if hides { -200.0 } else { TRAFFIC_LIGHTS.0 };
            window.set_traffic_light_position(point(px(x), px(TRAFFIC_LIGHTS.1)));
        }
        self.hides_lights = hides;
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
        if let Some((f, _, _)) = &self.finder {
            window.focus(&f.focus_handle(cx), cx);
            return;
        }
        let Some(o) = &self.open else {
            return;
        };
        let v = o.vault.read(cx);
        let paths = std::sync::Arc::new(v.files.without_folder(&v.config.attachments_dir));
        let call = self.engine_call(cx);
        let ws = o.workspace.read(cx);
        let mut commands = listed(|when| self.can(when, cx), ws.ext_commands(), cx);
        if self.settings.is_some() {
            commands.retain(|c| !c.action.partial_eq(&ToggleSettings));
        }
        hint_set_keys(&mut commands, ws.ext_keys(), cx);
        commands.extend(pane_commands(ws.ext_pane_specs()));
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

    fn show_flame(
        &mut self,
        flame: &Entity<FlamePlot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.open else {
            return;
        };
        let tab = open.workspace.read(cx).current().map(String::from);
        let view = FlamePlot::full(flame, window, cx);
        let sub = cx.subscribe_in(&view, window, |this, _, _: &FlameEvent, window, cx| {
            this.close_flame(window, cx);
        });
        open.flame = Some((view, sub, tab));
        cx.notify();
    }

    pub(crate) fn flame(&self) -> Option<&Entity<FlamePlot>> {
        Some(&self.open.as_ref()?.flame.as_ref()?.0)
    }

    /// Closes the flamegraph when another tab came up under it, such as one from an agent.
    fn drop_old_flame(&mut self, cx: &App) {
        if let Some(open) = &mut self.open
            && let Some((.., tab)) = &open.flame
            && tab.as_deref() != open.workspace.read(cx).current()
        {
            open.flame = None;
        }
    }

    fn close_flame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let flame = self.open.as_mut().and_then(|o| o.flame.take());
        if let Some((view, ..)) = flame {
            let before = view.read(cx).before();
            let to = before.unwrap_or_else(|| self.focus.clone());
            window.focus(&to, cx);
            cx.notify();
        }
    }

    fn show_finder(&mut self, finder: Entity<Finder>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(window, cx);
        self.close_flame(window, cx);
        if let Some(ws) = self.workspace() {
            let drawn = ws.read(cx).drawn.clone();
            finder.update(cx, |f, cx| f.set_drawn(drawn, cx));
        }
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

    /// Shows the settings over the notes, or closes them.
    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_finder(window, cx);
        self.close_flame(window, cx);
        self.close_menu(window, cx);
        if self.settings.is_some() {
            return self.leave_settings(window, cx);
        }
        self.with_workspace(cx, |w, cx| w.cover(window, cx));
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

    /// Shows the settings, at the page that `go` opens.
    fn show_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut SettingsView, &mut Window, &mut Context<SettingsView>),
    ) {
        if self.settings.is_none() {
            self.toggle_settings(window, cx);
        }
        self.close_finder(window, cx);
        if let Some((view, ..)) = &self.settings {
            view.update(cx, |view, cx| go(view, window, cx));
        }
    }

    /// Closes the settings, unless they refuse a typed text.
    fn leave_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_settings(window, cx);
        match &self.settings {
            Some((view, ..)) if view.read(cx).has_failed() => {
                view.update(cx, |view, _| view.mark_seen());
            }
            Some((view, ..)) if view.update(cx, |view, cx| view.holds_close(window, cx)) => {}
            _ => self.close_settings(window, cx),
        }
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, events, before)) = self.settings.take() else {
            return;
        };
        view.update(cx, |view, cx| view.leave(window, cx));
        self.leaving.push((view, events));
        let mut later = None;
        self.with_workspace(cx, |w, cx| later = w.uncover(cx));
        match later.or(before) {
            Some(before) => window.focus(&before, cx),
            None => self.restore_focus(window, cx),
        }
        cx.notify();
    }

    /// Closes what is over the notes, for an action that works on them.
    pub(crate) fn show_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(window, cx);
        self.close_finder(window, cx);
        self.close_flame(window, cx);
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
        let picked = ask_vault(cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = picked.await {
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

/// Every command Cmd+K can list. Move tab to new window shows only when the focused pane has
/// a tab.
#[cfg(test)]
pub(crate) fn commands(has_tab: bool, ext: &[String], cx: &App) -> Vec<Command> {
    listed(|when| when != When::Tab || has_tab, ext, cx)
}

/// The commands Cmd+K lists that can run, and the ones of the extensions.
fn listed(can: impl Fn(When) -> bool, ext: &[String], cx: &App) -> Vec<Command> {
    let own = commands::in_finder().filter(|row| can(row.when));
    let own = own.map(|row| Command {
        name: row.name.into(),
        key_hint: row
            .keys_on(cx)
            .first()
            .map_or("".into(), |key| commands::spell(key, cx).into()),
        words: row.search_words().into(),
        action: (row.action)(),
    });
    let ext = ext.iter().map(|name| Command {
        name: name.clone().into(),
        key_hint: "".into(),
        words: "".into(),
        action: Box::new(RunExtCommand(name.clone())),
    });
    own.chain(ext).collect()
}

/// Puts the keys that `config.ts` sets into the hints of `commands`.
fn hint_set_keys(commands: &mut [Command], set: &[CommandKeys], cx: &gpui_kit::App) {
    for command in commands {
        if let Some(key) = actions::changed_key(&*command.action, set, cx) {
            command.key_hint = key.into();
        }
    }
}

/// The Cmd+K entries of the extension panes.
fn pane_commands(panes: &[PaneSpec]) -> impl Iterator<Item = Command> {
    panes.iter().map(|p| Command {
        name: format!("Open pane: {}", p.title).into(),
        key_hint: "".into(),
        words: "".into(),
        action: Box::new(OpenExtPane(p.id.clone())),
    })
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

impl Shell {
    /// The window as a skin draws it. The sidebar and the workspace learn their places.
    fn window_skin(
        &self,
        docked: bool,
        notes: bool,
        width: f32,
        cx: &mut App,
    ) -> Option<Rc<SkinNode>> {
        let o = self.open.as_ref().filter(|_| notes)?;
        let ws = o.workspace.read(cx);
        let is_drawn = ws.drawn.read(cx).draws(Part::Window, cx) && !ws.makes_password();
        let tree = is_drawn.then(|| {
            let ws = o.workspace.read(cx);
            let drawn = ws.drawn.clone();
            let key = ws.active_note_key(cx);
            let copy = |cx: &App| o.workspace.read(cx).active_note_copy(cx);
            let (pane, me) = (ws.focused_pane(), o.workspace.downgrade());
            let (done, total) = drawn.update(cx, |d, cx| d.checkboxes(pane, key, &copy, me, cx));
            let ws = o.workspace.read(cx);
            let path = ws.current().unwrap_or_default();
            let v = o.vault.read(cx);
            let agents = v.party().take(MAX_PARTY).map(|p| {
                serde_json::json!({
                    "name": rnote_client::agent_label(&p.agent),
                    "last": p.kind,
                    "title": ws.tab_name(&p.path),
                    "path": p.path,
                })
            });
            let data = serde_json::json!({
                "vault": v.title(),
                "title": if path.is_empty() { String::new() } else { ws.tab_name(path) },
                "path": path,
                "hasSidebar": docked,
                "hasPanel": self.right_panel_open,
                "isNarrow": width < NARROW,
                "isWide": width >= WIDE,
                "agents": agents.collect::<Vec<_>>(),
                "tasks": { "done": done, "total": total },
            });
            drawn.update(cx, |d, cx| d.tree(Part::Window, "", data, cx))
        });
        let tree = tree.flatten();
        let has = |name| tree.as_ref().is_some_and(|tree| tree.has_piece(name));
        let bare = has("files").then(|| Bare {
            has_lists: has("lists"),
        });
        let layout = tree.as_ref().map(|_| SkinLayout {
            has_tabs: has("tabs"),
        });
        if o.sidebar.read(cx).bare() != bare {
            o.sidebar.update(cx, |s, _| s.set_bare(bare));
        }
        if o.right_panel.read(cx).is_placed != has("panel") {
            o.right_panel.update(cx, |p, _| p.is_placed = has("panel"));
        }
        if o.workspace.read(cx).skin_layout() != layout {
            o.workspace.update(cx, |w, _| w.set_skin_layout(layout));
        }
        tree
    }

    /// The tree of the skin with the native parts in it, over a strip that moves the window.
    fn skinned(
        &self,
        o: &Open,
        tree: &SkinNode,
        docked: bool,
        main: AnyElement,
        window: &Window,
        cx: &mut App,
    ) -> AnyElement {
        let p = cx.global::<Look>().skin();
        // A skin that forgets the files still has them.
        // One with a switch can have them in a box that is shut now.
        let has_files = ["files", "before"].iter().any(|name| tree.has_piece(name));
        let is_beside = docked && !has_files && !tree.has_shut_toggle();
        let docked_files = |files: Entity<Sidebar>| div().h_full().flex_none().child(files);
        let questions = o.workspace.update(cx, |w, cx| w.questions(p, cx));
        let mut main = Some(main);
        // A view that is twice on the screen would share its state.
        let mut files = Some(o.sidebar.clone());
        let (mut lists, mut tabs) = (Some(()), Some(()));
        let mut status = self.status_items(p, cx);
        let mut panel = self.right_panel_open.then(|| o.right_panel.clone());
        let mut count = 0;
        let mut piece = |name: &str, style: &NodeStyle, own: Vec<AnyElement>, cx: &mut App| {
            let has_own = !own.is_empty();
            count += 1;
            let id = (SharedString::from(name.to_string()), count as usize);
            let button = |action: fn() -> Box<dyn Action>| {
                h_flex()
                    .id(id.clone())
                    .cursor_pointer()
                    .flex_grow(1.)
                    .gap(px(if style.gap > 0.0 { style.gap } else { 8.0 }))
                    .hover(|d| d.opacity(0.7))
                    .children(own)
                    .on_click(move |_, window, cx| window.dispatch_action(action(), cx))
            };
            let el = match name {
                // What is in the note must not change its room, which picks the panes.
                "note" => div()
                    .relative()
                    .size_full()
                    .child(div().absolute().inset_0().flex().children(main.take()))
                    .into_any_element(),
                "before" => h_flex()
                    .size_full()
                    .children(files.take().filter(|_| docked).map(docked_files))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(div().absolute().inset_0().flex().children(main.take())),
                    )
                    .into_any_element(),
                "files" => div().size_full().child(files.take()?).into_any_element(),
                "lists" => lists.take().map(|()| {
                    let lists = o.sidebar.update(cx, |s, cx| s.view_tabs(p, cx));
                    lists.into_any_element()
                })?,
                "tabs" => tabs
                    .take()
                    .map(|()| (o.workspace).update(cx, |w, cx| w.placed_tabs(style.gap, cx)))?,
                "search" => button(|| Box::new(OpenFinder))
                    .w_full()
                    .when(!has_own, |d| {
                        d.child(Icon::new(IconName::Search)).child("Search")
                    })
                    .into_any_element(),
                "newNote" => button(|| Box::new(NewNote))
                    .when(!has_own, |d| d.child(Icon::new(IconName::Plus)))
                    .into_any_element(),
                "openSettings" => button(|| Box::new(ToggleSettings))
                    .when(!has_own, |d| d.child("Settings"))
                    .when(updates::has_news(cx), |d| {
                        let dot = crate::settings_view::news(p);
                        d.relative().child(dot.left(px(2.)).top(px(2.)))
                    })
                    .into_any_element(),
                "status" => status.take()?.w_full().into_any_element(),
                "panel" => div().size_full().child(panel.take()?).into_any_element(),
                _ => return None,
            };
            Some(el)
        };
        let drawn = o.workspace.read(cx).drawn.downgrade();
        let mut painter = Painter::new(p, drawn, &["note", "before"], &mut piece);
        let tree = painter.paint(tree, cx).size_full();
        let strip = || {
            div()
                .w_full()
                .h(px(HEADER_H))
                .map(|d| frame::drag_row(d, window))
        };
        let is_asking = !questions.is_empty();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            // Under the buttons of the window.
            .when(is_asking, |d| d.child(strip().flex_none()))
            .children(questions)
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .when(is_beside, |d| d.child(docked_files(o.sidebar.clone())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .relative()
                            // A skin must not draw over the questions.
                            .overflow_hidden()
                            .child(strip().absolute().top_0().left_0())
                            .child(tree),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drop_old_flame(cx);
        // A close or a quit that waits must still see that a pane was refused.
        let quits = cx.try_global::<QuitAttempt>().is_some_and(|q| q.0.busy);
        let waits = self.close.busy || quits;
        self.closing.retain(|(w, _)| {
            let w = w.read(cx);
            w.has_drafts(cx) || (waits && w.pdf_refusal.is_some())
        });
        self.leaving.retain(|(pane, _)| {
            let pane = pane.read(cx);
            pane.is_saving() || (waits && pane.has_failed())
        });
        let look = cx.global::<Look>();
        let p = look.skin();
        let settings = self.settings.as_ref().map(|s| s.0.clone());
        let notes = settings.is_none() || !settings_view::fills(window);
        let rail_w = if notes {
            self.vault_rail_width(cx)
        } else {
            0.0
        };
        let avail_w = frame::inside(window).size.width.as_f32() - rail_w;
        let docked = sidebar_beside(avail_w, self.sidebar_hidden(cx));
        if docked {
            self.overlay = false;
        }
        self.sync_skin(window, cx);
        let skin = self.window_skin(docked, notes, avail_w, cx);
        self.sync_lights(skin.as_deref(), window, cx);
        let rail = self
            .vault_rail(skin.is_some(), p, window, cx)
            .filter(|_| notes);
        let places = |name| skin.as_ref().is_some_and(|tree| tree.has_piece(name));
        let room = avail_w - if docked { SIDEBAR_W } else { 0.0 };
        let own_panel = self.right_panel_open && !places("panel");
        let panel_beside = own_panel && room - PANEL_W >= PANE_MIN_W;
        let panel_over = own_panel && !panel_beside;
        let drawer = self.bottom_drawer(p, window, cx).filter(|_| notes);
        let status = self.status_bar(p, window, cx);
        let status = status.filter(|_| notes && !places("status"));
        if let Some(o) = self.open.as_ref().filter(|_| notes) {
            let below = drawer.as_ref().map_or(0.0, |_| DRAWER_H)
                + status.as_ref().map_or(0.0, |_| STATUS_H);
            let inset = if panel_beside { PANEL_W } else { 0.0 };
            let sidebar_open = docked || self.overlay;
            let right_panel_open = self.right_panel_open;
            if !right_panel_open && o.right_panel.read(cx).has_note() {
                o.right_panel.update(cx, |p, _| p.forget_note());
            }
            // An update draws all that reads the workspace again, also when nothing changes.
            let insets = [rail_w, inset, below];
            if !(o.workspace.read(cx)).is_placed(insets, sidebar_open, right_panel_open) {
                o.workspace.update(cx, |w, cx| {
                    w.set_left_inset(rail_w, cx);
                    w.set_bottom_inset(below, cx);
                    w.set_right_inset(inset, cx);
                    w.set_panel_state(sidebar_open, right_panel_open);
                });
            }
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
                if !e.modifiers.secondary(cx)
                    && let Some(ws) = this.workspace().cloned()
                {
                    ws.update(cx, |w, cx| w.drop_peek(cx));
                }
            }))
            .size_full()
            .bg(fill(p.page))
            .map(|d| frame::round(d, frame::ALL, window, cx))
            .text_color(fill(p.text))
            .font_family(window_font(cx))
            .font_features(tabular())
            .text_size(px(p.sizes.ui_size))
            .capture_any_mouse_down(
                cx.listener(|this, _, _, cx| this.with_workspace(cx, Workspace::secret_input)),
            )
            .on_scroll(
                cx.listener(|this, _, _, cx| this.with_workspace(cx, Workspace::secret_input)),
            )
            .capture_key_down(
                cx.listener(move |this, ev: &gpui_kit::KeyDownEvent, window, cx| {
                    this.with_workspace(cx, Workspace::secret_input);
                    let is_covered = this.settings.is_some() || this.flame().is_some();
                    if ev.keystroke.key != "escape" || is_covered {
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
        let root = self.with_commands(root, cx);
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
        // The sidebar over the page is over the status bar too.
        let (at_left, over_at) = match rail_w > 0. {
            true => ([false; 4], [false; 4]),
            false => (self.at_left(cx), frame::LEFT),
        };
        let over = |o: &Open| {
            div()
                .absolute()
                .top_0()
                .left(px(rail_w))
                .h_full()
                .w(px(SIDEBAR_W))
                .bg(fill(p.sidebar))
                .map(|d| frame::round(d, over_at, window, cx))
                .occlude()
                .shadow(vec![gpui_kit::BoxShadow {
                    color: tint(Color(0x000000), 0.18),
                    offset: gpui_kit::point(px(0.0), px(0.0)),
                    blur_radius: px(24.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .child(o.sidebar.clone())
        };
        let is_skinned = skin.is_some();
        let mut overlay = None;
        let row = match &self.open {
            _ if !notes => row.children(settings.clone()),
            Some(o) if skin.is_some() => {
                let main = main(o);
                let has_files = skin.as_ref().is_some_and(|tree| tree.has_piece("files"));
                overlay = (self.overlay && !has_files).then(|| over(o));
                row.children(skin.map(|tree| self.skinned(o, &tree, docked, main, window, cx)))
            }
            Some(o) if docked => row
                .child(
                    div()
                        .h_full()
                        .flex_none()
                        .bg(fill(p.sidebar))
                        .map(|d| frame::round(d, at_left, window, cx))
                        .child(o.sidebar.clone()),
                )
                .child(main(o)),
            Some(o) => {
                overlay = self.overlay.then(|| over(o));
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
                            .border_b_1()
                            .border_color(fill(p.line))
                            .map(|d| frame::drag_row(d, window)),
                    )
                    .child(crate::note_view::welcome(p, cx)),
            ),
        };
        let row = match &self.open {
            Some(o) if notes && panel_beside => row.child(o.right_panel.clone()),
            _ => row,
        };
        // A banner of the note or the sidebar over it would show under a round corner.
        let (round, ground) = match self.open {
            Some(_) if docked => (RAIL_ROUND, p.sidebar),
            Some(_) => (0.0, p.page),
            None => (RAIL_ROUND, p.page),
        };
        let corner = (rail_w > 0. && !is_skinned).then(|| Self::rail_corner(round, p, ground));
        let row = row.relative().children(corner);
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
                    .map(|d| frame::round(d, frame::RIGHT, window, cx))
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
        let flame = self.flame().filter(|_| notes).map(|flame| {
            let cover = div().absolute().inset_0().occlude();
            let cover = cover.bg(fill(p.page)).child(flame.clone());
            frame::round(cover, frame::ALL, window, cx)
        });
        let root = root.children(flame).children(settings.filter(|_| notes));
        // A click beside the finder closes only that.
        let under = div().absolute().inset_0().occlude();
        let under = under.debug_selector(|| "under-finder".into());
        let under = (self.settings.is_some() && self.finder.is_some()).then_some(under);
        let root = root.children(under);
        root.when_some(self.finder.as_ref(), |d, (f, _, _)| d.child(f.clone()))
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()))
            .child(frame::follow())
            .when(!self.hides_lights, |d| {
                d.children(frame::controls(p, window, cx))
            })
    }
}

#[cfg(test)]
mod tests;
