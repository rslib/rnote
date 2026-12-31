//! Saves of a note and what comes back from the disk: a new text, a conflict or an error.

use std::time::Duration;

use gpui_kit::{App, Context};
use rnote_editor::{Buffer, Conflict, Editor, Merged, Pick, merge3, resolve};

use super::find::Find;
use super::layout::LineCache;
use super::{EditorEvent, EditorView, Frame, SAVE_PAUSE};

/// A save on the way this long without an answer marks the tab.
const SAVE_LATE: Duration = Duration::from_secs(2);
/// The wait before the first retry of a failed save; each failure in a row doubles it.
const RETRY_FIRST: Duration = Duration::from_secs(1);
/// The longest wait between retries.
const RETRY_MAX: Duration = Duration::from_secs(8);

impl EditorView {
    /// Replaces the text and keeps the selections where the change lets them stay.
    /// The change is one undo step.
    pub fn set_text(&mut self, new: &str, cx: &mut Context<Self>) {
        if let Some(edit) = self.replace_text(new, cx) {
            self.after_edit(&[edit], cx);
        }
    }

    /// [`Self::set_text`] for a change away from the caret: the page does not scroll to it.
    pub fn set_text_in_place(&mut self, new: &str, cx: &mut Context<Self>) {
        let scroll = self.autoscroll;
        self.set_text(new, cx);
        self.autoscroll = scroll;
    }

