//! Saves of the open notes, and the ways out of one that cannot save.

use std::hash::{DefaultHasher, Hash, Hasher};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, EntityId, div, px};
use rnote_editor::Pick;
use serde_json::json;

use super::collab::{one_line, writer_name};
use super::editors::{Ed, EdKey};
use super::{Workspace, clamp_shown};
use crate::editor::EditorView;
use crate::style::{BANNER_GAP, BANNER_H, MEDIUM, TAB_PAD};
use crate::theme::{Skin, fill};
use crate::vault::Save;

/// One editor's unsaved edits, as a quit or a close names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The editor and a hash of its text: a later edit is a new draft.
    pub id: (EntityId, u64),
    /// The note and its vault, for the warning.
    pub name: String,
}

/// True while `ed`'s edits can still reach the disk without the user.
pub(super) fn saves_alone(ed: &Ed<Entity<EditorView>>, cx: &App) -> bool {
    let e = ed.view.read(cx);
    e.is_dirty() && !e.needs_attention() && !e.is_stopped() && ed.gone.is_none() && !ed.orphan
}

/// What a save reply does to its editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Route {
    Saved(String),
    /// Merge with the note on disk at the path the save went to.
    Merge(String, String),
    Retry,
    /// The editor moved since the save went out: the conflict read is of the old
    /// path, so retry and read the note where the editor is now.
    Reread,
    /// Keep the draft and stop saving it.
    Stop,
    /// The note is not valid UTF-8: stop saving and show it read-only.
    Lossy(String),
    /// No note at the path and no move known: keep the draft until a move.
    Gone,
}

/// Routes save reply `r` of an editor; `orphan` when its note was deleted or
/// replaced, `moved` when it no longer holds the path the save went to.
pub(super) fn route(r: Save, orphan: bool, moved: bool) -> Route {
    match r {
        Save::Saved(hash) => Route::Saved(hash),
        _ if orphan => Route::Stop,
        Save::Conflict(..) | Save::Lossy(_) if moved => Route::Reread,
        Save::Lossy(text) => Route::Lossy(text),
        Save::Conflict(text, hash) => Route::Merge(text, hash),
        Save::Gone if !moved => Route::Gone,
        Save::Gone | Save::Failed => Route::Retry,
    }
}

/// A button of the conflict banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    Previous,
    Next,
    Mine,
    Theirs,
    Both,
    /// No conflict is left, as after an edit over the last one: autosave starts again.
    Resume,
}

impl Way {
    fn label(self) -> &'static str {
        match self {
            Way::Previous => "Previous",
            Way::Next => "Next",
            Way::Mine => "Keep yours",
            Way::Theirs => "Keep theirs",
            Way::Both => "Keep both",
            Way::Resume => "Resume autosave",
        }
    }
}

/// The banner's buttons with `n` conflicts left.
pub(super) fn ways_out(n: usize) -> Vec<Way> {
    match n {
        0 => vec![Way::Resume],
        1 => vec![Way::Mine, Way::Theirs, Way::Both],
        _ => vec![Way::Previous, Way::Next, Way::Mine, Way::Theirs, Way::Both],
    }
}

impl Workspace {
    pub(super) fn on_saved(
        &mut self,
        view: Entity<EditorView>,
        path: &str,
        r: Save,
        cx: &mut Context<Self>,
    ) {
        let (orphan, now) = match self.ed_of(&view) {
            Some(ed) => (ed.orphan, ed.key.1.clone()),
            None => (false, path.to_string()),
        };
        match route(r, orphan, now != path) {
            Route::Saved(hash) => {
                view.update(cx, |e, cx| e.saved(hash, cx));
                self.emit_hook("note.saved", json!({ "path": now }), cx);
            }
            Route::Merge(text, hash) => view.update(cx, |e, cx| e.conflict(text, hash, cx)),
            Route::Retry => view.update(cx, |e, cx| e.save_failed(cx)),
            Route::Reread => {
                view.update(cx, |e, cx| e.save_failed(cx));
                self.vault.update(cx, |v, cx| v.read_note(&now, true, cx));
            }
            Route::Stop => view.update(cx, |e, cx| e.save_gone(cx)),
            Route::Lossy(text) => {
                view.update(cx, |e, cx| e.save_gone(cx));
                self.vault.update(cx, |v, cx| v.show_lossy(path, text, cx));
                let msg = format!("{path} is not valid UTF-8. Your edit is kept until you quit.");
                self.set_notice(msg, cx);
            }
            Route::Gone => {
                view.update(cx, |e, cx| e.save_gone(cx));
                if let Some(ed) = self
                    .eds
                    .open
                    .values_mut()
                    .chain(&mut self.eds.retiring)
                    .find(|ed| ed.view == view)
                {
                    ed.gone = Some(path.to_string());
                }
                let msg =
                    format!("{path} moved or was deleted. Its last edit is kept until you quit.");
                self.set_notice(msg, cx);
            }
        }
    }

    /// Makes conflict `index` of `key`'s editor the one its banner shows, kept in
    /// range, and scrolls the editor to it.
    pub(super) fn show_conflict(&mut self, key: &EdKey, index: usize, cx: &mut Context<Self>) {
        let Some(ed) = self.eds.open.get(key) else {
            return;
        };
        let n = ed.view.read(cx).conflicts().len();
        let i = clamp_shown(Some(index), n);
        self.eds.shown.insert(key.clone(), i);
        ed.view.update(cx, |e, cx| {
            if let Some(c) = e.conflicts().get(i) {
                let line = e.editor().buffer().byte_to_line(c.range_in_merged.start);
                e.scroll_to_line(line, cx);
            }
        });
        cx.notify();
    }

