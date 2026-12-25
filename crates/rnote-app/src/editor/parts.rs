//! The secret parts of a note: where they are after an edit and how the caret passes them.

use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use rnote_editor::{Replace, Selection, Selections};

use super::EditorView;

pub(super) type Ranges = Rc<[Range<usize>]>;

/// The secret parts of `text`, the note at `edit_gen`.
pub(super) struct Parts {
    pub(super) edit_gen: u64,
    pub(super) text: rnote_editor::Rope,
    pub(super) ranges: Ranges,
}

pub(super) fn read_parts(text: &rnote_editor::Rope) -> Ranges {
    let text = text.to_string();
    let parts = rnote_core::secret_parts(&text).into_iter();
    parts.map(|p| p.range).collect()
}

/// The parts of `text` with no parse, when the edit since `last` only changed words outside
/// of them.
pub(super) fn moved_parts(last: &Parts, text: &rnote_editor::Rope) -> Option<Ranges> {
    let (cut, len) = rnote_editor::word_edit(&last.text, text)?;
    let shift = |r: &Range<usize>| {
        if r.end <= cut.start {
            Some(r.clone())
        } else {
            let by = |at: usize| at - cut.end + cut.start + len;
            (cut.end <= r.start).then(|| by(r.start)..by(r.end))
        }
    };
    last.ranges.iter().map(shift).collect()
}

impl EditorView {
    pub(crate) fn has_parts(&self) -> bool {
        !self.part_lines.is_empty()
    }

    pub(super) fn part_ranges(&self) -> Ranges {
        if self.part_lines.is_empty() {
            Rc::default()
        } else {
            self.parse_parts()
        }
    }

    /// The secret parts of the text, read once per edit.
    pub(super) fn parse_parts(&self) -> Ranges {
        let mut parts = self.parts.borrow_mut();
        if let Some(p) = parts.as_ref()
            && p.edit_gen == self.edit_gen
        {
            return p.ranges.clone();
        }
        let text = self.editor.buffer().snapshot();
        let ranges = parts
            .as_ref()
            .and_then(|p| moved_parts(p, &text))
            .unwrap_or_else(|| read_parts(&text));
        debug_assert_eq!(ranges, read_parts(&text));
        *parts = Some(Parts {
            edit_gen: self.edit_gen,
            text,
            ranges: ranges.clone(),
        });
        ranges
    }

    /// Moves a caret off the hidden lines of a closed part, on to its far side.
    pub(super) fn skip_parts(&mut self) {
        let head = self.head();
        let was = std::mem::replace(&mut self.last_head, head);
        let parts = self.part_ranges();
        let hides = |at: usize| parts.iter().find(|r| r.start < at && at < r.end);
        if !self
            .editor
            .selections()
            .iter()
            .any(|s| hides(s.head).is_some())
        {
            return;
        }
        let list = self
            .editor
            .selections()
            .iter()
            .map(|s| match hides(s.head) {
                Some(r) => {
                    // A drag moves in the row, so only its start tells the side.
                    let from = if self.dragging { s.anchor } else { was };
                    let to = if from <= r.start { r.end } else { r.start };
                    Selection::new(if s.is_empty() { to } else { s.anchor }, to)
                }
                None => *s,
            })
            .collect();
        self.editor.set_selections(Selections::new(list));
        self.last_head = self.head();
    }

    /// The caret when it stands right before or right after a secret part, and which.
    pub(super) fn part_edge(&self) -> Option<(usize, bool)> {
        let at = self.single_selection().filter(|r| r.is_empty())?.start;
        self.part_ranges().iter().find_map(|r| {
            (at == r.start || at == r.end).then_some((at, at == r.end && at != r.start))
        })
    }

    /// Types `text` on a line of its own above or below the part at the caret.
    pub(super) fn type_beside_part(&mut self, text: &str, now: Instant) -> Option<Vec<Replace>> {
        let (at, after) = self.part_edge().filter(|_| !text.is_empty())?;
        let (text, caret) = match (after, text) {
            (true, "\n") => ("\n".to_string(), at + 1),
            (true, _) => (format!("\n{text}"), at + 1 + text.len()),
            (false, "\n") => ("\n".to_string(), at),
            (false, _) => (format!("{text}\n"), at + text.len()),
        };
        let plan = vec![(at..at, text.len())];
        let select = Selections::new(vec![Selection::cursor(caret)]);
        self.editor
            .apply_edits(vec![(at..at, text)], Some(select), now)
            .then_some(plan)
    }
}
