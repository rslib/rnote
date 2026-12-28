//! The tables of a note, drawn as tables. Each row stays a line of the note with the caret in
//! its text, so an edit in a cell is an edit of the note as any other.

mod edit;
mod source;

use std::cell::{OnceCell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Context, Pixels, Point, Window, fill, linear_color_stop,
    linear_gradient, point, px, quad, size, transparent_black,
};
use rnote_editor::{Replace, Selection, Selections};

pub use source::{Cell, Change, Side, cells, is_escaped};

use super::layout::{self, LaidLine, Show};
use super::{EditorView, FrameLine, Overlay, blocks};
use crate::theme;

/// The room around the words of a cell.
pub const PAD_X: Pixels = px(10.0);
pub const PAD_Y: Pixels = px(6.0);
/// The room under a table, which holds the button for a new row.
pub const ROOM: Pixels = px(20.0);
/// The width of the button for a new column.
pub const SIDE: Pixels = px(20.0);
/// How far the edge of a table that goes on out of view fades.
pub const FADE: Pixels = px(36.0);
pub const ROUND: Pixels = px(5.0);
/// The narrowest column, and the widest that a long word makes one, in px.
const LEAST: f32 = 72.0;
const WIDEST_WORD: f32 = 280.0;
/// How many cells of a column are measured, the longest ones first.
const MEASURED: usize = 4;

/// How a row of a drawn table looks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RowLook {
    pub widths: Rc<[u32]>,
    pub sides: Rc<[Side]>,
    pub is_head: bool,
    /// The row at the end of the table.
    pub is_last: bool,
    /// The column of the cell that shows its marks, and the byte of the caret when it is
    /// past the words.
    pub open: Option<(usize, usize)>,
}

/// A cell of a row as it is laid out.
pub struct CellBox {
    /// The byte of the line where its words start, and where its end is.
    pub start: usize,
    pub end: usize,
    /// The column, from the left of the table.
    pub x: Pixels,
    pub w: Pixels,
    pub laid: LaidLine,
}

impl CellBox {
    /// The top left of the words, from the top left of the row.
    pub fn words(&self) -> Point<Pixels> {
        point(self.x + PAD_X, PAD_Y)
    }

    /// Byte `at` of the line as a byte of the words.
    pub fn inner(&self, at: usize) -> usize {
        at.saturating_sub(self.start).min(self.laid.len())
    }
}

/// The cells of a column that can be its widest: how long each is, its line and its words.
#[derive(Default)]
struct Longest(Vec<(usize, usize, Range<usize>)>);

impl Longest {
    fn add(&mut self, len: usize, line: usize, words: &Range<usize>) {
        let at = self.0.partition_point(|(other, ..)| *other >= len);
        if at < MEASURED {
            self.0.insert(at, (len, line, words.clone()));
            self.0.truncate(MEASURED);
        }
    }
}

/// A table of the note.
pub struct Grid {
    pub lines: Range<usize>,
    /// The columns that the head has. A row can have more.
    pub columns: usize,
    sides: Rc<[Side]>,
    longest: Vec<[Longest; 2]>,
    widths: OnceCell<Rc<[u32]>>,
}

impl Grid {
    pub fn separator(&self) -> usize {
        self.lines.start + 1
    }

    /// The width of all columns once a frame drew the table.
    pub fn width(&self) -> Pixels {
        let widths = self.widths.get().into_iter().flat_map(|w| w.iter());
        px(widths.sum::<u32>() as f32)
    }

    /// The row under `line` or over it, over the separator.
    pub fn next_row(&self, line: usize, is_down: bool) -> Option<usize> {
        let next = |line: usize| match is_down {
            true => Some(line + 1),
            false => line.checked_sub(1),
        };
        let mut to = next(line)?;
        if to == self.separator() {
            to = next(to)?;
        }
        self.lines.contains(&to).then_some(to)
    }
}

/// What a scan found: the lines it read, and the table that they are.
type Seen = (Range<usize>, Option<Rc<Grid>>);

/// What an editor knows of the tables in its note.
#[derive(Default)]
pub struct Grids {
    /// The scans since the text or its look changed.
    seen: RefCell<Vec<Seen>>,
    /// A byte of the table that shows its Markdown, until the caret leaves it.
    raw: Option<usize>,
    /// How far each table is scrolled to the side, by a byte in its head.
    offsets: Vec<(usize, Pixels)>,
    /// The row and the column under the pointer.
    pub hover: Option<(usize, Option<usize>)>,
}

