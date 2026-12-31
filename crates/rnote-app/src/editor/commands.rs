//! What the Edit and Format menus do in a note. The keys of a note run the same actions.

use std::ops::Range;
use std::time::Instant;

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, Search, SelectAll, Undo};
use gpui_kit::prelude::*;
use gpui_kit::{Action, ClipboardEntry, ClipboardItem, Context, Div, Stateful, Window};
use rnote_editor::{Replace, Selection, Selections, changed_range};

use super::line_marks::{ListKind, set_heading, toggle_list, toggle_quote};
use super::{EditorEvent, EditorView, blocks, clipboard_text, image_ext, markdown_edit};

gpui_kit::actions!(rnote_editor, [PastePlain]);

/// A change of the marks of the selection or of its lines.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = rnote_editor, no_json)]
pub enum Format {
    Bold,
    Italic,
    Strike,
    Highlight,
    Code,
    Link,
    /// 1 to 6, or 0 for no heading.
    Heading(u8),
    Bullets,
    Numbers,
    Task,
    Quote,
    /// Puts in the block of this name in the slash menu.
    Block(&'static str),
}

/// Moves the list items of the selection, with all under them, over the next one.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = rnote_editor, no_json)]
pub enum MoveItem {
    Up,
    Down,
}

/// Shows only the list item at the caret and what is under it, or goes back one level.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = rnote_editor, no_json)]
pub enum Zoom {
    In,
    Out,
}

/// Makes a note of the list item or the heading at the caret, or takes such a note back.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = rnote_editor, no_json)]
pub enum OwnNote {
    Move,
    BringBack,
}

type Edits = Option<Vec<Replace>>;

impl EditorView {
    /// Handles the commands of a note. The menu shows an item gray that nothing handles, so
    /// a field in the note, such as its title, leaves only Find.
    pub(super) fn with_commands(
        &self,
        body: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let body = body.on_action(cx.listener(|this, _: &Search, window, cx| {
            this.hover_at(None, false, cx);
            this.open_find(window, cx);
        }));
        if !self.focus.is_focused(window) {
            return body;
        }
        body.when(self.editor.can_undo(), |body| {
            body.on_action(cx.listener(|this, _: &Undo, _, cx| {
                this.command(cx, |this, _, _| this.history_edit(false));
                cx.emit(EditorEvent::Undone);
            }))
        })
        .when(self.editor.can_redo(), |body| {
            body.on_action(cx.listener(|this, _: &Redo, _, cx| {
                this.command(cx, |this, _, _| this.history_edit(true));
                cx.emit(EditorEvent::Undone);
            }))
        })
        .when(
            self.editor.selections().iter().any(|s| !s.is_empty()),
            |body| {
                body.on_action(cx.listener(|this, _: &Copy, _, cx| {
                    this.fit_selections();
                    let text = this.editor.copy();
                    if !text.is_empty() {
                        this.write_clip(text, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &Cut, _, cx| this.command(cx, Self::cut_edit)))
            },
        )
        .on_action(cx.listener(|this, _: &Paste, _, cx| this.command(cx, Self::paste_edit)))
        .on_action(cx.listener(|this, _: &PastePlain, _, cx| {
            this.command(cx, |this, now, cx| {
                let text = clipboard_text(&cx.read_from_clipboard()?)?;
                this.type_text(&text, now)
            });
        }))
        .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
            this.command(cx, |this, _, _| {
                match (this.first_shown_byte(), this.end_visible_byte()) {
                    (0, end) if end == this.editor.buffer().len() => this.editor.select_all(),
                    (first, end) => {
                        let all = Selection::new(first, end);
                        this.editor.set_selections(Selections::new(vec![all]));
                    }
                }
                None
            });
        }))
        .on_action(cx.listener(|this, to: &MoveItem, _, cx| {
            let down = *to == MoveItem::Down;
            this.command(cx, |this, now, _| this.move_items(down, now));
        }))
        .on_action(cx.listener(|this, to: &Zoom, _, cx| {
            this.hover_at(None, false, cx);
            this.zoom_step(*to == Zoom::In, cx);
        }))
        .when(!self.is_secret(), |body| {
            body.on_action(cx.listener(|this, act: &OwnNote, window, cx| {
                let line = this.editor.buffer().byte_to_line(this.head());
                this.ask_own_note(act.clone(), line, window, cx);
            }))
        })
        .on_action(cx.listener(|this, format: &Format, window, cx| {
            if *format == Format::Task && this.submits_part(window, cx) {
                return;
            }
            let format = format.clone();
            this.command(cx, move |this, now, _| this.format_edit(&format, now));
        }))
    }

