//! The text of a Markdown table: its cells, and the edits that change its rows and columns.
//! An edit touches only the bytes that it must, so no other cell gets new spaces.

use std::ops::Range;

/// The side of a column that its words keep to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Center,
    Right,
}

/// One cell, in bytes of its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// All between the two pipes.
    pub zone: Range<usize>,
    /// The words. An empty range where the caret goes when there are none.
    pub text: Range<usize>,
}

/// The bytes of the pipes of `line` that no backslash escapes.
fn pipes(line: &str) -> Vec<usize> {
    let is_pipe = |&(i, b): &(usize, u8)| b == b'|' && !is_escaped(line, i);
    let bytes = line.bytes().enumerate();
    bytes.filter(is_pipe).map(|(i, _)| i).collect()
}

/// True when an odd number of backslashes stands before byte `at`.
pub fn is_escaped(line: &str, at: usize) -> bool {
    let before = line.as_bytes()[..at].iter().rev();
    before.take_while(|&&b| b == b'\\').count() % 2 == 1
}

/// True when `line` ends with the pipe of a cell.
fn ends_cell(line: &str) -> bool {
    line.ends_with('|') && !is_escaped(line, line.len() - 1)
}

/// The cells of a table row. The last one needs no pipe after it.
pub fn cells(line: &str) -> Vec<Cell> {
    let pipes = pipes(line);
    let mut out = Vec::with_capacity(pipes.len());
    for (i, pipe) in pipes.iter().enumerate() {
        let start = pipe + 1;
        let end = match pipes.get(i + 1) {
            Some(next) => *next,
            None if line[start..].trim().is_empty() => break,
            None => line.len(),
        };
        let inner = &line[start..end];
        let words = inner.trim();
        let text = if words.is_empty() {
            let at = start + usize::from(inner.starts_with([' ', '\t']));
            at..at
        } else {
            let at = start + inner.len() - inner.trim_start().len();
            at..at + words.len()
        };
        out.push(Cell {
            zone: start..end,
            text,
        });
    }
    out
}

/// The sides of the columns that a separator row such as `| --- | :-: |` sets.
pub fn sides(separator: &str) -> Vec<Side> {
    let cells = cells(separator).into_iter();
    let side = |cell: Cell| {
        let mark = &separator[cell.text];
        match (mark.starts_with(':'), mark.ends_with(':')) {
            (true, true) => Side::Center,
            (false, true) => Side::Right,
            _ => Side::Left,
        }
    };
    cells.map(side).collect()
}

/// A change of a table. Rows count its lines: 0 is the head, 1 the separator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// An empty row in front of this one, 2 at least.
    AddRow(usize),
    DeleteRow(usize),
    /// Swaps this row with the one under it.
    SwapRows(usize),
    /// An empty column in front of this one.
    AddColumn(usize),
    DeleteColumn(usize),
    /// Swaps this column with the one right of it.
    SwapColumns(usize),
    Align(usize, Side),
    /// Gives a short row its cells up to this row and column.
    Fill(usize, usize),
}

pub type Edits = Vec<(Range<usize>, String)>;

struct Line<'a> {
    at: usize,
    text: &'a str,
    cells: Vec<Cell>,
}

impl Line<'_> {
    /// True when no pipe is after the last cell.
    fn is_open(&self) -> bool {
        let last = self.cells.last();
        last.is_some_and(|cell| cell.zone.end == self.text.len())
    }

    /// The text that gives the line `more` cells of `cell` at its end, and where it goes.
    fn grow(&self, more: usize, cell: &str) -> (Range<usize>, String) {
        let text = self.text.trim_end();
        let close = if self.is_open() { " |" } else { "" };
        let at = self.at + text.len();
        (
            at..at,
            format!("{close}{}", format!("{cell}|").repeat(more)),
        )
    }

    /// The words between the pipes of cell `column`, where the note has them.
    fn zone(&self, column: usize) -> Option<Range<usize>> {
        let zone = &self.cells.get(column)?.zone;
        Some(self.at + zone.start..self.at + zone.end)
    }
}

