//! The window's root view: the sidebar and the panes of one vault, and the
//! window-wide actions.

use std::time::{Duration, Instant};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AsyncApp, Context, Entity, EntityId, FocusHandle, Focusable, Global, PathPromptOptions,
    SharedString, Subscription, WeakEntity, Window, WindowControlArea, div, px,
};

use crate::actions::{
    self, CloseTab, FocusDown, FocusLeft, FocusRight, FocusUp, NewNote, OpenFinder, OpenRecent,
    OpenThemeFile, OpenVault, SelectTab, SplitDown, SplitRight, ToggleSidebar,
};
use crate::finder::{Command, Finder, FinderEvent};
use crate::fonts::{UI, tabular};
use crate::sidebar::Sidebar;
use crate::smoke;
use crate::state::Saved;
use crate::style::{HEADER_H, SIDEBAR_W, UI_PX, sidebar_docked};
use crate::theme::{self, Color, Look, fill, tint};
use crate::vault::EngineHandle;
use crate::vault::Vault;
use crate::workspace::layout::{Axis, Dir};
use crate::workspace::{Draft, FADED, Fade, Workspace};
use crate::workspace::{SidebarHidden, sidebar_beside};

struct Open {
    vault: Entity<Vault>,
    sidebar: Entity<Sidebar>,
    workspace: Entity<Workspace>,
    _sub: Subscription,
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
    /// The sidebar shows over the page on a narrow window.
    overlay: bool,
    /// The note open when the overlay opened: picking another one closes it.
    overlay_note: Option<String>,
    /// Counts keystrokes, so the fade timer of an older one does nothing.
    typed: u64,
    _appearance: Subscription,
    _keys: Subscription,
}

/// The chrome comes back this long after the last keystroke.
const FADE_IDLE: Duration = Duration::from_millis(1500);

/// How long a quit or a window close waits for unsaved edits to reach the disk.
const SAVE_WAIT: Duration = Duration::from_secs(5);
const SAVE_POLL: Duration = Duration::from_millis(50);

/// Every window's shell, so a quit can save all of them.
#[derive(Default)]
struct Shells(Vec<WeakEntity<Shell>>);

