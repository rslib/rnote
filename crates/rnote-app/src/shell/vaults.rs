//! Closing a vault: it goes from the window and from the bar of vaults.

use std::path::PathBuf;

use gpui_kit::{
    App, Context, DismissEvent, Entity, MouseDownEvent, WeakEntity, Window, prelude::*,
};

use super::{QuitAttempt, Shell, Shells, settle};
use crate::context_menu::{ContextMenu, Items};
use crate::state::Saved;
use crate::vault;

/// Takes `path` from the vaults that rnote knows, unless a window shows it. Its files and its
/// saved tabs stay.
fn forget(path: &str, cx: &mut App) {
    if windows_on(path, cx).next().is_some() {
        return;
    }
    let is_other = |p: &str| vault::folder_key(p) != vault::folder_key(path);
    let saved = cx.global_mut::<Saved>();
    saved.app.recent.retain(|p| is_other(p));
    saved.app.windows.retain(|w| is_other(&w.vault));
    saved.save_app();
    cx.refresh_windows();
    // The menu bar names a recent vault by its place in the list.
    let all = cx.global::<Shells>().0.clone();
    for shell in all.iter().filter_map(WeakEntity::upgrade) {
        let window = shell.read(cx).window;
        let sync = |_, window: &mut Window, cx: &mut App| {
            shell.update(cx, |s, cx| s.sync_menus(window, cx));
        };
        window.update(cx, sync).ok();
    }
}

fn windows_on(path: &str, cx: &App) -> impl Iterator<Item = Entity<Shell>> {
    let all = cx.try_global::<Shells>().into_iter().flat_map(|s| &s.0);
    all.filter_map(WeakEntity::upgrade)
        .filter(|shell| shell.read(cx).shows_vault(path, cx))
}

impl Shell {
    pub(super) fn shows_vault(&self, path: &str, cx: &App) -> bool {
        self.open.as_ref().is_some_and(|open| {
            vault::folder_key(&open.vault.read(cx).path) == vault::folder_key(path)
        })
    }

    /// The menu of a vault in the bar.
    pub(super) fn vault_menu(
        &mut self,
        path: String,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let me = cx.weak_entity();
        let items = Items::default().item("Close Vault", move |window, cx| {
            me.update(cx, |shell, cx| shell.close_vault(path.clone(), window, cx))
                .ok();
        });
        let (at, before) = (press.position, window.focused(cx));
        cx.defer_in(window, move |shell, window, cx| {
            let menu = cx.new(|cx| ContextMenu::new(items, at, before, window, cx));
            let closes = cx.subscribe(&menu, |shell, _, _: &DismissEvent, cx| {
                shell.menu = None;
                cx.notify();
            });
            shell.menu = Some((menu, closes));
            cx.notify();
        });
    }

    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((menu, _)) = self.menu.take() {
            menu.update(cx, |menu, cx| menu.close(window, cx));
            cx.notify();
        }
    }

    /// Closes the vault at `path` in all windows.
    pub(crate) fn close_vault(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shows_vault(&path, cx) {
            self.close_open(path.clone(), window, cx);
        }
        // The other windows cannot be read while this one updates.
        cx.defer(move |cx| {
            let others: Vec<_> = windows_on(&path, cx).collect();
            for shell in others {
                let window = shell.read(cx).window;
                let close = |_, window: &mut Window, cx: &mut App| {
                    shell.update(cx, |s, cx| s.close_open(path.clone(), window, cx));
                };
                window.update(cx, close).ok();
            }
            forget(&path, cx);
        });
    }

    /// Closes the open vault at `path`. Its edits save first, and it stays when they cannot.
    fn close_open(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let quits = cx.try_global::<QuitAttempt>().is_some_and(|q| q.0.busy);
        let Some(open) = self.open.as_ref().filter(|_| !quits && !self.close.busy) else {
            return;
        };
        self.close.busy = true;
        let ws = open.workspace.clone();
        self.save_settings(window, cx);
        ws.update(cx, |w, cx| {
            w.pdf_refusal = None;
            w.flush_all(cx);
        });
        cx.spawn_in(window, async move |this, cx| {
            let edits = |cx: &App| {
                let shell = this.upgrade();
                let shell = shell.as_ref().map(|s| s.read(cx));
                let has_code = shell.is_some_and(|s| s.typed_code(cx).next().is_some());
                let saves = shell.is_some_and(|s| s.saves_settings(cx));
                let w = ws.read(cx);
                let has_drafts = saves || has_code || w.has_drafts(cx);
                (has_drafts, saves || w.saving(cx))
            };
            let saved = settle(cx, edits).await;
            this.update_in(cx, |shell, window, cx| {
                shell.close.busy = false;
                let refused = shell.panes().any(|pane| pane.read(cx).has_failed());
                if refused || ws.read(cx).pdf_refusal.is_some() {
                    return;
                }
                if !saved {
                    let mut drafts = ws.read(cx).drafts(cx);
                    drafts.extend(shell.settings_drafts(cx).chain(shell.typed_code(cx)));
                    return shell.tell_unsaved(drafts, "The vault stays open.", cx);
                }
                if shell.shows_vault(&path, cx) {
                    shell.leave_vault(window, cx);
                }
                cx.defer(move |cx| forget(&path, cx));
            })
            .ok();
        })
        .detach();
    }

    /// Shows the vault used before the open one in its place, or the start page. One that no
    /// other window shows goes first.
    fn leave_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_notes(window, cx);
        let recent = &cx.global::<Saved>().app.recent;
        let mut others: Vec<PathBuf> = recent.iter().map(PathBuf::from).collect();
        others.retain(|p| p.is_dir() && !self.shows_vault(&p.to_string_lossy(), cx));
        let me = cx.entity().downgrade();
        let shown: Vec<String> = cx
            .try_global::<Shells>()
            .into_iter()
            .flat_map(|s| &s.0)
            .filter(|s| **s != me)
            .filter_map(|s| s.upgrade()?.read(cx).vault_root(cx))
            .map(|root| vault::folder_key(&root.to_string_lossy()))
            .collect();
        others.sort_by_key(|p| shown.contains(&vault::folder_key(&p.to_string_lossy())));
        match others.into_iter().next() {
            Some(next) => self.open_vault(next.to_string_lossy().into_owned(), None, window, cx),
            None => {
                self.leave_open(cx);
                self.templates = Vec::new();
                self.overlay = false;
                window.set_window_title("rnote");
                window.focus(&self.focus, cx);
                if window.is_window_active() {
                    crate::theme::bring_to_front(cx, None);
                }
                self.sync_panel_state(window, cx);
                cx.notify();
            }
        }
        self.sync_menus(window, cx);
    }
}
