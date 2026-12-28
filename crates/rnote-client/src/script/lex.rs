//! Splits TypeScript into tokens and pairs its brackets.

pub const MAX_NESTING_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokKind {
    Ident,
    Number,
    String,
    Template,
    TemplateHead,
    TemplateMid,
    TemplateTail,
    Regex,
    LineComment,
    BlockComment,
    Whitespace,
    Newline,
    Punct,
}

#[derive(Debug, Clone, Copy)]
pub struct Token {
    pub kind: TokKind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }

    pub fn is_trivia(self) -> bool {
        matches!(
            self.kind,
            TokKind::Whitespace | TokKind::Newline | TokKind::LineComment | TokKind::BlockComment
        )
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$' || !b.is_ascii()
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || !b.is_ascii()
}

/// True when a `/` after `tok` divides. `prev` is the token before it and `is_value` says the
/// same of that one.
fn is_value(tok: Token, prev: Option<Token>, is_value: bool, src: &str) -> bool {
    let before = prev.map_or("", |p| p.text(src));
    match (tok.kind, tok.text(src)) {
        (TokKind::Ident, _) if matches!(before, "." | "?.") => true,
        // `a! / b`, where TypeScript says that `a` is there. `if (a)!/b/.test(c)` is a "not".
        (TokKind::Punct, "!") => {
            is_value
                && prev.is_some_and(|p| p.end == tok.start)
                && (!matches!(before, ")" | "}") || src[tok.end..].starts_with(' '))
        }
        _ => !allows_regex_after(tok, src),
    }
}

fn allows_regex_after(tok: Token, src: &str) -> bool {
    match tok.kind {
        TokKind::Punct => !matches!(tok.text(src), ")" | "]" | "}" | "++" | "--"),
        TokKind::Ident => matches!(
            tok.text(src),
            "return"
                | "throw"
                | "case"
                | "default"
                | "typeof"
                | "void"
                | "delete"
                | "in"
                | "instanceof"
                | "of"
                | "await"
                | "yield"
                | "else"
                | "do"
                | "new"
                | "export"
        ),
        TokKind::TemplateHead | TokKind::TemplateMid => true,
        _ => false,
    }
}

fn scan_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        i += 1;
        if b == quote {
            break;
        }
    }
    i
}

fn scan_template_segment(bytes: &[u8], start: usize) -> (usize, bool) {
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'{') {
            return (i + 2, true);
        }
        i += 1;
        if b == b'`' {
            return (i, false);
        }
    }
    (i, false)
}

fn scan_regex(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    let mut in_class = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'[' {
            in_class = true;
        } else if b == b']' && in_class {
            in_class = false;
        } else if b == b'/' && !in_class {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            return i;
        } else if b == b'\n' || b == b'\r' {
            return i;
        }
        i += 1;
    }
    i
}

pub fn lex(src: &str) -> Vec<Token> {
    let bytes = src.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut last_sig: Option<Token> = None;
    let mut after_value = false;
    let mut brace_depth: usize = 0;
    let mut template_depths: Vec<usize> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        let start = i;
        let tok = if b == b'\n' {
            i += 1;
            Token {
                kind: TokKind::Newline,
                start,
                end: i,
            }
        } else if b == b'\r' {
            i += if bytes.get(i + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            Token {
                kind: TokKind::Newline,
                start,
                end: i,
            }
        } else if b == b' ' || b == b'\t' {
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            Token {
                kind: TokKind::Whitespace,
                start,
                end: i,
            }
        } else if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            Token {
                kind: TokKind::LineComment,
                start,
                end: i,
            }
        } else if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            Token {
                kind: TokKind::BlockComment,
                start,
                end: i,
            }
        } else if b == b'/' && !after_value {
            i = scan_regex(bytes, start);
            Token {
                kind: TokKind::Regex,
                start,
                end: i,
            }
        } else if b == b'\'' || b == b'"' {
            i = scan_quoted(bytes, start, b);
            Token {
                kind: TokKind::String,
                start,
                end: i,
            }
        } else if b == b'`' {
            let (end, has_expr) = scan_template_segment(bytes, start);
            i = end;
            if has_expr {
                template_depths.push(brace_depth);
                Token {
                    kind: TokKind::TemplateHead,
                    start,
                    end,
                }
            } else {
                Token {
                    kind: TokKind::Template,
                    start,
                    end,
                }
            }
        } else if b == b'}' && template_depths.last().copied() == Some(brace_depth) {
            template_depths.pop();
            let (end, has_expr) = scan_template_segment(bytes, start);
            i = end;
            if has_expr {
                template_depths.push(brace_depth);
                Token {
                    kind: TokKind::TemplateMid,
                    start,
                    end,
                }
            } else {
                Token {
                    kind: TokKind::TemplateTail,
                    start,
                    end,
                }
            }
        } else if b.is_ascii_digit()
            || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'.'
                    || ((bytes[i] == b'+' || bytes[i] == b'-')
                        && i > start
                        && (bytes[i - 1] == b'e' || bytes[i - 1] == b'E')))
            {
                i += 1;
            }
            Token {
                kind: TokKind::Number,
                start,
                end: i,
            }
        } else if is_ident_start(b) {
            let ch = src[i..].chars().next().expect("non-empty");
            i += ch.len_utf8();
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                let ch = src[i..].chars().next().expect("non-empty");
                i += ch.len_utf8();
            }
            Token {
                kind: TokKind::Ident,
                start,
                end: i,
            }
        } else {
            if b == b'{' {
                brace_depth += 1;
            } else if b == b'}' {
                brace_depth = brace_depth.saturating_sub(1);
            }
            let step = if (b == b'=' && bytes.get(i + 1) == Some(&b'>'))
                || (b == b'?' && bytes.get(i + 1) == Some(&b'?'))
                || (b == b'?'
                    && bytes.get(i + 1) == Some(&b'.')
                    && !bytes.get(i + 2).is_some_and(u8::is_ascii_digit))
                || ((b == b'+' || b == b'-') && bytes.get(i + 1) == Some(&b))
            {
                2
            } else if b == b'.'
                && bytes.get(i + 1) == Some(&b'.')
                && bytes.get(i + 2) == Some(&b'.')
            {
                3
            } else {
                1
            };
            i += step;
            Token {
                kind: TokKind::Punct,
                start,
                end: i,
            }
        };

        if !tok.is_trivia() {
            after_value = is_value(tok, last_sig, after_value, src);
            last_sig = Some(tok);
        }
        tokens.push(tok);
    }

    tokens
}

