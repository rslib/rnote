//! Closing a vault: it goes from the window and from the bar of vaults.

use gpui_kit::{Context, DismissEvent, MouseDownEvent, Window, prelude::*};

use super::{Shell, settle};
use crate::context_menu::{ContextMenu, Items};
use crate::state::Saved;
use crate::vault;

/// Takes `path` from the vaults that rnote knows. Its files and its saved tabs stay.
fn forget(path: &str, cx: &mut gpui_kit::App) {
    let key = vault::folder_key(path);
    let saved = cx.global_mut::<Saved>();
    saved.app.recent.retain(|p| vault::folder_key(p) != key);
    saved
        .app
        .windows
        .retain(|w| vault::folder_key(&w.vault) != key);
    saved.save_app();
    cx.refresh_windows();
}

impl Shell {
    pub(super) fn shows_vault(&self, path: &str, cx: &gpui_kit::App) -> bool {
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

    /// Closes the vault at `path`. The one of this window saves its edits first, and it stays
    /// when they cannot be saved.
    pub(crate) fn close_vault(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.shows_vault(&path, cx) {
            forget(&path, cx);
            self.sync_panel_state(window, cx);
            return;
        }
        if self.close.busy {
            return;
        }
        self.close.busy = true;
        self.clear_pdf_refusals(cx);
        self.save_settings(window, cx);
        self.flush(cx);
        cx.spawn_in(window, async move |this, cx| {
            let me = [this.clone()];
            let saved = settle(cx, |cx| super::edits_in(&me, cx)).await;
            this.update_in(cx, |shell, window, cx| {
                shell.close.busy = false;
                if shell.was_refused(cx) {
                    return;
                }
                if !saved {
                    return shell.warn_unsaved("The vault stays open.", cx);
                }
                if shell.shows_vault(&path, cx) {
                    shell.leave_vault(&path, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows the next vault of the bar in place of the one at `path`, or the start page.
    fn leave_vault(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut others = self.rail_vaults(cx).into_iter();
        let next = others.find(|p| p.is_dir() && !self.shows_vault(&p.to_string_lossy(), cx));
        match next {
            Some(next) => self.open_vault(next.to_string_lossy().into_owned(), None, window, cx),
            None => {
                self.show_notes(window, cx);
                self.leave_open(cx);
                self.templates = Vec::new();
                self.overlay = false;
                window.set_window_title("rnote");
                window.focus(&self.focus, cx);
                crate::theme::bring_to_front(cx, None);
                self.sync_panel_state(window, cx);
                cx.notify();
            }
        }
        forget(path, cx);
        self.sync_menus(window, cx);
    }
}
