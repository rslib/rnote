use std::ops::Range;

/// Result of pressing Enter on a source line at a caret byte offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnterAction {
    Newline,
    Continue(String),
    ClearPrefix(usize),
}

/// Text replacement and resulting selection for formatting wrap/unwrap helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapEdit {
    pub replace: Range<usize>,
    pub text: String,
    pub select: Range<usize>,
}

/// Kind of inline completion trigger before the caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerKind {
    WikiLink,
    Tag,
    Slash,
    Callout,
    Cite,
}

/// Active inline completion trigger and its byte start on the current line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    pub kind: TriggerKind,
    pub start_col: usize,
    pub query: String,
}

pub enum PrefixKind<'a> {
    Task { bullet: u8 },
    Bullet { bullet: u8 },
    Ordered { next: u64 },
    Quote { prefix: &'a str },
}

pub struct LinePrefix<'a> {
    pub indent: &'a str,
    pub len: usize,
    pub kind: PrefixKind<'a>,
}

impl LinePrefix<'_> {
    /// The prefix of a new line like this one, with `number` or else the next one.
    pub fn again(&self, number: Option<u64>) -> String {
        let indent = self.indent;
        match self.kind {
            PrefixKind::Task { bullet } => format!("{indent}{} [ ] ", bullet as char),
            PrefixKind::Bullet { bullet } => format!("{indent}{} ", bullet as char),
            PrefixKind::Ordered { next } => format!("{indent}{}. ", number.unwrap_or(next)),
            PrefixKind::Quote { prefix } => format!("{indent}{prefix}"),
        }
    }
}

fn split_indent(line: &str) -> (&str, &str) {
    let indent_len = line
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    (&line[..indent_len], &line[indent_len..])
}

pub fn parse_line_prefix(line: &str) -> Option<LinePrefix<'_>> {
    let (indent, rest) = split_indent(line);
    let rb = rest.as_bytes();

    if rb.len() >= 2 && matches!(rb[0], b'-' | b'*' | b'+') && rb[1] == b' ' {
        if rb.len() >= 6 && matches!(&rb[2..6], b"[ ] " | b"[x] " | b"[X] ") {
            return Some(LinePrefix {
                indent,
                len: indent.len() + 6,
                kind: PrefixKind::Task { bullet: rb[0] },
            });
        }
        return Some(LinePrefix {
            indent,
            len: indent.len() + 2,
            kind: PrefixKind::Bullet { bullet: rb[0] },
        });
    }

    let digits_len = rb.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits_len > 0
        && rb.get(digits_len..digits_len + 2) == Some(b". ")
        && let Ok(n) = rest[..digits_len].parse::<u64>()
    {
        return Some(LinePrefix {
            indent,
            len: indent.len() + digits_len + 2,
            kind: PrefixKind::Ordered {
                next: n.saturating_add(1),
            },
        });
    }

    let mut q_len = 0;
    while rest[q_len..].starts_with("> ") {
        q_len += 2;
    }
    if q_len > 0 {
        return Some(LinePrefix {
            indent,
            len: indent.len() + q_len,
            kind: PrefixKind::Quote {
                prefix: &rest[..q_len],
            },
        });
    }

    None
}

/// Computes list/quote continuation or prefix clearing for Enter at `col_byte`.
pub fn smart_enter(line: &str, col_byte: usize) -> EnterAction {
    let col = line.floor_char_boundary(col_byte.min(line.len()));
    let Some(p) = parse_line_prefix(line) else {
        return EnterAction::Newline;
    };
    if col < p.len {
        return EnterAction::Newline;
    }
    if line[p.len..].trim().is_empty() {
        return EnterAction::ClearPrefix(p.len);
    }
    EnterAction::Continue(p.again(None))
}

/// Returns `true` for bullet, task, and ordered list lines.
pub fn is_list_line(line: &str) -> bool {
    matches!(
        parse_line_prefix(line).map(|p| p.kind),
        Some(PrefixKind::Task { .. } | PrefixKind::Bullet { .. } | PrefixKind::Ordered { .. })
    )
}

