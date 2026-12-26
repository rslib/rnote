//! PDF tabs and the highlights in their sidecar notes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EntityId, Focusable, SharedString, Subscription, Task, Window,
};
use rnote_client::proto::Op;
use rnote_pdf::{OutlineEntry, PdfHighlight, PdfTarget, parse_highlights, sidecar_path};

use super::editors::EdKey;
use super::{PaneView, SIDECAR_MAX_BYTES, Workspace, read_vault_head, vault_files};
use crate::editor::{HighlightEmbed, PeekHighlight};
use crate::engine::{Renamed, Written};
use crate::pdf_view::{PdfView, PdfViewEvent};
use crate::vault::{NoteBody, PathChange, Save, Vault, followed, text_hash};

/// The view of one PDF tab, and its hold on the view's changes and events.
pub(super) struct PdfEntry {
    pub(super) view: Entity<PdfView>,
    given: Option<Sidecar>,
    pub(super) _obs: Subscription,
    pub(super) _sub: Subscription,
}

#[derive(Clone, Default)]
struct Sidecar {
    text: SharedString,
    hash: Option<SharedString>,
}

impl Sidecar {
    fn from_text(text: String) -> Self {
        Self {
            hash: Some(text_hash(&text).into()),
            text: text.into(),
        }
    }
}

pub(super) struct PdfSave {
    owner: EntityId,
    disk: Sidecar,
    sent: Sidecar,
    queued: Option<Sidecar>,
    reread: bool,
    held: Option<HeldPdf>,
}

enum HeldPdf {
    Send,
    Reply(String, Result<Save, String>),
}

impl PdfSave {
    fn latest(&self) -> &Sidecar {
        self.queued.as_ref().unwrap_or(&self.sent)
    }

    pub(super) fn draft(&self, side: &str, vault: &str) -> super::Draft {
        use std::hash::{DefaultHasher, Hash, Hasher};

        let mut h = DefaultHasher::new();
        self.latest().text.hash(&mut h);
        super::Draft {
            id: (self.owner, h.finish()),
            name: format!("{} ({vault})", super::shown_path(side)),
        }
    }
}

#[derive(Default)]
pub(super) struct PdfEmbeds {
    files: Rc<RefCell<HashMap<String, EmbeddedPdf>>>,
    frame: Rc<Cell<u64>>,
    pub(super) rev: u64,
}

#[derive(Default)]
struct EmbeddedPdf {
    editors: Vec<(EntityId, Weak<()>)>,
    used: u64,
    read: Option<Task<()>>,
    data: Option<(PathBuf, Option<SystemTime>, Vec<PdfHighlight>)>,
}

impl PdfEmbeds {
    pub(super) fn changed(&mut self, path: &str) {
        let pdf = super::shown_path(path);
        if let Some(entry) = self.files.borrow_mut().get_mut(pdf.as_ref()) {
            entry.read = None;
            self.rev += 1;
        }
    }

    pub(super) fn retain(&self, open: impl Fn(&EntityId) -> bool) {
        self.frame.set(self.frame.get() + 1);
        self.files.borrow_mut().retain(|_, entry| {
            entry
                .editors
                .retain(|(id, link)| open(id) && link.strong_count() != 0);
            !entry.editors.is_empty()
        });
    }
}

/// Resolves a vault-relative PDF path, rejecting symlinks and escapes outside `root`.
pub(crate) fn resolve_vault_pdf(root: &std::path::Path, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty()
        || std::path::Path::new(rel).is_absolute()
        || rel
            .split(['/', '\\'])
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!("invalid PDF path: {rel}"));
    }
    let canon_root =
        std::fs::canonicalize(root).map_err(|e| format!("cannot read vault folder: {e}"))?;
    let cand = canon_root.join(rel);
    let meta = std::fs::symlink_metadata(&cand).map_err(|e| format!("cannot open {rel}: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!("refusing to open symlinked PDF: {rel}"));
    }
    let canon = std::fs::canonicalize(&cand).map_err(|e| format!("cannot open {rel}: {e}"))?;
    if !canon.starts_with(&canon_root) || !canon.is_file() {
        return Err(format!("PDF path escapes the vault: {rel}"));
    }
    Ok(canon)
}