    /// Runs `edit` the way a key does.
    fn command(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Self, Instant, &mut Context<Self>) -> Edits,
    ) {
        // The change can move the text under the pointer; the next Cmd press names it again.
        self.hover_at(None, false, cx);
        let now = self.now(cx);
        self.clamp_selections();
        let edits = edit(self, now, cx);
        self.edited(edits, cx);
    }

    fn format_edit(&mut self, format: &Format, now: Instant) -> Edits {
        if let Some(sel) = self.single_selection()
            && let ends = [self.spot(sel.start), self.spot(sel.end)]
            && ends.iter().any(Option::is_some)
            && !matches!(&ends, [Some(from), Some(to)] if from.is_same_cell(to))
        {
            // A mark in one cell and its end in another mark nothing.
            return None;
        }
        match format {
            Format::Bold => self.wrap_edit("**", now),
            Format::Italic => self.wrap_edit("*", now),
            Format::Strike => self.wrap_edit("~~", now),
            Format::Highlight => self.wrap_edit("==", now),
            Format::Code => self.wrap_edit("`", now),
            Format::Link => self.link_edit(now),
            Format::Heading(level) => self.lines_edit(now, |lines| {
                let only = lines.len() == 1;
                let set = |line: &String| match line.trim().is_empty() && !only {
                    true => line.clone(),
                    false => set_heading(line, *level),
                };
                lines.iter().map(set).collect()
            }),
            Format::Bullets => self.lines_edit(now, |l| toggle_list(l, ListKind::Bullets)),
            Format::Numbers => self.lines_edit(now, |l| toggle_list(l, ListKind::Numbers)),
            Format::Task => self.task_line_edit(now),
            Format::Quote => self.lines_edit(now, toggle_quote),
            Format::Block(name) => self.block_edit(name, now),
        }
    }

    /// Wraps the selection in `mark`, or unwraps it.
    fn wrap_edit(&mut self, mark: &str, now: Instant) -> Edits {
        let sel = self.single_selection()?;
        let w = markdown_edit::toggle_wrap(&self.editor.text(), sel, mark);
        self.wrapped_edit(w, now)
    }

    /// Turns the selection into a Markdown link.
    fn link_edit(&mut self, now: Instant) -> Edits {
        let sel = self.single_selection()?;
        let w = markdown_edit::wrap_link(&self.editor.text(), sel);
        self.wrapped_edit(w, now)
    }

    fn wrapped_edit(&mut self, w: markdown_edit::WrapEdit, now: Instant) -> Edits {
        let guard = self.cell_guard(&w.replace, &w.text);
        self.replace_select(w.replace, &format!("{}{guard}", w.text), w.select, now)
    }

    /// Cycles the task box of the caret line, or makes the line a task.
    fn task_line_edit(&mut self, now: Instant) -> Edits {
        let (at, ix, start, line) = self.caret_in_prose()?;
        if self.is_grid_line(ix) {
            return None;
        }
        let new = markdown_edit::toggle_task_prefix(&line);
        let tail = line.len() - (at - start);
        let caret = start + new.len().saturating_sub(tail);
        self.replace_select(start..start + line.len(), &new, caret..caret, now)
    }

    /// Replaces the lines of the selections, but for code and front matter, by the ones that
    /// `change` gives, one for each. One undo step.
    fn lines_edit(&mut self, now: Instant, change: impl FnOnce(&[String]) -> Vec<String>) -> Edits {
        let lines = self.spanned_lines().into_iter();
        let lines: Vec<usize> = lines.filter(|&l| !self.is_verbatim(l)).collect();
        let old: Vec<String> = lines.iter().map(|&l| self.line_text(l)).collect();
        if old.is_empty() {
            return None;
        }
        let new = change(&old);
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        for ((&line, old), new) in lines.iter().zip(&old).zip(&new) {
            if old != new {
                let start = self.editor.buffer().line_to_byte(line);
                let (at, len) = changed_range(old, new);
                let text = new[at.start..at.start + len].to_string();
                edits.push((start + at.start..start + at.end, text));
            }
        }
        if edits.is_empty() {
            return None;
        }
        self.apply_line_edits(edits, now)
    }