/// Returns how many leading bytes to remove when outdenting a line.
pub fn outdent_bytes(line: &str) -> usize {
    if line.starts_with('\t') {
        1
    } else if line.starts_with("  ") {
        2
    } else if line.starts_with(' ') {
        1
    } else {
        0
    }
}

fn clamp_range(doc: &str, sel: Range<usize>) -> Range<usize> {
    let a = doc.floor_char_boundary(sel.start.min(doc.len()));
    let b = doc.floor_char_boundary(sel.end.min(doc.len()));
    if a <= b { a..b } else { b..a }
}

/// Toggles inline formatting `mark` around `sel`, or inserts a pair at an empty caret.
pub fn toggle_wrap(doc: &str, sel: Range<usize>, mark: &str) -> WrapEdit {
    let sel = clamp_range(doc, sel);
    let m = mark.len();
    let selected = &doc[sel.clone()];
    if m == 0 {
        return WrapEdit {
            replace: sel.clone(),
            text: selected.to_string(),
            select: sel,
        };
    }

    let single_same = |s: &str| {
        m == 1 && {
            let ch = mark.as_bytes()[0];
            s.as_bytes().first() == Some(&ch)
        }
    };
    let single_same_back = |s: &str| {
        m == 1 && {
            let ch = mark.as_bytes()[0];
            s.as_bytes().last() == Some(&ch)
        }
    };

    if !sel.is_empty()
        && doc[..sel.start].ends_with(mark)
        && doc[sel.end..].starts_with(mark)
        && !single_same_back(&doc[..sel.start - m])
        && !single_same(&doc[sel.end + m..])
    {
        return WrapEdit {
            replace: (sel.start - m)..(sel.end + m),
            text: selected.to_string(),
            select: (sel.start - m)..(sel.end - m),
        };
    }

    if !sel.is_empty()
        && selected.len() >= 2 * m
        && selected.starts_with(mark)
        && selected.ends_with(mark)
        && !single_same(&selected[m..])
        && !single_same_back(&selected[..selected.len() - m])
    {
        return WrapEdit {
            replace: sel.clone(),
            text: selected[m..selected.len() - m].to_string(),
            select: sel.start..(sel.end - 2 * m),
        };
    }

    WrapEdit {
        replace: sel.clone(),
        text: format!("{mark}{selected}{mark}"),
        select: (sel.start + m)..(sel.end + m),
    }
}

/// Wraps `sel` as a Markdown link `[text](url)` or `[](url)` depending on its content.
pub fn wrap_link(doc: &str, sel: Range<usize>) -> WrapEdit {
    let sel = clamp_range(doc, sel);
    let selected = &doc[sel.clone()];
    if selected.starts_with("http://") || selected.starts_with("https://") {
        let caret = sel.start + 1;
        return WrapEdit {
            replace: sel,
            text: format!("[]({selected})"),
            select: caret..caret,
        };
    }

    if !sel.is_empty() {
        let url_start = sel.end + 3;
        return WrapEdit {
            replace: sel,
            text: format!("[{selected}](url)"),
            select: url_start..(url_start + 3),
        };
    }

    let caret = sel.start + 1;
    WrapEdit {
        replace: sel,
        text: "[](url)".to_string(),
        select: caret..caret,
    }
}

/// Cycles task checkbox state or converts a bullet/plain line into an unchecked task.
pub fn toggle_task_prefix(line: &str) -> String {
    let (indent, rest) = split_indent(line);
    let rb = rest.as_bytes();
    if rb.len() >= 5
        && matches!(rb[0], b'-' | b'*' | b'+')
        && rb[1] == b' '
        && matches!(&rb[2..5], b"[ ]" | b"[x]" | b"[X]")
        && rb.get(5).is_none_or(|&b| b == b' ')
    {
        let next = if rb[3] == b' ' { 'x' } else { ' ' };
        return format!("{indent}{} [{next}]{}", rb[0] as char, &rest[5..]);
    }

    if let Some(p) = parse_line_prefix(line)
        && let PrefixKind::Bullet { bullet } = p.kind
    {
        return format!("{indent}{} [ ] {}", bullet as char, &line[p.len..]);
    }

    format!("{indent}- [ ] {rest}")
}

