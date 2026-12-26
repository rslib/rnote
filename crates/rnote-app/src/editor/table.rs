//! Query tables in the editor: the page each shows, the open cell, and the edits of
//! the fence and of the notes.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Focusable, Subscription, Window, px};
use rnote_core::{
    NewRow, QueryNote, QueryRow, is_property_column, parse_query_spec, query_matches,
    set_query_sort,
};
use rnote_editor::{Buffer, Replace, Selection, Selections};

use super::custom_blocks::{self, CellStep, RenderedBlock, TableAction};
use super::paging::{Held, Page, Shown};
use super::{EditorEvent, EditorView, Overlay};
use crate::sidebar;

#[derive(Default)]
pub(super) struct Tables {
    /// The page of each table that shows more than its first rows, by source.
    pages: HashMap<String, usize>,
    /// The source of a table and the path of its new note, until it shows that note.
    made: Option<(String, String)>,
    open: Option<OpenCell>,
    /// How many times rows were held.
    opened: u64,
    naming: Option<Naming>,
}

/// The line that opens the fence of a table, which edits above it move.
#[derive(Clone, Copy)]
struct Fence {
    line: usize,
    byte: usize,
}

/// The field for the name of a new note.
struct Naming {
    fence: Fence,
    /// The source of the table.
    source: String,
    lane: usize,
    row: Rc<NewRow>,
    input: Entity<InputState>,
    _blur: Subscription,
}

struct OpenCell {
    fence: Fence,
    /// The source of the table.
    source: String,
    held: Rc<Held>,
    path: String,
    column: usize,
    name: String,
    was: String,
    input: Entity<InputState>,
    _blur: Subscription,
}

/// Where the note of a "New note" line goes, or `None` when a file cannot have the name.
pub(crate) fn new_note_path(row: &NewRow, name: &str) -> Option<String> {
    let beside = match row.folder.as_str() {
        "" => "new.md".to_string(),
        folder => format!("{folder}/new.md"),
    };
    sidebar::tree::renamed_path(&beside, name)
}

impl Tables {
    /// What the table of `source` shows.
    pub fn shown(&self, source: &str) -> Shown {
        let made = self.made.as_ref().filter(|(of, _)| of == source);
        let open = self.open.as_ref().filter(|cell| cell.source == source);
        Shown {
            page: self.pages.get(source).copied(),
            row: made.map(|(_, path)| path.clone()),
            held: open.map(|cell| cell.held.clone()),
        }
    }

    /// Keeps the page of the new note once `block`, the table of `source`, shows it.
    pub fn settle(&mut self, source: &str, block: &RenderedBlock) {
        let made = self.made.as_ref().filter(|(of, _)| of == source);
        let Some((_, path)) = made else {
            return;
        };
        let page = match block {
            RenderedBlock::Table { rows, page, .. } => {
                rows.iter().any(|row| row.path == *path).then_some(page)
            }
            RenderedBlock::Lanes(board) => board.has(path).then(|| board.page()),
            _ => None,
        };
        if let Some(page) = page {
            self.made = None;
            self.show(source, page.at);
        }
    }

    /// Moves the open fields through the `edits` that made the text of `buf`.
    pub fn map(&mut self, buf: &Buffer, edits: &[Replace]) {
        let cell = self.open.as_mut().map(|cell| &mut cell.fence);
        let naming = self.naming.as_mut().map(|naming| &mut naming.fence);
        for fence in cell.into_iter().chain(naming) {
            let mut at = Selections::new(vec![Selection::cursor(fence.byte)]);
            for (range, len) in edits.iter().rev() {
                at.map_edit(range.clone(), *len);
            }
            fence.byte = at.iter().next().map_or(0, |s| s.head);
            fence.line = buf.byte_to_line(fence.byte.min(buf.len()));
        }
    }

    fn show(&mut self, source: &str, page: Option<usize>) {
        match page {
            Some(page) => self.pages.insert(source.to_string(), page),
            None => self.pages.remove(source),
        };
    }

    /// The note path, column and field of the open cell in the table of `fence_start`.
    pub fn open_cell(&self, fence_start: usize) -> Option<(String, usize, Entity<InputState>)> {
        let cell = self.open.as_ref().filter(|c| c.fence.line == fence_start)?;
        Some((cell.path.clone(), cell.column, cell.input.clone()))
    }

