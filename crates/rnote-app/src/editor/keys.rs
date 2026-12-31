//! The keys of a note and the edits they make.

use std::ops::Range;
use std::time::Instant;

use gpui_kit::{Context, KeyDownEvent, Window};
use rnote_editor::motion::{self, Motion};
use rnote_editor::{Editor, Replace, Selection, Selections};

use super::markdown_edit::{EnterAction, is_list_line};
use super::outline::Outline;
use super::{EditorView, layout, markdown_edit, outline};

/// What Tab inserts; spaces shape the same in every font.
const TAB: &str = "    ";

impl EditorView {
    /// The white space that keeps a new line at the caret in the block of code or math that an
    /// item opens on its line, because a line further to the left ends the block.
    fn lead_in_item_block(&mut self) -> Option<String> {
        let at = self.single_caret()?;
        let (ix, start, text) = self.line_at(at);
        let (before, after) = text.split_at_checked(at - start)?;
        let is_at_end = after.trim().is_empty();
        let opener = match self.verbatim_range(ix).or_else(|| self.math_block(ix)) {
            Some(block) => {
                self.item_fence(&block)?;
                if is_at_end && ix + 1 == block.end && self.closes(&block) {
                    return None;
                }
                block.start - 1
            }
            None => self.open_item(ix).filter(|&o| o < ix || is_at_end)?,
        };
        self.ensure_folds();
        if self.is_folded(opener) {
            return None;
        }
        // What is left of the white space goes along with the text.
        if before.trim().is_empty() && !is_at_end {
            return Some(before.to_string());
        }
        outline::item_text(&self.line_text(opener)).map(|item| item.lead)
    }

    /// Whether the last line of `block` is the fence or the `$$` that closes it.
    fn closes(&self, block: &Range<usize>) -> bool {
        let is_last = |ix: usize| {
            let text = self.line_text(ix);
            layout::is_fence_line(&text) || text.trim() == "$$"
        };
        block.end <= self.editor.buffer().line_count() && is_last(block.end - 1)
    }

    /// The item that opens a block of code or math on its line, when the block has no end yet and
    /// line `ix`, which is in no block, is the opener or under it.
    fn open_item(&self, ix: usize) -> Option<usize> {
        let mut left = usize::MAX;
        for above in (self.first_line()..=ix).rev() {
            let text = self.line_text(above);
            if text.trim().is_empty() {
                continue;
            }
            if let Some(item) = outline::item_text(&text)
                && (layout::is_fence_line(item.text) || item.text.trim() == "$$")
                && left >= item.least
                && !self.is_verbatim(above)
                && self.math_block(above).is_none()
            {
                let block = self.block_under(above).filter(|_| above < ix);
                return block.is_none_or(|b| !self.closes(&b)).then_some(above);
            }
            left = left.min(Outline::column(&text));
            if left == 0 || (above == ix && is_list_line(&text)) {
                return None;
            }
        }
        None
    }

    /// Enter: continues or leaves a list, task or quote, else breaks the line.
    fn enter_edit(&mut self, now: Instant) -> Option<Vec<Replace>> {
        if self.part_edge().is_some() {
            return self.type_beside_part("\n", now);
        }
        if let Some(edits) = self.enter_in_grid(now) {
            return edits;
        }
        if let Some(lead) = self.lead_in_item_block() {
            let text = format!("\n{lead}");
            let plan = self.planned_edits(None, text.len());
            return self.edit_with(plan, |ed| ed.insert(&text, now));
        }
        let caret = self.caret_in_prose();
        let Some(caret) = caret.filter(|(_, ix, ..)| self.math_block(*ix).is_none()) else {
            let plan = self.planned_edits(None, 1);
            return self.edit_with(plan, |ed| ed.insert("\n", now));
        };
        if let Some(edits) = self.enter_in_list(&caret, now) {
            return edits;
        }
        let (at, _, start, line) = caret;
        match markdown_edit::smart_enter(&line, at - start) {
            EnterAction::Continue(prefix) => {
                let text = format!("\n{prefix}");
                let plan = self.planned_edits(None, text.len());
                self.edit_with(plan, |ed| ed.insert(&text, now))
            }
            EnterAction::ClearPrefix(len) => {
                self.replace_select(start..start + len, "", start..start, now)
            }
            EnterAction::Newline => {
                let plan = self.planned_edits(None, 1);
                self.edit_with(plan, |ed| ed.insert("\n", now))
            }
        }
    }

