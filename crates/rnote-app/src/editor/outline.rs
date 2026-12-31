//! The items of a list with the lines under them, and what moves an item as a whole.
//!
//! A line that starts between the mark and the text of an item counts as under it, although
//! Markdown asks for more. A change says which item holds each line. The indents and numbers follow from that, so a line
//! never ends up too far to the left for Markdown to see it under its item.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::{Range, RangeInclusive};

use rnote_editor::Buffer;

use super::blocks::heading_level;
use super::layout::{block_lead, code_and_math, is_break};
use super::markdown_edit::{LinePrefix, PrefixKind, is_list_line, parse_line_prefix};

/// How far a tab goes at most.
const TAB_STOP: usize = 4;
/// How much further to the right than its item a line under it starts at least.
const LEAST_STEP: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `width` goes from the mark to the text, and `number` is set in a numbered list.
    Item {
        width: usize,
        number: Option<u64>,
    },
    Text,
    Blank,
}

#[derive(Debug, Clone)]
struct Line {
    text: String,
    /// The bytes of white space in front, or in code the ones in front of its block.
    indent: usize,
    /// The column where the text starts, or the one of the block of code that it is in.
    column: usize,
    kind: Kind,
    /// The item that holds this line.
    parent: Option<usize>,
}

impl Line {
    fn number(&self) -> Option<u64> {
        match self.kind {
            Kind::Item { number, .. } => number,
            _ => None,
        }
    }

    fn is_item(&self) -> bool {
        matches!(self.kind, Kind::Item { .. })
    }

    fn indent(&self) -> &str {
        &self.text[..self.indent]
    }

    /// The number at the start of the text, as it is written.
    fn digits(&self) -> &str {
        let text = &self.text[self.indent..];
        match self.number() {
            Some(_) => &text[..text.bytes().take_while(u8::is_ascii_digit).count()],
            None => "",
        }
    }

    /// `number` in the way this item writes its own one.
    fn written(&self, number: Option<u64>) -> Cow<'_, str> {
        let old = self.digits();
        match number.filter(|_| number != self.number()) {
            Some(n) if old.starts_with('0') => format!("{n:0width$}", width = old.len()).into(),
            Some(n) => n.to_string().into(),
            None => old.into(),
        }
    }

    /// The mark for a new item beside this one, whose prefix is `prefix`.
    fn mark(&self, prefix: &LinePrefix) -> String {
        let mark = prefix.again(self.number());
        match self.number() {
            Some(n) => mark.replacen(&n.to_string(), self.digits(), 1),
            None => mark,
        }
    }

    /// Writes this item as a number or a dot, as `beside` is.
    fn take_mark(&mut self, beside: &Line) {
        if self.number().is_some() == beside.number().is_some() {
            return;
        }
        let Some(own) = self.text[self.indent..].split_whitespace().next() else {
            return;
        };
        let Some(mark) = beside.text[beside.indent..].split_whitespace().next() else {
            return;
        };
        self.text = format!(
            "{}{mark}{}",
            self.indent(),
            &self.text[self.indent + own.len()..]
        );
        self.kind = kind_of(&self.text);
    }

    /// The first column that is under this item when its number is `number`.
    fn content(&self, column: usize, number: Option<u64>) -> usize {
        match self.kind {
            Kind::Item { width, .. } => {
                column + width + self.written(number).len() - self.digits().len()
            }
            _ => column,
        }
    }
}

/// A list with all lines under its items. An item holds the lines after it that start further
/// to the right.
pub struct Outline {
    lines: Vec<Line>,
    /// The line after the last one under each item. Empty lines at the end are not under it.
    ends: Vec<usize>,
}

/// The levels that an item can have at a place, and the line above the place.
pub type Levels = (RangeInclusive<usize>, Option<usize>);

/// The lines of a list after a change.
#[derive(Debug, PartialEq, Eq)]
pub struct Changed {
    pub lines: Vec<String>,
    /// The old place of each line. A new line has the number of the old lines.
    pub from: Vec<usize>,
}

/// A change before its indents and numbers are set.
struct Plan {
    /// The old lines, with a new one at the end.
    lines: Vec<Line>,
    order: Vec<usize>,
    /// The items that get the place of the one before them under their new parent.
    placed: HashSet<usize>,
    /// The lines that stay in their column under a new parent, when Markdown lets them.
    kept: HashSet<usize>,
    /// The items whose lines all have to be far enough to the right.
    fitted: HashSet<usize>,
    /// How many of the lines the list had before.
    old: usize,
}

fn width_of(indent: &str) -> usize {
    indent.bytes().fold(0, |column, b| match b {
        b'\t' => column + TAB_STOP - column % TAB_STOP,
        _ => column + 1,
    })
}

fn indent_len(text: &str) -> usize {
    text.len() - text.trim_start_matches([' ', '\t']).len()
}

fn kind_of(text: &str) -> Kind {
    if text.trim().is_empty() {
        return Kind::Blank;
    }
    if is_break(text) {
        return Kind::Text;
    }
    let text = &text[indent_len(text)..];
    let (mark, number) = match parse_line_prefix(text).map(|p| (p.len, p.kind)) {
        // Of the prefix only the dot and the space are no digits.
        Some((len, PrefixKind::Ordered { .. })) => (len - 1, text[..len - 2].parse().ok()),
        Some((_, PrefixKind::Task { .. } | PrefixKind::Bullet { .. })) => (1, None),
        _ => return Kind::Text,
    };
    let rest = &text[mark..];
    let spaces = rest.len() - rest.trim_start_matches(' ').len();
    // With more spaces the text is code, one space after the mark.
    let is_near = spaces <= TAB_STOP && !rest.trim().is_empty();
    Kind::Item {
        width: mark + if is_near { spaces } else { 1 },
        number,
    }
}

/// The text of a line that is an item, and where it is.
pub struct ItemText<'a> {
    pub text: &'a str,
    /// The least column of a line under the item.
    pub least: usize,
    /// The white space that puts a line at the column of `text`.
    pub lead: String,
}

pub fn item_text(line: &str) -> Option<ItemText<'_>> {
    let Kind::Item { width, .. } = kind_of(line) else {
        return None;
    };
    let indent = indent_len(line);
    Some(ItemText {
        text: line.get(indent + width..)?,
        least: Outline::column(line) + LEAST_STEP,
        lead: format!("{}{}", &line[..indent], " ".repeat(width)),
    })
}

/// The column of the text of a line that is an item.
pub fn content_column(line: &str) -> Option<usize> {
    match kind_of(line) {
        Kind::Item { width, .. } => Some(Outline::column(line) + width),
        _ => None,
    }
}

/// True for a line that goes on with the paragraph above it, wherever it starts.
fn is_wrapped(text: &str) -> bool {
    let text = text.trim();
    heading_level(text).is_none() && !text.starts_with(['>', '|']) && !is_break(text)
}