    /// The conflicts of the last merge that the caller has not settled, in the current
    /// text. An edit that touches a conflict drops it.
    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }

    /// The caller settled the conflicts (with `set_text`); autosave starts again.
    pub fn conflicts_resolved(&mut self, cx: &mut Context<Self>) {
        self.conflicts.clear();
        self.paused = false;
        self.retried = false;
        self.dirty = true;
        self.request_save(cx);
    }

    /// Settles conflict `index` with `pick`. After the last one, or with none left,
    /// autosave starts again.
    pub fn settle(&mut self, index: usize, pick: Pick, cx: &mut Context<Self>) {
        let merged = Merged {
            text: self.editor.text(),
            conflicts: std::mem::take(&mut self.conflicts),
        };
        match resolve(&merged, index, pick) {
            Some(next) => {
                self.set_text(&next.text, cx);
                self.conflicts = next.conflicts;
            }
            None => self.conflicts = merged.conflicts,
        }
        if self.conflicts.is_empty() {
            self.conflicts_resolved(cx);
        }
    }

    /// Another writer changed the note on disk to `text` with `hash`. With no edits
    /// the editor takes the text and saves nothing; with edits it merges as `conflict`
    /// does. Neither is an undo step. While a save is on the way only the latest read
    /// waits for that save's answer. After `saved`, a held read whose hash is not the
    /// new base asks for a fresh read (`RereadWanted`) in its place, since it may be
    /// older than the save; after a failed save it plays.
    /// A change seen while a conflict pauses autosave is left to the save after
    /// `settle`, which meets it on disk.
    pub fn disk_changed(&mut self, text: String, hash: String, cx: &mut Context<Self>) {
        if self.in_flight.is_some() {
            self.held_disk = Some((text, hash));
            return;
        }
        self.stopped = false;
        if hash == self.base {
            return;
        }
        if self.paused {
            return;
        }
        if self.dirty {
            self.conflict(text, hash, cx);
            return;
        }
        let edits = self.editor.apply_remote(&text);
        self.map_marks(&edits);
        self.text_changed();
        self.clamp_selections();
        self.reveal_caret();
        self.base = hash;
        self.base_text = self.editor.buffer().clone();
        cx.notify();
    }

    /// The save landed as `new_hash`.
    pub fn saved(&mut self, new_hash: String, cx: &mut Context<Self>) {
        let Some(text) = self.in_flight.take() else {
            return;
        };
        self.sent_at = None;
        self.late_task = None;
        self.base = new_hash;
        self.base_text = text;
        self.failed = false;
        self.retried = false;
        self.fails = 0;
        self.retry_task = None;
        // A read held during the save may predate it, so only a fresh read tells
        // whether the disk changed after the save.
        if self
            .held_disk
            .take()
            .is_some_and(|(_, hash)| hash != self.base)
        {
            cx.emit(EditorEvent::RereadWanted);
        }
        if self.dirty && std::mem::take(&mut self.save_again) {
            self.request_save(cx);
        }
        cx.notify();
    }

    /// The save failed for a reason other than a conflict. The latest text saves again
    /// after 1 s, then 2 s, 4 s and 8 s after each failure in a row; an edit saves sooner.
    pub fn save_failed(&mut self, cx: &mut Context<Self>) {
        if self.in_flight.take().is_none() {
            return;
        }
        self.sent_at = None;
        self.late_task = None;
        self.dirty = true;
        self.failed = true;
        self.save_again = false;
        let wait = RETRY_FIRST
            .saturating_mul(1 << self.fails.min(3))
            .min(RETRY_MAX);
        self.fails = self.fails.saturating_add(1);
        self.retry_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| this.request_save(cx));
        }));
        if let Some((text, hash)) = self.held_disk.take() {
            self.disk_changed(text, hash, cx);
        }
        cx.notify();
    }

    /// The save found no note at its path. The edit stays dirty and failed with no
    /// retry timer, and no save goes until `resume` or valid text from `disk_changed`.
    pub fn save_gone(&mut self, cx: &mut Context<Self>) {
        if self.in_flight.take().is_none() {
            return;
        }
        self.sent_at = None;
        self.late_task = None;
        self.dirty = true;
        self.failed = true;
        self.save_again = false;
        self.retry_task = None;
        self.held_disk = None;
        self.stopped = true;
        cx.notify();
    }

    /// The save was not sent, since its path waits for a rename or delete to land.
    /// The edit stays dirty, with no retry timer and no failure; `flush` sends it.
    pub fn hold_save(&mut self, cx: &mut Context<Self>) {
        if self.in_flight.take().is_none() {
            return;
        }
        self.sent_at = None;
        self.late_task = None;
        self.dirty = true;
        self.save_again = false;
        if let Some((text, hash)) = self.held_disk.take() {
            self.disk_changed(text, hash, cx);
        }
        cx.notify();
    }

    /// True after `save_gone` until `resume` or `disk_changed`: no save can reach
    /// the disk without the user.
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// The note has a place to save to again, such as after a move: sends the edit.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.stopped = false;
        self.request_save(cx);
    }

    /// The save met a newer note on disk: merge with it and save once more.
    /// During an IME composition the merge waits until the composition ends.
    pub fn conflict(&mut self, theirs_text: String, theirs_hash: String, cx: &mut Context<Self>) {
        if self.in_flight.take().is_some() {
            self.dirty = true;
        }
        self.sent_at = None;
        self.late_task = None;
        self.save_again = false;
        // The read that came with this conflict is as new as any change held before it.
        self.held_disk = None;
        if self.marked.is_some() {
            self.held_conflict = Some((theirs_text, theirs_hash));
            return;
        }
        let base = self.base_text.text();
        let mine = self.editor.text();
        let merged = merge3(&base, &mine, &theirs_text);
        if self.secret && (!merged.conflicts.is_empty() || self.retried) {
            self.paused = true;
            cx.emit(EditorEvent::ConflictShown);
            return;
        }
        let edits = self.editor.apply_merge(&merged.text, &base, &theirs_text);
        self.map_marks(&edits);
        self.text_changed();
        self.clamp_selections();
        self.reveal_caret();
        self.base = theirs_hash;
        let same = merged.text == theirs_text;
        self.base_text = if same {
            debug_assert!(self.editor.text() == theirs_text);
            self.editor.buffer().clone()
        } else {
            Buffer::new(&theirs_text)
        };
        self.autoscroll = true;
        cx.notify();
        if merged.conflicts.is_empty() && same {
            self.dirty = false;
            self.failed = false;
            self.retried = false;
            self.fails = 0;
            self.retry_task = None;
            return;
        }
        self.dirty = true;
        if merged.conflicts.is_empty() && !self.retried {
            self.retried = true;
            self.request_save(cx);
            return;
        }
        self.conflicts = merged.conflicts;
        self.paused = true;
        self.failed = true;
        cx.emit(EditorEvent::ConflictShown);
    }

    /// True when the save on the way was sent `SAVE_LATE` ago or more, or a save failed.
    /// The view notifies at the moment a save turns late.
    pub fn is_save_late(&self, cx: &App) -> bool {
        if self.failed {
            return true;
        }
        let now = cx.background_executor().now();
        self.in_flight.is_some() && self.sent_at.is_some_and(|t| now >= t + SAVE_LATE)
    }

    /// True while some edits are not on disk.
    pub fn is_dirty(&self) -> bool {
        self.dirty || self.in_flight.is_some()
    }

    /// Saves the unsaved edits now, without the pause. While a save is on the way the
    /// next one goes right after `saved`; during an IME composition it goes when the
    /// composition ends; while a conflict pauses autosave it does nothing.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        self.request_save(cx);
    }

    /// True while a conflict pauses autosave: from `ConflictShown` until `conflicts_resolved`.
    pub fn needs_attention(&self) -> bool {
        self.paused
    }

    pub fn flush_secret(&mut self, cx: &mut Context<Self>) {
        self.marked = None;
        self.composition_ended(cx);
        self.flush(cx);
    }

    pub fn secret_base(&self) -> &str {
        &self.base
    }

    pub(crate) fn discard_for_seal(&mut self) {
        self.editor = Editor::new("");
        self.base_text = self.editor.buffer().clone();
        self.in_flight = None;
        self.held_disk = None;
        self.held_conflict = None;
        self.conflicts.clear();
        self.save_task = None;
        self.retry_task = None;
        self.stopped = true;
        self.frame = Frame::default();
        self.cache = LineCache::default();
        self.parts.take();
        self.find = Find::default();
        self.find_open = false;
        self.find_input = None;
        self.text_changed();
    }

    pub fn make_secret(&mut self) {
        self.secret = true;
    }

    pub fn secret_save(&self) -> Option<(rnote_seal::Zeroizing<String>, String)> {
        Some((
            rnote_seal::Zeroizing::new(self.in_flight.as_ref()?.text()),
            self.base.clone(),
        ))
    }

    pub(super) fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.edit_epoch += 1;
        let epoch = self.edit_epoch;
        if self.paused {
            return;
        }
        let delay = if self.secret {
            Duration::from_secs(3)
        } else {
            SAVE_PAUSE
        };
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.edit_epoch == epoch {
                    this.request_save(cx);
                }
            });
        }));
    }

    /// Sends a save of the text. While the text holds IME marked text, or a conflict
    /// waits for the composition, the save waits for the composition to end.
    pub(super) fn request_save(&mut self, cx: &mut Context<Self>) {
        if self.paused || self.stopped || !self.dirty {
            return;
        }
        if self.marked.is_some() || self.held_conflict.is_some() {
            self.save_held = true;
            return;
        }
        if self.in_flight.is_some() {
            self.save_again = true;
            return;
        }
        self.in_flight = Some(self.editor.buffer().clone());
        self.dirty = false;
        self.retry_task = None;
        self.sent_at = Some(self.now(cx));
        self.save_seq += 1;
        let seq = self.save_seq;
        self.late_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_LATE).await;
            let _ = this.update(cx, |this, cx| {
                if this.save_seq == seq && this.in_flight.is_some() {
                    cx.notify();
                }
            });
        }));
        if self.secret {
            cx.emit(EditorEvent::SecretSave);
            return;
        }
        cx.emit(EditorEvent::SaveRequested {
            text: self.editor.text(),
            base: self.base.clone(),
        });
    }
}