    /// The lines that the selections span, from the first visible one, once each. A
    /// selection that ends at a line start leaves that line out.
    pub(super) fn spanned_lines(&self) -> Vec<usize> {
        let buf = self.editor.buffer();
        let min = self.first_visible_line();
        let mut lines: Vec<usize> = Vec::new();
        for s in self.editor.selections().iter() {
            let first = buf.byte_to_line(s.start());
            let mut last = buf.byte_to_line(s.end());
            if last > first && buf.line_to_byte(last) == s.end() {
                last -= 1;
            }
            lines.extend((first..=last).filter(|&l| l >= min && self.drawn_grid(l).is_none()));
        }
        lines.dedup();
        lines
    }

    /// Tab puts each item of a list under the one before it, and indents other lines;
    /// Shift+Tab goes the other way. One undo step. Gives `None` when no line changes.
    fn indent_edit(&mut self, outdent: bool, now: Instant) -> Option<Vec<Replace>> {
        let lines = self.spanned_lines();
        let in_list = |&l: &usize| self.is_list_item(l);
        let items: Vec<usize> = lines.iter().copied().filter(in_list).collect();
        // The empty lines and the lines under an item go with the items.
        let is_under = |&l: &usize| {
            let text = self.line_text(l);
            text.trim().is_empty() || text.starts_with([' ', '\t'])
        };
        if !items.is_empty()
            && lines
                .iter()
                .all(|l| items.binary_search(l).is_ok() || is_under(l))
        {
            return self.level_edit(&items, outdent, now);
        }
        let plan: Vec<Replace> = lines
            .iter()
            .filter_map(|&l| {
                let start = self.editor.buffer().line_to_byte(l);
                if !outdent {
                    return Some((start..start, TAB.len()));
                }
                let n = markdown_edit::outdent_bytes(&self.line_text(l));
                (n > 0).then_some((start..start + n, 0))
            })
            .collect();
        if plan.is_empty() {
            return None;
        }
        let text = if outdent { "" } else { TAB };
        let edits = plan.into_iter().map(|(r, _)| (r, text.to_string()));
        self.apply_line_edits(edits.collect(), now)
    }

    /// Backspace between an empty pair such as `()` deletes both.
    fn pair_backspace(&mut self, now: Instant) -> Option<Vec<Replace>> {
        let (at, _, start, line) = self.caret_in_prose()?;
        if at <= self.first_visible_byte() {
            return None;
        }
        let (before, after) = line.split_at(at - start);
        if !markdown_edit::is_empty_pair(before.chars().next_back(), after.chars().next()) {
            return None;
        }
        let from = at - before.chars().next_back()?.len_utf8();
        self.replace_select(from..at + 1, "", from..from, now)
    }

    /// Typing one char: steps over a closing char that is next, or adds the closing char
    /// of an opening one. Gives true when it took the char.
    pub(super) fn type_pair(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some((at, _, start, line)) = self.caret_in_prose() else {
            return false;
        };
        if self.is_under_grid(&(at..at)) {
            return false;
        }
        let (before, after) = line.split_at(at - start);
        let (prev, next) = (before.chars().next_back(), after.chars().next());
        let quote = matches!(text, "\"" | "`");
        if matches!(text, ")" | "]" | "}" | "\"" | "`") && next.is_some_and(|c| text.starts_with(c))
        {
            self.editor
                .set_selections(Selections::new(vec![Selection::cursor(at + 1)]));
            self.after_move(cx);
            return true;
        }
        let Some(close) = markdown_edit::closing_pair(text) else {
            return false;
        };
        let word = prev.is_some_and(|c| c.is_alphanumeric());
        let doubled = prev.is_some_and(|c| text.starts_with(c));
        if !markdown_edit::should_auto_close(next) || (quote && (word || doubled)) {
            return false;
        }
        let now = self.now(cx);
        let pair = format!("{text}{close}");
        let caret = at + text.len();
        let Some(edits) = self.replace_select(at..at, &pair, caret..caret, now) else {
            return false;
        };
        self.after_edit(&edits, cx);
        self.composition_ended(cx);
        true
    }

    /// Makes the secret part that the note asks a password for. True when it asks for one.
    pub(super) fn submits_part(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.make_line.is_none() || !self.focus.is_focused(window) {
            return false;
        }
        let Some(host) = self.part_host.clone() else {
            return false;
        };
        window.defer(cx, move |window, cx| {
            host.update(cx, |w, cx| w.submit_make(window, cx)).ok();
        });
        true
    }

