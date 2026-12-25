//! PDF tabs and the highlights in their sidecar notes.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EntityId, Focusable, SharedString, Subscription, Window,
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
    /// The hash of the sidecar text whose highlights the view has: `Some(None)` with no
    /// sidecar, `None` before the view got any.
    pub(super) given: Option<Option<String>>,
    pub(super) _obs: Subscription,
    pub(super) _sub: Subscription,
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

    /// What an editor needs to draw its `![[file.pdf#hl-x]]` embeds: the highlight that
    /// a target names, read from the vault.
    pub(super) fn highlight_peek(&self, cx: &App) -> PeekHighlight {
        let vault = self.vault.read(cx);
        let (files, root) = (vault.files.clone(), PathBuf::from(&vault.path));
        Rc::new(move |target| {
            let target = target.split('|').next().unwrap_or("");
            let (name, sub) = target.split_once('#')?;
            let PdfTarget::Highlight(id) = rnote_pdf::parse_pdf_subpath(sub)? else {
                return None;
            };
            let pdf = crate::vault::resolve_in(&files, name.trim())
                .filter(|p| rnote_pdf::is_pdf_path(p))?;
            let file = resolve_vault_pdf(&root, &pdf).ok()?;
            let highlight = find_highlight(&root, &pdf, &id)?;
            let modified = file.metadata().and_then(|m| m.modified()).ok();
            Some(HighlightEmbed {
                pdf,
                file,
                modified,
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
        // While a write is on the way the vault's text is behind the views.
        if self.pdf_saves.contains_key(&side) {
            return;
        }
        let Some(given) = self.pdfs.get(key).map(|e| e.given.clone()) else {
            return;
        };
        let vault = self.vault.read(cx);
        let found: Option<(SharedString, String)> = match vault.notes.get(&side) {
            Some(NoteBody::Text(text, hash)) => Some((text.clone(), hash.to_string())),
            Some(NoteBody::Lossy(_)) => return,
            Some(NoteBody::Gone) => None,
            // The file list leaves out dot files, so the disk says if the sidecar is there.
            body => {
                let ask = body.is_none();
                let root = PathBuf::from(&vault.path);
                if !root.join(&side).is_file() {
                    None
                } else {
                    if ask {
                        self.vault.update(cx, |v, cx| v.load_note(&side, cx));
                    }
                    if matches!(given, Some(Some(_))) {
                        return;
                    }
                    // Until the engine answers, a view with no sidecar text shows the disk.
                    vault_files::read_in_vault(&root, &side).ok().map(|t| {
                        let hash = text_hash(&t);
                        (t.into(), hash)
                    })
                }
            }
        };
        let hash = found.as_ref().map(|f| f.1.clone());
        if given.as_ref() == Some(&hash) {
            return;
        }
        let highlights = found.map_or_else(Vec::new, |(text, _)| parse_highlights(&text));
        if let Some(entry) = self.pdfs.get_mut(key) {
            entry.given = Some(hash);
            entry
                .view
                .update(cx, |v, cx| v.set_highlights(highlights, cx));
        }
    }

    /// Gives every view of the PDF `pdf` the highlights of the sidecar text `text`.
    fn show_highlights(&self, pdf: &str, text: &str, not: Option<EntityId>, cx: &mut App) {
        for (k, e) in &self.pdfs {
            if k.1 == pdf && Some(e.view.entity_id()) != not {
                let highlights = parse_highlights(text);
                e.view.update(cx, |v, cx| v.set_highlights(highlights, cx));
            }
        }
    }

    /// Notes that every view of the PDF `pdf` has the sidecar text with `hash`.
    fn gave(&mut self, pdf: &str, hash: Option<String>) {
        for (k, e) in &mut self.pdfs {
            if k.1 == pdf {
                e.given = Some(hash.clone());
            }
        }
    }

    fn on_pdf_event(&mut self, view: Entity<PdfView>, ev: &PdfViewEvent, cx: &mut Context<Self>) {
        let Some(key) = self
            .pdfs
            .iter()
            .find(|(_, e)| e.view == view)
            .map(|(k, _)| k.clone())
        else {
            return;
        };
        let PdfViewEvent::SaveHighlights {
            sidecar_path: side,
            content,
        } = ev;
        if let Some(next) = self.pdf_saves.get_mut(side) {
            *next = Some(content.clone());
        } else {
            let vault = self.vault.read(cx);
            let existing = match vault.notes.get(side) {
                Some(NoteBody::Text(t, _)) => Some(t.to_string()),
                _ => vault_files::read_in_vault(std::path::Path::new(&vault.path), side).ok(),
            };
            if existing
                .as_deref()
                .is_some_and(|t| !keeps_all_highlights(t))
            {
                let msg = format!(
                    "{side} has highlights that rnote cannot read, so the change was not saved."
                );
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
                return;
            }
            self.report_highlights(&key.1, side, existing.as_deref(), content, cx);
            let base = self.pdfs.get(&key).and_then(|e| e.given.clone().flatten());
            self.write_sidecar(&key.1, side.clone(), content.clone(), base, cx);
        }
        // The other panes that show this file change at once.
        self.show_highlights(&key.1, content, Some(view.entity_id()), cx);
    }

    /// Writes `content` as the sidecar `side` of the PDF `pdf`: over the text with hash
    /// `base`, or with no `base` as a new file.
    fn write_sidecar(
        &mut self,
        pdf: &str,
        side: String,
        content: String,
        base: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let vault = self.vault.read(cx);
        // A file that is there but was never read must not be written over, and before
        // the engine has opened the vault there is none to make a file in.
        let refused = vault.holds_saves(&side)
            || base.is_none()
                && (std::path::Path::new(&vault.path).join(&side).exists() || vault.name.is_none());
        if refused {
            let msg = format!("Cannot save {side}.");
            self.vault.update(cx, |v, cx| v.fail(msg, cx));
            return;
        }
        let reply = match base {
            Some(base) => {
                let save = vault.save(&side, content.clone(), base);
                cx.spawn(async move |_, _| Some(save.await))
            }
            None => {
                let hash = text_hash(&content);
                let make = self
                    .vault
                    .update(cx, |v, cx| v.create(side.clone(), content.clone(), cx));
                cx.spawn(async move |_, _| make.await.map(|_| Save::Saved(hash)))
            }
        };
        self.pdf_saves.insert(side.clone(), None);
        let pdf = pdf.to_string();
        cx.spawn(async move |this, cx| {
            let r = reply.await;
            this.update(cx, |w, cx| w.sidecar_written(&pdf, side, content, r, cx))
                .ok();
        })
        .detach();
    }

    /// The reply of a sidecar write; none when the vault already said why it failed.
    fn sidecar_written(
        &mut self,
        pdf: &str,
        side: String,
        content: String,
        r: Option<Save>,
        cx: &mut Context<Self>,
    ) {
        let Some(next) = self.pdf_saves.remove(&side) else {
            return;
        };
        match r {
            Some(Save::Saved(hash)) => {
                self.gave(pdf, Some(hash.clone()));
                self.vault.update(cx, |v, _| v.took_save(&side, content));
                if let Some(next) = next {
                    self.write_sidecar(pdf, side, next, Some(hash), cx);
                }
            }
            Some(Save::Conflict(text, hash)) => {
                self.show_highlights(pdf, &text, None, cx);
                self.gave(pdf, Some(hash));
                self.vault.update(cx, |v, _| v.took_save(&side, text));
                self.set_notice(
                    format!("{side} changed on disk, so the last highlight change was not saved."),
                    cx,
                );
            }
            Some(Save::Gone) => {
                self.gave(pdf, None);
                self.set_notice(format!("{side} moved or was deleted."), cx);
            }
            Some(Save::Lossy(_)) => {
                self.set_notice(
                    format!("{side} is not valid UTF-8, so it is not saved."),
                    cx,
                );
            }
            Some(Save::Failed) => {
                let msg = format!("Cannot save {side}.");
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
            }
            None => {}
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
