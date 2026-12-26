//! What a window does with papers: open a citation, refresh the notes, copy a PDF.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{Context, Entity, Task};
use rnote_client::proto::PapersReply;
use rnote_core::{Paper, PropNode, PropScalar, add_pdf_link, paper_file_stem};
use rnote_pdf::{PdfHighlight, is_pdf_path, parse_highlights, sidecar_path};

use super::command_asks;
use super::vault_files::store_pdf;
use super::{SIDECAR_MAX_BYTES, Workspace, read_vault_head};
use crate::editor::EditorView;
use crate::editor::highlights::{HighlightRequest, HighlightsData};
use crate::editor::papers::{PaperItem, paper_items};
use crate::paths::Paths;
use crate::vault::{NoteBody, PaperRefresh, refreshed_paper, resolve_in};

const NO_CITEKEY: &str = "This note has no citekey property.";

/// The `citekey` of a paper note, from its front matter.
fn citekey_of(text: &str) -> Option<String> {
    rnote_core::parse_front_matter_tree(text)
        .into_iter()
        .find_map(|(k, v)| match v {
            PropNode::Scalar(PropScalar::Text(s) | PropScalar::Number(s))
                if k == "citekey" && !s.is_empty() =>
            {
                Some(s)
            }
            _ => None,
        })
}

fn refreshed_notice(written: usize, skipped: usize) -> String {
    let notes = if written == 1 { "note" } else { "notes" };
    let skipped = match skipped {
        0 => String::new(),
        n => format!(", {n} skipped"),
    };
    format!("Refreshed {written} paper {notes}{skipped}.")
}

/// What the `highlights` fence `source` shows in a note with text `note`: the highlights
/// of the PDF it names, else of the first PDF that the note links.
fn read_highlights(root: &Path, files: &Paths, note: &str, source: &str) -> HighlightsData {
    let pdf_of = |target: &str| resolve_in(files, target).filter(|p| is_pdf_path(p));
    let source = source.trim();
    let pdf = if source.is_empty() {
        let links = rnote_core::parse(note).links;
        match links.iter().find_map(|l| pdf_of(&l.target)) {
            Some(pdf) => pdf,
            None if links.iter().any(|l| is_pdf_path(&l.target)) => {
                return HighlightsData::NotFound;
            }
            None => return HighlightsData::NoPdf,
        }
    } else {
        let name = source.trim_start_matches(['!', '[']).trim_end_matches(']');
        let name = name.split(['|', '#']).next().unwrap_or_default();
        match pdf_of(name.trim()) {
            Some(pdf) => pdf,
            None => return HighlightsData::NotFound,
        }
    };
    let side = read_vault_head(root, &sidecar_path(&pdf), SIDECAR_MAX_BYTES);
    let mut list = side.map_or(Vec::new(), |text| parse_highlights(&text));
    // Down the page, then across it.
    list.sort_by(|a, b| {
        let top = |h: &PdfHighlight| h.rects.first().map_or((0.0, 0.0), |r| (r[1], r[0]));
        let (a_top, b_top) = (top(a), top(b));
        (a.page.cmp(&b.page))
            .then(a_top.0.total_cmp(&b_top.0))
            .then(a_top.1.total_cmp(&b_top.1))
    });
    HighlightsData::Found { pdf, list }
}

