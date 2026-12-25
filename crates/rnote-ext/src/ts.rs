// Adapted from crates/rnote-core/src/config.rs to preserve ES module exports
// while stripping TypeScript annotations and type-only imports.

const MAX_NESTING_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokKind {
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
struct Token {
    kind: TokKind,
    start: usize,
    end: usize,
}

impl Token {
    fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }

    fn is_trivia(self) -> bool {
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

fn allows_regex_after(prev: Option<Token>, src: &str) -> bool {
    let Some(tok) = prev else {
        return true;
    };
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

fn lex(src: &str) -> Vec<Token> {
    let bytes = src.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut last_sig: Option<Token> = None;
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
        } else if b == b'/' && allows_regex_after(last_sig, src) {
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
            last_sig = Some(tok);
        }
        tokens.push(tok);
    }

    tokens
}

fn next_sig(tokens: &[Token], mut i: usize) -> usize {
    while i < tokens.len() && tokens[i].is_trivia() {
        i += 1;
    }
    i
}

struct BracketTables {
    pair_end: Vec<usize>,
    angle_end: Vec<Option<usize>>,
}

fn is_adjacent_eq(tokens: &[Token], src: &str, idx: usize) -> bool {
    tokens.get(idx + 1).is_some_and(|n| {
        n.kind == TokKind::Punct && n.start == tokens[idx].end && n.text(src) == "="
    })
}

fn is_adjacent_op(tokens: &[Token], src: &str, idx: usize) -> bool {
    let Some(next) = tokens.get(idx + 1) else {
        return false;
    };
    let cur = tokens[idx];
    if cur.kind != TokKind::Punct || next.kind != TokKind::Punct || cur.end != next.start {
        return false;
    }
    matches!(
        (cur.text(src), next.text(src)),
        ("&", "&") | ("|", "|") | ("=", "=") | ("!", "=") | ("<", "=") | (">", "=")
    )
}

fn compute_bracket_tables(tokens: &[Token], src: &str) -> BracketTables {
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

fn skip_balanced_pair(tables: &BracketTables, open_idx: usize) -> usize {
    tables
        .pair_end
        .get(open_idx)
        .copied()
        .unwrap_or(open_idx + 1)
}

fn skip_balanced_angles(tables: &BracketTables, open_idx: usize) -> Option<usize> {
    tables.angle_end.get(open_idx).copied().flatten()
}

fn looks_like_type_args(
    tokens: &[Token],
    src: &str,
    tables: &BracketTables,
    open_idx: usize,
) -> Option<usize> {
    let end = skip_balanced_angles(tables, open_idx)?;
    if let Some(next_tok) = tokens.get(open_idx + 1)
        && next_tok.kind == TokKind::Punct
        && next_tok.start == tokens[open_idx].end
        && next_tok.text(src) == "<"
    {
        let inner_end = skip_balanced_angles(tables, open_idx + 1)?;
        let after_inner = next_sig(tokens, inner_end);
        if after_inner >= end - 1 || tokens[after_inner].text(src) != "(" {
            return None;
        }
    }
    let inner = &tokens[open_idx + 1..end - 1];
    if !inner.iter().any(|t| !t.is_trivia()) {
        return None;
    }
    let mut paren = 0usize;
    let mut brace = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;
    let mut saw_extends_at_top = false;

    for (offset, t) in inner.iter().enumerate() {
        let k = open_idx + 1 + offset;
        if is_adjacent_op(tokens, src, k) {
            return None;
        }
        match t.kind {
            TokKind::Number | TokKind::Regex => return None,
            TokKind::Ident => {
                if brace == 0
                    && matches!(
                        t.text(src),
                        "return"
                            | "throw"
                            | "if"
                            | "else"
                            | "for"
                            | "while"
                            | "do"
                            | "switch"
                            | "case"
                            | "break"
                            | "continue"
                            | "try"
                            | "catch"
                            | "finally"
                            | "var"
                            | "let"
                            | "const"
                            | "delete"
                            | "await"
                            | "yield"
                            | "instanceof"
                    )
                {
                    return None;
                }
                if t.text(src) == "extends" && paren + brace + bracket + angle == 0 {
                    saw_extends_at_top = true;
                }
            }
            TokKind::Punct => match t.text(src) {
                "(" => paren += 1,
                ")" => paren = paren.saturating_sub(1),
                "{" => brace += 1,
                "}" => brace = brace.saturating_sub(1),
                "[" => bracket += 1,
                "]" => bracket = bracket.saturating_sub(1),
                "<" if paren + brace + bracket == 0 => angle += 1,
                ">" if paren + brace + bracket == 0 => angle = angle.saturating_sub(1),
                "++" | "--" | "??" | "?." => return None,
                "+" | "-" | "*" | "/" | "%" | "!" | "=" | "^" | "~" if brace == 0 => {
                    return None;
                }
                ";" if paren + brace + bracket + angle == 0 => return None,
                "?" | ":" if paren + brace + bracket + angle == 0 && !saw_extends_at_top => {
                    return None;
                }
                _ => {}
            },
            _ => {}
        }
        if paren + brace + bracket + angle > MAX_NESTING_DEPTH {
            return None;
        }
    }
    Some(end)
}

fn skip_type(
    tokens: &[Token],
    src: &str,
    tables: &BracketTables,
    start: usize,
    stop_on_arrow: bool,
    stop_on_open_brace: bool,
) -> usize {
    let mut i = next_sig(tokens, start);
    let mut cond_ternary = 0usize;

    if i < tokens.len()
        && tokens[i].kind == TokKind::Punct
        && matches!(tokens[i].text(src), "|" | "&")
    {
        i = next_sig(tokens, i + 1);
    }

    loop {
        while i < tokens.len()
            && tokens[i].kind == TokKind::Ident
            && matches!(
                tokens[i].text(src),
                "readonly" | "keyof" | "typeof" | "infer" | "unique" | "asserts"
            )
        {
            i = next_sig(tokens, i + 1);
        }

        if i >= tokens.len() {
            return start;
        }

        let t = tokens[i];
        let mut end = match t.kind {
            TokKind::Ident | TokKind::String | TokKind::Number | TokKind::Template => i + 1,
            TokKind::Punct if matches!(t.text(src), "(" | "[" | "{") => {
                skip_balanced_pair(tables, i)
            }
            TokKind::Punct if t.text(src) == "<" => {
                let after = skip_balanced_angles(tables, i).unwrap_or(i + 1);
                let next = next_sig(tokens, after);
                if next < tokens.len() && tokens[next].text(src) == "(" {
                    skip_balanced_pair(tables, next)
                } else {
                    after
                }
            }
            _ => return start,
        };

        loop {
            let next = next_sig(tokens, end);
            if next >= tokens.len() {
                break;
            }
            let nt = tokens[next];
            if nt.kind == TokKind::Punct && nt.text(src) == "." {
                let after_dot = next_sig(tokens, next + 1);
                if after_dot < tokens.len() && tokens[after_dot].kind == TokKind::Ident {
                    end = after_dot + 1;
                    continue;
                }
            } else if nt.kind == TokKind::Punct && nt.text(src) == "<" {
                if let Some(after) = skip_balanced_angles(tables, next) {
                    end = after;
                    continue;
                }
            } else if nt.kind == TokKind::Punct && nt.text(src) == "[" {
                end = skip_balanced_pair(tables, next);
                continue;
            }
            break;
        }

        let next = next_sig(tokens, end);
        if next >= tokens.len() {
            return end;
        }
        let nt = tokens[next];
        if nt.kind == TokKind::Punct {
            let txt = nt.text(src);
            if txt == "|" || txt == "&" {
                i = next_sig(tokens, next + 1);
                continue;
            }
            if txt == "=>" && !stop_on_arrow {
                i = next_sig(tokens, next + 1);
                continue;
            }
            if txt == "?" && cond_ternary > 0 {
                cond_ternary -= 1;
                i = next_sig(tokens, next + 1);
                continue;
            }
            if txt == ":" && cond_ternary > 0 {
                i = next_sig(tokens, next + 1);
                continue;
            }
            if txt == "{" && stop_on_open_brace {
                return end;
            }
        } else if nt.kind == TokKind::Ident && nt.text(src) == "extends" {
            cond_ternary += 1;
            i = next_sig(tokens, next + 1);
            continue;
        } else if nt.kind == TokKind::Ident && nt.text(src) == "is" && !stop_on_arrow {
            i = next_sig(tokens, next + 1);
            continue;
        }

        return end;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Paren { ternary: usize },
    Bracket { ternary: usize },
    Brace { ternary: usize },
    Destructure,
    Params { in_default: bool, has_arrow: bool },
}

fn is_control_keyword(s: &str) -> bool {
    matches!(
        s,
        "if" | "for"
            | "while"
            | "switch"
            | "catch"
            | "with"
            | "return"
            | "throw"
            | "typeof"
            | "void"
            | "delete"
            | "await"
            | "yield"
            | "new"
            | "case"
            | "else"
            | "do"
    )
}

fn can_end_expr(tok: Option<Token>, src: &str) -> bool {
    let Some(t) = tok else {
        return false;
    };
    match t.kind {
        TokKind::Number
        | TokKind::String
        | TokKind::Template
        | TokKind::TemplateTail
        | TokKind::Regex => true,
        TokKind::Punct => matches!(t.text(src), ")" | "]" | "}" | "++" | "--"),
        TokKind::Ident => !matches!(
            t.text(src),
            "import"
                | "from"
                | "export"
                | "default"
                | "const"
                | "let"
                | "var"
                | "function"
                | "class"
                | "return"
                | "throw"
                | "typeof"
                | "void"
                | "delete"
                | "in"
                | "instanceof"
                | "of"
                | "await"
                | "yield"
                | "new"
                | "else"
                | "do"
                | "case"
                | "if"
                | "while"
                | "for"
                | "switch"
                | "catch"
                | "interface"
                | "type"
        ),
        _ => false,
    }
}

fn can_end_expr_for_type_args(tok: Option<Token>, src: &str) -> bool {
    let Some(t) = tok else {
        return false;
    };
    match t.kind {
        TokKind::Ident => {
            can_end_expr(Some(t), src)
                && !matches!(
                    t.text(src),
                    "true" | "false" | "null" | "undefined" | "this" | "super"
                )
        }
        TokKind::Punct => matches!(t.text(src), ")" | "]"),
        _ => false,
    }
}

fn prev_sig_in(tokens: &[Token], mut i: usize) -> Option<Token> {
    while i > 0 {
        i -= 1;
        if !tokens[i].is_trivia() {
            return Some(tokens[i]);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn classify_paren(
    tokens: &[Token],
    src: &str,
    tables: &BracketTables,
    open_idx: usize,
    prev: Option<Token>,
    pending_fn_params: bool,
    in_brace: bool,
    ternary_active: bool,
) -> Option<bool> {
    if pending_fn_params {
        return Some(false);
    }
    let close_idx = skip_balanced_pair(tables, open_idx);
    let after = next_sig(tokens, close_idx);
    if after < tokens.len() && tokens[after].text(src) == "=>" {
        return Some(true);
    }
    if after < tokens.len() && tokens[after].text(src) == ":" && !ternary_active {
        let after_arrow_ret = skip_type(tokens, src, tables, after + 1, true, false);
        let tok_after = next_sig(tokens, after_arrow_ret);
        if tok_after < tokens.len() && tokens[tok_after].text(src) == "=>" {
            return Some(true);
        }
        let is_method_name = prev.is_some_and(|p| {
            (p.kind == TokKind::Ident && !is_control_keyword(p.text(src)))
                || (p.kind == TokKind::Punct && p.text(src) == "]")
        });
        if in_brace && is_method_name {
            let after_fn_ret = skip_type(tokens, src, tables, after + 1, false, true);
            let tok_after = next_sig(tokens, after_fn_ret);
            if tok_after < tokens.len() && tokens[tok_after].text(src) == "{" {
                return Some(false);
            }
        }
    }
    if after < tokens.len() && tokens[after].text(src) == "{" && in_brace {
        let is_method_name = prev.is_some_and(|p| {
            (p.kind == TokKind::Ident && !is_control_keyword(p.text(src)))
                || (p.kind == TokKind::Punct && p.text(src) == "]")
        });
        if is_method_name {
            return Some(false);
        }
    }
    None
}

fn current_ternary_mut(scopes: &mut [ScopeKind]) -> Option<&mut usize> {
    for scope in scopes.iter_mut().rev() {
        match scope {
            ScopeKind::Paren { ternary }
            | ScopeKind::Bracket { ternary }
            | ScopeKind::Brace { ternary } => return Some(ternary),
            ScopeKind::Params { .. } | ScopeKind::Destructure => {}
        }
    }
    None
}

fn skip_import_stmt(tokens: &[Token], src: &str, start: usize) -> usize {
    let mut i = start + 1;
    let mut brace = 0usize;
    while i < tokens.len() {
        let t = tokens[i];
        if t.kind == TokKind::Punct {
            match t.text(src) {
                "{" => brace += 1,
                "}" => brace = brace.saturating_sub(1),
                ";" if brace == 0 => return i + 1,
                _ => {}
            }
        } else if t.kind == TokKind::String && brace == 0 {
            let next = next_sig(tokens, i + 1);
            if next < tokens.len() && tokens[next].text(src) == ";" {
                return next + 1;
            }
            return i + 1;
        }
        i += 1;
    }
    tokens.len()
}

fn emit_filtered_import(
    tokens: &[Token],
    src: &str,
    tables: &BracketTables,
    start: usize,
    out: &mut String,
) -> Option<usize> {
    let first = next_sig(tokens, start + 1);
    if first >= tokens.len() || tokens[first].text(src) != "{" {
        return None;
    }
    let close = skip_balanced_pair(tables, first);
    if close <= first + 1 || close > tokens.len() {
        return None;
    }
    let mut items: Vec<String> = Vec::new();
    let mut saw_inline_type = false;
    let mut i = first + 1;
    let body_end = close - 1;
    while i < body_end {
        let sig = next_sig(tokens, i);
        if sig >= body_end {
            break;
        }
        let mut end = sig;
        while end < body_end && tokens[end].text(src) != "," {
            end += 1;
        }
        let is_type = tokens[sig].kind == TokKind::Ident && tokens[sig].text(src) == "type" && {
            let next = next_sig(tokens, sig + 1);
            next < end
                && tokens[next].kind == TokKind::Ident
                && !matches!(tokens[next].text(src), "as")
        };
        if is_type {
            saw_inline_type = true;
        } else if end > sig {
            let seg = src[tokens[sig].start..tokens[end - 1].end].trim();
            if !seg.is_empty() {
                items.push(seg.to_string());
            }
        }
        i = end + 1;
    }
    if !saw_inline_type {
        return None;
    }
    let after_brace = next_sig(tokens, close);
    if after_brace >= tokens.len() || tokens[after_brace].text(src) != "from" {
        return None;
    }
    let mod_tok = next_sig(tokens, after_brace + 1);
    if mod_tok >= tokens.len() || tokens[mod_tok].kind != TokKind::String {
        return None;
    }
    let mut stmt_end = mod_tok + 1;
    let semi = next_sig(tokens, stmt_end);
    let has_semi = semi < tokens.len() && tokens[semi].text(src) == ";";
    if has_semi {
        stmt_end = semi + 1;
    }
    if !items.is_empty() {
        out.push_str("import { ");
        out.push_str(&items.join(", "));
        out.push_str(" } from ");
        out.push_str(tokens[mod_tok].text(src));
        if has_semi {
            out.push(';');
        }
    }
    Some(stmt_end)
}

fn try_skip_type_alias(
    tokens: &[Token],
    src: &str,
    tables: &BracketTables,
    start: usize,
) -> Option<usize> {
    let mut i = next_sig(tokens, start + 1);
    if i >= tokens.len() || tokens[i].kind != TokKind::Ident {
        return None;
    }
    i = next_sig(tokens, i + 1);
    if i < tokens.len() && tokens[i].text(src) == "<" {
        i = skip_balanced_angles(tables, i)?;
        i = next_sig(tokens, i);
    }
    if i >= tokens.len() || tokens[i].text(src) != "=" {
        return None;
    }
    let after = skip_type(tokens, src, tables, i + 1, false, false);
    let next = next_sig(tokens, after);
    if next < tokens.len() && tokens[next].text(src) == ";" {
        Some(next + 1)
    } else {
        Some(after)
    }
}

fn find_specifier_brace_end(
    tokens: &[Token],
    src: &str,
    tables: &BracketTables,
    start: usize,
    is_import: bool,
) -> Option<usize> {
    let mut next = next_sig(tokens, start + 1);
    if next >= tokens.len() {
        return None;
    }
    if is_import && tokens[next].kind == TokKind::Ident {
        let after_ident = next_sig(tokens, next + 1);
        if after_ident < tokens.len() && tokens[after_ident].text(src) == "," {
            next = next_sig(tokens, after_ident + 1);
        }
    }
    if next < tokens.len() && tokens[next].text(src) == "{" {
        return Some(skip_balanced_pair(tables, next));
    }
    None
}

fn skip_ts_decl(tokens: &[Token], src: &str, tables: &BracketTables, start: usize) -> usize {
    if tokens[start].text(src) == "type"
        && let Some(end) = try_skip_type_alias(tokens, src, tables, start)
    {
        return end;
    }
    let mut i = start + 1;
    while i < tokens.len() {
        let t = tokens[i];
        if t.kind == TokKind::Punct {
            match t.text(src) {
                "{" => {
                    let after = skip_balanced_pair(tables, i);
                    let next = next_sig(tokens, after);
                    if tokens[start].text(src) == "type"
                        && next < tokens.len()
                        && tokens[next].kind == TokKind::Ident
                        && tokens[next].text(src) == "from"
                    {
                        let mod_tok = next_sig(tokens, next + 1);
                        if mod_tok < tokens.len() && tokens[mod_tok].kind == TokKind::String {
                            let semi = next_sig(tokens, mod_tok + 1);
                            if semi < tokens.len() && tokens[semi].text(src) == ";" {
                                return semi + 1;
                            }
                            return mod_tok + 1;
                        }
                    }
                    if next < tokens.len() && tokens[next].text(src) == ";" {
                        return next + 1;
                    }
                    return after;
                }
                ";" => return i + 1,
                _ => {}
            }
        } else if t.kind == TokKind::Newline {
            let prev = prev_sig_in(tokens, i);
            let next = next_sig(tokens, i + 1);
            if prev.is_some_and(|p| p.kind == TokKind::Ident || p.text(src) == ")")
                && next < tokens.len()
                && tokens[next].text(src) != "{"
                && tokens[next].text(src) != "="
            {
                return i;
            }
        }
        i += 1;
    }
    tokens.len()
}

/// The line ends of the tokens in `gone`, whose text is left out.
fn line_ends<'a>(
    src: &'a str,
    tokens: &[Token],
    gone: std::ops::Range<usize>,
) -> impl Iterator<Item = char> + 'a {
    let at = |i: usize| tokens.get(i).map_or(src.len(), |t| t.start);
    src[at(gone.start)..at(gone.end)]
        .chars()
        .filter(|c| matches!(c, '\n' | '\r'))
}

/// Strips TypeScript annotations while preserving ES module imports and exports. Each line of
/// code keeps its number.
pub fn strip_typescript_module(src: &str) -> String {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let tokens = lex(src);
    let tables = compute_bracket_tables(&tokens, src);
    let mut out = String::with_capacity(src.len());
    let mut scopes: Vec<ScopeKind> = Vec::new();
    let mut excess_depth: usize = 0;
    let mut root_ternary: usize = 0;
    let mut at_stmt_start = true;
    let mut pending_fn_params = false;
    let mut var_stmt_depth: Option<usize> = None;
    let mut in_var_binding = false;
    let mut last_kept: Option<Token> = None;
    let mut specifier_brace_end: Option<usize> = None;
    // The line ends of a type inside an expression wait for the next line end of the source,
    // because a new line before `=>` is an error.
    let mut owed = String::new();
    let mut i = 0;

    let ternary_active = |scopes: &[ScopeKind], root: usize| -> bool {
        for s in scopes.iter().rev() {
            match s {
                ScopeKind::Paren { ternary }
                | ScopeKind::Bracket { ternary }
                | ScopeKind::Brace { ternary } => return *ternary > 0,
                ScopeKind::Params { .. } | ScopeKind::Destructure => {}
            }
        }
        root > 0
    };

    while i < tokens.len() {
        let t = tokens[i];
        if t.is_trivia() {
            if t.kind == TokKind::Newline
                && in_var_binding
                && last_kept.is_some_and(|p| p.text(src) != ",")
            {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() && tokens[next].text(src) != "=" {
                    in_var_binding = false;
                    var_stmt_depth = None;
                }
            }
            if t.kind == TokKind::Newline
                && last_kept.is_some_and(|p| {
                    matches!(
                        p.kind,
                        TokKind::Ident
                            | TokKind::Number
                            | TokKind::String
                            | TokKind::Template
                            | TokKind::TemplateTail
                            | TokKind::Regex
                    ) || matches!(p.text(src), ")" | "]" | "}" | "++" | "--")
                })
            {
                at_stmt_start = true;
            }
            out.push_str(t.text(src));
            if t.kind == TokKind::Newline {
                out.push_str(&std::mem::take(&mut owed));
            }
            i += 1;
            continue;
        }

        let txt = t.text(src);
        let prev_was_dot = last_kept.is_some_and(|p| matches!(p.text(src), "." | "?."));

        if at_stmt_start && t.kind == TokKind::Ident {
            if txt == "import" {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() && tokens[next].text(src) == "type" {
                    let after_type = next_sig(&tokens, next + 1);
                    if after_type < tokens.len()
                        && !matches!(tokens[after_type].text(src), "from" | "," | "=")
                    {
                        let end = skip_import_stmt(&tokens, src, i);
                        out.extend(line_ends(src, &tokens, i..end));
                        i = end;
                        at_stmt_start = true;
                        continue;
                    }
                }
                if let Some(after) = emit_filtered_import(&tokens, src, &tables, i, &mut out) {
                    out.extend(line_ends(src, &tokens, i..after));
                    i = after;
                    at_stmt_start = true;
                    continue;
                }
                if let Some(end) = find_specifier_brace_end(&tokens, src, &tables, i, true) {
                    specifier_brace_end = Some(end);
                }
            } else if txt == "export" {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() {
                    let ntxt = tokens[next].text(src);
                    if matches!(ntxt, "interface" | "type" | "declare") {
                        if ntxt == "type" {
                            let after_type = next_sig(&tokens, next + 1);
                            if after_type < tokens.len() && tokens[after_type].text(src) == "*" {
                                let end = skip_import_stmt(&tokens, src, next);
                                out.extend(line_ends(src, &tokens, i..end));
                                i = end;
                                at_stmt_start = true;
                                continue;
                            }
                        }
                        let end = skip_ts_decl(&tokens, src, &tables, next);
                        out.extend(line_ends(src, &tokens, i..end));
                        i = end;
                        at_stmt_start = true;
                        continue;
                    }
                }
                if let Some(end) = find_specifier_brace_end(&tokens, src, &tables, i, false) {
                    specifier_brace_end = Some(end);
                }
            } else if txt == "interface" {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() && tokens[next].kind == TokKind::Ident {
                    let end = skip_ts_decl(&tokens, src, &tables, i);
                    out.extend(line_ends(src, &tokens, i..end));
                    i = end;
                    at_stmt_start = true;
                    continue;
                }
            } else if txt == "type" {
                if let Some(end) = try_skip_type_alias(&tokens, src, &tables, i) {
                    out.extend(line_ends(src, &tokens, i..end));
                    i = end;
                    at_stmt_start = true;
                    continue;
                }
            } else if txt == "declare" {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len()
                    && matches!(
                        tokens[next].text(src),
                        "const"
                            | "let"
                            | "var"
                            | "function"
                            | "class"
                            | "interface"
                            | "type"
                            | "enum"
                            | "namespace"
                            | "module"
                            | "global"
                            | "abstract"
                            | "async"
                    )
                {
                    let end = skip_ts_decl(&tokens, src, &tables, i);
                    out.extend(line_ends(src, &tokens, i..end));
                    i = end;
                    at_stmt_start = true;
                    continue;
                }
            }
        }

        if specifier_brace_end.is_some_and(|end| i >= end) {
            specifier_brace_end = None;
        }
        let in_specifiers = specifier_brace_end.is_some_and(|end| i < end);

        if t.kind == TokKind::Ident
            && !prev_was_dot
            && !in_specifiers
            && matches!(txt, "as" | "satisfies")
        {
            let next = next_sig(&tokens, i + 1);
            if can_end_expr(last_kept, src)
                && next < tokens.len()
                && !matches!(
                    tokens[next].text(src),
                    ":" | "=" | "," | ")" | "]" | "}" | ";" | "."
                )
            {
                let after = skip_type(&tokens, src, &tables, next, true, false);
                if after > next {
                    owed.extend(line_ends(src, &tokens, i..after));
                    i = after;
                    continue;
                }
            }
        }

        if !prev_was_dot && t.kind == TokKind::Ident && matches!(txt, "const" | "let" | "var") {
            var_stmt_depth = Some(scopes.len());
            in_var_binding = true;
        }

        if !prev_was_dot && t.kind == TokKind::Ident && txt == "function" {
            pending_fn_params = true;
        }

        if t.kind == TokKind::Punct
            && txt == "<"
            && !prev_was_dot
            && !is_adjacent_eq(&tokens, src, i)
        {
            if pending_fn_params {
                if let Some(after) = skip_balanced_angles(&tables, i) {
                    owed.extend(line_ends(src, &tokens, i..after));
                    i = after;
                    continue;
                }
            } else if last_kept.is_none_or(|p| {
                matches!(
                    p.text(src),
                    "=" | "(" | "," | ":" | "return" | "=>" | "[" | "?" | ";" | "{"
                )
            }) {
                if let Some(after) = skip_balanced_angles(&tables, i) {
                    let next = next_sig(&tokens, after);
                    if next < tokens.len()
                        && tokens[next].text(src) == "("
                        && classify_paren(
                            &tokens,
                            src,
                            &tables,
                            next,
                            None,
                            false,
                            false,
                            ternary_active(&scopes, root_ternary),
                        )
                        .is_some()
                    {
                        owed.extend(line_ends(src, &tokens, i..after));
                        i = after;
                        continue;
                    }
                }
            } else if can_end_expr_for_type_args(last_kept, src)
                && let Some(end) = skip_balanced_angles(&tables, i)
            {
                let next = next_sig(&tokens, end);
                if next < tokens.len()
                    && tokens[next].text(src) == "("
                    && looks_like_type_args(&tokens, src, &tables, i).is_some()
                {
                    owed.extend(line_ends(src, &tokens, i..end));
                    i = end;
                    continue;
                }
            }
        }

        if in_var_binding && excess_depth == 0 && var_stmt_depth == Some(scopes.len()) {
            if t.kind == TokKind::Punct && (txt == "!" || txt == "?") {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() && tokens[next].text(src) == ":" {
                    owed.extend(line_ends(src, &tokens, i..next));
                    i = next;
                    continue;
                }
            }
            if t.kind == TokKind::Punct && txt == ":" {
                let after = skip_type(&tokens, src, &tables, i + 1, false, false);
                owed.extend(line_ends(src, &tokens, i..after));
                i = after;
                continue;
            }
            if t.kind == TokKind::Punct && (txt == "=" || txt == ";")
                || (t.kind == TokKind::Ident && (txt == "in" || txt == "of"))
            {
                in_var_binding = false;
                if txt == ";" || txt == "in" || txt == "of" {
                    var_stmt_depth = None;
                }
            }
        } else if excess_depth == 0
            && var_stmt_depth == Some(scopes.len())
            && t.kind == TokKind::Punct
        {
            if txt == "," {
                in_var_binding = true;
            } else if txt == ";" {
                var_stmt_depth = None;
            }
        }

        if excess_depth == 0
            && let Some(ScopeKind::Params { in_default, .. }) = scopes.last_mut()
        {
            if !*in_default {
                if t.kind == TokKind::Punct && txt == "?" {
                    let next = next_sig(&tokens, i + 1);
                    if next < tokens.len()
                        && matches!(tokens[next].text(src), ":" | "," | ")" | "=")
                    {
                        i += 1;
                        continue;
                    }
                }
                if t.kind == TokKind::Punct && txt == ":" {
                    let after = skip_type(&tokens, src, &tables, i + 1, false, false);
                    owed.extend(line_ends(src, &tokens, i..after));
                    i = after;
                    continue;
                }
                if t.kind == TokKind::Punct && txt == "=" {
                    *in_default = true;
                }
            } else if t.kind == TokKind::Punct && txt == "," {
                *in_default = false;
            }
        }

        if t.kind == TokKind::Punct {
            match txt {
                "(" => {
                    if excess_depth > 0 || scopes.len() >= MAX_NESTING_DEPTH {
                        pending_fn_params = false;
                        excess_depth += 1;
                    } else {
                        let in_brace = matches!(scopes.last(), Some(ScopeKind::Brace { .. }));
                        let active_tern = ternary_active(&scopes, root_ternary);
                        if let Some(has_arrow) = classify_paren(
                            &tokens,
                            src,
                            &tables,
                            i,
                            last_kept,
                            pending_fn_params,
                            in_brace,
                            active_tern,
                        ) {
                            pending_fn_params = false;
                            scopes.push(ScopeKind::Params {
                                in_default: false,
                                has_arrow,
                            });
                        } else {
                            scopes.push(ScopeKind::Paren { ternary: 0 });
                        }
                    }
                }
                ")" => {
                    let popped = if excess_depth > 0 {
                        excess_depth -= 1;
                        None
                    } else {
                        scopes.pop()
                    };
                    out.push_str(txt);
                    last_kept = Some(t);
                    i += 1;
                    at_stmt_start = false;
                    if let Some(ScopeKind::Params { has_arrow, .. }) = popped {
                        let next = next_sig(&tokens, i);
                        if next < tokens.len()
                            && tokens[next].text(src) == ":"
                            && !ternary_active(&scopes, root_ternary)
                        {
                            let after =
                                skip_type(&tokens, src, &tables, next + 1, has_arrow, !has_arrow);
                            owed.extend(line_ends(src, &tokens, i..after));
                            i = after;
                        }
                    }
                    continue;
                }
                "[" => {
                    if excess_depth > 0 || scopes.len() >= MAX_NESTING_DEPTH {
                        excess_depth += 1;
                    } else if (in_var_binding && var_stmt_depth == Some(scopes.len()))
                        || matches!(
                            scopes.last(),
                            Some(ScopeKind::Params {
                                in_default: false,
                                ..
                            }) | Some(ScopeKind::Destructure)
                        )
                    {
                        scopes.push(ScopeKind::Destructure);
                    } else {
                        scopes.push(ScopeKind::Bracket { ternary: 0 });
                    }
                }
                "{" => {
                    pending_fn_params = false;
                    if excess_depth > 0 || scopes.len() >= MAX_NESTING_DEPTH {
                        excess_depth += 1;
                    } else if (in_var_binding && var_stmt_depth == Some(scopes.len()))
                        || matches!(
                            scopes.last(),
                            Some(ScopeKind::Params {
                                in_default: false,
                                ..
                            }) | Some(ScopeKind::Destructure)
                        )
                    {
                        scopes.push(ScopeKind::Destructure);
                    } else {
                        scopes.push(ScopeKind::Brace { ternary: 0 });
                    }
                }
                "]" | "}" => {
                    if excess_depth > 0 {
                        excess_depth -= 1;
                    } else {
                        scopes.pop();
                    }
                }
                ";" => {
                    pending_fn_params = false;
                }
                "?" => {
                    if excess_depth == 0
                        && let Some(tern) = current_ternary_mut(&mut scopes)
                    {
                        *tern += 1;
                    } else if excess_depth == 0 {
                        root_ternary += 1;
                    }
                }
                ":" => {
                    if excess_depth == 0
                        && let Some(tern) = current_ternary_mut(&mut scopes)
                    {
                        *tern = tern.saturating_sub(1);
                    } else if excess_depth == 0 {
                        root_ternary = root_ternary.saturating_sub(1);
                    }
                }
                _ => {}
            }
        }

        at_stmt_start = (t.kind == TokKind::Punct && matches!(txt, ";" | "{" | "}"))
            || (t.kind == TokKind::Ident && txt == "else");

        out.push_str(txt);
        last_kept = Some(t);
        i += 1;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_after_a_removed_type_keeps_its_line() {
        for src in [
            "interface A {\n  a: string;\n}\nat4();",
            "export interface A {\n  a: string;\n} at3();\nat4();",
            "type A = {\n  a: string;\n};\nat4();",
            "export type A =\n  | B\n  | C;\nat4();",
            "import type {\n  A,\n} from \"rnote\";\nat4();",
            "import {\n  type A,\n  b,\n} from \"rnote\";\nat5();",
            "import {\r\n  type A,\r\n} from \"rnote\";\r\nat4();",
            "export type {\n  A,\n} from \"rnote\";\nat4();",
            "declare global {\n  /* a\n b */\n}\nat5();",
            "const a: {\n  b: string;\n} = at3x();\nat4();",
            "const a = (b: {\n  c: string;\n}): {\n  d: string;\n} => b;\nat6();",
            "function a<\n  T,\n>(b: T) {}\nat4();",
            "const a = b as {\n  c: string;\n};\nat4();",
            "const a = b<{\n  c: string;\n}>(d);\nat4();",
        ] {
            let js = strip_typescript_module(src);
            let line = js.lines().count();
            let last = js.lines().last().unwrap();
            assert_eq!(last.trim(), format!("at{line}();"), "{src}\n->\n{js}");
        }
    }

    #[test]
    fn a_type_over_many_lines_puts_no_line_end_before_an_arrow() {
        let js = strip_typescript_module("const a = (b): {\n  c: string;\n} => b;\n");
        assert_eq!(js.lines().next(), Some("const a = (b) => b;"));
    }
}
