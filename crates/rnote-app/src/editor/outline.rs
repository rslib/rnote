//! The items of a list with the ones under them, and what moves an item as a whole.

use std::collections::HashSet;
use std::ops::Range;

use super::markdown_edit::{LinePrefix, PrefixKind, parse_line_prefix};

/// How far a tab goes at most.
const TAB_STOP: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `content` is the column of its text, and `number` is set in a numbered list.
    Item {
        content: usize,
        number: Option<u64>,
    },
    Text,
    Blank,
}

#[derive(Debug, Clone)]
struct Line {
    text: String,
    /// The column where the text starts, or the one of the block that it is in.
    column: usize,
    /// The bytes of white space in front.
    indent: usize,
    kind: Kind,
}

/// A list with all lines under its items. An item holds the lines after it that start further
/// to the right.
pub struct Outline {
    lines: Vec<Line>,
}

/// The lines of a list after a change, as many as before.
#[derive(Debug, PartialEq, Eq)]
pub struct Changed {
    pub lines: Vec<String>,
    /// The old place of each line.
    pub from: Vec<usize>,
}

fn indent_of(text: &str) -> (usize, usize) {
    let mut column = 0;
    let mut bytes = 0;
    for b in text.bytes() {
        match b {
            b' ' => column += 1,
            b'\t' => column += TAB_STOP - column % TAB_STOP,
            _ => break,
        }
        bytes += 1;
    }
    (column, bytes)
}

fn item_prefix(text: &str) -> Option<LinePrefix<'_>> {
    parse_line_prefix(text).filter(|p| !matches!(p.kind, PrefixKind::Quote { .. }))
}

/// `text` with `to` in place of the indent `from`, or that many columns further when it does
/// not start with `from`.
fn shifted(text: &str, from: &str, to: &str) -> String {
    if text.trim().is_empty() {
        return text.to_string();
    }
    if let Some(rest) = text.strip_prefix(from) {
        return format!("{to}{rest}");
    }
    let (column, bytes) = indent_of(text);
    let column = (column + indent_of(to).0).saturating_sub(indent_of(from).0);
    format!("{}{}", " ".repeat(column), &text[bytes..])
}

impl Outline {
    /// `lines` with the column of the block for each line in code, where nothing is an item.
    pub fn new(lines: impl IntoIterator<Item = (String, Option<usize>)>) -> Self {
        let line = |(text, block): (String, Option<usize>)| {
            let (column, indent) = indent_of(&text);
            let kind = match (block, item_prefix(&text)) {
                (Some(_), _) => Kind::Text,
                (None, _) if text.trim().is_empty() => Kind::Blank,
                (None, Some(prefix)) => {
                    let (width, number) = match prefix.kind {
                        PrefixKind::Ordered { next } => {
                            (prefix.len - indent, Some(next.saturating_sub(1)))
                        }
                        _ => (2, None),
                    };
                    Kind::Item {
                        content: column + width,
                        number,
                    }
                }
                (None, None) => Kind::Text,
            };
            Line {
                column: block.unwrap_or(column),
                text,
                indent,
                kind,
            }
        };
        Outline {
            lines: lines.into_iter().map(line).collect(),
        }
    }

