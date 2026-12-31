//! Board tabs: their views, their saves and the import of other formats.

use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Focusable, Subscription, Window};

use super::editors::EdKey;
use super::saves::{Route, route};
use super::vault_files::Stamp;
use super::{PaneView, Workspace, vault_files};
use crate::board_view::{BoardContext, BoardView, BoardViewEvent};
use crate::vault::Save;

/// The view of one board tab, and its hold on the view's events.
pub(super) struct BoardEntry {
    pub(super) view: Entity<BoardView>,
    pub(super) _sub: Subscription,
    pub(super) _obs: Subscription,
}

impl Workspace {
    /// Board views of `from`, or of a file under the folder `from`, follow it to `to`, with
    /// their unsaved edits.
    pub(super) fn rekey_boards(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let dir = format!("{from}/");
        let moved: Vec<EdKey> = self
            .boards
            .keys()
            .filter(|k| k.1 == from || k.1.starts_with(&dir))
            .cloned()
            .collect();
        for k in moved {
            let Some(entry) = self.boards.remove(&k) else {
                continue;
            };
            let path = format!("{to}{}", &k.1[from.len()..]);
            entry.view.update(cx, |b, cx| b.resume(cx));
            if let Some(replaced) = self.boards.insert((k.0, path), entry) {
                replaced.view.update(cx, |b, cx| b.release_images(cx));
            }
        }
    }

    /// Drops the board views that `keep` refuses, and their PDF thumbnails from the GPU.
    pub(super) fn retain_boards(
        &mut self,
        cx: &mut Context<Self>,
        keep: impl Fn(&EdKey, &BoardView) -> bool,
    ) {
        let gone: Vec<EdKey> = self
            .boards
            .iter()
            .filter(|(k, b)| !keep(k, b.view.read(cx)))
            .map(|(k, _)| k.clone())
            .collect();
        for k in gone {
            if let Some(entry) = self.boards.remove(&k) {
                entry.view.update(cx, |b, cx| b.release_images(cx));
            }
        }
    }

    /// The key of the tab that shows `view`.
    pub(super) fn board_key(&self, view: &Entity<BoardView>) -> Option<EdKey> {
        self.boards
            .iter()
            .find(|(_, b)| b.view == *view)
            .map(|(k, _)| k.clone())
    }

    fn on_board_event(
        &mut self,
        view: Entity<BoardView>,
        ev: &BoardViewEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.board_key(&view) else {
            return;
        };
        match ev {
            BoardViewEvent::OpenNote(target) => {
                self.focus_pane(key.0, cx);
                self.open_link_target(target, false, cx);
            }
            BoardViewEvent::Error(msg) => {
                let msg = format!("{}: {msg}", key.1);
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
            }
            BoardViewEvent::PasteImage { world, bytes, ext } => {
                let root = self.vault_root(cx);
                let (at, bytes, ext) = (Stamp::now(), bytes.clone(), ext.clone());
                let dir = self.attachments_dir(key.1.clone(), cx);
                let task = cx.background_executor().spawn(async move {
                    let (dir, warning) = dir.await;
                    let mut errors: Vec<String> = warning.into_iter().collect();
                    match vault_files::store_pasted(&root, &dir, &at, &ext, &bytes) {
                        Ok(path) => (vec![path], errors),
                        Err(e) => {
                            errors.push(format!("Cannot save the pasted image: {e}"));
                            (Vec::new(), errors)
                        }
                    }
                });
                self.attach_to_board(view, *world, task, cx);
            }
            BoardViewEvent::DropFiles { world, paths } => {
                let root = self.vault_root(cx);
                let paths = paths.clone();
                let dir = self.attachments_dir(key.1.clone(), cx);
                let task = cx.background_executor().spawn(async move {
                    let (dir, warning) = dir.await;
                    let (embeds, mut errors) = vault_files::store_dropped(&root, &dir, &paths);
                    errors.extend(warning);
                    let stored = embeds
                        .iter()
                        .filter_map(|e| e.strip_prefix("![[")?.strip_suffix("]]"))
                        .map(String::from)
                        .collect();
                    (stored, errors)
                });
                self.attach_to_board(view, *world, task, cx);
            }
            BoardViewEvent::Save(text) => {
                let path = key.1.clone();
                if self.vault.read(cx).holds_saves(&path) {
                    view.update(cx, |b, cx| b.save_failed(true, cx));
                    return;
                }
                let base = view.read(cx).base().to_string();
                let save = self.vault.read(cx).save(&path, text.clone(), base);
                cx.spawn(async move |this, cx| {
                    let r = save.await;
                    this.update(cx, |ws, cx| ws.on_board_saved(view, &path, r, cx))
                        .ok();
                })
                .detach();
            }
        }
    }