const EMPTY: &str = "  ";
const RULE: &str = " --- ";

/// The edits of `table`, the lines of one table, that make `change`. `None` when it cannot
/// be made.
pub fn edits(table: &str, change: Change) -> Option<Edits> {
    let mut at = 0;
    let mut lines = Vec::new();
    for raw in table.split('\n') {
        let text = raw.strip_suffix('\r').unwrap_or(raw);
        let cells = cells(text);
        lines.push(Line { at, text, cells });
        at += raw.len() + 1;
    }
    let br = match table.find("\r\n") {
        Some(_) => "\r\n",
        None => "\n",
    };
    let columns = lines.first()?.cells.len();
    let end = |row: usize| lines[row].at + lines[row].text.len();
    let blank = |row: usize| if row == 1 { RULE } else { EMPTY };
    let mut out = Edits::new();
    match change {
        Change::AddRow(row) => {
            if !(2..=lines.len()).contains(&row) {
                return None;
            }
            let head = lines[0].text;
            let indent = &head[..head.len() - head.trim_start().len()];
            let cells = format!("{EMPTY}|").repeat(columns);
            out.push((end(row - 1)..end(row - 1), format!("{br}{indent}|{cells}")));
        }
        Change::DeleteRow(row) => {
            if !(2..lines.len()).contains(&row) {
                return None;
            }
            out.push((end(row - 1)..end(row), String::new()));
        }
        Change::SwapRows(row) => {
            if row < 2 || row + 1 >= lines.len() {
                return None;
            }
            let (a, b) = (&lines[row], &lines[row + 1]);
            out.push((a.at..end(row), b.text.to_string()));
            out.push((b.at..end(row + 1), a.text.to_string()));
        }
        Change::AddColumn(column) => {
            for (row, line) in lines.iter().enumerate() {
                let have = line.cells.len();
                if let Some(zone) = line.zone(column) {
                    out.push((zone.start..zone.start, format!("{}|", blank(row))));
                } else if row < 2 || have == column {
                    out.push(line.grow(column + 1 - have, blank(row)));
                }
            }
        }
        Change::DeleteColumn(column) => {
            if columns < 2 && lines.iter().all(|line| line.cells.len() < 2) {
                return None;
            }
            for (row, line) in lines.iter().enumerate() {
                let Some(zone) = line.zone(column) else {
                    continue;
                };
                if line.cells.len() == 1 {
                    // A row with no cell would end the table.
                    if row != 1 {
                        out.push((zone, EMPTY.to_string()));
                    }
                } else if zone.end < line.at + line.text.len() {
                    out.push((zone.start..zone.end + 1, String::new()));
                    if line.cells.len() == 2 && line.is_open() {
                        let end = line.at + line.text.len();
                        out.push((end..end, "|".to_string()));
                    }
                } else {
                    // The pipe in front stays, because a row has two at least.
                    out.push((zone, String::new()));
                }
            }
        }
        Change::SwapColumns(column) => {
            if column + 1 >= columns {
                return None;
            }
            for line in &lines {
                let words = |zone: &Range<usize>| table[zone.clone()].to_string();
                match (line.zone(column), line.zone(column + 1)) {
                    (Some(a), Some(b)) => {
                        let (left, right) = (words(&a), words(&b));
                        out.push((a, right));
                        out.push((b, left));
                    }
                    (Some(a), None) => {
                        let text = words(&a);
                        out.push((a, EMPTY.to_string()));
                        out.push(line.grow(1, &text));
                    }
                    _ => {}
                }
            }
        }
        Change::Align(column, side) => {
            let line = lines.get(1)?;
            let text = &line.cells.get(column)?.text;
            let old = &line.text[text.clone()];
            let dashes = "-".repeat(old.matches('-').count().max(3));
            let new = match side {
                Side::Left => dashes,
                Side::Center => format!(":{}:", &dashes[..dashes.len().max(4) - 1]),
                Side::Right => format!("{dashes}:"),
            };
            out.push((line.at + text.start..line.at + text.end, new));
        }
        Change::Fill(row, column) => {
            let line = lines.get(row)?;
            let more = (column + 1).saturating_sub(line.cells.len());
            if more > 0 {
                out.push(line.grow(more, blank(row)));
            }
        }
    }
    out.retain(|(range, new)| table[range.clone()] != **new);
    Some(out)
}