/// `line` without its first `columns` columns of white space.
fn without_columns(line: &str, columns: usize) -> String {
    let (indent, text) = line.split_at(indent_len(line));
    if text.trim().is_empty() {
        return String::new();
    }
    let mut column = 0;
    for at in 0..indent.len() {
        if column >= columns {
            return format!("{}{}{text}", " ".repeat(column - columns), &indent[at..]);
        }
        column = width_of(&indent[..=at]);
    }
    format!("{}{text}", " ".repeat(column.saturating_sub(columns)))
}

impl Outline {
    /// The list that `text` is.
    pub fn of_text(text: &str) -> Self {
        let blocks = code_and_math(&Buffer::new(text));
        let lines: Vec<&str> = text.split('\n').collect();
        Outline::new(lines.iter().enumerate().map(|(i, line)| {
            let block = blocks.iter().find(|block| block.contains(&i));
            let indent = block.map(|b| block_lead(b.start, |ix| lines[ix].to_string()));
            (line.to_string(), indent)
        }))
    }

    /// `lines` with the white space in front of the block for each line in code or math, where nothing
    /// is an item.
    pub fn new(lines: impl IntoIterator<Item = (String, Option<String>)>) -> Self {
        let mut all: Vec<Line> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        // The item whose paragraph the line before is in.
        let mut paragraph = None;
        for (text, block) in lines {
            let mut kind = kind_of(&text);
            let mut indent = indent_len(&text);
            let mut column = width_of(&text[..indent]);
            let is_prose = block.is_none();
            if let Some(block) = block {
                let is_in = text.starts_with(&block);
                if kind != Kind::Blank || is_in {
                    kind = Kind::Text;
                }
                if is_in {
                    indent = block.len();
                }
                column = width_of(&block);
            }
            let mut parent = None;
            let above = paragraph.take().filter(|_| is_prose);
            if let Some(item) = above.filter(|_| kind == Kind::Text && is_wrapped(&text)) {
                parent = Some(item);
                paragraph = above;
            } else if kind != Kind::Blank {
                while open
                    .last()
                    .is_some_and(|&i| all[i].column + LEAST_STEP > column)
                {
                    open.pop();
                }
                parent = open.last().copied();
            }
            let line = Line {
                text,
                indent,
                column,
                kind,
                parent,
            };
            if line.is_item() {
                open.push(all.len());
                let mark = parse_line_prefix(&line.text).map_or(0, |mark| mark.len);
                paragraph = (line.text.trim_end().len() > mark).then_some(all.len());
            } else if line.kind == Kind::Text && is_prose && is_wrapped(&line.text) {
                paragraph = line.parent;
            }
            all.push(line);
        }
        let mut ends: Vec<usize> = (1..=all.len()).collect();
        for i in (0..all.len()).rev() {
            if let Some(parent) = all[i].parent {
                ends[parent] = ends[parent].max(ends[i]);
            }
        }
        Outline { lines: all, ends }
    }

    /// The lines around `middle` that are in one list, with the first of them. `line` gives the
    /// text of a line of the note, and `block` the white space in front of its block of code or math.
    pub fn around(
        middle: usize,
        note: Range<usize>,
        line: impl Fn(usize) -> String,
        block: impl Fn(usize) -> Option<String>,
    ) -> Option<(usize, Self)> {
        let read = |ix: usize| {
            let (text, code) = (line(ix), block(ix));
            let is_in = match &code {
                Some(indent) => !indent.is_empty(),
                None => text.trim().is_empty() || Self::column(&text) > 0 || is_list_line(&text),
            };
            is_in.then_some((text, code))
        };
        let own = read(middle)?;
        let mut lines: Vec<_> = (note.start..middle).rev().map_while(read).collect();
        let first = middle - lines.len();
        lines.reverse();
        lines.push(own);
        lines.extend((middle + 1..note.end).map_while(read));
        Some((first, Outline::new(lines)))
    }

    /// The column where `text` starts.
    pub fn column(text: &str) -> usize {
        width_of(&text[..indent_len(text)])
    }

    pub fn is_item(&self, i: usize) -> bool {
        self.lines[i].is_item()
    }

    /// The item that holds line `i`.
    pub fn parent(&self, i: usize) -> Option<usize> {
        self.lines[i].parent
    }

    /// How many items hold line `i`.
    pub fn level(&self, i: usize) -> usize {
        std::iter::successors(self.parent(i), |&i| self.parent(i)).count()
    }

    /// The line after the last one under item `i`.
    pub fn end(&self, i: usize) -> usize {
        self.ends[i]
    }

    /// Whether an item is under item `i`.
    pub fn has_items(&self, i: usize) -> bool {
        self.lines[i + 1..self.ends[i]].iter().any(Line::is_item)
    }

    /// How many items are under item `i`.
    pub fn count_under(&self, i: usize) -> usize {
        let under = &self.lines[i + 1..self.ends[i]];
        under.iter().filter(|line| line.is_item()).count()
    }

