//! The keys of a note and the edits they make.

use std::ops::Range;
use std::time::Instant;

use gpui_kit::{Context, KeyDownEvent, Window};
use rnote_editor::motion::{self, Motion};
use rnote_editor::{Editor, Replace, Selection, Selections};

use super::markdown_edit::EnterAction;
use super::{EditorEvent, EditorView, clipboard_text, image_ext, markdown_edit};

/// What Tab inserts; spaces shape the same in every font.
const TAB: &str = "    ";
/// What Tab adds in front of a list line.
const LIST_INDENT: &str = "  ";

impl EditorView {
    /// Enter: continues or leaves a list, task or quote, else breaks the line.
    fn enter_edit(&mut self, now: Instant) -> Option<Vec<Replace>> {
        if self.part_edge().is_some() {
            return self.type_beside_part("\n", now);
        }
        let Some((at, _, start, line)) = self.caret_in_prose() else {
            let plan = self.planned_edits(None, 1);
            return self.edit_with(plan, |ed| ed.insert("\n", now));
        };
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
    fn spanned_lines(&self) -> Vec<usize> {
        let buf = self.editor.buffer();
        let min = self.first_visible_line();
        let mut lines: Vec<usize> = Vec::new();
        for s in self.editor.selections().iter() {
            let first = buf.byte_to_line(s.start());
            let mut last = buf.byte_to_line(s.end());
            if last > first && buf.line_to_byte(last) == s.end() {
                last -= 1;
            }
            lines.extend((first..=last).filter(|&l| l >= min));
        }
        lines.dedup();
        lines
    }

    /// Tab on a list line or over several lines indents each line; Shift+Tab removes a
    /// step of indent from each. One undo step. Gives `None` when no line changes.
    fn indent_edit(&mut self, outdent: bool, now: Instant) -> Option<Vec<Replace>> {
        let lines = self.spanned_lines();
        let unit = if !outdent
            && lines
                .iter()
                .all(|&l| !self.is_verbatim(l) && markdown_edit::is_list_line(&self.line_text(l)))
        {
            LIST_INDENT
        } else {
            TAB
        };
        let plan: Vec<Replace> = lines
            .iter()
            .filter_map(|&l| {
                let start = self.editor.buffer().line_to_byte(l);
                if !outdent {
                    return Some((start..start, unit.len()));
                }
                let n = markdown_edit::outdent_bytes(&self.line_text(l));
                (n > 0).then_some((start..start + n, 0))
            })
            .collect();
        if plan.is_empty() {
            return None;
        }
        let mut moved = self.editor.selections().clone();
        for (r, len) in plan.iter().rev() {
            moved.map_edit(r.clone(), *len);
        }
        let text = if outdent { "" } else { unit };
        let edits: Vec<(Range<usize>, String)> = plan
            .iter()
            .map(|(r, _)| (r.clone(), text.to_string()))
            .collect();
        self.edit_with(plan, |ed| ed.apply_edits(edits, Some(moved), now))
    }

    /// Cmd+B, Cmd+I, Cmd+E and the like: wraps the selection in `mark`, or unwraps it.
    fn wrap_edit(&mut self, mark: &str, now: Instant) -> Option<Vec<Replace>> {
        let sel = self.single_selection()?;
        let w = markdown_edit::toggle_wrap(&self.editor.text(), sel, mark);
        self.replace_select(w.replace, &w.text, w.select, now)
    }

    /// Cmd+Shift+K: turns the selection into a Markdown link.
    fn link_edit(&mut self, now: Instant) -> Option<Vec<Replace>> {
        let sel = self.single_selection()?;
        let w = markdown_edit::wrap_link(&self.editor.text(), sel);
        self.replace_select(w.replace, &w.text, w.select, now)
    }

    /// Cmd+Enter: cycles the task box of the caret line, or makes the line a task.
    fn task_line_edit(&mut self, now: Instant) -> Option<Vec<Replace>> {
        let (at, _, start, line) = self.caret_in_prose()?;
        let new = markdown_edit::toggle_task_prefix(&line);
        let tail = line.len() - (at - start);
        let caret = start + new.len().saturating_sub(tail);
        self.replace_select(start..start + line.len(), &new, caret..caret, now)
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

    pub(super) fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A key can move the text under the pointer; the next Cmd press names it again.
        self.hover_at(None, false, cx);
        let k = &e.keystroke;
        let m = &k.modifiers;
        let cmd_only = m.platform && !m.control && !m.alt && !m.function;
        if self.make_line.is_some()
            && self.focus.is_focused(window)
            && matches!(k.key.as_str(), "enter" | "return")
            && let Some(host) = self.part_host.clone()
        {
            window.defer(cx, move |window, cx| {
                host.update(cx, |w, cx| w.submit_make(window, cx)).ok();
            });
            cx.stop_propagation();
            return;
        }
        let done = match k.key.as_str() {
            "f" if cmd_only && !m.shift => {
                self.open_find(window, cx);
                true
            }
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
        if self.table_jump(shift, cx) {
            return;
        }
        let now = self.now(cx);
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
            let list = self
                .caret_in_prose()
                .is_some_and(|(.., line)| markdown_edit::is_list_line(&line));
            if multi || list {
                self.indent_edit(false, now)
            } else {
                let plan = self.planned_edits(None, TAB.len());
                self.edit_with(plan, |ed| ed.insert(TAB, now))
            }
        };
        match edits {
            Some(edits) => {
                self.after_edit(&edits, cx);
                self.composition_ended(cx);
            }
            None => self.after_move(cx),
        }
    }

    fn handle_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        let (cmd, alt, shift) = (m.platform, m.alt, m.shift);
        // The Return key sets `function` on a Mac keyboard with Fn held or on the numpad.
        if self.completion.is_some() && !m.control && !cmd && !alt {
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
        if m.control || m.function {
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
        let motion = match e.keystroke.key.as_str() {
            "left" if cmd => Some(Motion::LineStart),
            "left" if alt => Some(Motion::WordLeft),
            "left" => Some(Motion::CharLeft),
            "right" if cmd => Some(Motion::LineEnd),
            "right" if alt => Some(Motion::WordRight),
            "right" => Some(Motion::CharRight),
            "up" if cmd => Some(Motion::DocStart),
            "up" => Some(Motion::LineUp),
            "down" if cmd => Some(Motion::DocEnd),
            "down" => Some(Motion::LineDown),
            "home" => Some(Motion::LineStart),
            "end" => Some(Motion::LineEnd),
            _ => None,
        };
        if let Some(mo) = motion {
            if shift {
                self.editor.extend_by(mo);
            } else {
                self.editor.move_by(mo);
            }
            self.clamp_selections();
            self.after_move(cx);
            return true;
        }
        let delete = |this: &mut Self, m: Motion, f: fn(&mut Editor, Instant) -> bool| {
            let plan = this.planned_edits(Some(m), 0);
            this.edit_with(plan, |ed| f(ed, now))
        };
        let backspace = |this: &mut Self, m: Motion, f: fn(&mut Editor, Instant) -> bool| {
            this.clamp_selections();
            let min = this.first_visible_byte();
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
        let insert = |this: &mut Self, text: &str| {
            if this.part_edge().is_some() {
                return this.type_beside_part(text, now);
            }
            let plan = this.planned_edits(None, text.len());
            this.edit_with(plan, |ed| ed.insert(text, now))
        };
        self.clamp_selections();
        let edits = match e.keystroke.key.as_str() {
            "backspace" if cmd => {
                self.editor.extend_by(Motion::LineStart);
                backspace(self, Motion::CharLeft, Editor::backspace)
            }
            "backspace" if alt => backspace(self, Motion::WordLeft, Editor::backspace_word),
            "backspace" => self
                .pair_backspace(now)
                .or_else(|| backspace(self, Motion::CharLeft, Editor::backspace)),
            "delete" if alt => delete(self, Motion::WordRight, Editor::delete_word_forward),
            "delete" => delete(self, Motion::CharRight, Editor::delete_forward),
            "enter" if cmd && !shift => self.task_line_edit(now),
            "enter" if !cmd => self.enter_edit(now),
            "b" if cmd && !shift => self.wrap_edit("**", now),
            "i" if cmd && !shift => self.wrap_edit("*", now),
            "e" if cmd && !shift => self.wrap_edit("`", now),
            "x" if cmd && shift => self.wrap_edit("~~", now),
            "h" if cmd && shift => self.wrap_edit("==", now),
            "k" if cmd && shift => self.link_edit(now),
            "a" if cmd && !shift => {
                let min = self.first_visible_byte();
                if min > 0 {
                    self.editor
                        .set_selections(Selections::new(vec![Selection::new(
                            min,
                            self.editor.buffer().len(),
                        )]));
                } else {
                    self.editor.select_all();
                }
                self.after_move(cx);
                return true;
            }
            "c" if cmd && !shift => {
                let text = self.editor.copy();
                if !text.is_empty() {
                    self.write_clip(text, cx);
                }
                return true;
            }
            "x" if cmd && !shift => {
                let plan = self.planned_edits(None, 0);
                let mut text = String::new();
                let edits = self.edit_with(plan, |ed| {
                    text = ed.cut(now);
                    !text.is_empty()
                });
                if text.is_empty() {
                    return true;
                }
                self.write_clip(text, cx);
                edits
            }
            "v" if cmd && !shift => {
                let Some(item) = cx.read_from_clipboard() else {
                    return true;
                };
                let files = item.entries().iter().find_map(|e| match e {
                    gpui_kit::ClipboardEntry::ExternalPaths(p) if !p.paths().is_empty() => {
                        Some(p.paths().to_vec())
                    }
                    _ => None,
                });
                // Finder puts the file names on the clipboard as text beside the paths.
                if let Some(paths) = files {
                    cx.emit(EditorEvent::DropFiles { paths });
                    return true;
                }
                if let Some(t) = clipboard_text(&item) {
                    insert(self, &t)
                } else {
                    if let Some(img) = item.entries().iter().find_map(|e| match e {
                        gpui_kit::ClipboardEntry::Image(img) => Some(img),
                        _ => None,
                    }) {
                        cx.emit(EditorEvent::PasteImage {
                            bytes: img.bytes().to_vec(),
                            ext: image_ext(img.format()).into(),
                        });
                    }
                    return true;
                }
            }
            "z" if cmd && shift => self.history_edit(true),
            "z" if cmd => self.history_edit(false),
            _ => return false,
        };
        match edits {
            Some(edits) => {
                self.after_edit(&edits, cx);
                self.composition_ended(cx);
            }
            None => self.after_move(cx),
        }
        true
    }
}