    pub(super) fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A key can move the text under the pointer; the next Cmd press names it again.
        self.hover_at(None, false, cx);
        let k = &e.keystroke;
        let m = &k.modifiers;
        let cmd_only = m.secondary(cx) && !(m.platform && m.control) && !m.alt && !m.function;
        if matches!(k.key.as_str(), "enter" | "return") && self.submits_part(window, cx) {
            cx.stop_propagation();
            return;
        }
        let done = match k.key.as_str() {
            "g" if cmd_only => {
                self.find_step(!m.shift, cx);
                true
            }
            // Keys that reach here from the find field are not for the note.
            _ if !self.focus.is_focused(window) => false,
            "escape" if self.find_open && !m.modified() => {
                self.close_find(window, cx);
                true
            }
            _ => self.handle_key(e, cx),
        };
        if done {
            cx.stop_propagation();
        }
    }

    pub(super) fn on_tab(&mut self, shift: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            if shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            return;
        }
        self.hover_at(None, false, cx);
        self.handle_tab(shift, cx);
    }

    fn handle_tab(&mut self, shift: bool, cx: &mut Context<Self>) {
        if self.completion.is_some() {
            self.step_completion(!shift);
            cx.notify();
            return;
        }
        let now = self.now(cx);
        if let Some(edits) = self.tab_in_grid(shift, now) {
            self.edited(edits, cx);
            return;
        }
        if self.table_jump(shift, cx) {
            return;
        }
        self.clamp_selections();
        let edits = if shift {
            self.indent_edit(true, now)
        } else {
            let buf = self.editor.buffer();
            let multi = self
                .editor
                .selections()
                .iter()
                .any(|s| buf.byte_to_line(s.start()) != buf.byte_to_line(s.end()));
            let list = self.single_caret().map(|at| buf.byte_to_line(at));
            let list = list.is_some_and(|line| self.is_list_item(line));
            if multi || list {
                self.indent_edit(false, now)
            } else {
                let plan = self.planned_edits(None, TAB.len());
                self.edit_with(plan, |ed| ed.insert(TAB, now))
            }
        };
        self.edited(edits, cx);
    }

    fn handle_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        let is_mac = cx.platform_info().is_mac();
        let (cmd, alt, shift) = (m.secondary(cx), m.alt, m.shift);
        // On macOS Cmd goes by lines and Option by words. Elsewhere Ctrl goes by words.
        let (by_line, by_word) = if is_mac { (cmd, alt) } else { (false, cmd) };
        // The Return key sets `function` on a Mac keyboard with Fn held or on the numpad.
        if self.completion.is_some() && !m.control && !m.platform && !alt {
            match (e.keystroke.key.as_str(), shift) {
                ("tab", _) => {
                    self.handle_tab(shift, cx);
                    return true;
                }
                (key @ ("down" | "up"), false) => {
                    self.step_completion(key == "down");
                    cx.notify();
                    return true;
                }
                ("enter" | "return", false) => return self.accept_completion(cx),
                ("escape", false) => {
                    self.completion = None;
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        if m.function || (if is_mac { m.control } else { m.platform }) {
            return false;
        }
        let now = self.now(cx);
        if cmd && alt && !shift {
            match e.keystroke.key.as_str() {
                "[" => {
                    self.fold_at_caret(true, cx);
                    return true;
                }
                "]" => {
                    self.fold_at_caret(false, cx);
                    return true;
                }
                _ => {}
            }
        }
        if e.keystroke.key == "tab" && !cmd && !alt {
            self.handle_tab(shift, cx);
            return true;
        }
        let is_arrow = matches!(e.keystroke.key.as_str(), "left" | "right" | "up" | "down");
        if alt && !is_mac && is_arrow {
            return false;
        }
        let motion = match e.keystroke.key.as_str() {
            "left" if by_line => Some(Motion::LineStart),
            "left" if by_word => Some(Motion::WordLeft),
            "left" => Some(Motion::CharLeft),
            "right" if by_line => Some(Motion::LineEnd),
            "right" if by_word => Some(Motion::WordRight),
            "right" => Some(Motion::CharRight),
            "up" if by_line => Some(Motion::DocStart),
            "up" => Some(Motion::LineUp),
            "down" if by_line => Some(Motion::DocEnd),
            "down" => Some(Motion::LineDown),
            "home" if by_word && !is_mac => Some(Motion::DocStart),
            "end" if by_word && !is_mac => Some(Motion::DocEnd),
            "home" => Some(Motion::LineStart),
            "end" => Some(Motion::LineEnd),
            _ => None,
        };
        if let Some(mo @ (Motion::LineUp | Motion::LineDown)) = motion.filter(|_| !shift)
            && let Some(edits) = self.leave_grid(mo == Motion::LineDown, now)
        {
            self.edited(edits, cx);
            return true;
        }
        if let Some(mo) = motion {
            let is_left = matches!(mo, Motion::CharLeft | Motion::WordLeft) && !shift;
            if self.move_in_grid(mo, shift) || is_left && self.left_in_list() {
                // The caret went from cell to cell, or past white space that hides.
            } else if shift {
                self.editor.extend_by(mo);
            } else {
                self.editor.move_by(mo);
            }
            self.step_over_fold(mo);
            self.clamp_selections();
            self.after_move(cx);
            return true;
        }
        let delete = |this: &mut Self, m: Motion, f: fn(&mut Editor, Instant) -> bool| {
            if this.keeps_hidden(m) {
                return None;
            }
            let plan = this.planned_edits(Some(m), 0);
            this.edit_with(plan, |ed| f(ed, now))
        };
        let backspace = |this: &mut Self, m: Motion, f: fn(&mut Editor, Instant) -> bool| {
            this.clamp_selections();
            let min = this.first_shown_byte();
            let mut pinned_at_min = false;
            if min > 0 {
                let mut movable = Vec::new();
                for s in this.editor.selections().iter() {
                    if s.is_empty() && s.head <= min {
                        pinned_at_min = true;
                    } else {
                        movable.push(*s);
                    }
                }
                if movable.is_empty() {
                    return None;
                }
                if pinned_at_min {
                    this.editor.set_selections(Selections::new(movable));
                }
            }
            if min > 0 && m == Motion::WordLeft {
                let buf = this.editor.buffer();
                let mut adjusted = false;
                let list: Vec<Selection> = this
                    .editor
                    .selections()
                    .iter()
                    .map(|s| {
                        if s.is_empty()
                            && s.head > min
                            && motion::apply(buf, *s, m, false).head < min
                        {
                            adjusted = true;
                            Selection::new(s.head, min)
                        } else {
                            *s
                        }
                    })
                    .collect();
                if adjusted {
                    this.editor.set_selections(Selections::new(list));
                }
            }
            let res = delete(this, m, f);
            if pinned_at_min {
                let mut list: Vec<Selection> = this.editor.selections().iter().copied().collect();
                list.insert(0, Selection::new(min, min));
                this.editor.set_selections(Selections::new(list));
            }
            res
        };
        self.clamp_selections();
        let deleted = match e.keystroke.key.as_str() {
            "backspace" if by_line => Some(Motion::LineStart),
            "backspace" if by_word => Some(Motion::WordLeft),
            "backspace" => Some(Motion::CharLeft),
            "delete" if by_word => Some(Motion::WordRight),
            "delete" => Some(Motion::CharRight),
            _ => None,
        };
        if let Some(edits) = deleted.and_then(|by| self.delete_in_grid(by, now)) {
            self.edited(edits, cx);
            return true;
        }
        if e.keystroke.key == "escape"
            && !m.modified()
            && let Some(edits) = self.escape_grid(now)
        {
            self.edited(edits, cx);
            return true;
        }
        let edits = match e.keystroke.key.as_str() {
            "backspace" if by_line => {
                self.editor.extend_by(Motion::LineStart);
                backspace(self, Motion::CharLeft, Editor::backspace)
            }
            "backspace" if by_word => backspace(self, Motion::WordLeft, Editor::backspace_word),
            "backspace" => match self.pair_backspace(now) {
                Some(edits) => Some(edits),
                None => match self.backspace_in_list(now) {
                    Some(edits) => edits,
                    None => backspace(self, Motion::CharLeft, Editor::backspace),
                },
            },
            "delete" if by_word => delete(self, Motion::WordRight, Editor::delete_word_forward),
            "delete" => delete(self, Motion::CharRight, Editor::delete_forward),
            "enter" if !cmd => self.enter_edit(now),
            _ => return false,
        };
        self.edited(edits, cx);
        cx.notify();
        true
    }
}