impl Grids {
    pub fn forget(&mut self) {
        self.seen.get_mut().clear();
    }

    /// Drops what goes by a place in the text, for a new text.
    pub fn leave(&mut self) {
        self.raw = None;
        self.offsets.clear();
    }

    /// Moves the bytes of the open table and of the scrolled ones through `edits`.
    pub fn map(&mut self, edits: &[Replace]) {
        let offsets = self.offsets.iter_mut().map(|(at, _)| at);
        for at in self.raw.iter_mut().chain(offsets) {
            let mut moved = Selections::new(vec![Selection::cursor(*at)]);
            for (range, len) in edits.iter().rev() {
                moved.map_edit(range.clone(), *len);
            }
            *at = moved.iter().next().map_or(0, |s| s.head);
        }
    }
}

/// A cell of a drawn table and the byte `at` in it.
pub struct Spot {
    pub grid: Rc<Grid>,
    pub line: usize,
    /// The first byte of the line.
    pub start: usize,
    pub text: String,
    pub cells: Vec<Cell>,
    pub column: usize,
    pub at: usize,
}

impl Spot {
    /// The bytes of the words of the cell.
    pub fn words(&self) -> Range<usize> {
        let words = &self.cells[self.column].text;
        self.start + words.start..self.start + words.end
    }

    /// The row in the table: 0 is the head and 1 the separator.
    pub fn row(&self) -> usize {
        self.line - self.grid.lines.start
    }

    /// True when byte `at` is between a pipe in the words and its backslash.
    pub fn is_in_pipe(&self, at: usize) -> bool {
        let at = at - self.start;
        self.text[at..].starts_with('|') && is_escaped(&self.text, at)
    }

    pub fn is_same_cell(&self, other: &Spot) -> bool {
        (self.line, self.column) == (other.line, other.column)
    }
}

impl EditorView {
    /// The table that line `ix` is a part of, also while it shows its Markdown.
    pub(super) fn grid_at(&self, ix: usize) -> Option<Rc<Grid>> {
        let seen = |ix: usize| {
            let seen = self.grids.seen.borrow();
            let found = seen.iter().find(|(lines, _)| lines.contains(&ix));
            found.map(|(_, grid)| grid.clone())
        };
        if let Some(grid) = seen(ix) {
            return grid;
        }
        let is_row = |ix: usize| blocks::is_table_row(&self.line_text(ix));
        if !is_row(ix) || self.is_verbatim(ix) {
            return None;
        }
        let first = (0..ix).rev().take_while(|&ix| is_row(ix)).last();
        let mut lines = Vec::new();
        let first = first.unwrap_or(ix);
        for ix in first..self.editor.buffer().line_count() {
            let text = self.line_text(ix);
            if !blocks::is_table_row(&text) {
                break;
            }
            lines.push(text);
        }
        let head = lines.windows(2).position(|two| {
            blocks::is_table_separator(&two[1]) && cells(&two[0]).len() == cells(&two[1]).len()
        });
        let end = first + lines.len();
        let grid = head.map(|head| Rc::new(read_grid(&lines[head..], first + head)));
        let start = grid.as_ref().map_or(end, |grid| grid.lines.start);
        let mut all = self.grids.seen.borrow_mut();
        all.push((first..start, None));
        all.push((start..end, grid));
        drop(all);
        seen(ix).flatten()
    }

    /// The table of line `ix` when it draws as one: not in source mode, not while it shows
    /// its Markdown and not while the caret is on its separator, as when it is typed.
    pub(super) fn drawn_grid(&self, ix: usize) -> Option<Rc<Grid>> {
        if self.source_mode {
            return None;
        }
        let grid = self.grid_at(ix)?;
        let bytes = self.lines_bytes(&grid.lines);
        if self
            .grids
            .raw
            .is_some_and(|at| (bytes.start..=bytes.end).contains(&at))
        {
            return None;
        }
        let buf = self.editor.buffer();
        let mut heads = self.editor.selections().iter();
        let is_typed = heads.any(|s| {
            let mut ends = [s.anchor, s.head].into_iter();
            ends.all(|at| buf.byte_to_line(at) == grid.separator())
        });
        (!is_typed).then_some(grid)
    }

