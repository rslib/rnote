//! The window's root view: the sidebar and the panes of one vault, and the
//! window-wide actions.

use std::time::{Duration, Instant};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AsyncApp, Context, Entity, FocusHandle, Focusable, Global, PathPromptOptions,
    SharedString, Subscription, WeakEntity, Window, WindowControlArea, div, px,
};

use crate::actions::{
    self, CloseTab, FocusDown, FocusLeft, FocusRight, FocusUp, NewNote, OpenRecent, OpenVault,
    SelectTab, SplitDown, SplitRight,
};
use crate::fonts::{UI, tabular};
use crate::sidebar::Sidebar;
use crate::smoke;
use crate::state::Saved;
use crate::style::{HEADER_H, UI_PX};
use crate::theme::{self, Look, fill};
use crate::vault::Vault;
use crate::workspace::Workspace;
use crate::workspace::layout::{Axis, Dir};

struct Open {
    vault: Entity<Vault>,
    sidebar: Entity<Sidebar>,
    workspace: Entity<Workspace>,
    _sub: Subscription,
}

pub struct Shell {
    open: Option<Open>,
    /// Workspaces of vaults this window left, until their last edits are saved.
    closing: Vec<Entity<Workspace>>,
    /// The notes a close warned about; a close that finds only these goes ahead.
    close_armed: Option<Vec<String>>,
    focus: FocusHandle,
    marked: bool,
    _appearance: Subscription,
}

/// How long a quit or a window close waits for unsaved edits to reach the disk.
const SAVE_WAIT: Duration = Duration::from_secs(5);
const SAVE_POLL: Duration = Duration::from_millis(50);

/// Every window's shell, so a quit can save all of them.
#[derive(Default)]
struct Shells(Vec<WeakEntity<Shell>>);

impl Global for Shells {}

/// The notes a quit warned about; a quit that finds only these goes ahead.
struct QuitArmed(Vec<String>);

impl Global for QuitArmed {}

/// True when the notes left unsaved are all ones the user was warned about.
fn warned_of(unsaved: &[String], warned: Option<&Vec<String>>) -> bool {
    warned.is_some_and(|w| unsaved.iter().all(|n| w.contains(n)))
}

/// Cmd+Q: saves every unsaved edit first, then quits. Edits that cannot save (a conflict,
/// no engine) stop the quit with a notice that names their notes; a second Cmd+Q saves
/// what it can and quits when only those notes are left.
pub fn quit(cx: &mut App) {
    let shells: Vec<WeakEntity<Shell>> = cx.default_global::<Shells>().0.clone();
    for s in &shells {
        s.update(cx, |s, cx| s.flush(cx)).ok();
    }
    cx.spawn(async move |cx| {
        let saved = settle(&shells, cx).await;
        let unsaved = cx.update(|cx| unsaved_in(&shells, cx));
        let warned =
            cx.update(|cx| warned_of(&unsaved, cx.try_global::<QuitArmed>().map(|a| &a.0)));
        if saved || warned {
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
            cx.set_global(QuitArmed(unsaved));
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

/// The notes with unsaved edits in `shells`, sorted.
fn unsaved_in(shells: &[WeakEntity<Shell>], cx: &App) -> Vec<String> {
    let mut names: Vec<String> = shells
        .iter()
        .filter_map(|s| s.upgrade())
        .flat_map(|s| s.read(cx).unsaved(cx))
        .collect();
    names.sort();
    names.dedup();
    names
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
            shell.update(cx, |s, cx| s.flush(cx));
            let win = window.window_handle();
            let me = me.clone();
            cx.spawn(async move |cx| {
                let saved = settle(std::slice::from_ref(&me), cx).await;
                let unsaved = cx.update(|cx| unsaved_in(std::slice::from_ref(&me), cx));
                let warned = me
                    .read_with(cx, |s, _| warned_of(&unsaved, s.close_armed.as_ref()))
                    .unwrap_or(true);
                if saved || warned {
                    win.update(cx, |_, window, _| window.remove_window()).ok();
                } else {
                    me.update(cx, |s, cx| {
                        s.close_armed = Some(unsaved);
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
            closing: Vec::new(),
            close_armed: None,
            focus: cx.focus_handle(),
            marked: false,
            _appearance: appearance,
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

    fn unsaved(&self, cx: &App) -> Vec<String> {
        self.workspaces()
            .flat_map(|w| w.read(cx).unsaved(cx))
            .collect()
    }

    /// Names the notes with unsaved edits in the vault's notice line.
    fn warn_unsaved(&mut self, then: &str, cx: &mut Context<Self>) {
        let mut names = self.unsaved(cx);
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
        let sub = cx.observe_in(&vault, window, |_, v, window, cx| {
            let title: SharedString = v.read(cx).title().into();
            window.set_window_title(&title);
        });
        window.set_window_title(&vault.read(cx).title());
        let app = cx.global::<Saved>().app.clone();
        actions::set_menus(&app, cx);
        self.open = Some(Open {
            vault,
            sidebar,
            workspace,
            _sub: sub,
        });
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

    fn on_open_vault(&mut self, _: &OpenVault, window: &mut Window, cx: &mut Context<Self>) {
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
        if let Some(p) = cx.global::<Saved>().app.recent.get(a.0).cloned() {
            self.open_vault(p, window, cx);
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.closing.retain(|w| w.read(cx).has_drafts(cx));
        let p = cx.global::<Look>().palette;
        if !self.marked {
            self.marked = true;
            window.on_next_frame(|_, cx| smoke::mark(cx, "window"));
        }
        let root = h_flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            .size_full()
            .bg(fill(p.paper))
            .text_color(fill(p.ink))
            .font_family(UI)
            .font_features(tabular())
            .text_size(px(UI_PX))
            .on_action(cx.listener(Self::on_open_vault))
            .on_action(cx.listener(Self::on_open_recent))
            .on_action(cx.listener(|this, _: &NewNote, _, cx| {
                this.with_vault(cx, |v, cx| v.new_note(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                this.with_vault(cx, |v, cx| v.close_tab(cx));
            }))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| {
                this.with_vault(cx, |v, cx| v.split(Axis::Row, cx));
            }))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| {
                this.with_vault(cx, |v, cx| v.split(Axis::Column, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusLeft, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Left, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusRight, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Right, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusUp, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Up, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusDown, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Down, cx));
            }))
            .on_action(cx.listener(|this, a: &SelectTab, _, cx| {
                this.with_vault(cx, |v, cx| v.select_tab(a.0, cx));
            }));
        match &self.open {
            Some(o) => root.child(o.sidebar.clone()).child(o.workspace.clone()),
            None => root.child(
                v_flex()
                    .size_full()
                    .child(
                        div()
                            .h(px(HEADER_H + 1.0))
                            .w_full()
                            .flex_none()
                            .border_b_1()
                            .border_color(fill(p.hairline))
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .child(crate::note_view::welcome(p)),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_quit_goes_ahead_only_for_the_notes_it_warned_about() {
        let w = vec!["a.md".to_string(), "b.md".to_string()];
        assert!(!warned_of(&["a.md".into()], None), "no warning yet");
        assert!(warned_of(&["a.md".into()], Some(&w)));
        assert!(warned_of(&[], Some(&w)));
        assert!(
            !warned_of(&["c.md".into()], Some(&w)),
            "a new draft needs a new warning"
        );
    }
}
