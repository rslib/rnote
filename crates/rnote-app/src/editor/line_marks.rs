//! The marks at the start of a line that the Format menu sets: headings, lists and quotes.

use super::blocks::heading_level;
use super::markdown_edit::{PrefixKind, parse_line_prefix};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Bullets,
    Numbers,
}

/// Splits `line` after its quote marks.
fn split_quote(line: &str) -> (&str, &str) {
    let mut at = 0;
    while let Some(rest) = line[at..].strip_prefix('>') {
        at = line.len() - rest.strip_prefix(' ').unwrap_or(rest).len();
    }
    line.split_at(at)
}

/// `text` with no heading marks in front.
fn without_heading(text: &str) -> &str {
    match heading_level(text) {
        Some(_) => text.trim_start().trim_start_matches('#').trim_start(),
        None => text,
    }
}

/// `line` as a heading of `level` (1 to 6), or with no heading marks for 0.
pub fn set_heading(line: &str, level: u8) -> String {
    let (quote, text) = split_quote(line);
    let text = without_heading(text);
    if level == 0 {
        return format!("{quote}{text}");
    }
    let start = parse_line_prefix(text).map_or(0, |p| p.len);
    let marks = "#".repeat(level.into());
    format!("{quote}{marks} {}", text[start..].trim_start())
}

/// `lines` as a list of `kind`, or as plain lines when each is in such a list already.
/// Empty lines stay, unless there is nothing else.
pub fn toggle_list(lines: &[String], kind: ListKind) -> Vec<String> {
    let is_set = |line: &String| {
        let (_, text) = split_quote(line);
        match parse_line_prefix(text).map(|p| p.kind) {
            Some(PrefixKind::Bullet { .. }) => kind == ListKind::Bullets,
            Some(PrefixKind::Ordered { .. }) => kind == ListKind::Numbers,
            _ => false,
        }
    };
    let all_empty = lines.iter().all(|line| is_empty(line));
    let skip = |line: &String| is_empty(line) && !all_empty;
    let remove = lines.iter().filter(|line| !skip(line)).all(is_set);
    // The number that is next at each depth, the deepest last.
    let mut next: Vec<(usize, u64)> = Vec::new();
    let change = |line: &String| {
        if skip(line) {
            return line.clone();
        }
        let (quote, text) = split_quote(line);
        let text = without_heading(text);
        let start = parse_line_prefix(text).map_or(text.len() - text.trim_start().len(), |p| p.len);
        let depth = text.len() - text.trim_start().len();
        let (indent, body) = (&text[..depth], &text[start..]);
        if remove {
            return format!("{quote}{indent}{body}");
        }
        if kind == ListKind::Bullets {
            return format!("{quote}{indent}- {body}");
        }
        next.retain(|(at, _)| *at <= depth);
        let number = match next.last_mut() {
            Some((at, number)) if *at == depth => {
                *number += 1;
                *number
            }
            _ => {
                next.push((depth, 1));
                1
            }
        };
        format!("{quote}{indent}{number}. {body}")
    };
    lines.iter().map(change).collect()
}

/// `lines` in a quote, or out of it when all of them are in one.
pub fn toggle_quote(lines: &[String]) -> Vec<String> {
    let remove = lines.iter().all(|line| line.starts_with('>'));
    let change = |line: &String| match line.strip_prefix('>').filter(|_| remove) {
        Some(rest) => rest.strip_prefix(' ').unwrap_or(rest).to_string(),
        None if is_empty(line) && lines.len() > 1 => ">".to_string(),
        None => format!("> {line}"),
    };
    lines.iter().map(change).collect()
}

fn is_empty(line: &str) -> bool {
    split_quote(line).1.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(lines: &[&str], kind: ListKind) -> Vec<String> {
        let lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        toggle_list(&lines, kind)
    }

    fn quote(lines: &[&str]) -> Vec<String> {
        let lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        toggle_quote(&lines)
    }

    #[test]
    fn a_heading_replaces_the_marks_of_the_line() {
        for (line, level, want) in [
            ("Plan", 2, "## Plan"),
            ("# Plan", 3, "### Plan"),
            ("### Plan", 0, "Plan"),
            ("Plan", 0, "Plan"),
            ("- Plan", 1, "# Plan"),
            ("- Plan", 0, "- Plan"),
            ("> Plan", 1, "> # Plan"),
            ("> ## Plan", 0, "> Plan"),
            ("#tag", 1, "# #tag"),
            ("", 1, "# "),
            ("\u{e9}t\u{e9}", 6, "###### \u{e9}t\u{e9}"),
        ] {
            assert_eq!(set_heading(line, level), want, "{line:?} as {level}");
        }
    }

    #[test]
    fn a_list_goes_on_and_off_and_changes_its_kind() {
        use ListKind::{Bullets, Numbers};
        assert_eq!(list(&["a", "", "b"], Bullets), ["- a", "", "- b"]);
        assert_eq!(list(&["- a", "", "- b"], Bullets), ["a", "", "b"]);
        assert_eq!(list(&["- a", "b"], Bullets), ["- a", "- b"]);
        assert_eq!(list(&["- a", "- [ ] b"], Numbers), ["1. a", "2. b"]);
        assert_eq!(list(&["3. a", "4. b"], Numbers), ["a", "b"]);
        assert_eq!(list(&["# a"], Bullets), ["- a"]);
        assert_eq!(list(&["> a"], Bullets), ["> - a"]);
        assert_eq!(list(&[""], Bullets), ["- "]);
        assert_eq!(
            list(&["- a", "  - b", "  - c", "- d", "  - e"], Numbers),
            ["1. a", "  1. b", "  2. c", "2. d", "  1. e"]
        );
    }

    #[test]
    fn a_quote_takes_every_line() {
        assert_eq!(quote(&["a", "", "b"]), ["> a", ">", "> b"]);
        assert_eq!(quote(&["> a", ">", "> b"]), ["a", "", "b"]);
        assert_eq!(quote(&["> a", "b"]), ["> > a", "> b"]);
        assert_eq!(quote(&[""]), ["> "]);
    }
}
