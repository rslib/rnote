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
use rnote_client::proto::{ErrorKind, Op};
use rnote_pdf::{OutlineEntry, PdfHighlight, PdfTarget, parse_highlights, sidecar_path};

use super::editors::EdKey;
use super::{PaneView, SIDECAR_MAX_BYTES, Workspace, read_vault_head, vault_files};
use crate::editor::{HighlightEmbed, PeekHighlight};
use crate::engine::{NoteText, Renamed, Written};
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
    write: u64,
    moved: bool,
    disk: Sidecar,
    sent: Sidecar,
    queued: Option<Sidecar>,
    reread: bool,
    held: Option<HeldPdf>,
    /// The change record of the create, when the last write made the file.
    made: Rc<Cell<Option<i64>>>,
}

enum HeldPdf {
    Send,
    Reply(String, Result<Save, String>),
}

impl PdfSave {
    #[cfg(test)]
    pub(super) fn waiting(owner: EntityId) -> Self {
        Self {
            owner,
            write: 0,
            moved: false,
            disk: Sidecar::from_text(String::new()),
            sent: Sidecar::from_text(String::new()),
            queued: None,
            reread: false,
            held: None,
            made: Rc::default(),
        }
    }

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
    #[cfg(test)]
    counts: Rc<std::cell::Cell<(usize, usize)>>,
    pub(super) rev: u64,
}

#[derive(Default)]
struct EmbeddedPdf {
    editors: Vec<(EntityId, Weak<()>)>,
    read: Option<Task<()>>,
    data: Option<(PathBuf, Option<SystemTime>, Vec<PdfHighlight>)>,
}

impl PdfEmbeds {
    pub(super) fn changed(&mut self, path: &str) {
        let pdf = super::shown_path(path);
        if rnote_pdf::is_pdf_path(&pdf) {
            if let Some(entry) = self.files.borrow_mut().get_mut(pdf.as_ref()) {
                entry.read = None;
            }
            self.rev += 1;
        }
    }