    fn on_board_saved(
        &mut self,
        view: Entity<BoardView>,
        path: &str,
        r: Save,
        cx: &mut Context<Self>,
    ) {
        let Some((_, now)) = self.board_key(&view) else {
            return;
        };
        let failed = r == Save::Failed;
        match route(r, false, now != path) {
            Route::Saved(hash) => view.update(cx, |b, cx| b.saved(hash, cx)),
            Route::Merge(text, hash) => view.update(cx, |b, cx| b.conflict(&text, &hash, cx)),
            Route::Retry => {
                view.update(cx, |b, cx| b.save_failed(true, cx));
                if failed {
                    self.vault
                        .update(cx, |v, cx| v.fail(format!("Cannot save {now}."), cx));
                }
            }
            Route::Reread => {
                view.update(cx, |b, cx| b.save_failed(true, cx));
                self.vault.update(cx, |v, cx| v.read_note(&now, true, cx));
            }
            Route::Gone | Route::Stop => {
                view.update(cx, |b, cx| b.save_failed(false, cx));
                self.set_notice(format!("{path} moved or was deleted."), cx);
            }
            Route::Lossy(_) => {
                view.update(cx, |b, cx| b.save_failed(false, cx));
                self.set_notice(
                    format!("{path} is not valid UTF-8, so it is not saved."),
                    cx,
                );
            }
        }
    }

    /// The board view of `key`, made from the loaded text the first time it shows.
    pub(super) fn board_view(
        &mut self,
        key: &EdKey,
        (text, hash): (&str, &str),
        cx: &mut Context<Self>,
    ) -> Entity<BoardView> {
        if let Some(b) = self.boards.get(key) {
            return b.view.clone();
        }
        let orphan = self
            .boards
            .iter()
            .find(|(k, b)| {
                k.1 == key.1 && !self.layout.pane(k.0).is_some_and(|p| p.tabs.contains(&k.1)) && {
                    let v = b.view.read(cx);
                    v.is_dirty() || v.has_conflict()
                }
            })
            .map(|(k, _)| k.clone());
        if let Some(old_key) = orphan
            && let Some(entry) = self.boards.remove(&old_key)
        {
            let view = entry.view.clone();
            self.boards.insert(key.clone(), entry);
            return view;
        }
        let view = cx.new(|cx| BoardView::new(text, hash, cx));
        let sub = cx.subscribe(&view, |this, view, ev, cx| {
            this.on_board_event(view, ev, cx)
        });
        let obs = cx.observe(&view, |this, view, cx| {
            let Some(key) = this.board_key(&view) else {
                return;
            };
            if view.read(cx).is_dirty() {
                if this.is_preview(key.0, &key.1) {
                    this.keep_tab(key.0, &key.1, cx);
                }
            } else if !this
                .layout
                .pane(key.0)
                .is_some_and(|p| p.tabs.contains(&key.1))
            {
                // A closed board finished saving: the next frame drops its view.
                cx.notify();
            }
        });
        self.boards.insert(
            key.clone(),
            BoardEntry {
                view: view.clone(),
                _sub: sub,
                _obs: obs,
            },
        );
        view
    }

    /// The pane body of a `.rboard` tab: the board fills the pane.
    pub(super) fn board_pane(
        &mut self,
        v: &PaneView,
        path: &str,
        body: (&str, &str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.board_view(&(v.id, path.to_string()), body, cx);
        let wanted = view.read(cx).referenced_paths();
        let peek = self.peek_targets(wanted.iter().map(String::as_str), cx);
        let query = self.query_provider(cx);
        let (vault_root, vault_rev) = {
            let v = self.vault.read(cx);
            (Some(PathBuf::from(&v.path)), v.tree_rev + v.content_rev())
        };
        let ctx = BoardContext {
            vault_root,
            path: path.to_string(),
            peek: Some(peek),
            query: Some(query),
            vault_rev,
            pdf: Some(self.pdf_service.clone()),
            blocks: self.ext.blocks.clone(),
        };
        view.update(cx, |b, cx| b.set_context(ctx, cx));
        if v.focused
            && (self.focus_note || self.focus.is_focused(window))
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && self.name_box.is_none()
            && !self.task_input_focused(window, cx)
        {
            window.focus(&view.focus_handle(cx), cx);
            self.focus_note = false;
        }
        view.into_any_element()
    }

    /// Makes an empty board in the vault root and opens it.
    pub fn new_board(&mut self, cx: &mut Context<Self>) {
        let path = crate::board_view::untitled_board(&self.vault.read(cx).files);
        let text = rnote_core::serialize_board(&rnote_core::Board::default()).unwrap_or_default();
        let made = self.vault.update(cx, |v, cx| v.create(path, text, cx));
        self.open_made(made, cx);
    }

    /// Reads a `.canvas`, `.excalidraw` or `.excalidraw.md` file, makes a board of it
    /// in the vault root and opens it.
    pub fn import_board(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let read = cx.background_executor().spawn(async move {
            vault_files::read_text(std::fs::File::open(file)?, rnote_client::safe_fs::MAX_TEXT)
        });
        cx.spawn(async move |this, cx| {
            let src = read.await;
            this.update(cx, |w, cx| w.finish_import(name, src, cx)).ok();
        })
        .detach();
    }

    fn finish_import(
        &mut self,
        name: String,
        src: std::io::Result<String>,
        cx: &mut Context<Self>,
    ) {
        let board = match src {
            Ok(src) => crate::board_view::import_board(&name, &src),
            Err(e) => Err(format!("cannot read the file: {e}")),
        };
        match board.and_then(|b| rnote_core::serialize_board(&b)) {
            Ok(text) => {
                let path = crate::board_view::import_board_path(&self.vault.read(cx).files, &name);
                let made = self.vault.update(cx, |v, cx| v.create(path, text, cx));
                self.open_made(made, cx);
            }
            Err(e) => self.set_notice(format!("Cannot import {name}: {e}"), cx),
        }
    }
}