/// `table` after `edits`.
pub fn applied(table: &str, edits: &Edits) -> String {
    let mut out = table.to_string();
    let mut edits: Vec<_> = edits.iter().collect();
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, new) in edits {
        out.replace_range(range.clone(), new);
    }
    out
}

/// `text` as words of one cell: on one line, with each pipe escaped. `before` is the line
/// up to where it goes.
pub fn as_words(text: &str, before: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let lines = text.split('\n').map(|line| line.trim_end_matches('\r'));
    for (i, line) in lines.enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(line);
    }
    let start = before.len();
    let mut all = format!("{before}{out}");
    let mut at = start;
    while let Some(i) = all[at..].find('|') {
        let pipe = at + i;
        at = pipe + 1;
        if !is_escaped(&all, pipe) {
            all.insert(pipe, '\\');
            at += 1;
        }
    }
    all.split_off(start)
}

/// What goes in behind `words`, put over the bytes `cut` of `line`, so that the row keeps its
/// cells: the next pipe stays the end of the cell or a pipe in its words, and a last cell with
/// no pipe after it gets one when it has no words left.
pub fn guard(line: &str, cut: &Range<usize>, words: &str) -> &'static str {
    let rest = &line[cut.end..];
    let slashes = rest.len() - rest.trim_start_matches('\\').len();
    let before = format!("{}{words}", &line[..cut.start]);
    if rest.trim().is_empty() {
        // A line needs two pipes to be a row, also when the second one is in the words.
        let is_short = ends_cell(before.trim_end()) || before.matches('|').count() < 2;
        let is_open = !ends_cell(line.trim_end()) && is_short;
        return if is_open { " |" } else { "" };
    }
    if !rest[slashes..].starts_with('|') {
        return "";
    }
    let is_word = is_escaped(line, cut.end + slashes);
    let ends_open = is_escaped(&before, before.len());
    let stays = slashes % 2 == 1;
    if is_word == (ends_open != stays) {
        ""
    } else if is_word == stays {
        " "
    } else {
        "\\"
    }
}