    /// The column where `text` starts.
    pub fn column(text: &str) -> usize {
        indent_of(text).0
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    fn is_item(&self, i: usize) -> bool {
        matches!(self.lines[i].kind, Kind::Item { .. })
    }

    fn number(&self, i: usize) -> Option<u64> {
        match self.lines[i].kind {
            Kind::Item { number, .. } => number,
            _ => None,
        }
    }

    fn indent(&self, i: usize) -> &str {
        &self.lines[i].text[..self.lines[i].indent]
    }

    /// The line after the last one under item `i`. Empty lines at the end are not under it.
    pub fn end(&self, i: usize) -> usize {
        let mut end = i + 1;
        for (j, line) in self.lines.iter().enumerate().skip(i + 1) {
            match line.kind {
                Kind::Blank => continue,
                _ if line.column <= self.lines[i].column => break,
                _ => end = j + 1,
            }
        }
        end
    }

    /// The item that holds line `i`.
    fn parent(&self, i: usize) -> Option<usize> {
        let column = self.lines[i].column;
        (0..i)
            .rev()
            .find(|&j| self.is_item(j) && self.lines[j].column < column)
    }

    /// The item before `i` in the same list.
    fn before(&self, i: usize) -> Option<usize> {
        let column = self.lines[i].column;
        (0..i)
            .rev()
            .find(|&j| self.is_item(j) && self.lines[j].column <= column)
            .filter(|&j| self.lines[j].column == column)
    }

    /// The items of `picked` that no other picked one holds.
    fn roots(&self, picked: &[usize]) -> Vec<usize> {
        let mut end = 0;
        let mut roots = Vec::new();
        for &i in picked {
            if i >= end && self.is_item(i) {
                end = self.end(i);
                roots.push(i);
            }
        }
        roots
    }

    /// The indent that an item gets as the last one under `parent`.
    fn indent_under(&self, parent: usize) -> String {
        let child = (parent + 1..self.end(parent)).find(|&i| self.is_item(i));
        if let Some(child) = child {
            return self.indent(child).to_string();
        }
        let indent = self.indent(parent);
        if self.lines.iter().any(|line| line.text.starts_with('\t')) {
            return format!("{indent}\t");
        }
        match self.lines[parent].kind {
            Kind::Item { content, .. } => {
                let width = content - self.lines[parent].column;
                format!("{indent}{}", " ".repeat(width))
            }
            _ => indent.to_string(),
        }
    }

    /// Puts each picked item, with all under it, under the item before it.
    pub fn indented(&self, picked: &[usize]) -> Option<Changed> {
        let roots = self.roots(picked);
        let mut to: Vec<Option<String>> = Vec::new();
        for (n, &i) in roots.iter().enumerate() {
            let same = n > 0 && self.before(i) == Some(roots[n - 1]);
            to.push(match same {
                // It goes where the one before it goes.
                true => to[n - 1].clone(),
                false => self.before(i).map(|before| self.indent_under(before)),
            });
        }
        self.with_indents(&roots, to, None)
    }

    /// Puts each picked item, with all under it, one level up.
    pub fn outdented(&self, picked: &[usize]) -> Option<Changed> {
        let roots = self.roots(picked);
        let to = roots.iter().map(|&i| self.indent_above(i)).collect();
        self.with_indents(&roots, to, None)
    }

    /// Puts the item `i` that has no text one level up, with the mark of the item that held
    /// it. Gives nothing for an item that no other one holds.
    pub fn left(&self, i: usize) -> Option<Changed> {
        let parent = self.parent(i)?;
        let line = &self.lines[parent].text;
        let prefix = item_prefix(line)?;
        let mark = prefix.again(self.number(parent)).trim_start().to_string();
        let to = Some(self.indent(parent).to_string());
        self.with_indents(&[i], vec![to], Some(mark))
    }

    fn indent_above(&self, i: usize) -> Option<String> {
        if let Some(parent) = self.parent(i) {
            return Some(self.indent(parent).to_string());
        }
        let indent = self.indent(i);
        let less = indent.strip_prefix('\t');
        let less = less.or_else(|| indent.strip_prefix("  "));
        less.or_else(|| indent.strip_prefix(' '))
            .map(str::to_string)
    }

    fn with_indents(
        &self,
        roots: &[usize],
        to: Vec<Option<String>>,
        mark: Option<String>,
    ) -> Option<Changed> {
        let mut lines: Vec<String> = self.lines.iter().map(|line| line.text.clone()).collect();
        for (&root, to) in roots.iter().zip(&to) {
            let Some(to) = to else { continue };
            for i in root..self.end(root) {
                lines[i] = shifted(&lines[i], self.indent(root), to);
            }
            if let Some(mark) = &mark {
                let old = item_prefix(&self.lines[root].text).map_or(0, |p| p.len);
                lines[root] = format!("{to}{mark}{}", &self.lines[root].text[old..]);
            }
        }
        self.renumbered(lines, (0..self.lines.len()).collect(), |first, old| {
            let stays = !roots.contains(&first) && old.first() == Some(&first);
            stays.then(|| self.number(first)).flatten().unwrap_or(1)
        })
    }

    /// Swaps the items that hold the picked lines, with all under them, with the item before
    /// or after them in the same list.
    pub fn moved(&self, picked: Range<usize>, down: bool) -> Option<Changed> {
        let owner = |i: usize| match self.lines[i].kind {
            Kind::Item { .. } => Some(i),
            Kind::Text => self.parent(i),
            Kind::Blank => None,
        };
        let owners: Vec<usize> = picked.filter_map(owner).collect();
        let column = owners.iter().map(|&i| self.lines[i].column).min()?;
        let mut first = *owners.iter().min()?;
        while self.lines[first].column > column {
            first = self.parent(first)?;
        }
        if self.lines[first].column != column {
            return None;
        }
        let end = owners.iter().map(|&i| self.end(i)).max()?;
        let is_next = |&i: &usize| self.is_item(i) && self.lines[i].column == column;
        let (top, bottom) = if down {
            let next = (end..self.lines.len()).find(|&i| self.lines[i].kind != Kind::Blank);
            let next = next.filter(is_next)?;
            (first..end, next..self.end(next))
        } else {
            let before = self.before(first)?;
            (before..self.end(before), first..end)
        };
        // The empty lines between the two stay between them.
        let from: Vec<usize> = (0..top.start)
            .chain(bottom.clone())
            .chain(top.end..bottom.start)
            .chain(top)
            .chain(bottom.end..self.lines.len())
            .collect();
        let lines = from.iter().map(|&i| self.lines[i].text.clone()).collect();
        self.renumbered(lines, from, |_, old| {
            old.iter()
                .filter_map(|&i| self.number(i))
                .min()
                .unwrap_or(1)
        })
    }

    /// Counts the numbered lists again that got or lost an item. `start` gives the first
    /// number from the first item of a list and the old list of that item.
    fn renumbered(
        &self,
        mut lines: Vec<String>,
        from: Vec<usize>,
        start: impl Fn(usize, &[usize]) -> u64,
    ) -> Option<Changed> {
        let blocks = from.iter().map(|&i| {
            let line = &self.lines[i];
            (line.kind == Kind::Text).then_some(line.column)
        });
        let new = Outline::new(lines.iter().cloned().zip(blocks));
        let old = self.numbered();
        let known: HashSet<&[usize]> = old.iter().map(Vec::as_slice).collect();
        for list in new.numbered() {
            let items: Vec<usize> = list.iter().map(|&i| from[i]).collect();
            if known.contains(items.as_slice()) {
                continue;
            }
            let was = old.iter().find(|old| old.contains(&items[0]));
            let was = was.map_or(&[][..], Vec::as_slice);
            // `1. 1. 1.` is a list that Markdown counts by itself.
            let mut numbers = was.iter().map(|&i| self.number(i));
            let first = numbers.next();
            let is_flat = was.len() > 1 && numbers.all(|n| Some(n) == first);
            let start = start(items[0], was);
            for (n, &i) in list.iter().enumerate() {
                let n = if is_flat { 0 } else { n as u64 };
                new.set_number(&mut lines, i, start.saturating_add(n));
            }
        }
        let is_new = |(line, old): (&String, &Line)| *line != old.text;
        lines
            .iter()
            .zip(&self.lines)
            .any(is_new)
            .then_some(Changed { lines, from })
    }

    /// The numbered lists, each with the lines of its items.
    fn numbered(&self) -> Vec<Vec<usize>> {
        let mut lists: Vec<Vec<usize>> = Vec::new();
        // The column of each open list, and its place in `lists` when it is a numbered one.
        let mut open: Vec<(usize, Option<usize>)> = Vec::new();
        for i in (0..self.lines.len()).filter(|&i| self.is_item(i)) {
            let column = self.lines[i].column;
            open.retain(|(at, _)| *at <= column);
            let is_numbered = self.number(i).is_some();
            match open.last() {
                Some(&(at, Some(list))) if at == column && is_numbered => lists[list].push(i),
                Some(&(at, None)) if at == column && !is_numbered => {}
                last => {
                    if last.is_some_and(|&(at, _)| at == column) {
                        open.pop();
                    }
                    open.push((column, is_numbered.then_some(lists.len())));
                    if is_numbered {
                        lists.push(vec![i]);
                    }
                }
            }
        }
        lists
    }

    /// Writes `number` in item `i` of `lines`, which are the ones of `self`, and keeps the
    /// lines under it far enough to the right.
    fn set_number(&self, lines: &mut [String], i: usize, number: u64) {
        let Some(old) = self.number(i).filter(|old| *old != number) else {
            return;
        };
        let indent = self.lines[i].indent;
        let digits = lines[i][indent..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let new = number.to_string();
        let rest = lines[i][indent + digits..].to_string();
        lines[i] = format!("{}{new}{rest}", self.indent(i));
        let grows = new.len().saturating_sub(old.to_string().len());
        let content = self.lines[i].column + new.len() + 2;
        let under = i + 1..self.end(i);
        let is_short = |j: usize| self.is_item(j) && self.lines[j].column < content;
        if grows > 0 && under.clone().any(is_short) {
            for j in under {
                if !lines[j].trim().is_empty() {
                    lines[j].insert_str(0, &" ".repeat(grows));
                }
            }
        }
    }

    /// The lines after a new item with `number` goes in before the item `next`: the ones of
    /// the same list count on when they counted before.
    pub fn counted_on(&self, next: usize, number: u64) -> Option<Changed> {
        let mut lines: Vec<String> = self.lines.iter().map(|line| line.text.clone()).collect();
        let column = self.lines.get(next)?.column;
        let mut number = number;
        let mut i = next;
        while i < lines.len() {
            if self.lines[i].kind == Kind::Blank {
                i += 1;
                continue;
            }
            if self.lines[i].column != column || self.number(i) != Some(number) {
                break;
            }
            number = number.saturating_add(1);
            self.set_number(&mut lines, i, number);
            i = self.end(i);
        }
        let from = (0..lines.len()).collect();
        (i > next).then_some(Changed { lines, from })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(text: &str) -> Outline {
        let mut fence = None;
        Outline::new(text.split('\n').map(|line| {
            let column = Outline::column(line);
            let is_fence = line.trim_start().starts_with("```");
            let block = fence.or(is_fence.then_some(column));
            if is_fence {
                fence = fence.xor(Some(column)).filter(|_| fence.is_none());
            }
            (line.to_string(), block)
        }))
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
            check(name, outline(old).moved(picked, down), new);
        }
        for (old, picked, down) in [
            ("- a\n- b", 0..1, false),
            ("- a\n- b", 1..2, true),
            ("- a\n  - x\n- b", 1..2, true),
            ("- a\n\n  - b", 1..2, false),
        ] {
            assert_eq!(outline(old).moved(picked, down), None, "{old:?}");
        }
    }

    #[test]
    fn the_items_after_a_new_one_count_on() {
        let new = outline("1. a\n2. b\n   - x\n\n3. c\n7. d").counted_on(1, 2);
        check("in a row", new, "1. a\n3. b\n   - x\n\n4. c\n7. d");
        assert_eq!(outline("1. a\n1. b").counted_on(1, 2), None);
    }
}