impl Global for Shells {}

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
        s.update(cx, |s, cx| s.flush(cx)).ok();
    }
    cx.spawn(async move |cx| {
        let saved = settle(&shells, cx).await;
        let left = cx.update(|cx| drafts_in(&shells, cx));
        if saved || warned_of(&left, warned.as_ref()) {
            cx.update(|cx| {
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

/// Waits until no shell has an edit on its way to disk, up to `SAVE_WAIT`. True when
/// every edit is saved; false when some wait on a conflict or did not save in time.
async fn settle(shells: &[WeakEntity<Shell>], cx: &mut AsyncApp) -> bool {
    let start = Instant::now();
    loop {
        let (drafts, saving) = cx.update(|cx| {
            let live: Vec<Entity<Shell>> = shells.iter().filter_map(|s| s.upgrade()).collect();
            (
                live.iter().any(|s| s.read(cx).has_drafts(cx)),
                live.iter().any(|s| s.read(cx).saving(cx)),
            )
        });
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
    pub fn new(vault: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Shell {
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            theme::window_appearance_changed(window.appearance(), cx);
        });
        theme::window_appearance_changed(window.appearance(), cx);
        let me = cx.entity().downgrade();
        cx.default_global::<Shells>().0.push(me.clone());
        window.on_window_should_close(cx, move |window, cx| {
            let Some(shell) = me.upgrade() else {
                return true;
            };
            if !shell.read(cx).has_drafts(cx) {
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
                let saved = settle(std::slice::from_ref(&me), cx).await;
                let left = cx.update(|cx| drafts_in(std::slice::from_ref(&me), cx));
                if saved || warned_of(&left, warned.as_ref()) {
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
        let keys = cx.observe_keystrokes(|this, ev, _, cx| this.on_typed(ev, cx));
        let mut shell = Shell {
            open: None,
            finder: None,
            closing: Vec::new(),
            close: Attempt::default(),
            focus: cx.focus_handle(),
            marked: false,
            overlay: false,
            overlay_note: None,
            typed: 0,
            _appearance: appearance,
            _keys: keys,
        };
        if let Some(path) = vault {
            shell.open_vault(path, window, cx);
        } else {
            window.set_window_title("rnote");
        }
        window.focus(&shell.focus, cx);
        shell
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

    /// Names the notes with unsaved edits in the vault's notice line.
    fn warn_unsaved(&mut self, then: &str, cx: &mut Context<Self>) {
        let mut names: Vec<String> = self.drafts(cx).into_iter().map(|d| d.name).collect();
        if names.is_empty() {
            return;
        }
        names.sort();
        names.dedup();
        let msg = format!("Edits in {} are not saved. {then}", names.join(", "));
        self.with_vault(cx, |v, cx| v.set_notice(msg, cx));
    }

    /// Shows the vault at `path` in this window.
    pub fn open_vault(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(old) = self.open.take() {
            old.workspace.update(cx, |w, cx| w.flush_all(cx));
            if old.workspace.read(cx).has_drafts(cx) {
                self.closing.push(old.workspace);
            }
        }
        let left = self
            .closing
            .iter()
            .position(|w| w.read(cx).vault().read(cx).path == path);
        let (vault, workspace) = match left {
            Some(i) => {
                let w = self.closing.remove(i);
                (w.read(cx).vault().clone(), w)
            }
            None => {
                let vault = cx.new(|cx| Vault::new(path, cx));
                let workspace = cx.new(|cx| Workspace::new(vault.clone(), cx));
                (vault, workspace)
            }
        };
        let sidebar = cx.new(|cx| Sidebar::new(vault.clone(), cx));
        let sub = cx.observe_in(&vault, window, |this, v, window, cx| {
            let title: SharedString = v.read(cx).title().into();
            window.set_window_title(&title);
            let now = v.read(cx).state.layout.current().map(str::to_string);
            if this.overlay && now != this.overlay_note {
                this.overlay = false;
                cx.notify();
            }
        });
        window.set_window_title(&vault.read(cx).title());
        let app = cx.global::<Saved>().app.clone();
        actions::set_menus(&app, cx);
        crate::shot::start(vault.clone(), workspace.clone(), cx);
        self.open = Some(Open {
            vault,
            sidebar,
            workspace,
            _sub: sub,
        });
        cx.notify();
    }

    /// A keystroke while the look fades the chrome: fade it now, bring it back after
    /// `FADE_IDLE`. Shortcuts with Cmd or Ctrl are not typing.
    fn on_typed(&mut self, ev: &gpui_kit::KeystrokeEvent, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        if !cx.global::<Look>().spec().fade || m.platform || m.control {
            return;
        }
        self.typed += 1;
        let at = self.typed;
        set_fade(true, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE_IDLE).await;
            this.update(cx, |this, cx| {
                if this.typed == at {
                    set_fade(false, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Cmd+Shift+S or the sidebar button: hides or shows the sidebar beside the page on a
    /// wide window, opens or closes it over the page on a narrow one.
    fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        if sidebar_docked(window.viewport_size().width.as_f32()) {
            let hidden = &mut cx.default_global::<SidebarHidden>().0;
            *hidden = !*hidden;
            cx.refresh_windows();
            return;
        }
        self.overlay = !self.overlay;
        self.overlay_note = self
            .open
            .as_ref()
            .and_then(|o| o.vault.read(cx).state.layout.current().map(str::to_string));
        cx.notify();
    }

    fn with_vault(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Vault, &mut Context<Vault>),
    ) {
        if let Some(o) = &self.open {
            o.vault.update(cx, f);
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
        let paths = v.files.clone();
        let name = v.name.clone();
        let engine = cx.global::<EngineHandle>().0.clone();
        let call: crate::finder::EngineCall = std::rc::Rc::new(move |op| {
            Box::pin(engine.call::<serde_json::Value>(name.as_deref(), op))
        });
        let commands = commands();
        let finder = cx.new(|cx| Finder::new(paths, commands, call, window, cx));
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
            FinderEvent::Open { path, line, split } => {
                self.close_finder(window, cx);
                let (path, split) = (path.clone(), *split);
                if let (Some(line), Some(o)) = (line, &self.open) {
                    let (p, l) = (path.clone(), line.saturating_sub(1));
                    o.workspace.update(cx, |w, cx| w.jump_to(p, l, cx));
                }
                self.with_vault(cx, |v, cx| {
                    if split {
                        v.split(Axis::Row, cx);
                    }
                    v.open_note(&path, cx);
                });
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
                this.update_in(cx, |this, window, cx| this.open_vault(path, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn on_open_recent(&mut self, a: &OpenRecent, window: &mut Window, cx: &mut Context<Self>) {
        self.close_finder(window, cx);
        if let Some(p) = cx.global::<Saved>().app.recent.get(a.0).cloned() {
            self.open_vault(p, window, cx);
        }
    }
}

/// The commands Cmd+K lists, with the keys `actions::bind_keys` gives them.
fn commands() -> Vec<Command> {
    let c = |name: &'static str, key: &'static str, action: Box<dyn gpui_kit::Action>| Command {
        name: name.into(),
        key_hint: key.into(),
        action,
    };
    vec![
        c("New note", "Cmd+N", Box::new(NewNote)),
        c("Split right", "Cmd+\\", Box::new(SplitRight)),
        c("Split down", "Cmd+Shift+\\", Box::new(SplitDown)),
        c("Close tab", "Cmd+W", Box::new(CloseTab)),
        c("Open vault", "Cmd+O", Box::new(OpenVault)),
        c("Open theme file", "Cmd+,", Box::new(OpenThemeFile)),
    ]
}

/// Fades the chrome or brings it back, and redraws when that changes.
fn set_fade(on: bool, cx: &mut App) {
    let fade = cx.default_global::<Fade>();
    if fade.0 != on {
        fade.0 = on;
        cx.refresh_windows();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.closing.retain(|w| w.read(cx).has_drafts(cx));
        let look = cx.global::<Look>();
        let (p, spec) = (look.palette, look.spec());
        let faded = cx.try_global::<Fade>().is_some_and(|f| f.0);
        let docked = sidebar_beside(window.viewport_size().width.as_f32(), cx);
        if docked {
            self.overlay = false;
        }
        if !self.marked {
            self.marked = true;
            window.on_next_frame(|_, cx| smoke::mark(cx, "window"));
        }
        let root = h_flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            .size_full()
            .bg(if spec.sheet {
                fill(p.back)
            } else {
                fill(p.paper)
            })
            .text_color(fill(p.ink))
            .font_family(UI)
            .font_features(tabular())
            .text_size(px(UI_PX))
            .on_action(cx.listener(Self::on_open_vault))
            .on_action(cx.listener(Self::on_open_recent))
            .on_action(cx.listener(|this, _: &NewNote, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| v.new_note(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| v.close_tab(cx));
            }))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| {
                    v.split(Axis::Row, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| {
                    v.split(Axis::Column, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &FocusLeft, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Left, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusRight, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Right, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusUp, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Up, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusDown, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Down, cx));
            }))
            .on_action(cx.listener(|this, a: &SelectTab, window, cx| {
                this.close_finder(window, cx);
                this.with_vault(cx, |v, cx| v.select_tab(a.0, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenFinder, window, cx| {
                this.open_finder(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)),
            )
            .capture_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, _, cx| {
                if this.overlay && ev.keystroke.key == "escape" {
                    this.overlay = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_move(|_, _, cx| set_fade(false, cx))
            .relative();
        let root = match &self.open {
            Some(o) if docked => root
                .child(
                    div()
                        .h_full()
                        .flex_none()
                        .when(faded, |d| d.opacity(FADED))
                        .child(o.sidebar.clone()),
                )
                .child(o.workspace.clone()),
            Some(o) => root.child(o.workspace.clone()).when(self.overlay, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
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
                        .child(o.sidebar.clone()),
                )
            }),
            None => root.child(
                v_flex()
                    .size_full()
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
        root.when_some(self.finder.as_ref(), |d, (f, _, _)| d.child(f.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(id: u64, rev: u64) -> Draft {
        Draft {
            id: (EntityId::from(id), rev),
            name: format!("{id}.md"),
        }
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
}