impl Workspace {
    /// Reads one `highlights` block off the UI thread and draws the editors again.
    pub(super) fn load_highlights(&mut self, request: HighlightRequest, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        let (root, files) = (PathBuf::from(&vault.path), vault.files.clone());
        let note = match vault.notes.get(&request.key.note_path) {
            Some(NoteBody::Text(text, _) | NoteBody::Lossy(text)) => text.clone(),
            _ => Default::default(),
        };
        let source = request.key.source.clone();
        let read = cx
            .background_executor()
            .spawn(async move { read_highlights(&root, &files, &note, &source) });
        cx.spawn(async move |this, cx| {
            let data = read.await;
            this.update(cx, |w, cx| {
                if w.highlights.finish(&request, data) {
                    w.redraw_query_blocks(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The papers the editors complete `@` from, made again only when the list changes.
    pub(super) fn paper_list(&mut self, cx: &Context<Self>) -> Rc<[PaperItem]> {
        let reply: &Arc<PapersReply> = self.vault.read(cx).papers();
        match &self.paper_items {
            Some((from, items)) if Arc::ptr_eq(from, reply) => items.clone(),
            _ => {
                let items = paper_items(reply.papers.iter().map(|row| &row.paper));
                self.paper_items = Some((reply.clone(), items.clone()));
                items
            }
        }
    }

    /// Opens the note of the paper `key`, and makes it first when there is none.
    pub(super) fn open_citation(&mut self, key: &str, split: bool, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        let Some(row) = vault.paper(key) else {
            let msg = format!("No paper \"{key}\" in the .bib files of this vault.");
            self.set_notice(msg, cx);
            return;
        };
        if let Some(note) = row.note.clone().filter(|n| vault.has_note(n)) {
            self.open_from_list(&note, split, cx);
            return;
        }
        let made = self.vault.update(cx, |v, cx| v.make_paper_note(key, cx));
        cx.spawn(async move |this, cx| {
            if let Some(path) = made.await {
                this.update(cx, |w, cx| w.open_from_list(&path, split, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// The editor that holds the newest text of `path`, when one is open.
    pub(super) fn editor_of_note(
        &self,
        path: &str,
        cx: &Context<Self>,
    ) -> Option<Entity<EditorView>> {
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .filter(|ed| !ed.orphan && ed.key.1 == path)
            .max_by_key(|ed| ed.view.read(cx).is_dirty())
            .map(|ed| ed.view.clone())
    }

    /// An open note goes through its editor, so an unsaved edit survives and undo works.
    fn refresh_paper_note_at(
        &mut self,
        path: String,
        paper: Paper,
        cx: &mut Context<Self>,
    ) -> Task<PaperRefresh> {
        let Some(view) = self.editor_of_note(&path, cx) else {
            return self
                .vault
                .update(cx, |v, cx| v.refresh_closed_paper(path, paper, cx));
        };
        if view.read(cx).needs_attention() {
            return Task::ready(PaperRefresh::Skipped);
        }
        let text = view.read(cx).text();
        Task::ready(match refreshed_paper(&text, &paper) {
            None => PaperRefresh::Skipped,
            Some(new) if new == text => PaperRefresh::Same,
            Some(new) => {
                view.update(cx, |e, cx| e.set_text(&new, cx));
                PaperRefresh::Written
            }
        })
    }

    /// Writes the fields of the `.bib` entries into the paper notes again.
    pub fn refresh_paper_notes(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        let jobs: Vec<(String, Paper)> = vault
            .papers()
            .papers
            .iter()
            .filter_map(|row| Some((row.note.clone()?, row.paper.clone())))
            .filter(|(note, _)| vault.has_note(note))
            .collect();
        cx.spawn(async move |this, cx| {
            let (mut written, mut skipped) = (0, 0);
            for (path, paper) in jobs {
                let Ok(step) = this.update(cx, |w, cx| w.refresh_paper_note_at(path, paper, cx))
                else {
                    return;
                };
                match step.await {
                    PaperRefresh::Written => written += 1,
                    PaperRefresh::Skipped => skipped += 1,
                    PaperRefresh::Same => {}
                }
            }
            this.update(cx, |w, cx| {
                w.set_notice(refreshed_notice(written, skipped), cx)
            })
            .ok();
        })
        .detach();
    }

    /// Copies the PDF that the `.bib` entry of the focused paper note names into the vault
    /// and links it in the note.
    pub fn copy_paper_pdf(&mut self, cx: &mut Context<Self>) {
        let view = self.focused_editor();
        let key = view.as_ref().and_then(|v| citekey_of(&v.read(cx).text()));
        let (Some(view), Some(key)) = (view, key) else {
            self.set_notice(NO_CITEKEY.into(), cx);
            return;
        };
        let vault = self.vault.read(cx);
        let key = vault.paper(&key).map_or(key, |row| row.paper.key.clone());
        let found = vault.paper_pdf(&key);
        let root = PathBuf::from(&vault.path);
        let target = vault.paper_path(&format!("{}.pdf", paper_file_stem(&key)));
        cx.spawn(async move |this, cx| {
            let copied = match found.await.map(|reply| reply.path) {
                Err(e) => Err(format!("Cannot find the PDF of \"{key}\": {e}")),
                Ok(None) => Err(format!("The .bib entry of \"{key}\" names no PDF.")),
                Ok(Some(source)) => cx
                    .background_executor()
                    .spawn(async move {
                        store_pdf(&root, &target, Path::new(&source)).map(|path| (source, path))
                    })
                    .await
                    .map_err(|e| format!("Cannot copy the PDF of \"{key}\": {e}")),
            };
            this.update(cx, |w, cx| match copied {
                Ok((source, path)) => w.link_pdf(&view, &source, &path, cx),
                Err(msg) => w.set_notice(msg, cx),
            })
            .ok();
        })
        .detach();
    }

    fn link_pdf(
        &mut self,
        view: &Entity<EditorView>,
        source: &str,
        pdf: &str,
        cx: &mut Context<Self>,
    ) {
        self.vault.update(cx, |v, cx| v.added_file(pdf, cx));
        let copied = format!(
            "Copied the PDF from {} to {}",
            command_asks::seen(source),
            command_asks::seen(pdf)
        );
        if self.ed_of(view).is_none_or(|ed| ed.orphan) || view.read(cx).needs_attention() {
            let msg = format!("{copied}, but could not link it in the note.");
            self.set_notice(msg, cx);
            return;
        }
        self.set_notice(format!("{copied}."), cx);
        let text = view.read(cx).text();
        let vault = self.vault.read(cx);
        let linked = rnote_core::parse(&text)
            .links
            .iter()
            .any(|l| l.target == pdf || vault.resolve_link(&l.target).as_deref() == Some(pdf));
        if !linked {
            view.update(cx, |e, cx| e.set_text(&add_pdf_link(&text, pdf), cx));
        }
    }
}