/// Returns the matching closing delimiter for auto-closing pair keys.
pub fn closing_pair(open: &str) -> Option<&'static str> {
    match open {
        "(" => Some(")"),
        "[" => Some("]"),
        "{" => Some("}"),
        "\"" => Some("\""),
        "`" => Some("`"),
        _ => None,
    }
}

/// Returns `true` when typing an opening pair before `next_char` should auto-close it.
pub fn should_auto_close(next_char: Option<char>) -> bool {
    match next_char {
        None => true,
        Some(c) => c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | '.' | ';' | ':'),
    }
}

/// Returns `true` when `prev` and `next` form an empty auto-closed pair.
pub fn is_empty_pair(prev: Option<char>, next: Option<char>) -> bool {
    matches!(
        (prev, next),
        (Some('('), Some(')'))
            | (Some('['), Some(']'))
            | (Some('{'), Some('}'))
            | (Some('"'), Some('"'))
            | (Some('`'), Some('`'))
    )
}

fn prefix_trigger(
    line: &str,
    trigger: char,
    is_query_char: impl Fn(char) -> bool,
    may_precede: impl Fn(char) -> bool,
) -> Option<(usize, &str)> {
    let query_start = line
        .char_indices()
        .rev()
        .find(|&(_, c)| !is_query_char(c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    if !line[..query_start].ends_with(trigger) {
        return None;
    }
    let start_col = query_start - trigger.len_utf8();
    let preceded_ok = line[..start_col]
        .chars()
        .next_back()
        .is_none_or(may_precede);
    preceded_ok.then_some((start_col, &line[query_start..]))
}

/// Detects `> [!kind` before the caret: the `[!` that opens a callout header and its query.
fn callout_trigger(line: &str) -> Option<Trigger> {
    let mut rest = line.trim_start();
    if !rest.starts_with('>') {
        return None;
    }
    while let Some(r) = rest.strip_prefix('>') {
        rest = r.trim_start_matches(' ');
    }
    let query = rest.strip_prefix("[!")?;
    query
        .bytes()
        .all(|b| b.is_ascii_alphabetic())
        .then(|| Trigger {
            kind: TriggerKind::Callout,
            start_col: line.len() - rest.len(),
            query: query.to_string(),
        })
}

/// Detects an active wiki-link, citation, tag, slash or callout completion trigger before
/// the caret.
pub fn detect_trigger(line_before_caret: &str) -> Option<Trigger> {
    if let Some(t) = callout_trigger(line_before_caret) {
        return Some(t);
    }
    if let Some(open) = line_before_caret.rfind("[[") {
        let after = &line_before_caret[open + 2..];
        if !after.contains("]]") && !after.contains('\n') {
            return Some(Trigger {
                kind: TriggerKind::WikiLink,
                start_col: open,
                query: after.to_string(),
            });
        }
    }

    if let Some((start_col, query)) = prefix_trigger(
        line_before_caret,
        '@',
        |c| !(c.is_whitespace() || matches!(c, '@' | ']' | ';' | ',' | '{' | '}')),
        |c| c.is_whitespace() || matches!(c, '(' | '[' | ';' | '-'),
    ) {
        return Some(Trigger {
            kind: TriggerKind::Cite,
            start_col,
            query: query.to_string(),
        });
    }

    if let Some((start_col, query)) = prefix_trigger(
        line_before_caret,
        '#',
        |c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'),
        char::is_whitespace,
    ) {
        return Some(Trigger {
            kind: TriggerKind::Tag,
            start_col,
            query: query.to_string(),
        });
    }

    if let Some((start_col, query)) = prefix_trigger(
        line_before_caret,
        '/',
        |c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'),
        char::is_whitespace,
    ) {
        return Some(Trigger {
            kind: TriggerKind::Slash,
            start_col,
            query: query.to_string(),
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply_wrap(doc: &str, edit: &WrapEdit) -> String {
        let mut out = String::with_capacity(doc.len() + edit.text.len());
        out.push_str(&doc[..edit.replace.start]);
        out.push_str(&edit.text);
        out.push_str(&doc[edit.replace.end..]);
        out
    }

    #[test]
    fn smart_enter_continues_and_clears_bullets() {
        assert_eq!(
            smart_enter("- hello", 7),
            EnterAction::Continue("- ".to_string())
        );
        assert_eq!(
            smart_enter("  * hello", 9),
            EnterAction::Continue("  * ".to_string())
        );
        assert_eq!(
            smart_enter("\t+ hello", 8),
            EnterAction::Continue("\t+ ".to_string())
        );
        assert_eq!(smart_enter("- ", 2), EnterAction::ClearPrefix(2));
        assert_eq!(smart_enter("  *   ", 4), EnterAction::ClearPrefix(4));
        assert_eq!(smart_enter("- hello", 1), EnterAction::Newline);
        assert_eq!(smart_enter("plain", 5), EnterAction::Newline);
        assert_eq!(smart_enter("-no-space", 9), EnterAction::Newline);
    }

    #[test]
    fn smart_enter_tasks_always_continue_unchecked() {
        assert_eq!(
            smart_enter("- [ ] todo", 10),
            EnterAction::Continue("- [ ] ".to_string())
        );
        assert_eq!(
            smart_enter("  - [x] done", 12),
            EnterAction::Continue("  - [ ] ".to_string())
        );
        assert_eq!(
            smart_enter("* [X] done", 10),
            EnterAction::Continue("* [ ] ".to_string())
        );
        assert_eq!(
            smart_enter("+ [ ] todo", 6),
            EnterAction::Continue("+ [ ] ".to_string())
        );
        assert_eq!(smart_enter("  - [ ] ", 8), EnterAction::ClearPrefix(8));
        assert_eq!(smart_enter("  - [x]  ", 8), EnterAction::ClearPrefix(8));
        assert_eq!(smart_enter("- [ ] todo", 4), EnterAction::Newline);
    }

    #[test]
    fn smart_enter_ordered_and_quotes() {
        assert_eq!(
            smart_enter("1. first", 8),
            EnterAction::Continue("2. ".to_string())
        );
        assert_eq!(
            smart_enter("  12. twelfth", 13),
            EnterAction::Continue("  13. ".to_string())
        );
        assert_eq!(
            smart_enter(&format!("{}. max", u64::MAX), 25),
            EnterAction::Continue(format!("{}. ", u64::MAX))
        );
        assert_eq!(smart_enter("3. ", 3), EnterAction::ClearPrefix(3));
        assert_eq!(smart_enter("3. item", 2), EnterAction::Newline);

        assert_eq!(
            smart_enter("> quote", 7),
            EnterAction::Continue("> ".to_string())
        );
        assert_eq!(
            smart_enter("  > > nested", 12),
            EnterAction::Continue("  > > ".to_string())
        );
        assert_eq!(smart_enter("> > ", 4), EnterAction::ClearPrefix(4));
        assert_eq!(smart_enter("> quote", 1), EnterAction::Newline);
        assert_eq!(smart_enter("> > quote", 2), EnterAction::Newline);
    }

    #[test]
    fn smart_enter_utf8_boundary_clamping() {
        let line = "- café";
        // 'é' occupies bytes 5..7; col_byte 6 is mid-char and clamps to 5 (>= 2).
        assert_eq!(
            smart_enter(line, 6),
            EnterAction::Continue("- ".to_string())
        );
        assert_eq!(
            smart_enter(line, 999),
            EnterAction::Continue("- ".to_string())
        );

        let mid_prefix = "é";
        assert_eq!(smart_enter(mid_prefix, 1), EnterAction::Newline);
    }

    #[test]
    fn list_line_and_outdent_bytes() {
        assert!(is_list_line("- item"));
        assert!(is_list_line("  * item"));
        assert!(is_list_line("\t+ item"));
        assert!(is_list_line("- [ ] task"));
        assert!(is_list_line("  * [x] task"));
        assert!(is_list_line("  + [X] task"));
        assert!(is_list_line("1. ordered"));
        assert!(is_list_line("  42. "));
        assert!(!is_list_line("> quote"));
        assert!(!is_list_line("-no-space"));
        assert!(!is_list_line("1.no-space"));
        assert!(!is_list_line("plain"));

        assert_eq!(outdent_bytes("\tfoo"), 1);
        assert_eq!(outdent_bytes("  foo"), 2);
        assert_eq!(outdent_bytes("    foo"), 2);
        assert_eq!(outdent_bytes(" foo"), 1);
        assert_eq!(outdent_bytes(" \tfoo"), 1);
        assert_eq!(outdent_bytes("foo"), 0);
        assert_eq!(outdent_bytes(""), 0);
    }

    #[test]
    fn toggle_wrap_all_marks_and_utf8() {
        let doc = "hello world";
        let edit = toggle_wrap(doc, 6..11, "**");
        assert_eq!(apply_wrap(doc, &edit), "hello **world**");
        assert_eq!(edit.select, 8..13);

        // Unwrap when wrapped immediately outside.
        let wrapped = "hello **world**";
        let edit = toggle_wrap(wrapped, 8..13, "**");
        assert_eq!(apply_wrap(wrapped, &edit), "hello world");
        assert_eq!(edit.select, 6..11);

        // Unwrap when selection includes the marks.
        let edit = toggle_wrap(wrapped, 6..15, "**");
        assert_eq!(apply_wrap(wrapped, &edit), "hello world");
        assert_eq!(edit.select, 6..11);

        // Empty selection inserts pair with caret in the middle.
        for mark in ["**", "*", "`", "~~", "=="] {
            let edit = toggle_wrap("ab", 1..1, mark);
            assert_eq!(apply_wrap("ab", &edit), format!("a{mark}{mark}b"));
            assert_eq!(edit.select, (1 + mark.len())..(1 + mark.len()));

            let wrapped_word = format!("x {mark}word{mark} y");
            let edit = toggle_wrap(&wrapped_word, (2 + mark.len())..(6 + mark.len()), mark);
            assert_eq!(apply_wrap(&wrapped_word, &edit), "x word y");
            assert_eq!(edit.select, 2..6);
        }

        // UTF-8 multi-byte characters adjacent to selection and inside selection.
        let utf8 = "héllo **wörld**!";
        let w_start = utf8.find("wörld").unwrap();
        let w_end = w_start + "wörld".len();
        let edit = toggle_wrap(utf8, w_start..w_end, "**");
        assert_eq!(apply_wrap(utf8, &edit), "héllo wörld!");
        assert_eq!(&apply_wrap(utf8, &edit)[edit.select.clone()], "wörld");

        // Multi-byte char just before selection must not panic when checking outer mark.
        let edge = "éhi";
        let edit = toggle_wrap(edge, 2..3, "**");
        assert_eq!(apply_wrap(edge, &edit), "é**h**i");
        assert_eq!(edit.select, 4..5);

        // Mid-char and inverted selection bounds clamp safely without panicking.
        // "café": c(0), a(1), f(2), é(3..5).
        let edit = toggle_wrap("café", Range { start: 4, end: 2 }, "*");
        assert_eq!(apply_wrap("café", &edit), "ca*f*é");
        let edit = toggle_wrap("café", Range { start: 5, end: 4 }, "*");
        assert_eq!(apply_wrap("café", &edit), "caf*é*");
    }

    #[test]
    fn wrap_link_cases() {
        let doc = "see https://example.com here";
        let start = "see ".len();
        let end = start + "https://example.com".len();
        let edit = wrap_link(doc, start..end);
        assert_eq!(apply_wrap(doc, &edit), "see [](https://example.com) here");
        assert_eq!(edit.select, (start + 1)..(start + 1));

        let doc = "see http://example.com";
        let edit = wrap_link(doc, 4..doc.len());
        assert_eq!(apply_wrap(doc, &edit), "see [](http://example.com)");
        assert_eq!(edit.select, 5..5);

        let doc = "click café now";
        let s = "click ".len();
        let e = s + "café".len();
        let edit = wrap_link(doc, s..e);
        assert_eq!(apply_wrap(doc, &edit), "click [café](url) now");
        let after = apply_wrap(doc, &edit);
        assert_eq!(&after[edit.select.clone()], "url");

        let edit = wrap_link("ab", 1..1);
        assert_eq!(apply_wrap("ab", &edit), "a[](url)b");
        assert_eq!(edit.select, 2..2);
    }

    #[test]
    fn toggle_task_prefix_cases() {
        assert_eq!(toggle_task_prefix("- [ ] rest"), "- [x] rest");
        assert_eq!(toggle_task_prefix("- [x] rest"), "- [ ] rest");
        assert_eq!(toggle_task_prefix("- [X] rest"), "- [ ] rest");
        assert_eq!(toggle_task_prefix("- [ ]"), "- [x]");
        assert_eq!(toggle_task_prefix("  * [ ] rest"), "  * [x] rest");
        assert_eq!(toggle_task_prefix("\t+ [x] rest"), "\t+ [ ] rest");
        assert_eq!(toggle_task_prefix("- rest"), "- [ ] rest");
        assert_eq!(toggle_task_prefix("  * rest"), "  * [ ] rest");
        assert_eq!(toggle_task_prefix("+ rest"), "+ [ ] rest");
        assert_eq!(toggle_task_prefix("  plain"), "  - [ ] plain");
        assert_eq!(toggle_task_prefix(""), "- [ ] ");
    }

    #[test]
    fn auto_close_pair_helpers() {
        assert_eq!(closing_pair("("), Some(")"));
        assert_eq!(closing_pair("["), Some("]"));
        assert_eq!(closing_pair("{"), Some("}"));
        assert_eq!(closing_pair("\""), Some("\""));
        assert_eq!(closing_pair("`"), Some("`"));
        assert_eq!(closing_pair("<"), None);

        assert!(should_auto_close(None));
        assert!(should_auto_close(Some(' ')));
        assert!(should_auto_close(Some('\t')));
        for c in [')', ']', '}', ',', '.', ';', ':'] {
            assert!(should_auto_close(Some(c)));
        }
        assert!(!should_auto_close(Some('a')));
        assert!(!should_auto_close(Some('(')));

        assert!(is_empty_pair(Some('('), Some(')')));
        assert!(is_empty_pair(Some('['), Some(']')));
        assert!(is_empty_pair(Some('{'), Some('}')));
        assert!(is_empty_pair(Some('"'), Some('"')));
        assert!(is_empty_pair(Some('`'), Some('`')));
        assert!(!is_empty_pair(Some('('), Some(']')));
        assert!(!is_empty_pair(None, Some(')')));
        assert!(!is_empty_pair(Some('('), None));
    }

    #[test]
    fn detect_trigger_cases() {
        assert_eq!(detect_trigger(""), None);
        assert_eq!(
            detect_trigger("see [[Note"),
            Some(Trigger {
                kind: TriggerKind::WikiLink,
                start_col: 4,
                query: "Note".to_string(),
            })
        );
        assert_eq!(
            detect_trigger("![[café"),
            Some(Trigger {
                kind: TriggerKind::WikiLink,
                start_col: 1,
                query: "café".to_string(),
            })
        );
        assert_eq!(
            detect_trigger("[[a]] and [["),
            Some(Trigger {
                kind: TriggerKind::WikiLink,
                start_col: 10,
                query: String::new(),
            })
        );
        assert_eq!(
            detect_trigger("[[open #tag"),
            Some(Trigger {
                kind: TriggerKind::WikiLink,
                start_col: 0,
                query: "open #tag".to_string(),
            })
        );
        assert_eq!(detect_trigger("[[done]]"), None);
        assert_eq!(detect_trigger("[[open\nnext"), None);

        assert_eq!(
            detect_trigger("#"),
            Some(Trigger {
                kind: TriggerKind::Tag,
                start_col: 0,
                query: String::new(),
            })
        );
        assert_eq!(
            detect_trigger("work #proj/sub_1-a"),
            Some(Trigger {
                kind: TriggerKind::Tag,
                start_col: 5,
                query: "proj/sub_1-a".to_string(),
            })
        );
        assert_eq!(
            detect_trigger("\t#café"),
            Some(Trigger {
                kind: TriggerKind::Tag,
                start_col: 1,
                query: "café".to_string(),
            })
        );
        assert_eq!(detect_trigger("##"), None);
        assert_eq!(detect_trigger("## heading"), None);
        assert_eq!(detect_trigger("# heading"), None);
        assert_eq!(detect_trigger("foo#bar"), None);
        assert_eq!(detect_trigger("#tag "), None);

        assert_eq!(
            detect_trigger("/"),
            Some(Trigger {
                kind: TriggerKind::Slash,
                start_col: 0,
                query: String::new(),
            })
        );
        assert_eq!(
            detect_trigger("  /todo-1_a"),
            Some(Trigger {
                kind: TriggerKind::Slash,
                start_col: 2,
                query: "todo-1_a".to_string(),
            })
        );
        assert_eq!(detect_trigger("https://"), None);
        assert_eq!(detect_trigger("https://example"), None);
        assert_eq!(detect_trigger("a/b"), None);
        assert_eq!(detect_trigger("/cmd "), None);
        assert_eq!(detect_trigger("/café"), None);
    }

    #[test]
    fn detects_callout_and_note_embed_triggers() {
        let callout = |start_col: usize, query: &str| {
            Some(Trigger {
                kind: TriggerKind::Callout,
                start_col,
                query: query.to_string(),
            })
        };
        assert_eq!(detect_trigger("> [!"), callout(2, ""));
        assert_eq!(detect_trigger("> [!ti"), callout(2, "ti"));
        assert_eq!(detect_trigger(">[!Warn"), callout(1, "Warn"));
        assert_eq!(detect_trigger("  > [!n"), callout(4, "n"));
        assert_eq!(detect_trigger("> > [!c"), callout(4, "c"));
        assert_eq!(detect_trigger("> [!tip] "), None);
        assert_eq!(detect_trigger("> [!tip]"), None);
        assert_eq!(detect_trigger("[!tip"), None);
        assert_eq!(detect_trigger("> [!ti1"), None);
        assert_eq!(detect_trigger("> text [!ti"), None);

        assert_eq!(
            detect_trigger("![[plan"),
            Some(Trigger {
                kind: TriggerKind::WikiLink,
                start_col: 1,
                query: "plan".to_string(),
            })
        );
    }

    #[test]
    fn an_at_starts_a_citation_only_where_one_can_start() {
        let cite = |line: &str| {
            detect_trigger(line)
                .filter(|t| t.kind == TriggerKind::Cite)
                .map(|t| (t.start_col, t.query))
        };
        for (line, col, query) in [
            ("@", 0, ""),
            ("see @smi", 4, "smi"),
            ("(@a", 1, "a"),
            ("[@a", 1, "a"),
            ("[@a; @b:c/d.e", 5, "b:c/d.e"),
            ("[-@a", 2, "a"),
            ("\t@é", 1, "é"),
        ] {
            assert_eq!(cite(line), Some((col, query.to_string())), "{line}");
        }
        for line in [
            "a@b", "mail me@", "@a ", "@a]", "@a;", "@a,", "@{a", "@a}", "@@", "[[@a",
        ] {
            assert_eq!(cite(line), None, "{line}");
        }
        assert_eq!(detect_trigger("[[@a").unwrap().kind, TriggerKind::WikiLink);
        assert_eq!(detect_trigger("@a #t").unwrap().kind, TriggerKind::Tag);
        assert_eq!(detect_trigger("@a /t").unwrap().kind, TriggerKind::Slash);
    }
}
