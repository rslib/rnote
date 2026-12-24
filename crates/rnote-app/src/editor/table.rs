//! Query tables in the editor: which show all their rows, the open cell, and the edits of
//! the fence and of the notes.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Focusable, Subscription, Window, px};
use rnote_core::{NewRow, QueryRow, is_property_column, set_query_sort};

use super::custom_blocks::{self, CellStep, RenderedBlock, TableAction};
use super::{EditorEvent, EditorView, Overlay};

#[derive(Default)]
pub(super) struct Tables {
    /// The sources of the tables that show all their rows.
    pub expanded: HashSet<String>,
    open: Option<OpenCell>,
    naming: Option<Naming>,
}

/// The field for the name of a new note.
struct Naming {
    fence_start: usize,
    /// The source of the table.
    source: String,
    lane: usize,
    row: Rc<NewRow>,
    input: Entity<InputState>,
    _blur: Subscription,
}

struct OpenCell {
    fence_start: usize,
    path: String,
    column: usize,
    name: String,
    was: String,
    input: Entity<InputState>,
    _blur: Subscription,
}

impl Tables {
    /// The note path, column and field of the open cell in the table of `fence_start`.
    pub fn open_cell(&self, fence_start: usize) -> Option<(String, usize, Entity<InputState>)> {
        let cell = self
            .open
            .as_ref()
            .filter(|c| c.fence_start == fence_start)?;
        Some((cell.path.clone(), cell.column, cell.input.clone()))
    }

    /// The lane and field for the name of a new note in the table of `fence_start`.
    pub fn naming(&self, fence_start: usize) -> Option<(usize, Entity<InputState>)> {
        let naming = self.naming.as_ref();
        let naming = naming.filter(|n| n.fence_start == fence_start)?;
        Some((naming.lane, naming.input.clone()))
    }
}

/// A query table as the last frame shows it.
struct Table {
    /// The bytes between the fence lines.
    source: Range<usize>,
    columns: Vec<String>,
    /// The rows that draw, without those that the footer counts.
    rows: Vec<QueryRow>,
    sort: (String, bool),
    /// What the "New note" line of each lane makes and where it is, in px from the top of
    /// the block. A table is one lane.
    new_rows: Vec<Option<(Rc<NewRow>, Range<f32>)>>,
}

impl EditorView {
    pub(super) fn table_action(
        &mut self,
        fence_start: usize,
        action: TableAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == TableAction::Cancel {
            self.tables.open = None;
            self.tables.naming = None;
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let from = self
            .tables
            .open
            .as_ref()
            .map(|c| (c.path.clone(), c.column));
        self.commit_cell(cx);
        let Some(table) = self.table_at(fence_start) else {
            return;
        };
        match action {
            TableAction::Cancel => {}
            TableAction::Sort { column } => self.sort_table(&table, column, cx),
            TableAction::ToggleRows => {
                let source = self.table_source(&table);
                if !self.tables.expanded.remove(&source) {
                    self.tables.expanded.insert(source);
                }
            }
            TableAction::NewRow { lane } => self.name_note(fence_start, &table, lane, window, cx),
            TableAction::Move {
                path,
                column,
                was,
                typed,
            } => {
                window.focus(&self.focus, cx);
                cx.emit(EditorEvent::SetCell {
                    path,
                    column,
                    was,
                    typed,
                });
            }
            TableAction::Edit { path, column } => {
                if self.toggle_cell(&table, &path, column, cx) {
                    window.focus(&self.focus, cx);
                } else {
                    self.open_cell(fence_start, &table, &path, column, window, cx);
                }
            }
            TableAction::Commit { step } => {
                match from.and_then(|(path, column)| step_cell(&table, &path, column, step)) {
                    Some((row, column)) => {
                        let path = table.rows[row].path.clone();
                        self.open_cell(fence_start, &table, &path, column, window, cx);
                    }
                    None => window.focus(&self.focus, cx),
                }
            }
        }
        cx.notify();
    }

    fn table_at(&mut self, fence_start: usize) -> Option<Table> {
        let fence = self.verbatim_range(fence_start)?;
        let lang = self.code_fence(&fence)?;
        let close = self.block_close(&fence, lang.as_deref())?;
        let (block, _) = self.custom_block(&fence, lang.as_deref())?;
        let source = self.editor.buffer().line_to_byte(fence.start + 1)..close;
        match block {
            RenderedBlock::Table {
                columns,
                rows,
                sort,
                expanded,
                new_row,
                ..
            } => {
                let shown = custom_blocks::shown_rows(rows.len(), expanded);
                let span = custom_blocks::new_row_span(&columns, shown);
                Some(Table {
                    source,
                    columns,
                    rows: rows[..shown].to_vec(),
                    sort,
                    new_rows: vec![new_row.map(|row| (row, span))],
                })
            }
            RenderedBlock::Lanes { board, expanded } => Some(Table {
                source,
                columns: Vec::new(),
                rows: Vec::new(),
                sort: Default::default(),
                new_rows: board.new_rows(expanded),
            }),
            _ => None,
        }
    }

    /// The source of `table` as [`EditorView::custom_block`] reads it.
    fn table_source(&self, table: &Table) -> String {
        let source = self.editor.buffer().slice(table.source.clone());
        let source = source.unwrap_or_default();
        source.trim_end_matches(['\n', '\r']).to_string()
    }

    /// Writes the new order into the fence; a second sort by a column turns it around.
    fn sort_table(&mut self, table: &Table, column: usize, cx: &mut Context<Self>) {
        let Some(name) = table.columns.get(column) else {
            return;
        };
        let ascending = !(table.sort.0.eq_ignore_ascii_case(name) && table.sort.1);
        let old = self.table_source(table);
        let mut text = self.editor.text();
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        // The line break tells `set_query_sort` which kind the note uses.
        let lines = if old.is_empty() {
            String::new()
        } else {
            format!("{old}{nl}")
        };
        let Some(new) = set_query_sort(&lines, name, ascending) else {
            return;
        };
        let new = new.trim_end_matches(nl).to_string();
        if self.tables.expanded.remove(&old) {
            self.tables.expanded.insert(new.clone());
        }
        let end = table.source.start + old.len();
        // An empty fence has no line break of its own.
        let rest = if table.source.is_empty() { nl } else { "" };
        text.replace_range(table.source.start..end, &format!("{new}{rest}"));
        self.set_text_in_place(&text, cx);
    }

    /// Swaps a `true` or `false` cell. False for any other cell.
    fn toggle_cell(
        &self,
        table: &Table,
        path: &str,
        column: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let row = table.rows.iter().find(|r| r.path == path);
        let was = row.and_then(|r| r.cells.get(column)).map(String::as_str);
        let typed = match was {
            Some("true") => "false",
            Some("false") => "true",
            _ => return false,
        };
        cx.emit(EditorEvent::SetCell {
            path: path.to_string(),
            column: table.columns[column].clone(),
            was: was.unwrap_or_default().to_string(),
            typed: typed.to_string(),
        });
        true
    }

    fn open_cell(
        &mut self,
        fence_start: usize,
        table: &Table,
        path: &str,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = table.rows.iter().position(|r| r.path == path) else {
            return;
        };
        let (Some(name), Some(was)) =
            (table.columns.get(column), table.rows[row].cells.get(column))
        else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(was.clone()));
        let blur = self.take_keyboard(&input, window, cx);
        self.show_span(fence_start, custom_blocks::row_span(&table.columns, row));
        self.tables.open = Some(OpenCell {
            fence_start,
            path: path.to_string(),
            column,
            name: name.clone(),
            was: was.clone(),
            input,
            _blur: blur,
        });
    }

