//! PDF tabs and the highlights in their sidecar notes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EntityId, Focusable, SharedString, Subscription, Task, Window,
};
use rnote_pdf::{OutlineEntry, PdfHighlight, PdfTarget, parse_highlights, sidecar_path};

use super::editors::EdKey;
use super::{PaneView, SIDECAR_MAX_BYTES, Workspace, read_vault_head, vault_files};
use crate::editor::{HighlightEmbed, PeekHighlight};
use crate::pdf_view::{PdfView, PdfViewEvent};
use crate::vault::{NoteBody, Save, text_hash};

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
    pub(super) rev: u64,
}

#[derive(Default)]
struct EmbeddedPdf {
    editors: HashSet<EntityId>,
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
        self.files.borrow_mut().retain(|_, entry| {
            entry.editors.retain(&open);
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

impl Workspace {
    /// Forgets the PDF views of `path`, or of a file under the folder `path`; releases
    /// their GPU textures so closing or moving a PDF never leaks images.
    pub(super) fn drop_pdfs(&mut self, path: &str, cx: &mut Context<Self>) {
        let dir = format!("{path}/");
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
        let (ws, app) = (cx.weak_entity(), cx.to_async());
        Rc::new(move |target| {
            let (name, sub) = target.split('|').next()?.split_once('#')?;
            let PdfTarget::Highlight(id) = rnote_pdf::parse_pdf_subpath(sub)? else {
                return None;
            };
            let pdf = crate::vault::resolve_in(&files, name.trim())
                .filter(|p| rnote_pdf::is_pdf_path(p))?;
            let mut cache = cache.borrow_mut();
            let entry = cache.entry(pdf.clone()).or_default();
            entry.editors.insert(editor);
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
        self.vault.update(cx, |v, cx| {
            v.load_note(side, cx);
            v.fail(
                format!("{side} {why}. Your highlight changes were not saved."),
                cx,
            );
        });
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
            if matches!(
                self.vault.read(cx).notes.get(side),
                Some(NoteBody::Lossy(_))
            ) || !keeps_all_highlights(&given.text)
            {
                self.reject_sidecar(
                    &pdf,
                    side,
                    given,
                    "has highlights that rnote cannot read",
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
        save: PdfSave,
        cx: &mut Context<Self>,
    ) -> bool {
        let vault = self.vault.read(cx);
        let base = &save.disk.hash;
        if vault.holds_saves(&side)
            || base.is_none()
                && (std::path::Path::new(&vault.path).join(&side).exists() || vault.name.is_none())
        {
            self.reject_sidecar(pdf, &side, save.disk, "cannot be written", cx);
            return false;
        }
        let content = save.sent.text.to_string();
        let reply = match base {
            Some(base) => {
                let write = vault.save(&side, content, base.to_string());
                cx.spawn(async move |_, _| Some(write.await))
            }
            None => {
                let hash = text_hash(&content);
                let make = self
                    .vault
                    .update(cx, |v, cx| v.create(side.clone(), content, cx));
                cx.spawn(async move |_, _| make.await.map(|_| Save::Saved(hash)))
            }
        };
        self.pdf_saves.insert(side.clone(), save);
        let pdf = pdf.to_string();
        cx.spawn(async move |this, cx| {
            let r = reply.await;
            this.update(cx, |w, cx| w.sidecar_written(&pdf, side, r, cx))
                .ok();
        })
        .detach();
        true
    }

    fn sidecar_written(
        &mut self,
        pdf: &str,
        side: String,
        r: Option<Save>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut save) = self.pdf_saves.remove(&side) else {
            return;
        };
        cx.notify();
        self.pdf_embeds.changed(pdf);
        match r {
            Some(Save::Saved(hash)) => {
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
            Some(Save::Conflict(text, hash)) => {
                let disk = Sidecar {
                    text: text.clone().into(),
                    hash: Some(hash.into()),
                };
                self.vault.update(cx, |v, _| v.took_save(&side, text));
                self.reject_sidecar(pdf, &side, disk, "changed on disk", cx);
            }
            Some(Save::Gone) => {
                self.vault
                    .update(cx, |v, _| v.notes.insert(side.clone(), NoteBody::Gone));
                self.reject_sidecar(pdf, &side, Sidecar::default(), "moved or was deleted", cx);
            }
            Some(Save::Lossy(text)) => {
                let disk = Sidecar::from_text(text.clone());
                self.vault.update(cx, |v, cx| v.show_lossy(&side, text, cx));
                self.reject_sidecar(pdf, &side, disk, "is not valid UTF-8", cx);
            }
            Some(Save::Failed) | None => {
                self.reject_sidecar(pdf, &side, save.disk, "cannot be written", cx);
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