    /// The lane and field for the name of a new note in the table of `fence_start`.
    pub fn naming(&self, fence_start: usize) -> Option<(usize, Entity<InputState>)> {
        let naming = self.naming.as_ref();
        let naming = naming.filter(|n| n.fence.line == fence_start)?;
        Some((naming.lane, naming.input.clone()))
    }
}

/// A query table as the last frame shows it.
struct Table {
    /// The bytes between the fence lines.
    source: Range<usize>,
    columns: Vec<String>,
    /// The rows of `page`.
    rows: Rc<[QueryRow]>,
    page: Page,
    /// The rows of the open cell.
    held: Option<Rc<Held>>,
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
        let steps = matches!(action, TableAction::Commit { .. });
        if !steps {
            self.tables.made = None;
        }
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
        // Read before the cell closes, so its row is still there.
        let table = self.table_at(fence_start);
        self.commit_cell(cx);
        if !steps {
            self.tables.made = None;
        }
        let Some(table) = table else {
            return;
        };
        match action {
            TableAction::Cancel => {}
            TableAction::Sort { column } => self.sort_table(&table, column, cx),
            TableAction::ShowPage { page } => {
                self.show_page(&table, page);
                // "Show more" adds rows below those that the reader sees.
                if table.page.at.is_some() {
                    self.show_span(fence_start, 0.0..custom_blocks::HEAD_H);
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
                let to = from.and_then(|(path, column)| {
                    self.step_cell(fence_start, table, &path, column, step)
                });
                match to {
                    Some((table, row, column)) => {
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
        let open = self.tables.open.as_ref();
        let open = open.filter(|cell| cell.fence.line == fence_start);
        let held = open.map(|cell| cell.held.clone());
        match block {
            RenderedBlock::Table {
                columns,
                rows,
                page,
                sort,
                new_row,
                ..
            } => {
                let span = custom_blocks::new_row_span(&columns, rows.len());
                Some(Table {
                    source,
                    columns,
                    rows,
                    page,
                    held,
                    sort,
                    new_rows: vec![new_row.map(|row| (row, span))],
                })
            }
            RenderedBlock::Lanes(board) => Some(Table {
                source,
                columns: Vec::new(),
                rows: Rc::default(),
                page: *board.page(),
                held: None,
                sort: Default::default(),
                new_rows: board.new_rows(),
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

    fn show_page(&mut self, table: &Table, page: Option<usize>) {
        let source = self.table_source(table);
        self.tables.show(&source, page);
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
        if self.tables.pages.remove(&old).is_some() {
            self.tables.show(&new, Some(0));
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
        let held = table.held.clone().unwrap_or_else(|| self.hold(table));
        self.tables.open = Some(OpenCell {
            fence: self.fence(fence_start),
            source: self.table_source(table),
            held,
            path: path.to_string(),
            column,
            name: name.clone(),
            was: was.clone(),
            input,
            _blur: blur,
        });
    }

    fn hold(&mut self, table: &Table) -> Rc<Held> {
        self.tables.opened += 1;
        let mut held = Held {
            id: self.tables.opened,
            page: table.page,
            paths: table.rows.iter().map(|row| row.path.clone()).collect(),
            sort: Vec::new(),
            around: [None, None],
        };
        if let Some(query) = &self.query {
            let data = query();
            let rows = held.rows(&data.notes);
            held.sort = rows.iter().map(|n| n.cell(&table.sort.0)).collect();
            let spec = parse_query_spec(&self.table_source(table));
            let found = query_matches(&spec, &data.notes);
            let shown = table.page.rows(found.len());
            let path = |i: usize| found.get(i).map(|note| note.path.clone());
            held.around = [shown.start.checked_sub(1).and_then(path), path(shown.end)];
        }
        Rc::new(held)
    }

    fn fence(&self, line: usize) -> Fence {
        let byte = self.editor.buffer().line_to_byte(line);
        Fence { line, byte }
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
            fence: self.fence(fence_start),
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
                let row = naming.row;
                // The new row can be on another page.
                let path = new_note_path(&row, &name).filter(|path| row.fits(path));
                self.tables.made = path.map(|path| (naming.source, path));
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

    /// The table with the property cell a `step` away from `column` of the note `path`, and
    /// the row and column of that cell. Goes to another page at the end of one.
    fn step_cell(
        &mut self,
        fence_start: usize,
        table: Table,
        path: &str,
        column: usize,
        step: CellStep,
    ) -> Option<(Table, usize, usize)> {
        let forward = match step {
            CellStep::None => return None,
            CellStep::Next => true,
            CellStep::Previous => false,
        };
        let row = table.rows.iter().position(|r| r.path == path)?;
        let (width, len) = (table.columns.len(), table.rows.len());
        let at = row * width + column;
        let cells = if forward { at + 1..len * width } else { 0..at };
        if let Some((row, column)) = property_cell(&table, cells, forward) {
            return Some((table, row, column));
        }
        // Edits can have moved rows to another page, so the next one comes from the whole list.
        let next = self.next_row(&table, row, forward)?;
        let source = self.table_source(&table);
        self.tables.made = Some((source, next.clone()));
        let table = self.table_at(fence_start)?;
        let row = table.rows.iter().position(|r| r.path == next)?;
        let (row, column) = property_cell(&table, row * width..(row + 1) * width, forward)?;
        Some((table, row, column))
    }

    /// The path of the first row after `row` that `table` does not show and that has a cell
    /// to edit, or of the last one before it when not `forward`.
    fn next_row(&self, table: &Table, row: usize, forward: bool) -> Option<String> {
        let data = self.query.as_ref()?();
        let spec = parse_query_spec(&self.table_source(table));
        let found = query_matches(&spec, &data.notes);
        let shown = table.rows.iter().enumerate();
        let shown: HashMap<&str, usize> = shown.map(|(i, r)| (r.path.as_str(), i)).collect();
        let held = table.held.iter();
        let held = held.flat_map(|held| held.paths.iter().zip(&held.sort));
        let old: HashMap<&str, &String> = held.map(|(path, was)| (path.as_str(), was)).collect();
        let mut at = vec![None; table.rows.len()];
        for (i, note) in found.iter().enumerate() {
            let Some(&row) = shown.get(note.path.as_str()) else {
                continue;
            };
            // An edit of what the table sorts by sent this row away from its place.
            let was = old.get(note.path.as_str());
            if was.is_none_or(|was| **was == note.cell(&table.sort.0)) {
                at[row] = Some(i);
            }
        }
        let first = (table.page.rows(usize::MAX).start).min(found.len());
        let new = |note: &&&QueryNote| {
            let edits = |column: &String| is_property_column(column, note.file.is_some());
            !shown.contains_key(note.path.as_str()) && table.columns.iter().any(edits)
        };
        let beside = |side: usize| {
            let path = table.held.as_ref()?.around[side].as_ref()?;
            found.iter().position(|note| note.path == *path)
        };
        // The row itself can be gone, and then its place is that of the closest one behind.
        let next = if forward {
            let from = at[..=row].iter().rev().flatten().next().map(|i| i + 1);
            let last = |held: &Rc<Held>| held.around[1].is_none();
            if from.is_none() && table.held.as_ref().is_some_and(last) {
                return None;
            }
            let from = from.or_else(|| beside(1)).unwrap_or(first);
            found[from..].iter().find(new)
        } else {
            let to = at[row..].iter().flatten().next().copied();
            let to = to.or_else(|| Some(beside(0)? + 1)).unwrap_or(first);
            found[..to].iter().rfind(new)
        };
        next.map(|note| note.path.clone())
    }
}

/// The row and column of the first cell of `cells` that edits a property, or the last one
/// when not `forward`. Cells count from the first row, row by row.
fn property_cell(table: &Table, mut cells: Range<usize>, forward: bool) -> Option<(usize, usize)> {
    let width = table.columns.len();
    let edits = |at: &usize| {
        let row = &table.rows[at / width];
        is_property_column(&table.columns[at % width], row.file.is_some())
    };
    let at = if forward {
        cells.find(edits)
    } else {
        cells.rev().find(edits)
    }?;
    Some((at / width, at % width))
}