    /// Settles the conflict that `key`'s banner shows with `pick`; after the last one
    /// autosave starts again.
    pub(super) fn settle(&mut self, key: &EdKey, pick: Pick, cx: &mut Context<Self>) {
        let Some(ed) = self.eds.open.get(key) else {
            return;
        };
        let i = self.shown_ix(key, cx);
        ed.view.update(cx, |e, cx| e.settle(i, pick, cx));
        self.show_conflict(key, i, cx);
    }

    fn take_way(&mut self, key: &EdKey, way: Way, cx: &mut Context<Self>) {
        let i = self.shown_ix(key, cx);
        match way {
            Way::Previous => self.show_conflict(key, i.saturating_sub(1), cx),
            Way::Next => self.show_conflict(key, i + 1, cx),
            Way::Mine => self.settle(key, Pick::Mine, cx),
            Way::Theirs => self.settle(key, Pick::Theirs, cx),
            Way::Both => self.settle(key, Pick::Both, cx),
            Way::Resume => {
                if let Some(ed) = self.eds.open.get(key) {
                    ed.view.update(cx, |e, cx| e.conflicts_resolved(cx));
                }
            }
        }
    }

    /// The lines above a note whose edits wait on a conflict: who changed it, the
    /// conflict shown with its two versions and the ways out.
    pub(super) fn banner(
        &self,
        key: &EdKey,
        p: Skin,
        text_x: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let conflicts = self
            .eds
            .open
            .get(key)
            .map(|ed| ed.view.read(cx).conflicts().to_vec())
            .unwrap_or_default();
        let n = conflicts.len();
        let i = self.shown_ix(key, cx);
        let who = writer_name(self.vault.read(cx).writers.get(&key.1).map(String::as_str));
        let what = match n {
            0 => format!("{who} changed this note too."),
            1 => format!("{who} changed 1 paragraph you also changed."),
            n => format!("{who} changed {n} paragraphs you also changed."),
        };
        let buttons: Vec<_> = ways_out(n)
            .into_iter()
            .map(|way| {
                let key = key.clone();
                div()
                    .id(way.label())
                    .flex_none()
                    .text_color(fill(p.text))
                    .font_weight(MEDIUM)
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .child(way.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.take_way(&key, way, cx)))
            })
            .collect();
        let row = || {
            h_flex()
                .w_full()
                .flex_none()
                .h(px(BANNER_H))
                .pl(px(text_x))
                .pr(px(TAB_PAD))
                .gap(px(BANNER_GAP))
                .items_center()
        };
        let top = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{what} Autosave waits.")),
            )
            .when(n > 0, |d| {
                d.child(div().flex_none().child(format!("{} of {n}", i + 1)))
            })
            .children(buttons);
        let versions = conflicts.get(i).map(|c| {
            let side = |label: &str, text: &str| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{label}: {}", one_line(text)))
            };
            row()
                .child(side("Yours", &c.mine))
                .child(side("Theirs", &c.theirs))
        });
        v_flex()
            .w_full()
            .flex_none()
            .bg(fill(p.popup))
            .border_b_1()
            .border_color(fill(p.line))
            .text_color(fill(p.muted))
            .child(top)
            .children(versions)
            .into_any_element()
    }

    /// Sends every unsaved edit now, open tabs and closed ones.
    pub fn flush_all(&mut self, cx: &mut Context<Self>) {
        self.lock_window(cx);
        for ed in self.eds.open.values().chain(&self.eds.retiring) {
            ed.view.update(cx, |e, cx| e.flush(cx));
        }
        for b in self.boards.values() {
            b.view.update(cx, |b, cx| b.flush(cx));
        }
    }

    /// True while some edit is not on disk.
    pub fn has_drafts(&self, cx: &App) -> bool {
        !self.pdf_saves.is_empty()
            || self.secrets.dirty(cx)
            || self
                .eds
                .open
                .values()
                .chain(&self.eds.retiring)
                .any(|ed| ed.view.read(cx).is_dirty())
            || self.boards.values().any(|b| b.view.read(cx).is_dirty())
    }

    /// True while some edit can still reach the disk without the user.
    pub fn saving(&self, cx: &App) -> bool {
        !self.pdf_saves.is_empty()
            || self.secrets.dirty(cx)
            || self
                .eds
                .open
                .values()
                .chain(&self.eds.retiring)
                .any(|ed| saves_alone(ed, cx))
            || self.boards.values().any(|b| b.view.read(cx).is_saving())
    }

    /// Every editor's unsaved edits.
    pub fn drafts(&self, cx: &App) -> Vec<Draft> {
        let vault = self.vault.read(cx).title();
        let notes = self
            .eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .filter(|ed| ed.view.read(cx).is_dirty())
            .map(|ed| {
                let mut h = DefaultHasher::new();
                ed.view.read(cx).text().hash(&mut h);
                Draft {
                    id: (ed.view.entity_id(), h.finish()),
                    name: format!("{} ({vault})", ed.key.1),
                }
            });
        let boards = self
            .boards
            .iter()
            .filter(|(_, b)| b.view.read(cx).is_dirty())
            .map(|(k, b)| {
                let mut h = DefaultHasher::new();
                b.view.read(cx).text().hash(&mut h);
                Draft {
                    id: (b.view.entity_id(), h.finish()),
                    name: format!("{} ({vault})", k.1),
                }
            });
        let pdfs = self
            .pdf_saves
            .iter()
            .map(|(side, save)| save.draft(side, &vault));
        notes
            .chain(boards)
            .chain(pdfs)
            .chain(self.secrets.drafts(cx))
            .collect()
    }
}