    pub(super) fn retain(&mut self, open: impl Fn(&EntityId) -> bool) {
        let mut files = self.files.borrow_mut();
        let full = files.len() == super::EMBEDS_MAX;
        files.retain(|_, entry| {
            entry
                .editors
                .retain(|(id, link)| open(id) && link.strong_count() != 0);
            !entry.editors.is_empty()
        });
        if full && files.len() < super::EMBEDS_MAX {
            self.rev += 1;
        }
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

fn waits_for_path(vault: &Vault, side: &str, written_here: bool) -> bool {
    let pdf = super::shown_path(side);
    vault.holds_saves(&pdf)
        || vault.holds_saves(side)
        || (written_here
            && vault.has_note(&pdf)
            && !std::path::Path::new(&vault.path)
                .join(pdf.as_ref())
                .is_file())
}

/// Rolls back the create `made` of `side` when its PDF is gone. The engine refuses it once the
/// file has a later change.
fn discard_create(vault: &Entity<Vault>, side: String, made: i64, cx: &mut App) -> Task<()> {
    let v = vault.read(cx);
    let root = std::path::Path::new(&v.path);
    if root.join(super::shown_path(&side).as_ref()).exists() || !root.join(&side).exists() {
        return Task::ready(());
    }
    let remove = v.call::<serde_json::Value>(Op::Rollback { change: made });
    let vault = vault.clone();
    cx.spawn(async move |cx| {
        if let Err(e) = remove.await
            && !matches!(e.kind, Some(ErrorKind::NotFound | ErrorKind::Conflict))
        {
            vault.update(cx, |v, cx| v.fail(format!("Cannot remove {side}: {e}"), cx));
        }
    })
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
        let (PathChange::Moved(from, _) | PathChange::Deleted(from)) = change;
        let changed: Vec<_> = self
            .pdf_saves
            .extract_if(|side, _| rnote_core::is_at_or_in(&super::shown_path(side), from))
            .collect();
        for (side, mut save) in changed {
            let pdf = super::shown_path(&side);
            let (lost, why) = if let Some(next) = followed(&pdf, std::slice::from_ref(change))
                && rnote_pdf::is_pdf_path(&next)
            {
                save.moved = true;
                let Some(other) = self.pdf_saves.insert(sidecar_path(&next), save) else {
                    continue;
                };
                (other, format!("{next} was replaced"))
            } else if matches!(change, PathChange::Moved(..)) {
                (save, format!("{pdf} no longer has a PDF file name"))
            } else {
                (save, format!("{pdf} was deleted"))
            };
            if let Some(HeldPdf::Reply(at, Ok(Save::Saved(_)))) = lost.held
                && let Some(made) = lost.made.get()
            {
                discard_create(&self.vault, at, made, cx).detach();
            }
            let msg = format!("{why}. Your highlight changes were not saved.");
            self.pdf_refusal = Some(msg.clone());
            self.set_notice(msg, cx);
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
                let here = matches!(held, HeldPdf::Reply(old, _) if old == side);
                (!waits_for_path(vault, side, here)).then(|| side.clone())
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
        #[cfg(test)]
        let counts = self.pdf_embeds.counts.clone();
        let link = Rc::new(());
        let (ws, app) = (cx.weak_entity(), cx.to_async());
        Rc::new(move |target| {
            let (name, sub) = target.split('|').next()?.split_once('#')?;
            let PdfTarget::Highlight(id) = rnote_pdf::parse_pdf_subpath(sub)? else {
                return None;
            };
            let pdf = crate::vault::resolve_in(&files, name.trim())
                .filter(|p| rnote_pdf::is_pdf_path(p))?;
            #[cfg(test)]
            counts.set((counts.get().0 + 1, counts.get().1));
            let mut cache = cache.borrow_mut();
            if cache.len() >= super::EMBEDS_MAX && !cache.contains_key(&pdf) {
                return None;
            }
            let entry = cache.entry(pdf.clone()).or_default();
            let owner = Rc::downgrade(&link);
            if !entry.editors.iter().any(|(_, old)| old.ptr_eq(&owner)) {
                entry.editors.push((editor, owner));
            }
            if entry.read.is_none() {
                #[cfg(test)]
                counts.set((counts.get().0, counts.get().1 + 1));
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
            self.sync_sidecar(key, false, cx);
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
        self.sync_sidecar(key, true, cx);
        view
    }

    /// Gives the view of `key` the highlights of its sidecar, when the sidecar's text is
    /// not the one the view has.
    fn sync_sidecar(&mut self, key: &EdKey, opening: bool, cx: &mut Context<Self>) {
        let side = sidecar_path(&key.1);
        if let Some(save) = self.pdf_saves.get(&side) {
            self.show_highlights(&key.1, save.latest().clone(), None, cx);
            return;
        }
        let vault = self.vault.read(cx);
        let disk = match vault.notes.get(&side) {
            Some(NoteBody::Text(text, hash)) if text.len() <= SIDECAR_MAX_BYTES => Sidecar {
                text: text.clone(),
                hash: Some(hash.clone()),
            },
            Some(NoteBody::Lossy(text)) if text.len() <= SIDECAR_MAX_BYTES => {
                Sidecar::from_text(text.to_string())
            }
            Some(NoteBody::Sealed(..)) => return,
            Some(NoteBody::Text(..) | NoteBody::Lossy(_) | NoteBody::Unreadable(_)) => {
                self.hide_highlights(&key.1, cx);
                return;
            }
            Some(NoteBody::Gone) => Sidecar::default(),
            body => {
                if self.pdfs[key].given.is_some() {
                    return;
                }
                let root = PathBuf::from(&vault.path);
                let exists = root.join(&side).is_file();
                if (body.is_none() && exists)
                    || (opening && matches!(body, Some(NoteBody::Loading)))
                {
                    self.vault.update(cx, |v, cx| v.load_note(&side, cx));
                }
                if !exists {
                    Sidecar::default()
                } else {
                    let Ok(text) =
                        vault_files::read_in_vault(&root, &side, SIDECAR_MAX_BYTES as u64)
                    else {
                        self.hide_highlights(&key.1, cx);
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

    /// Shows no highlights of `pdf` and refuses edits, because its sidecar cannot be used.
    fn hide_highlights(&mut self, pdf: &str, cx: &mut Context<Self>) {
        for (key, entry) in &mut self.pdfs {
            if key.1 != pdf {
                continue;
            }
            entry.given = None;
            if !entry.view.read(cx).highlights().is_empty() {
                entry
                    .view
                    .update(cx, |v, cx| v.set_highlights(Vec::new(), cx));
            }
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
        let mut usable = disk.text.len() <= SIDECAR_MAX_BYTES;
        let root = self.vault_root(cx);
        if disk.hash.is_none() {
            match vault_files::read_in_vault(&root, side, SIDECAR_MAX_BYTES as u64) {
                Ok(text) => {
                    self.vault.update(cx, |v, cx| {
                        v.took_save(side, text.clone());
                        cx.notify();
                    });
                    disk = Sidecar::from_text(text);
                }
                Err(_) => usable = root.join(side).symlink_metadata().is_err(),
            }
        }
        if usable {
            for (key, entry) in &mut self.pdfs {
                if key.1 == pdf {
                    entry.given = None;
                }
            }
            self.show_highlights(pdf, disk, None, cx);
        } else {
            self.hide_highlights(pdf, cx);
        }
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
            let size = self
                .vault_root(cx)
                .join(side)
                .metadata()
                .map_or(0, |m| m.len());
            let why = if size > SIDECAR_MAX_BYTES as u64 {
                "is too large"
            } else {
                "has not loaded"
            };
            self.set_notice(format!("{side} {why}. The change was not saved."), cx);
            return;
        };
        if content.len() > SIDECAR_MAX_BYTES {
            view.update(cx, |v, cx| {
                v.set_highlights(parse_highlights(&given.text), cx)
            });
            self.set_notice(
                format!("{side} would be too large. The change was not saved."),
                cx,
            );
            return;
        }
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
                write: 0,
                moved: false,
                disk: given.clone(),
                sent: list.clone(),
                queued: None,
                reread: false,
                held: None,
                made: Rc::default(),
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
        if waits_for_path(vault, &side, false) {
            save.held = Some(HeldPdf::Send);
            self.pdf_saves.insert(side, save);
            return true;
        }
        let content = save.sent.text.to_string();
        save.made = Rc::default();
        let made = save.made.clone();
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
                let make = self.vault.update(cx, |v, _| {
                    v.error = None;
                    v.call::<Written>(Op::Create {
                        path: side.clone(),
                        text: content,
                        reason: None,
                    })
                });
                cx.spawn(async move |_, _| {
                    make.await
                        .map(|w| {
                            made.set(w.record);
                            w.hash.map_or(Save::Failed, Save::Saved)
                        })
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
        mut save: PdfSave,
        reply: Task<Result<Save, String>>,
        cx: &mut Context<Self>,
    ) {
        self.pdf_write += 1;
        let write = self.pdf_write;
        save.write = write;
        save.moved = false;
        let made = save.made.clone();
        self.pdf_saves.insert(side.clone(), save);
        let vault = self.vault.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let now = this
                .read_with(cx, |w, _| {
                    w.pdf_saves
                        .iter()
                        .find(|(_, s)| s.write == write)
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
            } else if let (Ok(Save::Saved(_)), Some(made)) = (result, made.get()) {
                cx.update(|cx| discard_create(&vault, side, made, cx).detach());
            }
        })
        .detach();
    }

    fn check_moved_sidecar(
        &mut self,
        old: String,
        side: String,
        save: PdfSave,
        hash: String,
        cx: &mut Context<Self>,
    ) {
        let vault = self.vault.clone();
        let v = vault.read(cx);
        let root = std::path::Path::new(&v.path);
        let rename = if root.join(&side).exists() {
            None
        } else if old != side
            && root.join(&old).is_file()
            && !root.join(super::shown_path(&old).as_ref()).exists()
        {
            Some(v.call::<Renamed>(Op::Rename {
                from: old.clone(),
                to: side.clone(),
                folder: None,
                reason: None,
            }))
        } else {
            self.write_sidecar(&super::shown_path(&side), side.clone(), save, cx);
            return;
        };
        let path = side.clone();
        let made = save.made.get();
        let reply = cx.spawn(async move |_, cx| {
            let failure = match rename {
                Some(move_file) => move_file.await.err(),
                None => None,
            };
            let read = vault.read_with(cx, |v, _| {
                v.call::<NoteText>(Op::Read { path: path.clone() })
            });
            let result = read.await;
            let landed = result.as_ref().is_ok_and(|n| n.hash == hash);
            if old != path
                && let Some(made) = made
            {
                cx.update(|cx| discard_create(&vault, old, made, cx).detach());
            }
            match result {
                Ok(_) if landed => Ok(Save::Saved(hash)),
                Ok(n) => Ok(crate::vault::after_refusal(n)),
                Err(e) if e.kind == Some(ErrorKind::NotFound) && failure.is_none() => {
                    Ok(Save::Gone)
                }
                Err(e) => Err(format!("cannot be moved: {}", failure.unwrap_or(e))),
            }
        });
        self.await_sidecar(side, save, reply, cx);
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
        if waits_for_path(vault, &side, old == side) {
            save.held = Some(HeldPdf::Reply(old, reply));
            self.pdf_saves.insert(side, save);
            return;
        }
        if save.moved {
            if let Ok(Save::Saved(hash)) = reply {
                self.check_moved_sidecar(old, side, save, hash, cx);
            } else {
                if let Some(latest) = save.queued.take() {
                    save.sent = latest;
                }
                self.write_sidecar(pdf, side, save, cx);
            }
            return;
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
                        self.vault.update(cx, |v, cx| {
                            v.took_save(&side, text.clone());
                            cx.notify();
                        });
                        Sidecar {
                            text: text.into(),
                            hash: Some(hash.into()),
                        }
                    }
                };
                self.reject_sidecar(pdf, &side, disk, "changed on disk", false, cx);
            }
            Ok(Save::Gone) => {
                self.vault.update(cx, |v, cx| {
                    v.notes.insert(side.clone(), NoteBody::Gone);
                    cx.notify();
                });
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
            && self.name_box.is_none()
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
fn a_cleanup_only_reports_a_real_rollback_error(cx: &mut gpui_kit::TestAppContext) {
    use super::wiring_tests::{dir_vault, fake_engine, wait};

    for kind in ["not_found", "conflict", "denied", "io"] {
        let d = dir_vault(&[], cx);
        fake_engine(&d, None, cx);
        let side = sidecar_path("doc.pdf");
        std::fs::write(d.root.join(&side), "ours").unwrap();
        std::fs::write(d.root.join("rollback-error"), kind).unwrap();
        let undo = cx.update(|cx| discard_create(&d.vault, side.clone(), 2, cx));
        wait(&d, cx, "the rollback", |_| undo.is_ready());
        assert!(d.root.join("rollback-reply").exists());
        assert_eq!(
            d.vault.read_with(cx, |v, _| v.error.is_some()),
            matches!(kind, "denied" | "io"),
            "{kind}"
        );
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

#[cfg(test)]
#[gpui_kit::test]
fn edits_in_two_editors_never_cycle_through_the_pdf_cache(cx: &mut gpui_kit::TestAppContext) {
    use super::{EMBEDS_MAX, windows::draw, wiring_tests::dir_vault};
    let names: Vec<_> = (0..=EMBEDS_MAX).map(|n| format!("{n}.pdf")).collect();
    let mut notes = [String::from("a"), String::from("b")];
    for (i, name) in names.iter().enumerate() {
        notes[i % 2].push_str(&format!("\n\n![[{name}#hl-1]]"));
    }
    let d = dir_vault(&[("A.md", &notes[0]), ("B.md", &notes[1])], cx);
    for name in &names {
        std::fs::write(d.root.join(name), "pdf").unwrap();
        std::fs::write(d.root.join(sidecar_path(name)), "[]").unwrap();
    }
    d.vault.update(cx, |v, _| {
        v.files = std::sync::Arc::new(
            names
                .iter()
                .map(String::as_str)
                .chain(["A.md", "B.md"])
                .collect(),
        );
    });
    d.ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.layout.split(super::Axis::Row);
        w.open_note("B.md", cx);
    });
    draw(d.w, cx);
    let (eds, counts, cache) = d.ws.update(cx, |w, cx| {
        let eds: Vec<_> = w
            .eds
            .open
            .values()
            .map(|ed| (ed.view.clone(), w.highlight_peek(ed.view.entity_id(), cx)))
            .collect();
        (eds, w.pdf_embeds.counts.clone(), w.pdf_embeds.files.clone())
    });
    assert_eq!(eds.len(), 2);
    for round in 0..3 {
        d.ws.update(cx, |_, cx| cx.notify());
        draw(d.w, cx);
        if let Some(absent) = names.iter().find(|p| !cache.borrow().contains_key(*p)) {
            eds[1].1(&format!("{absent}#hl-1"));
        }
        for (i, name) in names.iter().enumerate() {
            eds[i % 2].1(&format!("{name}#hl-1"));
        }
        cx.run_until_parked();
        draw(d.w, cx);
        assert_eq!(counts.get().1, EMBEDS_MAX, "round {round}");
        let before = counts.get();
        for (ed, _) in &eds {
            ed.update(cx, |e, cx| e.insert_at(0, "x", cx));
        }
        draw(d.w, cx);
        assert_eq!(counts.get(), before, "typing must keep the cached lookups");
    }
    let absent = names
        .iter()
        .find(|p| !cache.borrow().contains_key(*p))
        .unwrap();
    d.ws.update(cx, |w, cx| {
        let before = w.pdf_embeds.rev;
        w.pdf_changed(&sidecar_path(absent), cx);
        assert!(w.pdf_embeds.rev > before);
    });
}