    /// The bytes in front of line `i` that say which item holds it.
    pub fn lead(&self, i: usize) -> usize {
        self.lines[i].indent
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// The item before `i` under the same parent, with no text of the parent between them.
    fn before(&self, i: usize) -> Option<usize> {
        let line = &self.lines[i];
        let first = line.parent.map_or(0, |parent| parent + 1);
        let is_beside = |other: &Line| other.kind != Kind::Blank && other.parent == line.parent;
        let before = (first..i).rev().find(|&j| is_beside(&self.lines[j]))?;
        self.lines[before].is_item().then_some(before)
    }

    /// The items of `picked` that no other picked one holds.
    fn roots(&self, picked: &[usize]) -> Vec<usize> {
        let mut end = 0;
        let mut roots = Vec::new();
        for &i in picked {
            if i >= end && self.lines[i].is_item() {
                end = self.ends[i];
                roots.push(i);
            }
        }
        roots
    }

    fn plan(&self) -> Plan {
        Plan {
            lines: self.lines.clone(),
            order: (0..self.lines.len()).collect(),
            placed: HashSet::new(),
            kept: HashSet::new(),
            fitted: HashSet::new(),
            old: self.lines.len(),
        }
    }

    /// Puts each picked item, with all under it, under the item before it.
    pub fn indented(&self, picked: &[usize]) -> Option<Changed> {
        let mut plan = self.plan();
        // The last root, and the item that it goes under.
        let mut last: Option<(usize, Option<usize>)> = None;
        for i in self.roots(picked) {
            let before = self.before(i);
            let to = match last {
                // It goes where the one before it goes.
                Some((root, to)) if before == Some(root) => to,
                _ => before,
            };
            last = Some((i, to));
            if let Some(to) = to {
                plan.lines[i].parent = Some(to);
                plan.placed.insert(i);
                plan.fitted.insert(to);
            }
        }
        self.finish(plan)
    }

    /// Puts each picked item, with all under it, one level up. It takes the lines after it that
    /// were under the same item.
    pub fn outdented(&self, picked: &[usize]) -> Option<Changed> {
        let mut plan = self.plan();
        let roots = self.roots(picked);
        for &i in &roots {
            self.lift(i, &roots, &mut plan);
        }
        self.finish(plan)
    }

    /// Puts the item `i` one level up. The lines after it go under it, as far as the next one
    /// of `roots`, which goes up by itself.
    fn lift(&self, i: usize, roots: &[usize], plan: &mut Plan) {
        let Some(parent) = self.lines[i].parent else {
            if self.lines[i].indent > 0 {
                plan.placed.insert(i);
            }
            return;
        };
        plan.placed.insert(i);
        // An item before it that goes up can have taken the parent.
        plan.lines[i].parent = plan.lines[parent].parent;
        let mut j = self.ends[i];
        while j < self.ends[parent] && roots.binary_search(&j).is_err() {
            if self.lines[j].kind != Kind::Blank {
                plan.lines[j].parent = Some(i);
                plan.kept.insert(j);
            }
            j = self.ends[j];
        }
    }

    /// Puts the item `i` that has no text one level up, with the mark of the item that held
    /// it. Gives nothing for an item that no other one holds.
    pub fn left(&self, i: usize) -> Option<Changed> {
        let held = &self.lines[self.lines[i].parent?];
        let prefix = parse_line_prefix(&held.text)?;
        let mut plan = self.plan();
        self.lift(i, &[i], &mut plan);
        let line = &mut plan.lines[i];
        let mark = held.mark(&prefix);
        line.text = format!("{}{}", line.indent(), mark.trim_start());
        line.kind = kind_of(&line.text);
        self.finish(plan)
    }

    /// Breaks item `i` at the byte `at` of its text. At its end, an item that holds others gets
    /// a new first one, else the new item takes all that is under the old one.
    pub fn broken(&self, i: usize, at: usize) -> Option<Changed> {
        let line = &self.lines[i];
        let next = (i + 1..self.ends[i]).find(|&j| self.lines[j].kind != Kind::Blank);
        let child = next.filter(|&j| self.lines[j].is_item() && line.text[at..].trim().is_empty());
        let like = child.map_or(line, |j| &self.lines[j]);
        let prefix = parse_line_prefix(&like.text)?;
        let new = self.lines.len();
        let mut plan = self.plan();
        let mark = like.mark(&prefix);
        let mut text = mark.clone();
        text.push_str(&line.text[at..]);
        // A mark with no text yet is as wide as one with text.
        let kind = kind_of(&format!("{mark}x"));
        plan.lines.push(Line {
            text,
            kind,
            ..like.clone()
        });
        plan.lines[i].text.truncate(at);
        plan.order.insert(i + 1, new);
        if child.is_none() {
            for line in &mut plan.lines[i + 1..self.ends[i]] {
                if line.parent == Some(i) {
                    line.parent = Some(new);
                }
            }
        }
        self.finish(plan)
    }

    /// Puts the text of item `i` from the byte `at` on in a new item, the first one under it.
    pub fn opened(&self, i: usize, at: usize) -> Option<Changed> {
        let line = &self.lines[i];
        let next = (i + 1..self.ends[i]).find(|&j| self.lines[j].is_item());
        let like = next.map_or(line, |j| &self.lines[j]);
        let mark = like.mark(&parse_line_prefix(&like.text)?);
        let new = self.lines.len();
        let mut plan = self.plan();
        plan.lines.push(Line {
            text: format!("{mark}{}", &line.text[at..]),
            kind: kind_of(&format!("{mark}x")),
            parent: Some(i),
            ..like.clone()
        });
        plan.lines[i].text.truncate(at);
        plan.order.insert(i + 1, new);
        if next.is_none() {
            plan.placed.insert(new);
            plan.fitted.insert(i);
        }
        self.finish(plan)
    }

    /// Puts a new item with no text after item `i` and all under it.
    pub fn followed(&self, i: usize) -> Option<Changed> {
        let line = &self.lines[i];
        let mark = line.mark(&parse_line_prefix(&line.text)?);
        let mut plan = self.plan();
        plan.order.insert(self.ends[i], self.lines.len());
        plan.lines.push(Line {
            text: mark,
            ..line.clone()
        });
        self.finish(plan)
    }

    /// Swaps the items that hold the picked lines, with all under them, with the item before
    /// or after them in the same list.
    pub fn moved(&self, picked: &[usize], down: bool) -> Option<Changed> {
        let owner = |&i: &usize| match self.lines[i].kind {
            Kind::Item { .. } => Some(i),
            Kind::Text => self.lines[i].parent,
            Kind::Blank => None,
        };
        let mut owners: Vec<usize> = picked.iter().filter_map(owner).collect();
        owners.sort_unstable();
        let column = owners.iter().map(|&i| self.lines[i].column).min()?;
        let mut first = *owners.first()?;
        while self.lines[first].column > column {
            first = self.lines[first].parent?;
        }
        let end = owners.iter().map(|&i| self.ends[i]).max()?;
        let is_beside = |&i: &usize| {
            let (a, b) = (&self.lines[i], &self.lines[first]);
            a.is_item() && a.parent == b.parent && a.number().is_some() == b.number().is_some()
        };
        let next_after =
            |i: usize| (i..self.lines.len()).find(|&i| self.lines[i].kind != Kind::Blank);
        let mut item = first;
        while item < end {
            let after = self.ends[item];
            let picked = owners.get(owners.partition_point(|&i| i < item));
            // An item between two picked ones stays, so there is no one place to go.
            if !is_beside(&item) || picked.is_none_or(|&i| i >= after) {
                return None;
            }
            item = next_after(after).unwrap_or(end);
        }
        let (top, bottom) = if down {
            let next = next_after(end).filter(is_beside)?;
            (first..end, next..self.ends[next])
        } else {
            let before = self.before(first).filter(is_beside)?;
            (before..self.ends[before], first..end)
        };
        let mut plan = self.plan();
        // The empty lines between the two stay between them.
        plan.order = (0..top.start)
            .chain(bottom.clone())
            .chain(top.end..bottom.start)
            .chain(top)
            .chain(bottom.end..self.lines.len())
            .collect();
        self.finish(plan)
    }

    /// The levels that item `i` can have when it goes in front of line `gap`, and the line above
    /// its new place. The lines under that place keep their items.
    pub fn levels_at(&self, i: usize, gap: usize) -> Option<Levels> {
        self.levels(i..self.ends[i], gap)
    }

    /// [`Self::levels_at`] for an item that is not in the list yet.
    pub fn levels_for_new(&self, gap: usize) -> Option<Levels> {
        self.levels(self.lines.len()..self.lines.len(), gap)
    }

    /// The levels in front of line `gap` for the item with the lines `own`.
    fn levels(&self, own: Range<usize>, gap: usize) -> Option<Levels> {
        if own.start < gap && gap < own.end {
            return None;
        }
        let is_other = |j: &usize| !own.contains(j) && self.lines[*j].kind != Kind::Blank;
        let above = (0..gap).rev().find(is_other);
        let below = (gap..self.lines.len()).find(is_other);
        if below.is_some_and(|j| !self.is_item(j)) {
            return None;
        }
        let least = below.map_or(0, |j| self.level(j));
        let most = above.map_or(0, |j| self.level(j) + usize::from(self.is_item(j)));
        (least <= most).then_some((least..=most, above))
    }

    /// Puts item `i`, with all under it, in front of line `gap` at `level`.
    pub fn put(&self, i: usize, gap: usize, level: usize) -> Option<Changed> {
        self.put_in(i, gap, level, self.lines.len())
    }

    /// Item `i` with all under it, as lines that start at the left edge.
    pub fn taken(&self, i: usize) -> Vec<String> {
        let own = &self.lines[i..self.ends[i]];
        let column = own[0].column;
        own.iter()
            .map(|line| without_columns(&line.text, column))
            .collect()
    }

    /// The lines under item `i`, as text that starts at the left edge.
    pub fn text_under(&self, i: usize) -> Vec<String> {
        let under = &self.lines[i + 1..self.ends[i]];
        let column = under.iter().filter(|line| line.kind != Kind::Blank);
        let column = column.map(|line| line.column).min().unwrap_or(0);
        under
            .iter()
            .map(|line| without_columns(&line.text, column))
            .collect()
    }

    /// The list without item `i` and all under it.
    pub fn removed(&self, i: usize) -> Option<Changed> {
        let mut own = i..self.ends[i];
        let is_empty = |j: usize| self.lines.get(j).is_none_or(|l| l.kind == Kind::Blank);
        // Of the empty lines on both sides one side stays.
        if own.end < self.lines.len() && is_empty(own.end) && (i == 0 || is_empty(i - 1)) {
            own.end += 1;
        }
        let mut plan = self.plan();
        plan.order.drain(own);
        self.finish(plan)
    }

    /// Puts the item with the lines `text`, as [`Self::taken`] gives them, in front of line `gap`
    /// at `level`.
    pub fn put_new(&self, text: &[String], gap: usize, level: usize) -> Option<Changed> {
        let old = self.lines.len();
        let mut new = Outline::of_text(&text.join("\n"));
        for line in &mut new.lines {
            line.parent = line.parent.map(|parent| parent + old);
        }
        let ends = new.ends.into_iter().map(|end| end + old);
        let all = Outline {
            lines: self.lines.iter().cloned().chain(new.lines).collect(),
            ends: self.ends.iter().copied().chain(ends).collect(),
        };
        all.put_in(old, gap, level, old)
    }

    /// [`Self::put`] in a list that had only its first `old` lines before.
    fn put_in(&self, i: usize, gap: usize, level: usize, old: usize) -> Option<Changed> {
        let (levels, above) = self.levels_at(i, gap)?;
        if !levels.contains(&level) {
            return None;
        }
        let holders = std::iter::successors(above, |&j| self.parent(j));
        let parent = match level.checked_sub(1) {
            Some(up) => Some(
                holders
                    .into_iter()
                    .find(|&j| self.is_item(j) && self.level(j) == up)?,
            ),
            None => None,
        };
        let own = i..self.ends[i];
        let mut plan = self.plan();
        // It goes right after the lines above, in front of the empty ones.
        let first = self.lines.iter().position(|line| line.kind != Kind::Blank);
        let to = above.map_or(first.unwrap_or(0), |j| j + 1);
        plan.order = (0..to)
            .filter(|j| !own.contains(j))
            .chain(own.clone())
            .chain((to..self.lines.len()).filter(|j| !own.contains(j)))
            .collect();
        plan.old = old;
        let is_there = i < old && plan.order.iter().enumerate().all(|(n, &j)| n == j);
        if is_there && self.lines[i].parent == parent {
            return None;
        }
        plan.lines[i].parent = parent;
        plan.placed.insert(i);
        plan.fitted.extend(parent);
        let is_beside =
            |j: &usize| !own.contains(j) && self.is_item(*j) && self.lines[*j].parent == parent;
        if let Some(beside) = (0..self.lines.len()).find(is_beside) {
            plan.lines[i].take_mark(&self.lines[beside]);
        }
        self.finish(plan)
    }

    /// Sets the numbers and the indents of `plan`.
    fn finish(&self, plan: Plan) -> Option<Changed> {
        let numbers = self.numbers(&plan);
        let has_tabs = self.lines.iter().any(|line| line.indent().contains('\t'));
        let count = plan.lines.len();
        let mut columns: Vec<usize> = plan.lines.iter().map(|line| line.column).collect();
        let mut indents: Vec<Option<String>> = vec![None; count];
        let mut is_changed = vec![false; count];
        // The last item under each parent.
        let mut last: HashMap<Option<usize>, usize> = HashMap::new();
        let mut lines = Vec::with_capacity(count);
        for &i in &plan.order {
            let line = &plan.lines[i];
            if line.kind == Kind::Blank {
                lines.push(line.text.clone());
                continue;
            }
            let indent_of = |i: usize| indents[i].as_deref().unwrap_or(plan.lines[i].indent());
            // The first column under the parent, when the lines there have to be as far. An item
            // that starts four further is only text, and no line may go under the item before it.
            let (mut least, mut most, mut best) = (0, usize::MAX, 0);
            if let Some(parent) = line.parent {
                let holder = &plan.lines[parent];
                let content = holder.content(columns[parent], numbers[parent]);
                let grows = content > holder.content(columns[parent], holder.number());
                let is_new = parent >= self.lines.len();
                let is_fitted = plan.fitted.contains(&parent) || plan.kept.contains(&i);
                is_changed[i] |= is_changed[parent];
                if is_changed[parent] || grows || is_new || is_fitted {
                    least = content;
                    if line.is_item() {
                        most = content + TAB_STOP - 1;
                    }
                    best = content;
                    if let Some(&beside) = last.get(&line.parent) {
                        let content = plan.lines[beside].content(columns[beside], numbers[beside]);
                        most = most.min(content - 1);
                        best = best.max(columns[beside]);
                    }
                }
            }
            is_changed[i] |= plan.placed.contains(&i);
            let mut indent = None;
            if plan.placed.contains(&i) {
                // An item of the first level only loses its own indent.
                let is_first = i < plan.old && self.lines[i].parent.is_none();
                let beside = last.get(&line.parent);
                let beside = beside.filter(|_| line.parent.is_some() || !is_first);
                indent = Some(match (beside, line.parent) {
                    (Some(&beside), _) => indent_of(beside).to_string(),
                    (None, Some(parent)) => {
                        let holder = indent_of(parent);
                        let tab = format!("{holder}\t");
                        let is_tabs = has_tabs && holder.bytes().all(|b| b == b'\t');
                        match is_tabs && width_of(&tab) >= least {
                            true => tab,
                            false => {
                                format!("{holder}{}", " ".repeat(least - columns[parent]))
                            }
                        }
                    }
                    (None, None) if !is_first => {
                        let first = self.lines.iter().find(|line| line.is_item());
                        first.map_or("", Line::indent).into()
                    }
                    (None, None) => {
                        let old = line.indent();
                        let less = old.strip_prefix('\t').or_else(|| old.strip_prefix("  "));
                        less.or_else(|| old.strip_prefix(' ')).unwrap_or(old).into()
                    }
                });
            } else {
                let shift = match line.parent.filter(|_| !plan.kept.contains(&i)) {
                    Some(parent) => columns[parent] as isize - plan.lines[parent].column as isize,
                    None => 0,
                };
                let column = line.column.saturating_add_signed(shift);
                let column = if column > most {
                    best
                } else {
                    column.max(least)
                };
                if column != line.column {
                    let own = width_of(line.indent());
                    let own = (own + column).saturating_sub(line.column);
                    // The tabs and spaces of the list stay when they reach the same column.
                    let same = line.parent.and_then(|parent| {
                        let rest = line.indent().strip_prefix(plan.lines[parent].indent())?;
                        Some(format!("{}{rest}", indent_of(parent)))
                    });
                    let tabs = line.indent().contains('\t') && own.is_multiple_of(TAB_STOP);
                    let same = same.filter(|same| width_of(same) == own);
                    indent = Some(same.unwrap_or_else(|| match tabs {
                        true => "\t".repeat(own / TAB_STOP),
                        false => " ".repeat(own),
                    }));
                    columns[i] = column;
                }
            }
            if let Some(indent) = indent.as_deref().filter(|_| plan.placed.contains(&i)) {
                columns[i] = width_of(indent);
            }
            if line.is_item() {
                last.insert(line.parent, i);
            }
            let mark = line.written(numbers[i]);
            let text = &line.text[line.indent + line.digits().len()..];
            lines.push(format!(
                "{}{mark}{text}",
                indent.as_deref().unwrap_or(line.indent())
            ));
            indents[i] = indent;
        }
        let is_same = plan.order.len() == plan.old
            && lines
                .iter()
                .zip(&self.lines)
                .all(|(new, old)| *new == old.text);
        (!is_same).then_some(Changed {
            lines,
            from: plan.order,
        })
    }

    /// The number of each line of `plan`. A list that got or lost an item counts again.
    fn numbers(&self, plan: &Plan) -> Vec<Option<u64>> {
        let mut numbers: Vec<Option<u64>> = plan.lines.iter().map(Line::number).collect();
        let old = numbered(&self.lines, 0..plan.old);
        let firsts: HashSet<usize> = old.iter().map(|list| list[0]).collect();
        let stays: HashSet<usize> = plan.order.iter().copied().collect();
        let is_away = |i: &usize| plan.placed.contains(i) || !stays.contains(i);
        // The item that has the place of a first one that went away.
        let next_first: HashMap<usize, usize> = old
            .iter()
            .filter(|list| is_away(&list[0]))
            .filter_map(|list| Some((*list.iter().find(|i| !is_away(i))?, list[0])))
            .collect();
        let known: HashSet<Vec<usize>> = old.into_iter().collect();
        for list in numbered(&plan.lines, plan.order.iter().copied()) {
            // Markdown starts a list right under other text only at 1.
            let is_moved = (plan.placed.contains(&list[0]) || plan.kept.contains(&list[0]))
                && plan.lines[list[0]].parent != self.lines[list[0]].parent;
            if known.contains(&list) && !is_moved {
                continue;
            }
            let is_new = |i: usize| plan.placed.contains(&i) || i >= plan.old;
            let stay = || list.iter().copied().filter(|&i| !is_new(i));
            let first = stay().find(|i| firsts.contains(i));
            // A list that was cut in two goes on with its own number.
            let cut = || stay().next().filter(|i| *i == list[0]);
            let start = first.or_else(|| {
                let next = stay().find_map(|i| next_first.get(&i).copied());
                next.or_else(cut)
            });
            let start = start.filter(|_| !is_moved);
            let start = start.and_then(|i| numbers[i]).unwrap_or(1);
            // `1. 1. 1.` is a list that Markdown counts by itself.
            let is_flat = stay().count() > 1 && stay().all(|i| numbers[i] == Some(start));
            for (n, &i) in list.iter().enumerate() {
                let n = if is_flat { 0 } else { n as u64 };
                numbers[i] = Some(start.saturating_add(n));
            }
        }
        numbers
    }
}

/// The numbered lists of `lines` in `order`, each with its items. Text between two items that is
/// not under the first one ends the list.
fn numbered(lines: &[Line], order: impl Iterator<Item = usize>) -> Vec<Vec<usize>> {
    let mut lists: Vec<Vec<usize>> = Vec::new();
    // The numbered list that goes on under each parent.
    let mut open: HashMap<Option<usize>, usize> = HashMap::new();
    for i in order.filter(|&i| lines[i].kind != Kind::Blank) {
        let parent = lines[i].parent;
        if lines[i].number().is_none() {
            open.remove(&parent);
            continue;
        }
        let list = *open.entry(parent).or_insert_with(|| {
            lists.push(Vec::new());
            lists.len() - 1
        });
        lists[list].push(i);
    }
    lists
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(text: &str) -> Outline {
        Outline::of_text(text)
    }

    fn text(changed: Option<Changed>) -> Option<String> {
        changed.map(|c| c.lines.join("\n"))
    }

    fn check(name: &str, got: Option<Changed>, want: &str) {
        assert_eq!(text(got).as_deref(), Some(want), "{name}");
    }

    #[test]
    fn an_item_goes_under_the_one_before_it_with_all_that_it_holds() {
        for (name, old, picked, new) in [
            ("alone", "- a\n- b", vec![1], "- a\n  - b"),
            (
                "with its own",
                "- a\n- b\n  - c\n\n    text\n- d",
                vec![1],
                "- a\n  - b\n    - c\n\n      text\n- d",
            ),
            ("under a number", "1. a\n2. b", vec![1], "1. a\n   1. b"),
            (
                "under a wide number",
                "10. a\n11. b",
                vec![1],
                "10. a\n    1. b",
            ),
            (
                "under a task",
                "- [ ] a\n- [ ] b",
                vec![1],
                "- [ ] a\n  - [ ] b",
            ),
            (
                "as the last one",
                "- a\n    - x\n- b",
                vec![2],
                "- a\n    - x\n    - b",
            ),
            (
                "with the tabs of the list",
                "- p\n\t- x\n- a\n- b\n\t- c",
                vec![3],
                "- p\n\t- x\n- a\n\t- b\n\t\t- c",
            ),
            (
                "two of one list",
                "- a\n- b\n- c",
                vec![1, 2],
                "- a\n  - b\n  - c",
            ),
            (
                "an item and one that it holds move once",
                "- a\n- b\n  - c",
                vec![1, 2],
                "- a\n  - b\n    - c",
            ),
            (
                "the list that it leaves counts on",
                "1. a\n2. b\n3. c\n4. d",
                vec![1],
                "1. a\n   1. b\n2. c\n3. d",
            ),
            (
                "code moves with it",
                "- a\n- b\n  ```\n  - no item\n  ```",
                vec![1],
                "- a\n  - b\n    ```\n    - no item\n    ```",
            ),
        ] {
            check(name, outline(old).indented(&picked), new);
        }
    }

    #[test]
    fn an_item_goes_to_a_new_place_with_all_that_it_holds() {
        for (old, i, gap, level, new) in [
            ("- a\n- b\n- c", 2, 0, 0, Some("- c\n- a\n- b")),
            ("- a\n  - x\n- b", 0, 3, 0, Some("- b\n- a\n  - x")),
            ("- a\n  - x\n- b", 0, 3, 1, Some("- b\n  - a\n    - x")),
            ("- a\n  - x\n- b", 2, 1, 1, Some("- a\n  - b\n  - x")),
            (
                "- a\n  - x\n    - y\n- b",
                2,
                0,
                0,
                Some("- y\n- a\n  - x\n- b"),
            ),
            // Only the depth changes.
            ("- a\n  - x\n- b", 2, 2, 2, Some("- a\n  - x\n    - b")),
            // The numbers count again, and the item takes the mark of its new list.
            ("1. a\n2. b\n3. c", 2, 1, 0, Some("1. a\n2. c\n3. b")),
            ("1. a\n2. b\n   - x", 2, 0, 0, Some("1. x\n2. a\n3. b")),
            (
                "- [ ] a\n- p\n  1. x",
                0,
                3,
                1,
                Some("- p\n  1. x\n  2. [ ] a"),
            ),
            // The empty lines and the text of an item.
            (
                "- a\n\n- b\n\n  text",
                2,
                0,
                0,
                Some("- b\n\n  text\n- a\n"),
            ),
            // Its own place, a place in itself and a depth that has no item above it.
            ("- a\n- b", 0, 1, 0, None),
            ("- a\n  - x\n    - y", 0, 2, 1, None),
            ("- a\n- b\n- c", 2, 1, 2, None),
            ("- a\n  - x\n- b", 2, 1, 0, None),
        ] {
            let got = outline(old).put(i, gap, level);
            let got = got.map(|new| new.lines.join("\n"));
            assert_eq!(got.as_deref(), new, "{i} to {gap} at {level} in {old:?}");
        }
    }

    #[test]
    fn the_first_item_of_a_list_goes_under_nothing() {
        for (old, picked) in [
            ("- a\n- b", vec![0]),
            ("- a\n- b", vec![0, 1]),
            ("- a\n  - b", vec![1]),
        ] {
            assert_eq!(outline(old).indented(&picked), None, "{old:?}");
        }
    }

    #[test]
    fn an_item_goes_up_one_level_with_all_that_it_holds() {
        for (name, old, picked, new) in [
            ("alone", "- a\n  - b", vec![1], "- a\n- b"),
            (
                "with its own",
                "- a\n  - b\n    - c",
                vec![1],
                "- a\n- b\n  - c",
            ),
            (
                "it takes the ones after it",
                "1. a\n   1. b\n   2. c\n   3. d\n2. e",
                vec![2],
                "1. a\n   1. b\n2. c\n   1. d\n3. e",
            ),
            (
                "from under a number",
                "1. a\n   - b\n     - c",
                vec![1],
                "1. a\n- b\n  - c",
            ),
            (
                "with tabs",
                "- a\n\t- b\n\t\t- c",
                vec![1],
                "- a\n- b\n\t- c",
            ),
            (
                "a longer number over a list that counts again",
                "9. a\n   1. b\n   2. c",
                vec![1],
                "9. a\n10. b\n    1. c",
            ),
            ("an indent with no item over it", "  - a", vec![0], "- a"),
        ] {
            check(name, outline(old).outdented(&picked), new);
        }
        assert_eq!(outline("- a\n- b").outdented(&[1]), None);
    }

    #[test]
    fn an_empty_item_leaves_with_the_mark_of_the_list_that_it_goes_to() {
        for (old, i, new) in [
            ("- a\n  - ", 1, "- a\n- "),
            ("- [x] a\n  1. ", 1, "- [x] a\n- [ ] "),
            ("1. a\n   - b\n   - \n2. c", 2, "1. a\n   - b\n2. \n3. c"),
        ] {
            check(old, outline(old).left(i), new);
        }
        assert_eq!(outline("- a\n- ").left(1), None);
    }

    #[test]
    fn an_item_moves_over_its_neighbor_with_all_that_it_holds() {
        for (name, old, picked, down, new) in [
            (
                "up",
                "- a\n  - x\n- b\n  - y\n- c",
                2..3,
                false,
                "- b\n  - y\n- a\n  - x\n- c",
            ),
            (
                "down",
                "- a\n  - x\n- b\n  - y\n- c",
                0..1,
                true,
                "- b\n  - y\n- a\n  - x\n- c",
            ),
            (
                "numbers stay",
                "3. a\n4. b\n5. c",
                1..2,
                true,
                "3. a\n4. c\n5. b",
            ),
            ("flat numbers stay", "1. a\n1. b", 0..1, true, "1. b\n1. a"),
            (
                "empty lines stay",
                "- a\n\n- b\n\n- c",
                0..1,
                true,
                "- b\n\n- a\n\n- c",
            ),
            ("two items", "- a\n- b\n- c", 1..3, false, "- b\n- c\n- a"),
            (
                "from a line under it",
                "- a\n- b\n  text",
                2..3,
                false,
                "- b\n  text\n- a",
            ),
            (
                "from an item under one to one beside it",
                "- z\n- a\n  - x\n- b",
                2..4,
                false,
                "- a\n  - x\n- b\n- z",
            ),
            (
                "a longer number moves the lines under it",
                "9. a\n   - x\n10. b\n    - y",
                0..1,
                true,
                "9. b\n    - y\n10. a\n    - x",
            ),
        ] {
            let picked: Vec<usize> = picked.collect();
            check(name, outline(old).moved(&picked, down), new);
        }
        for (old, picked, down) in [
            ("- a\n- b", 0..1, false),
            ("- a\n- b", 1..2, true),
            ("- a\n  - x\n- b", 1..2, true),
            ("- a\n\n  - b", 1..2, false),
            ("- a\n1. b", 0..1, true),
        ] {
            let picked: Vec<usize> = picked.collect();
            assert_eq!(outline(old).moved(&picked, down), None, "{old:?}");
        }
        let gap = outline("- a\n- b\n- c\n- d").moved(&[1, 3], false);
        assert_eq!(gap, None, "the one between them is not picked");
    }

    #[test]
    fn an_item_goes_as_far_as_markdown_needs() {
        for (name, old, picked, new) in [
            ("a wide mark", "-   a\n-   b", vec![1], "-   a\n    -   b"),
            (
                "an item that was not far enough",
                "1. a\n  1. x\n2. b",
                vec![2],
                "1. a\n   1. x\n   2. b",
            ),
            (
                "a tab under two levels",
                "1. a\n   - b\n   - c\n2. d\n\t- e",
                vec![2],
                "1. a\n   - b\n     - c\n2. d\n\t- e",
            ),
            (
                "a tab goes on with its item",
                "1. a\n   - x\n2. b\n\t- c",
                vec![2],
                "1. a\n   - x\n   1. b\n       - c",
            ),
            (
                "over an empty line",
                "- a\n- b\n\n- c",
                vec![1, 3],
                "- a\n  - b\n\n  - c",
            ),
        ] {
            check(name, outline(old).indented(&picked), new);
        }
        for (name, old, picked, new) in [
            (
                "it takes the ones after it",
                "- a\n  1. b\n  2. c\n  3. d",
                vec![1],
                "- a\n1. b\n   1. c\n   2. d",
            ),
            (
                "a list that is cut in two keeps its numbers",
                "1. a\n   - b\n   - c\n2. d\n\t- e",
                vec![2],
                "1. a\n   - b\n- c\n2. d\n\t- e",
            ),
            (
                "not four further than the text",
                "1000. a\n      - b\n      - c",
                vec![1],
                "1000. a\n- b\n  - c",
            ),
            (
                "one under another that it goes past",
                "- a\n  - b\n  - c\n    - d\n  - e",
                vec![1, 3],
                "- a\n- b\n  - c\n  - d\n  - e",
            ),
        ] {
            check(name, outline(old).outdented(&picked), new);
        }
    }

    #[test]
    fn a_change_leaves_the_rest_as_it_is() {
        for (name, old, picked, new) in [
            (
                "zeros in front of a number",
                "01. a\n02. b\n03. c",
                vec![1],
                "01. a\n    01. b\n02. c",
            ),
            (
                "a list over the changed one",
                "01. z\n    - a\n    - b",
                vec![2],
                "01. z\n    - a\n      - b",
            ),
            (
                "empty lines and tabs in code",
                "- a\n- b\n  ```\n  \tx\n\n  y\n  ```",
                vec![1],
                "- a\n  - b\n    ```\n    \tx\n\n    y\n    ```",
            ),
        ] {
            check(name, outline(old).indented(&picked), new);
        }
        let makefile = "- a\n  - b\n    ```make\n    all:\n    \tcc x\n    ```";
        check(
            "a tab in code",
            outline(makefile).outdented(&[1]),
            "- a\n- b\n  ```make\n  all:\n  \tcc x\n  ```",
        );
        check(
            "a wider number over a fence",
            outline("8. a\n9. b\n   ```\n   \tx\n   ```").broken(0, 4),
            "8. a\n9. \n10. b\n    ```\n    \tx\n    ```",
        );
    }

    #[test]
    fn a_list_under_other_text_starts_at_1() {
        for (old, new) in [
            ("1. a\n- c\n2. d", "1. a\n- c\n  1. d"),
            ("- a\n - b", "- a\n  - b"),
        ] {
            let last = old.lines().count() - 1;
            check(old, outline(old).indented(&[last]), new);
        }
        let old = "  3. a\n  4. b";
        check(old, outline(old).outdented(&[0]), "3. a\n  4. b");
        for (old, new) in [
            ("9. a\n   - b\n   9. c", "9. a\n- b\n   1. c"),
            ("- a\n  1. b\n5. c", "- a\n1. b\n2. c"),
        ] {
            check(old, outline(old).outdented(&[1]), new);
        }
        check(
            "one space",
            outline("- a\n - b\n - c").outdented(&[1]),
            "- a\n- b\n - c",
        );
    }

    #[test]
    fn a_paragraph_between_two_lists_keeps_them_apart() {
        let old = outline("- p\n  1. a\n\n  then\n\n  1. x\n  2. y");
        let new = "- p\n  1. a\n  2. \n\n  then\n\n  1. x\n  2. y";
        check("a new item", old.broken(1, 6), new);
        assert_eq!(old.moved(&[5], false), None);
        assert_eq!(old.moved(&[1], true), None);
        assert_eq!(old.indented(&[5]), None);
        check(
            "a wrapped line belongs to its item",
            outline("- a\n  - z\n  - b\n  wrapped").moved(&[2], false),
            "- a\n  - b\n  wrapped\n  - z",
        );
        check(
            "and one that starts with a tag",
            outline("- a\n  - z\n  - b\n  #tag").moved(&[2], false),
            "- a\n  - b\n  #tag\n  - z",
        );
    }

    #[test]
    fn an_item_goes_from_one_list_to_another() {
        let item = |text: &str, i: usize| outline(text).taken(i);
        for (name, from, i, item_text, left) in [
            ("alone", "- a", 0, "- a", ""),
            (
                "with code",
                "- a\n  - b\n    ```\n    \tx\n    ```\n- c",
                1,
                "- b\n  ```\n  \tx\n  ```",
                "- a\n- c",
            ),
            ("with tabs", "- a\n\t- b\n\t\t- c", 1, "- b\n\t- c", "- a"),
            (
                "the first number",
                "1. a\n2. b\n3. c",
                0,
                "1. a",
                "1. b\n2. c",
            ),
            (
                "a number between",
                "4. a\n5. b\n6. c",
                1,
                "5. b",
                "4. a\n5. c",
            ),
            ("empty lines", "- a\n\n- b\n\n- c", 2, "- b", "- a\n\n- c"),
        ] {
            assert_eq!(item(from, i).join("\n"), item_text, "{name}");
            check(name, outline(from).removed(i), left);
        }
        for (name, list, new, gap, level, want) in [
            (
                "in front",
                "- a\n- b",
                "- x\n  - y",
                0,
                0,
                "- x\n  - y\n- a\n- b",
            ),
            (
                "under an item",
                "- a\n- b",
                "- x\n  - y",
                1,
                1,
                "- a\n  - x\n    - y\n- b",
            ),
            ("at the end", "- a\n- b", "- x", 2, 0, "- a\n- b\n- x"),
            (
                "with a number",
                "3. a\n4. b",
                "- x\n  - y",
                1,
                0,
                "3. a\n4. x\n   - y\n5. b",
            ),
            (
                "at the end of numbers",
                "3. a\n4. b",
                "1. x",
                2,
                0,
                "3. a\n4. b\n5. x",
            ),
            (
                "in front of numbers",
                "3. a\n4. b",
                "7. x",
                0,
                0,
                "3. x\n4. a\n5. b",
            ),
            (
                "under tabs",
                "- a\n\t- b",
                "- x\n  - y",
                2,
                1,
                "- a\n\t- b\n\t- x\n\t  - y",
            ),
            ("under spaces", "    \n- a", "- x", 0, 0, "    \n- x\n- a"),
            ("from a number", "- a", "5. x", 1, 1, "- a\n  1. x"),
        ] {
            let new: Vec<String> = new.split('\n').map(String::from).collect();
            check(name, outline(list).put_new(&new, gap, level), want);
        }
    }

    /// The line that holds each line, as Markdown sees it. An empty line is under itself.
    fn holders(lines: &[String]) -> Vec<Option<usize>> {
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut holders = Vec::new();
        let mut fence = None;
        for (i, text) in lines.iter().enumerate() {
            if text.trim().is_empty() {
                holders.push(Some(i));
                continue;
            }
            let is_fence = text.trim_start().starts_with("```");
            if let Some(start) = fence.filter(|_| !is_fence) {
                holders.push(Some(start));
                continue;
            }
            let column = Outline::column(text);
            while open.last().is_some_and(|&(_, content)| content > column) {
                open.pop();
            }
            let content = open.last().map_or(0, |&(_, content)| content);
            assert!(column < content + TAB_STOP, "{lines:#?}");
            holders.push(open.last().map(|&(i, _)| i));
            if is_fence {
                fence = fence.xor(Some(i)).filter(|_| fence.is_none());
            } else if let Kind::Item { width, .. } = kind_of(text) {
                open.push((i, column + width));
            }
        }
        holders
    }

    /// What Markdown reads as code in `lines`.
    fn code(lines: &[String]) -> Vec<String> {
        let mut fence = None;
        let mut code = Vec::new();
        for line in lines {
            if line.trim_start().starts_with("```") {
                let indent = &line[..indent_len(line)];
                fence = fence.xor(Some(indent)).filter(|_| fence.is_none());
            } else if let Some(fence) = fence {
                code.push(line.strip_prefix(fence).unwrap_or(line).to_string());
            }
        }
        code.sort_unstable();
        code
    }

    #[test]
    fn each_line_stays_under_its_item_in_a_random_list() {
        use rand::{Rng, SeedableRng, rngs::StdRng};

        let mut rng = StdRng::seed_from_u64(3);
        let mut changes = [0; 5];
        for _ in 0..25_000 {
            let mut lines: Vec<String> = Vec::new();
            let mut open: Vec<(usize, String)> = Vec::new();
            for n in 0..rng.random_range(2..12) {
                let depth = rng.random_range(0..=open.len());
                let beside = open.get(depth).map(|(_, indent)| indent.clone());
                open.truncate(depth);
                let (content, mut indent) = open.last().cloned().unwrap_or_default();
                let is_tabs = content > 0 && indent.bytes().all(|b| b == b'\t');
                if let Some(beside) = beside {
                    indent = beside;
                } else if is_tabs && rng.random_bool(0.3) {
                    indent.push('\t');
                } else {
                    indent.push_str(&" ".repeat(content - width_of(&indent)));
                }
                let column = width_of(&indent);
                if column < content || column >= content + TAB_STOP {
                    continue;
                }
                match rng.random_range(0..12) {
                    0 if depth > 0 => {
                        lines.extend([String::new(), format!("{indent}text {n}"), String::new()]);
                    }
                    1 if depth > 0 => {
                        let body = ["\tx", "x", "  - x", ""][rng.random_range(0..4)];
                        let body = format!("{indent}{body}");
                        let end = format!("{indent}```");
                        lines.extend([end.clone(), body, String::new(), end]);
                    }
                    _ => {
                        let mark = ["- ", "- ", "* ", "-   ", "1. ", "9. ", "99. ", "09. "]
                            [rng.random_range(0..8)];
                        let line = format!("{indent}{mark}{n}");
                        if let Kind::Item { width, .. } = kind_of(&line) {
                            open.push((column + width, indent));
                        }
                        lines.push(line);
                    }
                }
            }
            let items = (0..lines.len()).filter(|&i| kind_of(&lines[i]) != Kind::Blank);
            let items: Vec<usize> = items.collect();
            let list = outline(&lines.join("\n"));
            let old = holders(&lines);
            let Some(&i) = items.get(rng.random_range(0..items.len().max(1))) else {
                continue;
            };
            if list.lines[i].is_item() {
                let taken = list.taken(i);
                let rest = list.removed(i).unwrap().lines;
                let mut both = [code(&taken), code(&rest)].concat();
                both.sort_unstable();
                assert_eq!(both, code(&lines), "{i} {lines:#?} {taken:#?} {rest:#?}");
                let under = |at: usize| old[at].filter(|&j| j >= i).map(|j| j - i);
                let want: Vec<_> = (i..list.end(i)).map(under).collect();
                assert_eq!(holders(&taken), want, "{i} {lines:#?} {taken:#?}");

                let gap = rng.random_range(0..=rest.len());
                let rest_list = outline(&rest.join("\n"));
                if let Some((levels, _)) =
                    rest_list.levels_for_new(gap).filter(|_| !rest.is_empty())
                {
                    let level = rng.random_range(levels);
                    let new = rest_list.put_new(&taken, gap, level).unwrap();
                    let is_all = |c: &Vec<String>| *c == code(&lines);
                    assert!(is_all(&code(&new.lines)), "{rest:#?} {taken:#?} {new:#?}");
                    let holders = holders(&new.lines);
                    let at = new
                        .from
                        .iter()
                        .position(|&from| from == rest.len())
                        .unwrap();
                    let up = std::iter::successors(holders[at], |&j| holders[j]).count();
                    assert_eq!(up, level, "{gap} {rest:#?} {taken:#?} {new:#?}");
                }
            }
            let key = rng.random_range(0..5);
            let (gap, level) = (rng.random_range(0..=lines.len()), rng.random_range(0..4));
            let changed = match key {
                0 => list.indented(&[i]),
                1 => list.outdented(&[i]),
                2 => list.moved(&[i], rng.random_bool(0.5)),
                3 if list.lines[i].is_item() => list.broken(i, lines[i].len() - 1),
                4 if list.lines[i].is_item() => list.put(i, gap, level),
                _ => None,
            };
            let Some(changed) = changed else { continue };
            changes[key] += 1;
            assert_eq!(
                code(&changed.lines),
                code(&lines),
                "{lines:#?} {changed:#?}"
            );
            let new = holders(&changed.lines);
            let beside = |j: usize| old[j] == old[i];
            for (line, &from) in new.iter().zip(&changed.from) {
                let holder = line.map(|line| changed.from[line]);
                let is_new = from == lines.len();
                let at = if is_new { i } else { from };
                let want = match key {
                    0 if at == i => (0..i).rev().find(|&j| beside(j)),
                    1 if at == i => old[i].and_then(|holder| old[holder]),
                    1 if at > i && beside(at) && old[i].is_some() => Some(i),
                    3 if !is_new && old[at] == Some(i) => Some(lines.len()),
                    4 if at == i => {
                        let (_, above) = list.levels_at(i, gap).unwrap();
                        let mut up = std::iter::successors(above, |&j| old[j]);
                        up.find(|&j| level == list.level(j) + 1)
                    }
                    _ => old[at],
                };
                assert_eq!(holder, want, "{key} {i} {lines:#?} {changed:#?}");
            }
        }
        assert!(changes.iter().all(|&n| n > 1000), "{changes:?}");
    }

    #[test]
    fn a_new_item_takes_what_is_under_the_old_one() {
        for (name, old, i, at, new) in [
            (
                "the rest counts on",
                "1. a\n2. b\n   - x\n\n3. c\n7. d",
                0,
                4,
                "1. a\n2. \n3. b\n   - x\n\n4. c\n5. d",
            ),
            (
                "in the middle, with a wider number",
                "9. ab\n   - c",
                0,
                4,
                "9. a\n10. b\n    - c",
            ),
            (
                "code under a number that gets wider",
                "8. a\n9. b\n   ```\n   x\n   ```",
                0,
                4,
                "8. a\n9. \n10. b\n    ```\n    x\n    ```",
            ),
            (
                "a new first one under it, after an empty line",
                "- a\n\n  - b",
                0,
                3,
                "- a\n  - \n\n  - b",
            ),
            ("flat", "1. a\n1. b\n1. c", 0, 4, "1. a\n1. \n1. b\n1. c"),
        ] {
            check(name, outline(old).broken(i, at), new);
        }
    }
}