/// Highlight `id` of the PDF `pdf`, read from its sidecar in the vault `root`.
pub(crate) fn find_highlight(root: &std::path::Path, pdf: &str, id: &str) -> Option<PdfHighlight> {
    let text = read_vault_head(root, &sidecar_path(pdf), SIDECAR_MAX_BYTES)?;
    parse_highlights(&text).into_iter().find(|h| h.id == id)
}

/// True when a write over the sidecar `text` loses no highlight or unknown field.
pub(super) fn keeps_all_highlights(text: &str) -> bool {
    text.trim().is_empty() || rnote_pdf::parse_highlights_strict(text).is_ok()
}

fn discard_create(vault: &Entity<Vault>, side: String, hash: String, cx: &mut App) {
    let v = vault.read(cx);
    let root = std::path::Path::new(&v.path);
    if root.join(super::shown_path(&side).as_ref()).exists() || !root.join(&side).exists() {
        return;
    }
    let remove = v.call::<serde_json::Value>(Op::Delete {
        path: side.clone(),
        base: Some(hash),
        reason: None,
    });
    let vault = vault.clone();
    cx.spawn(async move |cx| {
        if let Err(e) = remove.await {
            vault.update(cx, |v, cx| v.fail(format!("Cannot remove {side}: {e}"), cx));
        }
    })
    .detach();
}

impl Workspace {
    /// Forgets the PDF views of `path`, or of a file under the folder `path`; releases
    /// their GPU textures so closing or moving a PDF never leaks images.
    pub(super) fn drop_pdfs(&mut self, path: &str, cx: &mut Context<Self>) {
        let dir = format!("{path}/");
        let mut cache = self.pdf_embeds.files.borrow_mut();
        let before = cache.len();
        cache.retain(|p, _| p != path && !p.starts_with(&dir));
        if cache.len() != before {
            self.pdf_embeds.rev += 1;
        }
        drop(cache);
        let gone: Vec<EdKey> = self
            .pdfs
            .keys()
            .filter(|k| k.1 == path || k.1.starts_with(&dir))
            .cloned()
            .collect();
        for k in gone {
            if let Some(entry) = self.pdfs.remove(&k) {
                entry.view.update(cx, |v, cx| v.release_images(cx));
            }
        }
    }

    pub(super) fn follow_pdf_saves(&mut self, change: &PathChange, cx: &mut Context<Self>) {
        for (side, save) in std::mem::take(&mut self.pdf_saves) {
            let pdf = super::shown_path(&side);
            if let Some(next) = followed(&pdf, std::slice::from_ref(change))
                && rnote_pdf::is_pdf_path(&next)
            {
                self.pdf_saves.insert(sidecar_path(&next), save);
            } else {
                if save.disk.hash.is_none()
                    && let Some(HeldPdf::Reply(at, Ok(Save::Saved(hash)))) = save.held
                {
                    discard_create(&self.vault, at, hash, cx);
                }
                let msg = format!("{pdf} was deleted. Your highlight changes were not saved.");
                self.pdf_refusal = Some(msg.clone());
                self.set_notice(msg, cx);
            }
        }
        self.release_pdf_saves(cx);
    }

    pub(super) fn release_pdf_saves(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        let ready: Vec<_> = self
            .pdf_saves
            .iter()
            .filter_map(|(side, save)| {
                let held = save.held.as_ref()?;
                let pdf = super::shown_path(side);
                if vault.holds_saves(&pdf) || vault.holds_saves(side) {
                    return None;
                }
                if let HeldPdf::Reply(old, _) = held
                    && old == side
                    && !std::path::Path::new(&vault.path)
                        .join(pdf.as_ref())
                        .is_file()
                {
                    return None;
                }
                Some(side.clone())
            })
            .collect();
        for side in ready {
            let mut save = self.pdf_saves.remove(&side).unwrap();
            match save.held.take().unwrap() {
                HeldPdf::Send => {
                    self.write_sidecar(&super::shown_path(&side), side.clone(), save, cx);
                }
                HeldPdf::Reply(old, reply) => self.sidecar_written(old, side, save, reply, cx),
            }
        }
    }