/// True when the last quote of `text` ends it.
pub fn closes(text: &str) -> bool {
    let quote = match text.chars().next() {
        Some('}') => '`',
        Some(quote) => quote,
        None => return false,
    };
    let slashes = |inner: &str| inner.len() - inner.trim_end_matches('\\').len();
    text.len() > 1
        && text
            .strip_suffix(quote)
            .is_some_and(|inner| slashes(inner) % 2 == 0)
}

pub fn next_sig(tokens: &[Token], mut i: usize) -> usize {
    while i < tokens.len() && tokens[i].is_trivia() {
        i += 1;
    }
    i
}

pub struct BracketTables {
    pub pair_end: Vec<usize>,
    pub angle_end: Vec<Option<usize>>,
}

pub fn is_adjacent_eq(tokens: &[Token], src: &str, idx: usize) -> bool {
    tokens.get(idx + 1).is_some_and(|n| {
        n.kind == TokKind::Punct && n.start == tokens[idx].end && n.text(src) == "="
    })
}

pub fn compute_bracket_tables(tokens: &[Token], src: &str) -> BracketTables {
    let n = tokens.len();
    let mut pair_end = vec![n; n];
    let mut angle_end = vec![None; n];
    let mut paren_stack = Vec::new();
    let mut bracket_stack = Vec::new();
    let mut brace_stack = Vec::new();
    let mut scope_angles: Vec<Vec<(usize, usize)>> = vec![Vec::new()];
    let mut overflow_scopes: usize = 0;

    for (i, t) in tokens.iter().enumerate() {
        if t.kind != TokKind::Punct {
            continue;
        }
        match t.text(src) {
            "(" => {
                paren_stack.push(i);
                if scope_angles.len() <= MAX_NESTING_DEPTH {
                    scope_angles.push(Vec::new());
                } else {
                    overflow_scopes += 1;
                }
            }
            "[" => {
                bracket_stack.push(i);
                if scope_angles.len() <= MAX_NESTING_DEPTH {
                    scope_angles.push(Vec::new());
                } else {
                    overflow_scopes += 1;
                }
            }
            "{" => {
                brace_stack.push(i);
                if scope_angles.len() <= MAX_NESTING_DEPTH {
                    scope_angles.push(Vec::new());
                } else {
                    overflow_scopes += 1;
                }
            }
            ")" => {
                if let Some(open) = paren_stack.pop() {
                    pair_end[open] = i + 1;
                }
                if overflow_scopes > 0 {
                    overflow_scopes -= 1;
                } else if scope_angles.len() > 1 {
                    scope_angles.pop();
                } else {
                    scope_angles[0].clear();
                }
            }
            "]" => {
                if let Some(open) = bracket_stack.pop() {
                    pair_end[open] = i + 1;
                }
                if overflow_scopes > 0 {
                    overflow_scopes -= 1;
                } else if scope_angles.len() > 1 {
                    scope_angles.pop();
                } else {
                    scope_angles[0].clear();
                }
            }
            "}" => {
                if let Some(open) = brace_stack.pop() {
                    pair_end[open] = i + 1;
                }
                if overflow_scopes > 0 {
                    overflow_scopes -= 1;
                } else if scope_angles.len() > 1 {
                    scope_angles.pop();
                } else {
                    scope_angles[0].clear();
                }
            }
            ";" => {
                if overflow_scopes == 0 {
                    scope_angles.last_mut().expect("non-empty").clear();
                }
            }
            "<" => {
                if overflow_scopes == 0 && !is_adjacent_eq(tokens, src, i) {
                    scope_angles.last_mut().expect("non-empty").push((i, 1));
                }
            }
            ">" => {
                if overflow_scopes == 0
                    && let Some((open, sub_depth)) =
                        scope_angles.last_mut().expect("non-empty").pop()
                {
                    if sub_depth <= MAX_NESTING_DEPTH {
                        angle_end[open] = Some(i + 1);
                    }
                    if let Some(parent) = scope_angles.last_mut().expect("non-empty").last_mut() {
                        parent.1 = parent.1.max(sub_depth + 1);
                    }
                }
            }
            _ => {}
        }
    }

    BracketTables {
        pair_end,
        angle_end,
    }
}

pub fn skip_balanced_pair(tables: &BracketTables, open_idx: usize) -> usize {
    tables
        .pair_end
        .get(open_idx)
        .copied()
        .unwrap_or(open_idx + 1)
}

pub fn skip_balanced_angles(tables: &BracketTables, open_idx: usize) -> Option<usize> {
    tables.angle_end.get(open_idx).copied().flatten()
}