    /// How line `ix` draws as a part of a table, or `None` when it is of none.
    pub(super) fn grid_show(&self, ix: usize, text: &str, window: &Window) -> Option<Show> {
        if !blocks::is_table_row(text) {
            return None;
        }
        let grid = self.drawn_grid(ix)?;
        if ix == grid.separator() {
            return Some(Show::Separator);
        }
        let widths = grid.widths.get_or_init(|| self.grid_widths(&grid, window));
        Some(Show::Row(Rc::new(RowLook {
            widths: widths.clone(),
            sides: grid.sides.clone(),
            is_head: ix == grid.lines.start,
            is_last: ix + 1 == grid.lines.end || grid.next_row(ix, true).is_none(),
            open: self.open_cell_of(ix),
        })))
    }

    fn open_cell_of(&self, ix: usize) -> Option<(usize, usize)> {
        let sel = self.editor.selections().iter().next_back()?;
        let buf = self.editor.buffer();
        if !self.active || buf.byte_to_line(sel.head) != ix {
            return None;
        }
        let spot = self.spot(sel.head)?;
        if !sel.is_empty() && !self.spot(sel.anchor)?.is_same_cell(&spot) {
            return None;
        }
        let past = spot.at.max(sel.anchor);
        let past = if past > spot.words().end {
            past - spot.start
        } else {
            0
        };
        Some((spot.column, past))
    }

    /// Measures the cells that can be the widest, so a long table costs no more.
    fn grid_widths(&self, grid: &Grid, window: &Window) -> Rc<[u32]> {
        let pad = f32::from(PAD_X) * 2.0 + 1.0;
        let mut natural = Vec::new();
        let mut least = Vec::new();
        for longest in &grid.longest {
            let (mut all, mut word) = (LEAST, LEAST);
            for (_, line, words) in longest.iter().flat_map(|l| &l.0) {
                let text = self.line_text(*line);
                let is_head = *line == grid.lines.start;
                let words = &text[words.clone()];
                let needs = layout::cell_needs(words, is_head, &self.style, window);
                all = all.max(f32::from(needs.0) + pad);
                word = word.max(f32::from(needs.1).min(WIDEST_WORD) + pad);
            }
            natural.push(all);
            least.push(word.min(all));
        }
        let room = f32::from(self.laid_width);
        let widths = source::widths(&natural, &least, room);
        // Whole px, with what is left over in the last column.
        let mut left = 0.0;
        let whole = widths.iter().map(|w| {
            let w = w + left;
            left = w.fract();
            w as u32
        });
        whole.collect()
    }

    /// The cell of a drawn table that holds byte `at` or is next to it on its line.
    pub(super) fn spot(&self, at: usize) -> Option<Spot> {
        let (line, start, text) = self.line_at(at);
        let grid = self.drawn_grid(line).filter(|g| g.separator() != line)?;
        let cells = cells(&text);
        let column = cells.partition_point(|cell| cell.zone.end < at - start);
        Some(Spot {
            grid,
            line,
            start,
            text,
            column: column.min(cells.len().checked_sub(1)?),
            cells,
            at,
        })
    }

    /// How far the table of the line `laid` is scrolled to the side.
    pub(super) fn grid_offset(&self, ix: usize, laid: &LaidLine) -> Pixels {
        if laid.cells.is_empty() || self.grids.offsets.is_empty() {
            return px(0.0);
        }
        let Some(grid) = self.grid_at(ix) else {
            return px(0.0);
        };
        self.offset_of(&grid).clamp(px(0.0), self.grid_past(&grid))
    }

    /// How far `grid` was scrolled to the side, which can be more than it is wide now.
    fn offset_of(&self, grid: &Grid) -> Pixels {
        let table = self.lines_bytes(&grid.lines);
        let mut offsets = self.grids.offsets.iter();
        let found = offsets.find(|(at, _)| table.contains(at));
        found.map_or(px(0.0), |(_, offset)| *offset)
    }