    pub(super) fn pdf_changed(&mut self, path: &str, cx: &mut Context<Self>) {
        self.pdf_embeds.changed(path);
        let Some(pdf) = rnote_pdf::pdf_of_sidecar(path) else {
            return;
        };
        if let Some(save) = self.pdf_saves.get_mut(path) {
            save.reread = true;
        } else if matches!(
            self.vault.read(cx).notes.get(path),
            None | Some(NoteBody::Loading)
        ) {
            for (key, entry) in &mut self.pdfs {
                if key.1 == pdf {
                    entry.given = None;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn highlight_peek(&self, editor: EntityId, cx: &Context<Self>) -> PeekHighlight {
        let vault = self.vault.read(cx);
        let (files, root) = (vault.files.clone(), PathBuf::from(&vault.path));
        let cache = self.pdf_embeds.files.clone();
        let frame = self.pdf_embeds.frame.clone();
        let link = Rc::new(());
        let (ws, app) = (cx.weak_entity(), cx.to_async());
        Rc::new(move |target| {
            let (name, sub) = target.split('|').next()?.split_once('#')?;
            let PdfTarget::Highlight(id) = rnote_pdf::parse_pdf_subpath(sub)? else {
                return None;
            };
            let pdf = crate::vault::resolve_in(&files, name.trim())
                .filter(|p| rnote_pdf::is_pdf_path(p))?;
            let mut cache = cache.borrow_mut();
            if cache.len() >= super::EMBEDS_MAX && !cache.contains_key(&pdf) {
                let oldest = cache
                    .iter()
                    .filter(|(_, entry)| entry.used < frame.get())
                    .min_by_key(|(_, entry)| entry.used)
                    .map(|(path, _)| path.clone())?;
                cache.remove(&oldest);
            }
            let entry = cache.entry(pdf.clone()).or_default();
            entry.used = frame.get();
            let owner = Rc::downgrade(&link);
            if !entry.editors.iter().any(|(_, old)| old.ptr_eq(&owner)) {
                entry.editors.push((editor, owner));
            }
            if entry.read.is_none() {
                let (root, name) = (root.clone(), pdf.clone());
                let read = app.background_executor().spawn(async move {
                    let file = resolve_vault_pdf(&root, &name).ok()?;
                    let text = read_vault_head(&root, &sidecar_path(&name), SIDECAR_MAX_BYTES)?;
                    let modified = file.metadata().and_then(|m| m.modified()).ok();
                    Some((file, modified, parse_highlights(&text)))
                });
                let (ws, pdf) = (ws.clone(), pdf.clone());
                entry.read = Some(app.spawn(async move |cx| {
                    let data = read.await;
                    ws.update(cx, |w, cx| {
                        let mut files = w.pdf_embeds.files.borrow_mut();
                        let Some(entry) = files.get_mut(&pdf) else {
                            return;
                        };
                        if entry.data != data {
                            entry.data = data;
                            drop(files);
                            w.pdf_embeds.rev += 1;
                            w.redraw_query_blocks(cx);
                        }
                    })
                    .ok();
                }));
            }
            let (file, modified, list) = entry.data.as_ref()?;
            let highlight = list.iter().find(|h| h.id == id)?.clone();
            Some(HighlightEmbed {
                pdf,
                file: file.clone(),
                modified: *modified,
                highlight,
            })
        })
    }

    /// The PDF view of `key`, made the first time its tab shows or a link jumps in it.
    pub(super) fn pdf_view(&mut self, key: &EdKey, cx: &mut Context<Self>) -> Entity<PdfView> {
        if let Some(view) = self.pdfs.get(key).map(|e| e.view.clone()) {
            self.sync_sidecar(key, cx);
            return view;
        }
        let root = PathBuf::from(&self.vault.read(cx).path);
        let service = self.pdf_service.clone();
        let rel = key.1.clone();
        let view = match resolve_vault_pdf(&root, &rel) {
            Ok(abs) => cx.new(|cx| PdfView::new(service, abs, rel, cx)),
            Err(msg) => cx.new(|cx| PdfView::with_error(service, rel, msg, cx)),
        };
        let obs = cx.observe(&view, |_, _, cx| cx.notify());
        let sub = cx.subscribe(&view, |this, view, ev, cx| this.on_pdf_event(view, ev, cx));
        self.pdfs.insert(
            key.clone(),
            PdfEntry {
                view: view.clone(),
                given: None,
                _obs: obs,
                _sub: sub,
            },
        );
        self.sync_sidecar(key, cx);
        view
    }

    /// Gives the view of `key` the highlights of its sidecar, when the sidecar's text is
    /// not the one the view has.
    fn sync_sidecar(&mut self, key: &EdKey, cx: &mut Context<Self>) {
        let side = sidecar_path(&key.1);
        if let Some(save) = self.pdf_saves.get(&side) {
            self.show_highlights(&key.1, save.latest().clone(), None, cx);
            return;
        }
        let vault = self.vault.read(cx);
        let disk = match vault.notes.get(&side) {
            Some(NoteBody::Text(text, hash)) => Sidecar {
                text: text.clone(),
                hash: Some(hash.clone()),
            },
            Some(NoteBody::Lossy(text)) => Sidecar::from_text(text.to_string()),
            Some(NoteBody::Sealed(..)) => return,
            Some(NoteBody::Gone) => Sidecar::default(),
            body => {
                if self.pdfs[key].given.is_some() {
                    return;
                }
                let root = PathBuf::from(&vault.path);
                if !root.join(&side).is_file() {
                    Sidecar::default()
                } else {
                    if body.is_none() {
                        self.vault.update(cx, |v, cx| v.load_note(&side, cx));
                    }
                    let Ok(text) = vault_files::read_in_vault(&root, &side) else {
                        return;
                    };
                    Sidecar::from_text(text)
                }
            }
        };
        self.show_highlights(&key.1, disk, None, cx);
    }

    fn show_highlights(
        &mut self,
        pdf: &str,
        list: Sidecar,
        source: Option<EntityId>,
        cx: &mut App,
    ) {
        let mut parsed = None;
        for (k, entry) in &mut self.pdfs {
            if k.1 != pdf
                || entry
                    .given
                    .as_ref()
                    .is_some_and(|old| old.hash == list.hash)
            {
                continue;
            }
            if Some(entry.view.entity_id()) != source {
                let highlights = parsed.get_or_insert_with(|| parse_highlights(&list.text));
                entry
                    .view
                    .update(cx, |v, cx| v.set_highlights(highlights.clone(), cx));
            }
            entry.given = Some(list.clone());
        }
    }

    fn reject_sidecar(
        &mut self,
        pdf: &str,
        side: &str,
        mut disk: Sidecar,
        why: &str,
        persistent: bool,
        cx: &mut Context<Self>,
    ) {
        if disk.hash.is_none()
            && let Ok(text) = vault_files::read_in_vault(&self.vault_root(cx), side)
        {
            self.vault
                .update(cx, |v, _| v.took_save(side, text.clone()));
            disk = Sidecar::from_text(text);
        }
        for (key, entry) in &mut self.pdfs {
            if key.1 == pdf {
                entry.given = None;
            }
        }
        self.show_highlights(pdf, disk, None, cx);
        let message = format!("{side} {why}. Your highlight changes were not saved.");
        self.pdf_refusal = Some(message.clone());
        for (key, refused) in &mut self.moving {
            if key.1 == pdf {
                *refused = true;
            }
        }
        self.vault.update(cx, |v, cx| v.load_note(side, cx));
        if persistent {
            self.vault.update(cx, |v, cx| v.fail(message, cx));
        } else {
            self.set_notice(message, cx);
        }
    }

    fn on_pdf_event(&mut self, view: Entity<PdfView>, ev: &PdfViewEvent, cx: &mut Context<Self>) {
        let Some((key, entry)) = self.pdfs.iter().find(|(_, e)| e.view == view) else {
            return;
        };
        let pdf = key.1.clone();
        let PdfViewEvent::SaveHighlights {
            sidecar_path: side,
            revision,
            content,
        } = ev;
        if *revision != view.read(cx).highlight_rev {
            self.set_notice(
                format!("{side} changed. The earlier edit was not saved."),
                cx,
            );
            return;
        }
        let Some(given) = entry.given.clone() else {
            view.update(cx, |v, cx| v.set_highlights(Vec::new(), cx));
            self.set_notice(
                format!("{side} has not loaded. The change was not saved."),
                cx,
            );
            return;
        };
        let list = Sidecar::from_text(content.clone());
        if let Some(save) = self.pdf_saves.get_mut(side) {
            save.queued = Some(list.clone());
        } else {
            if let Some(NoteBody::Lossy(text)) = self.vault.read(cx).notes.get(side) {
                let disk = Sidecar::from_text(text.to_string());
                self.reject_sidecar(&pdf, side, disk, "is not valid UTF-8", false, cx);
                return;
            }
            if !keeps_all_highlights(&given.text) {
                self.reject_sidecar(
                    &pdf,
                    side,
                    given,
                    "has highlights that rnote cannot read",
                    true,
                    cx,
                );
                return;
            }
            let save = PdfSave {
                owner: view.entity_id(),
                disk: given.clone(),
                sent: list.clone(),
                queued: None,
                reread: false,
                held: None,
            };
            if !self.write_sidecar(&pdf, side.clone(), save, cx) {
                return;
            }
        }
        self.report_highlights(&pdf, &given.text, content, cx);
        self.show_highlights(&pdf, list, Some(view.entity_id()), cx);
    }

    fn write_sidecar(
        &mut self,
        pdf: &str,
        side: String,
        mut save: PdfSave,
        cx: &mut Context<Self>,
    ) -> bool {
        let vault = self.vault.read(cx);
        if vault.holds_saves(pdf) || vault.holds_saves(&side) {
            save.held = Some(HeldPdf::Send);
            self.pdf_saves.insert(side, save);
            return true;
        }
        let content = save.sent.text.to_string();
        let reply = match &save.disk.hash {
            Some(base) => {
                let write = vault.save(&side, content, base.to_string());
                cx.spawn(async move |_, _| Ok(write.await))
            }
            None => {
                let root = std::path::Path::new(&vault.path);
                if root.join(&side).exists() || !root.join(pdf).is_file() || vault.name.is_none() {
                    self.reject_sidecar(pdf, &side, save.disk, "cannot be written", true, cx);
                    return false;
                }
                let make = vault.call::<Written>(Op::Create {
                    path: side.clone(),
                    text: content,
                    reason: None,
                });
                cx.spawn(async move |_, _| {
                    make.await
                        .map(|w| w.hash.map_or(Save::Failed, Save::Saved))
                        .map_err(|e| format!("cannot be created: {e}"))
                })
            }
        };
        self.await_sidecar(side, save, reply, cx);
        true
    }

    fn await_sidecar(
        &mut self,
        side: String,
        save: PdfSave,
        reply: Task<Result<Save, String>>,
        cx: &mut Context<Self>,
    ) {
        let owner = save.owner;
        let create = save.disk.hash.is_none();
        self.pdf_saves.insert(side.clone(), save);
        let vault = self.vault.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let now = this
                .read_with(cx, |w, _| {
                    w.pdf_saves
                        .iter()
                        .find(|(_, s)| s.owner == owner)
                        .map(|(side, _)| side.clone())
                })
                .ok()
                .flatten();
            if let Some(now) = now {
                this.update(cx, |w, cx| {
                    let save = w.pdf_saves.remove(&now).unwrap();
                    w.sidecar_written(side, now, save, result, cx);
                })
                .ok();
            } else if create && let Ok(Save::Saved(hash)) = result {
                cx.update(|cx| discard_create(&vault, side, hash, cx));
            }
        })
        .detach();
    }

    fn sidecar_written(
        &mut self,
        old: String,
        side: String,
        mut save: PdfSave,
        reply: Result<Save, String>,
        cx: &mut Context<Self>,
    ) {
        let pdf = super::shown_path(&side).into_owned();
        let pdf = pdf.as_str();
        let vault = self.vault.read(cx);
        let root = std::path::Path::new(&vault.path);
        if vault.holds_saves(pdf)
            || vault.holds_saves(&side)
            || (old == side && vault.has_note(pdf) && !root.join(pdf).is_file())
        {
            save.held = Some(HeldPdf::Reply(old, reply));
            self.pdf_saves.insert(side, save);
            return;
        }
        if old != side {
            if let Ok(Save::Saved(hash)) = &reply {
                if save.disk.hash.is_none()
                    && root.join(&old).is_file()
                    && !root.join(&side).exists()
                    && !root.join(super::shown_path(&old).as_ref()).exists()
                {
                    let moved = vault.call::<Renamed>(Op::Rename {
                        from: old,
                        to: side.clone(),
                        reason: None,
                    });
                    let hash = hash.clone();
                    let reply = cx.spawn(async move |_, _| {
                        moved
                            .await
                            .map(|_| Save::Saved(hash))
                            .map_err(|e| format!("cannot be moved: {e}"))
                    });
                    self.await_sidecar(side, save, reply, cx);
                    return;
                }
            } else {
                if let Some(latest) = save.queued.take() {
                    save.sent = latest;
                }
                self.write_sidecar(pdf, side, save, cx);
                return;
            }
        }
        cx.notify();
        self.pdf_embeds.changed(pdf);
        match reply {
            Ok(Save::Saved(hash)) => {
                save.sent.hash = Some(hash.into());
                self.vault.update(cx, |v, cx| {
                    v.took_save(&side, save.sent.text.to_string());
                    if save.queued.is_none() && save.reread {
                        v.load_note(&side, cx);
                    }
                    cx.notify();
                });
                if let Some(next) = save.queued.take() {
                    save.disk = save.sent;
                    save.sent = next;
                    self.write_sidecar(pdf, side, save, cx);
                } else {
                    self.show_highlights(pdf, save.sent, None, cx);
                }
            }
            Ok(Save::Conflict(text, hash)) => {
                let disk = match self.vault.read(cx).notes.get(&side) {
                    Some(NoteBody::Text(now, base)) if Some(base) != save.disk.hash.as_ref() => {
                        Sidecar {
                            text: now.clone(),
                            hash: Some(base.clone()),
                        }
                    }
                    Some(NoteBody::Lossy(now)) => Sidecar::from_text(now.to_string()),
                    Some(NoteBody::Gone) => Sidecar::default(),
                    _ => {
                        self.vault
                            .update(cx, |v, _| v.took_save(&side, text.clone()));
                        Sidecar {
                            text: text.into(),
                            hash: Some(hash.into()),
                        }
                    }
                };
                self.reject_sidecar(pdf, &side, disk, "changed on disk", false, cx);
            }
            Ok(Save::Gone) => {
                self.vault
                    .update(cx, |v, _| v.notes.insert(side.clone(), NoteBody::Gone));
                self.reject_sidecar(
                    pdf,
                    &side,
                    Sidecar::default(),
                    "moved or was deleted",
                    false,
                    cx,
                );
            }
            Ok(Save::Lossy(text)) => {
                let disk = Sidecar::from_text(text.clone());
                self.vault.update(cx, |v, cx| v.show_lossy(&side, text, cx));
                self.reject_sidecar(pdf, &side, disk, "is not valid UTF-8", false, cx);
            }
            Err(why) => self.reject_sidecar(pdf, &side, save.disk, &why, true, cx),
            Ok(Save::Failed) => {
                self.reject_sidecar(pdf, &side, save.disk, "cannot be written", true, cx);
            }
        }
    }

    /// The pane body of a `.pdf` tab: the pages fill the pane.
    pub(super) fn pdf_pane(
        &mut self,
        v: &PaneView,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.pdf_view(&(v.id, path.to_string()), cx);
        if v.focused
            && (self.focus_note || self.focus.is_focused(window))
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && !self.task_input_focused(window, cx)
        {
            window.focus(&view.focus_handle(cx), cx);
            self.focus_note = false;
        }
        view.into_any_element()
    }

    /// The outline of the PDF in the focused pane, empty until the file has opened;
    /// none when the focused tab is not a PDF.
    pub fn active_pdf_outline(&self, cx: &App) -> Option<Vec<OutlineEntry>> {
        let path = self
            .layout
            .current()
            .filter(|p| rnote_pdf::is_pdf_path(p))?;
        let key = (self.layout.focused, path.to_string());
        Some(
            self.pdfs
                .get(&key)
                .map(|e| e.view.read(cx).outline().to_vec())
                .unwrap_or_default(),
        )
    }

    /// The PDF view of the focused pane, when its tab is a PDF that has one.
    pub(crate) fn active_pdf(&self) -> Option<Entity<PdfView>> {
        let path = self.layout.current()?.to_string();
        let key = (self.layout.focused, path);
        self.pdfs.get(&key).map(|e| e.view.clone())
    }

    /// Scrolls the PDF of the focused pane to `page` (1-based).
    pub fn jump_active_pdf_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(path) = self.layout.current().filter(|p| rnote_pdf::is_pdf_path(p)) else {
            return;
        };
        let key = (self.layout.focused, path.to_string());
        let view = self.pdf_view(&key, cx);
        view.update(cx, |v, cx| v.jump_to_page(page, cx));
    }

    /// Scrolls the PDF of the focused pane to highlight `id` and marks it.
    pub fn jump_active_pdf_highlight(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(view) = self.active_pdf() {
            view.update(cx, |v, cx| v.jump_to_highlight(id, cx));
        }
    }
}

#[cfg(test)]
#[gpui_kit::test]
fn pdf_embeds_drop_a_folder_and_bound_the_files_kept(cx: &mut gpui_kit::TestAppContext) {
    use super::windows::draw;
    use super::wiring_tests::dir_vault;
    use crate::vault::VaultEvent;
    let d = dir_vault(&[("A.md", "body")], cx);
    let names: Vec<_> = (0..super::EMBEDS_MAX + 4)
        .map(|n| format!("a/{n}.pdf"))
        .collect();
    d.vault.update(cx, |v, _| {
        v.files = std::sync::Arc::new(names.iter().map(String::as_str).collect())
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let (cache, peek) = d.ws.update(cx, |w, cx| {
        let ed = w.eds.open.values().next().unwrap().view.entity_id();
        (w.pdf_embeds.files.clone(), w.highlight_peek(ed, cx))
    });
    for change in [
        PathChange::Moved("a".into(), "b".into()),
        PathChange::Deleted("a".into()),
    ] {
        peek("a/0.pdf#hl-1");
        assert_eq!(cache.borrow().len(), 1);
        d.vault
            .update(cx, |_, cx| cx.emit(VaultEvent::Path(change)));
        assert!(cache.borrow().is_empty());
    }
    for name in names {
        peek(&format!("{name}#hl-1"));
    }
    assert_eq!(cache.borrow().len(), super::EMBEDS_MAX);
    cx.run_until_parked();
    drop(peek);
    d.ws.update(cx, |_, cx| cx.notify());
    draw(d.w, cx);
    assert!(cache.borrow().is_empty());
}