    /// Opens the field for the name of a new note.
    fn name_note(
        &mut self,
        fence_start: usize,
        table: &Table,
        lane: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((row, span)) = table.new_rows.get(lane).cloned().flatten() else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Name of the new note"));
        let blur = self.take_keyboard(&input, window, cx);
        self.show_span(fence_start, span);
        self.tables.naming = Some(Naming {
            fence_start,
            source: self.table_source(table),
            lane,
            row,
            input,
            _blur: blur,
        });
    }

    /// Gives `input` the keyboard, and writes what it holds once it loses it.
    fn take_keyboard(
        &self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let blur = cx.subscribe_in(input, window, |this, input, ev: &InputEvent, window, cx| {
            if let InputEvent::Blur = ev {
                // A cell that scrolled out of view still holds the keyboard.
                if input.focus_handle(cx).is_focused(window) {
                    window.focus(&this.focus, cx);
                }
                this.commit_cell(cx);
                cx.notify();
            }
        });
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        blur
    }

    /// Scrolls just far enough to have `span` in view, in px from the top of the table.
    fn show_span(&mut self, fence_start: usize, span: Range<f32>) {
        let top = self.frame.overlays.iter().find_map(|o| match o {
            Overlay::CustomBlock {
                y, fence_start: f, ..
            } if *f == fence_start => Some(*y),
            _ => None,
        });
        let Some(top) = top else {
            return;
        };
        let (start, end) = (top + px(span.start), top + px(span.end));
        if start < px(0.0) {
            self.offset += start;
        } else if end > self.frame.bounds.size.height {
            self.offset += end - self.frame.bounds.size.height;
        }
    }

    /// Closes the open cell or name field and asks for the write of what it holds.
    fn commit_cell(&mut self, cx: &mut Context<Self>) {
        if let Some(naming) = self.tables.naming.take() {
            let name = naming.input.read(cx).value().trim().to_string();
            if !name.is_empty() {
                // The new row can be past the first ones.
                self.tables.expanded.insert(naming.source);
                let row = naming.row;
                cx.emit(EditorEvent::NewRow { row, name });
            }
        }
        let Some(cell) = self.tables.open.take() else {
            return;
        };
        let typed = cell.input.read(cx).value().trim().to_string();
        if typed != cell.was.trim() {
            cx.emit(EditorEvent::SetCell {
                path: cell.path,
                column: cell.name,
                was: cell.was,
                typed,
            });
        }
    }
}

/// The row and column of the property cell a `step` away from `column` of the note `path`.
fn step_cell(table: &Table, path: &str, column: usize, step: CellStep) -> Option<(usize, usize)> {
    let row = table.rows.iter().position(|r| r.path == path)?;
    let width = table.columns.len();
    let edits = |at: &usize| {
        is_property_column(
            &table.columns[at % width],
            table.rows[at / width].file.is_some(),
        )
    };
    let at = row * width + column;
    let to = match step {
        CellStep::None => None,
        CellStep::Next => (at + 1..table.rows.len() * width).find(edits),
        CellStep::Previous => (0..at).rev().find(edits),
    }?;
    Some((to / width, to % width))
}