    fn set_offset(&mut self, grid: &Grid, to: Pixels) {
        let table = self.lines_bytes(&grid.lines);
        let offsets = &mut self.grids.offsets;
        offsets.retain(|(at, _)| !table.contains(at));
        // Behind the first pipe, so a line put over the table moves it.
        offsets.push((table.start + 1, to));
    }

    /// How much of the table is out of view at the side.
    fn grid_past(&self, grid: &Grid) -> Pixels {
        (grid.width() - self.laid_width).max(px(0.0))
    }

    /// Scrolls the table of line `ix` to the side until the cell of byte `at` of it shows.
    pub(super) fn show_cell(&mut self, ix: usize, laid: &LaidLine, at: usize) {
        let (Some(cell), Some(grid)) = (laid.cells.get(laid.column_of(at)), self.grid_at(ix))
        else {
            return;
        };
        let past = self.grid_past(&grid);
        if past <= px(0.0) {
            return;
        }
        let now = self.grid_offset(ix, laid);
        let least = cell.x + cell.w - self.laid_width;
        let to = now.max(least).min(cell.x).clamp(px(0.0), past);
        self.set_offset(&grid, to);
    }

    /// Scrolls the wide table at `at` by `by`. False when there is none there.
    pub(super) fn scroll_grid(&mut self, at: Point<Pixels>, by: Pixels) -> bool {
        let Some(grid) = self.grid_under(at).and_then(|(ix, _)| self.grid_at(ix)) else {
            return false;
        };
        let past = self.grid_past(&grid);
        if past <= px(0.0) {
            return false;
        }
        let now = self.offset_of(&grid);
        self.set_offset(&grid, (now - by).clamp(px(0.0), past));
        true
    }

    /// The row and the column at the window point `at`. The room of the two buttons counts
    /// as the table, with no column.
    pub(super) fn grid_under(&self, at: Point<Pixels>) -> Option<(usize, Option<usize>)> {
        let o = self.frame.bounds.origin;
        let (x, y) = (at.x - o.x, at.y - o.y);
        if self.frame.stale || x < px(0.0) || x >= self.laid_width + SIDE {
            return None;
        }
        let mut lines = self.frame.lines.iter();
        let l = lines.find(|l| y >= l.y && y < l.y + l.laid.height())?;
        if l.laid.cells.is_empty() {
            return None;
        }
        let in_row = y < l.y + l.laid.row_h && x < self.laid_width;
        let x = x + l.dx;
        let mut cells = l.laid.cells.iter();
        let column = cells.position(|cell| cell.x <= x && x < cell.x + cell.w);
        Some((l.ix, column.filter(|_| in_row)))
    }

    /// The box of a cell of the line `l`, in window coordinates.
    pub(super) fn cell_box(&self, l: &FrameLine, column: usize) -> Option<Bounds<Pixels>> {
        let cell = l.laid.cells.get(column)?;
        let o = self.frame.bounds.origin;
        Some(Bounds::new(
            point(o.x + cell.x - l.dx, o.y + l.y),
            size(cell.w, l.laid.row_h),
        ))
    }
}

/// The looks of the tables in view.
impl EditorView {
    pub(super) fn hover_grid(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let now = at.and_then(|at| self.grid_under(at));
        if now != self.grids.hover {
            self.grids.hover = now;
            cx.notify();
        }
    }

    /// Runs `paint`, which draws line `l`, in the text column when `l` is a row of a table.
    pub(super) fn in_grid(
        &self,
        l: &FrameLine,
        window: &mut Window,
        paint: impl FnOnce(&mut Window),
    ) {
        let bounds = self.column_bounds();
        let mask = (!l.laid.cells.is_empty()).then_some(ContentMask { bounds });
        window.with_content_mask(mask, paint);
    }

    fn column_bounds(&self) -> Bounds<Pixels> {
        let frame = self.frame.bounds;
        Bounds::new(frame.origin, size(self.laid_width, frame.size.height))
    }

    /// False for a caret in a cell that is scrolled out at the side.
    pub(super) fn is_in_column(&self, caret: &Bounds<Pixels>) -> bool {
        let column = self.column_bounds();
        let slack = self.style.caret_width;
        caret.left() >= column.left() && caret.left() <= column.right() + slack
    }