/// About how many characters `cell` shows once its marks hide, and the longest word.
pub fn rough_len(cell: &str) -> (usize, usize) {
    let (mut all, mut word, mut longest) = (0, 0, 0);
    let mut rest = cell;
    while let Some(c) = rest.chars().next() {
        if let Some(url) = rest.strip_prefix("](") {
            rest = url.find(')').map_or("", |end| &url[end + 1..]);
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if matches!(c, '*' | '`' | '[' | ']' | '\\') {
            continue;
        }
        all += 1;
        word = if c.is_whitespace() { 0 } else { word + 1 };
        longest = longest.max(word);
    }
    (all, longest)
}

/// The width of each column in a table that has `room`: `natural` is what the words need on
/// one line and `least` what the longest word needs. The table fills the room, and is wider
/// only when the longest words do not fit. When some words must wrap, it is those of the
/// widest columns.
pub fn widths(natural: &[f32], least: &[f32], room: f32) -> Vec<f32> {
    let sum = |of: &[f32]| of.iter().sum::<f32>();
    let (all, min) = (sum(natural), sum(least));
    if all <= 0.0 || min >= room {
        return least.to_vec();
    }
    if all <= room {
        return natural.iter().map(|w| w * room / all).collect();
    }
    let at = |level: f32| {
        let pairs = natural.iter().zip(least);
        pairs.map(move |(all, min)| level.clamp(*min, all.max(*min)))
    };
    let (mut low, mut high) = (0.0, room);
    for _ in 0..24 {
        let level = (low + high) / 2.0;
        match at(level).sum::<f32>() > room {
            true => high = level,
            false => low = level,
        }
    }
    at(low).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRIP: &str = "| Item | Who |\n|:--|---:|\n| Rope | [[Mara]] |\n| Tea |";

    fn after(table: &str, change: Change) -> String {
        applied(table, &edits(table, change).expect("a change"))
    }

    fn words(line: &str) -> Vec<&str> {
        let cells = cells(line).into_iter();
        cells.map(|cell| &line[cell.text]).collect()
    }

    #[test]
    fn a_line_splits_at_the_pipes_that_are_not_escaped() {
        assert_eq!(words("| a | b c |"), ["a", "b c"]);
        assert_eq!(words("|a|b"), ["a", "b"]);
        assert_eq!(
            words(r"| [[A\|b]] | c \\| d |"),
            [r"[[A\|b]]", r"c \\", "d"]
        );
        assert_eq!(words("|  || x |"), ["", "", "x"]);
        assert_eq!(
            cells("|  ||")[0].text,
            2..2,
            "the caret has a space beside it"
        );
        assert_eq!(cells("|  ||")[1].text, 4..4);
        assert_eq!(
            words("| \u{e9}t\u{e9} | \u{1f600} |"),
            ["\u{e9}t\u{e9}", "\u{1f600}"]
        );
    }

    #[test]
    fn a_separator_gives_the_sides() {
        let want = [Side::Left, Side::Left, Side::Center, Side::Right];
        assert_eq!(sides("| --- | :-- | :-: | --: |"), want);
    }

    #[test]
    fn a_row_goes_in_and_out() {
        assert_eq!(
            after(TRIP, Change::AddRow(2)),
            "| Item | Who |\n|:--|---:|\n|  |  |\n| Rope | [[Mara]] |\n| Tea |"
        );
        assert_eq!(after(TRIP, Change::AddRow(4)), format!("{TRIP}\n|  |  |"));
        assert_eq!(
            after(TRIP, Change::DeleteRow(3)),
            "| Item | Who |\n|:--|---:|\n| Rope | [[Mara]] |"
        );
        assert_eq!(
            after(TRIP, Change::SwapRows(2)),
            "| Item | Who |\n|:--|---:|\n| Tea |\n| Rope | [[Mara]] |"
        );
        for change in [
            Change::AddRow(1),
            Change::DeleteRow(0),
            Change::DeleteRow(1),
            Change::DeleteRow(4),
            Change::SwapRows(3),
            Change::SwapRows(0),
        ] {
            assert_eq!(edits(TRIP, change), None, "{change:?}");
        }
        let windows = "| a |\r\n| - |";
        assert_eq!(after(windows, Change::AddRow(2)), "| a |\r\n| - |\r\n|  |");
    }

    #[test]
    fn a_column_goes_in_and_out() {
        assert_eq!(
            after(TRIP, Change::AddColumn(1)),
            "| Item |  | Who |\n|:--| --- |---:|\n| Rope |  | [[Mara]] |\n| Tea |  |"
        );
        assert_eq!(
            after(TRIP, Change::AddColumn(2)),
            "| Item | Who |  |\n|:--|---:| --- |\n| Rope | [[Mara]] |  |\n| Tea |"
        );
        assert_eq!(
            after(TRIP, Change::DeleteColumn(0)),
            "| Who |\n|---:|\n| [[Mara]] |\n|  |"
        );
        assert_eq!(
            after("|a|b\n|-|-\n|1|2", Change::DeleteColumn(1)),
            "|a|\n|-|\n|1|"
        );
        assert_eq!(after("|a|b\n|-|-", Change::DeleteColumn(0)), "|b|\n|-|");
        assert_eq!(
            after("|a|b\n|-|-", Change::AddColumn(2)),
            "|a|b |  |\n|-|- | --- |"
        );
        assert_eq!(edits("| a |\n| - |", Change::DeleteColumn(0)), None);
    }

    #[test]
    fn a_column_moves_with_its_side() {
        assert_eq!(
            after(TRIP, Change::SwapColumns(0)),
            "| Who | Item |\n|---:|:--|\n| [[Mara]] | Rope |\n|  | Tea |"
        );
        assert_eq!(edits(TRIP, Change::SwapColumns(1)), None);
    }

    #[test]
    fn a_side_changes_only_the_separator() {
        let rule = |change| after("| a |\n| --- |", change)[6..].to_string();
        assert_eq!(rule(Change::Align(0, Side::Center)), "| :---: |");
        assert_eq!(rule(Change::Align(0, Side::Right)), "| ---: |");
        assert_eq!(
            edits("| a |\n| --- |", Change::Align(0, Side::Left)),
            Some(vec![])
        );
        assert_eq!(
            after("|a|\n|:-:|", Change::Align(0, Side::Left)),
            "|a|\n|---|"
        );
    }

    #[test]
    fn a_short_row_gets_its_cells() {
        assert!(after(TRIP, Change::Fill(3, 1)).ends_with("\n| Tea |  |"));
        assert_eq!(edits(TRIP, Change::Fill(2, 1)), Some(vec![]));
    }

    #[test]
    fn each_change_keeps_a_table() {
        for table in [TRIP, "|a|b\n|-|-\n|1|2", "| a | b |\r\n| - | - |\r\n|  ||"] {
            for at in 0..4 {
                for change in [
                    Change::AddRow(at),
                    Change::DeleteRow(at),
                    Change::SwapRows(at),
                    Change::AddColumn(at),
                    Change::DeleteColumn(at),
                    Change::SwapColumns(at),
                    Change::Fill(at, at),
                ] {
                    let Some(edits) = edits(table, change) else {
                        continue;
                    };
                    let new = applied(table, &edits);
                    let lines: Vec<&str> = new.lines().collect();
                    let is_row = crate::editor::blocks::is_table_row;
                    assert!(lines.iter().all(|l| is_row(l)), "{change:?}: {new:?}");
                    let count = |line: &str| cells(line).len();
                    assert_eq!(count(lines[0]), count(lines[1]), "{change:?}: {new:?}");
                }
            }
        }
    }

    #[test]
    fn typed_text_stays_in_its_cell() {
        assert_eq!(as_words("a|b", ""), r"a\|b");
        assert_eq!(as_words(r"a\|b", ""), r"a\|b");
        assert_eq!(
            as_words("|", r"| x\"),
            "|",
            "the backslash is there already"
        );
        assert_eq!(as_words("one\r\ntwo\nthree", ""), "one two three");
    }

    #[test]
    fn widths_fill_the_room_and_wrap_before_the_table_gets_wide() {
        assert_eq!(
            widths(&[100.0, 300.0], &[50.0, 60.0], 800.0),
            [200.0, 600.0]
        );
        let tight = widths(&[100.0, 900.0], &[60.0, 100.0], 500.0);
        assert_eq!(tight[0], 100.0, "a short column does not wrap");
        assert!((tight[1] - 400.0).abs() < 0.1);
        assert_eq!(
            widths(&[400.0, 400.0], &[300.0, 300.0], 500.0),
            [300.0, 300.0]
        );
    }

    #[test]
    fn the_length_of_a_cell_leaves_its_marks_out() {
        assert_eq!(rough_len("**bold** and `code`"), (13, 4));
        assert_eq!(rough_len("[docs](https://example.com/long) x"), (6, 4));
    }
}