    /// Applies edits of separate lines as one undo step, and the selections move with the text.
    pub(super) fn apply_line_edits(
        &mut self,
        edits: Vec<(Range<usize>, String)>,
        now: Instant,
    ) -> Edits {
        let plan: Vec<Replace> = edits
            .iter()
            .map(|(r, text)| (r.clone(), text.len()))
            .collect();
        let mut moved = self.editor.selections().clone();
        for (r, len) in plan.iter().rev() {
            moved.map_edit(r.clone(), *len);
        }
        self.edit_with(plan, |ed| ed.apply_edits(edits, Some(moved), now))
    }

    /// Puts the block `name` of the slash menu on the caret line when that is empty, else
    /// under it, with an empty line to the text around it.
    pub(super) fn block_edit(&mut self, name: &str, now: Instant) -> Edits {
        let items = blocks::slash_items("", "");
        let item = items.iter().find(|item| item.name == name)?;
        let mut line = self.editor.buffer().byte_to_line(self.caret());
        let block = self.verbatim_range(line).or_else(|| self.block_under(line));
        if let Some(fence) = block {
            line = fence.end.min(self.editor.buffer().line_count()) - 1;
        } else if let Some(table) = self.grid_at(line) {
            line = table.lines.end - 1;
        }
        let (start, text) = (
            self.editor.buffer().line_to_byte(line),
            self.line_text(line),
        );
        let is_empty = text.trim().is_empty();
        let at = if is_empty {
            start..start + text.len()
        } else {
            start + text.len()..start + text.len()
        };
        let is_under = line > 0 && self.grid_at(line - 1).is_some();
        let before = match (is_empty, is_under) {
            (true, true) => "\n",
            (true, false) => "",
            (false, _) => "\n\n",
        };
        let last = line + 1 >= self.editor.buffer().line_count();
        let after = if last || self.line_text(line + 1).trim().is_empty() {
            ""
        } else {
            "\n"
        };
        let caret = at.start + before.len() + item.insert.len() - item.caret_back;
        let text = format!("{before}{}{after}", item.insert);
        self.replace_select(at, &text, caret..caret, now)
    }

    fn cut_edit(&mut self, now: Instant, cx: &mut Context<Self>) -> Edits {
        if let Some(text) = self.over_cells_text() {
            self.write_clip(text, cx);
            return self.over_cells("", now).flatten();
        }
        let whole = self.editor.copy();
        if self.trim_to_grids(true) {
            return None;
        }
        if let Some(edits) = self.over_words("", now) {
            self.write_clip(whole, cx);
            return edits;
        }
        let plan = self.planned_edits(None, 0);
        let mut text = String::new();
        let edits = self.edit_with(plan, |ed| {
            text = whole;
            !ed.cut(now).is_empty()
        });
        if !text.is_empty() {
            self.write_clip(text, cx);
        }
        edits
    }

    /// Types the text of the clipboard. Files and an image go to the workspace instead.
    fn paste_edit(&mut self, now: Instant, cx: &mut Context<Self>) -> Edits {
        let item: ClipboardItem = cx.read_from_clipboard()?;
        let files = item.entries().iter().find_map(|e| match e {
            ClipboardEntry::ExternalPaths(p) if !p.paths().is_empty() => Some(p.paths().to_vec()),
            _ => None,
        });
        // Finder puts the file names on the clipboard as text beside the paths.
        if let Some(paths) = files {
            cx.emit(EditorEvent::DropFiles { paths });
            return None;
        }
        if let Some(text) = clipboard_text(&item) {
            return self.type_text(&text, now);
        }
        let image = item.entries().iter().find_map(|e| match e {
            ClipboardEntry::Image(image) => Some(image),
            _ => None,
        })?;
        cx.emit(EditorEvent::PasteImage {
            bytes: image.bytes().to_vec(),
            ext: image_ext(image.format()).into(),
        });
        None
    }

    pub(super) fn type_text(&mut self, text: &str, now: Instant) -> Edits {
        if self.part_edge().is_some() {
            return self.type_beside_part(text, now);
        }
        self.trim_to_grids(text.is_empty());
        let text = &*self.fitted_text(text);
        let fitted = self.over_cells(text, now);
        if let Some(edits) = fitted.or_else(|| self.over_words(text, now)) {
            return edits;
        }
        let plan = self.planned_edits(None, text.len());
        self.edit_with(plan, |ed| ed.insert(text, now))
    }

    /// Ends a key or a command: `edits` is what it changed.
    pub(super) fn edited(&mut self, edits: Edits, cx: &mut Context<Self>) {
        match edits {
            Some(edits) => {
                self.after_edit(&edits, cx);
                self.composition_ended(cx);
            }
            None => self.after_move(cx),
        }
    }
}