    /// The lines between the rows, the marks of the cells under the pointer and the caret,
    /// and the fade of a table that goes on at the side.
    pub(super) fn paint_grids(&self, focused: bool, window: &mut Window, cx: &App) {
        let skin = Self::skin(cx);
        let column = self.column_bounds();
        let rule = theme::fill(skin.line);
        for l in self.frame.lines.iter().filter(|l| !l.laid.cells.is_empty()) {
            let Some(grid) = self.grid_at(l.ix) else {
                continue;
            };
            let past = self.grid_past(&grid);
            let row = Bounds::new(
                point(column.left(), column.top() + l.y),
                size(grid.width().min(self.laid_width), l.laid.row_h),
            );
            let color = match l.ix == grid.lines.start {
                true => self.style.muted,
                false => rule,
            };
            let at = point(row.left(), row.bottom() - px(1.0));
            window.paint_quad(fill(Bounds::new(at, size(row.size.width, px(1.0))), color));
            if past > px(0.0) {
                let page = theme::fill(skin.page);
                let clear = page.opacity(0.0);
                let fade = |x, from, to| {
                    let at = Bounds::new(point(x, row.top()), size(FADE, row.size.height));
                    let stops = (linear_color_stop(from, 0.0), linear_color_stop(to, 1.0));
                    fill(at, linear_gradient(90.0, stops.0, stops.1))
                };
                if l.dx > px(0.0) {
                    window.paint_quad(fade(row.left(), page, clear));
                }
                if l.dx < past {
                    window.paint_quad(fade(row.right() - FADE, clear, page));
                }
            }
        }
        window.with_content_mask(Some(ContentMask { bounds: column }), |window| {
            let caret = self.single_caret().filter(|_| focused);
            let open = caret.and_then(|at| self.spot(at));
            let open = open.map(|spot| (spot.line, spot.column));
            let hover = self
                .grids
                .hover
                .and_then(|(ix, column)| Some((ix, column?)));
            for (cell, is_open) in [(hover.filter(|_| hover != open), false), (open, true)] {
                let line = cell.and_then(|(ix, _)| self.frame.lines.iter().find(|l| l.ix == ix));
                let Some(at) = line
                    .zip(cell)
                    .and_then(|(l, cell)| self.cell_box(l, cell.1))
                else {
                    continue;
                };
                let (back, width) = match is_open {
                    true => (transparent_black(), px(2.0)),
                    false => (self.style.text.opacity(0.04), px(0.0)),
                };
                window.paint_quad(quad(
                    at,
                    ROUND,
                    back,
                    width,
                    self.style.accent,
                    BorderStyle::Solid,
                ));
            }
        });
    }

    /// The buttons for a new row and a new column of the table under the pointer.
    pub(super) fn grid_overlay(&self, lines: &[FrameLine]) -> Option<Overlay> {
        let (ix, _) = self.grids.hover?;
        let grid = self.drawn_grid(ix)?;
        let mut rows = lines.iter();
        let first = rows.find(|l| grid.lines.contains(&l.ix))?;
        let last = rows.rfind(|l| grid.lines.contains(&l.ix) && l.laid.row_h > px(0.0));
        let last = last.unwrap_or(first);
        let bottom = last.y + last.laid.row_h;
        Some(Overlay::Grid {
            line: grid.lines.start,
            rows: grid.lines.len(),
            columns: grid.columns,
            top: first.y,
            bottom,
            has_end: last.laid.extra > px(0.0),
        })
    }
}

/// The table that starts at line `first` with `lines`: a head, a separator and the rows.
fn read_grid(lines: &[String], first: usize) -> Grid {
    let sides = source::sides(&lines[1]);
    let mut longest: Vec<[Longest; 2]> = Vec::new();
    for (i, line) in lines.iter().enumerate().filter(|(i, _)| *i != 1) {
        for (column, cell) in cells(line).into_iter().enumerate() {
            if longest.len() <= column {
                longest.push(Default::default());
            }
            let (all, word) = source::rough_len(&line[cell.text.clone()]);
            longest[column][0].add(all, first + i, &cell.text);
            longest[column][1].add(word, first + i, &cell.text);
        }
    }
    Grid {
        lines: first..first + lines.len(),
        columns: sides.len(),
        sides: sides.into(),
        longest,
        widths: OnceCell::new(),
    }
}
