//! Vault configuration loader (`.rnote/config.ts`) powered by QuickJS and
//! date pattern formatting.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::io::Read;
use std::path::{Component, Path};
use std::time::{Duration, Instant};

use rquickjs::{
    CatchResultExt, Coerced, Context, Filter, FromJs, Function, Object, Runtime, Value,
};

use crate::template::TemplateContext;

const JS_MEMORY_LIMIT: usize = 4 * 1024 * 1024;
const JS_STACK_LIMIT: usize = 256 * 1024;
const JS_TIMEOUT: Duration = Duration::from_millis(100);
const CUSTOM_BLOCK_JS_TIMEOUT: Duration = Duration::from_millis(150);
const MAX_CONFIG_BYTES: usize = 256 * 1024;
const MAX_NESTING_DEPTH: usize = 64;
const DEFAULT_EXPORT_GLOBAL: &str = "__rnote_default";
const RESERVED_BLOCK_NAMES: &[&str] = &["mermaid", "query", "base", "typst", "canvas"];
const MAX_CUSTOM_BLOCK_NOTES: usize = 2_000;
const MAX_BLOCK_TEXT_BYTES: usize = 32 * 1024;
const MAX_BLOCK_LIST_ITEMS: usize = 200;
const MAX_BLOCK_LIST_ITEM_BYTES: usize = 512;
const MAX_BLOCK_KV_PAIRS: usize = 100;
const MAX_BLOCK_KV_KEY_BYTES: usize = 128;
const MAX_BLOCK_KV_VALUE_BYTES: usize = 512;
const MAX_BLOCK_TABLE_COLS: usize = 16;
const MAX_BLOCK_TABLE_ROWS: usize = 200;
const MAX_BLOCK_TABLE_CELL_BYTES: usize = 256;
const MAX_BLOCK_TABLE_LINK_BYTES: usize = 512;

/// Per-vault folder and daily-note settings loaded from `.rnote/config.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultConfig {
    pub daily_dir: String,
    pub daily_format: String,
    pub daily_template: Option<String>,
    pub templates_dir: String,
    pub attachments_dir: String,
    pub block_names: Vec<String>,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            daily_dir: "daily".into(),
            daily_format: "YYYY-MM-DD".into(),
            daily_template: None,
            templates_dir: "templates".into(),
            attachments_dir: "attachments".into(),
            block_names: Vec::new(),
        }
    }
}

/// Structured output returned by a programmable custom block in `.rnote/config.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomBlockOutput {
    Text(String),
    List(Vec<String>),
    Kv(Vec<(String, String)>),
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        links: Vec<Option<String>>,
    },
}

/// Vault context passed to a programmable custom block function.
#[derive(Debug, Clone, Copy)]
pub struct CustomBlockCtx<'a> {
    pub note_path: &'a str,
    pub notes: &'a [crate::QueryNote],
}

/// Error returned while reading, stripping or evaluating `.rnote/config.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

/// Decision for an agent vault action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleDecision {
    Allow,
    Ask,
    Deny,
}

/// Per-action rule overrides for the default scope or one folder.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RuleSetConfig {
    pub read: Option<RuleDecision>,
    pub search: Option<RuleDecision>,
    pub create: Option<RuleDecision>,
    pub edit: Option<RuleDecision>,
    pub rename: Option<RuleDecision>,
    pub delete: Option<RuleDecision>,
}

/// Agent folder rules loaded from `config.rules` in `.rnote/config.ts`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct VaultRulesConfig {
    pub default: RuleSetConfig,
    pub folders: BTreeMap<String, RuleSetConfig>,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

/// Formats date/time components by replacing `YYYY`, `MM`, `DD`, `HH`, `mm`, `ss`.
pub fn format_date(
    pattern: &str,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: u32,
) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut rest = pattern;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("YYYY") {
            let _ = write!(out, "{year:04}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("MM") {
            let _ = write!(out, "{month:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("DD") {
            let _ = write!(out, "{day:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("HH") {
            let _ = write!(out, "{hour:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("mm") {
            let _ = write!(out, "{min:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("ss") {
            let _ = write!(out, "{sec:02}");
            rest = after;
        } else {
            let ch = rest.chars().next().expect("non-empty rest");
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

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

/// Strips TypeScript annotations and rewrites `export default` to a global
/// assignment so `.rnote/config.ts` evaluates in QuickJS without external tools.
pub fn strip_typescript(src: &str) -> String {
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
                        i = skip_import_stmt(&tokens, src, i);
                        at_stmt_start = true;
                        continue;
                    }
                }
            } else if txt == "export" {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() {
                    let ntxt = tokens[next].text(src);
                    if ntxt == "default" {
                        out.push_str("globalThis.");
                        out.push_str(DEFAULT_EXPORT_GLOBAL);
                        out.push_str(" =");
                        last_kept = Some(tokens[next]);
                        i = next + 1;
                        at_stmt_start = false;
                        continue;
                    }
                    if matches!(ntxt, "interface" | "type" | "declare") {
                        i = skip_ts_decl(&tokens, src, &tables, next);
                        at_stmt_start = true;
                        continue;
                    }
                    if matches!(
                        ntxt,
                        "const" | "let" | "var" | "function" | "async" | "class"
                    ) {
                        i = next;
                        continue;
                    }
                }
            } else if txt == "interface" {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() && tokens[next].kind == TokKind::Ident {
                    i = skip_ts_decl(&tokens, src, &tables, i);
                    at_stmt_start = true;
                    continue;
                }
            } else if txt == "type" {
                if let Some(end) = try_skip_type_alias(&tokens, src, &tables, i) {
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
                    i = skip_ts_decl(&tokens, src, &tables, i);
                    at_stmt_start = true;
                    continue;
                }
            }
        }

        if t.kind == TokKind::Ident && !prev_was_dot && matches!(txt, "as" | "satisfies") {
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
                    i = end;
                    continue;
                }
            }
        }

        if in_var_binding && excess_depth == 0 && var_stmt_depth == Some(scopes.len()) {
            if t.kind == TokKind::Punct && (txt == "!" || txt == "?") {
                let next = next_sig(&tokens, i + 1);
                if next < tokens.len() && tokens[next].text(src) == ":" {
                    i = next;
                    continue;
                }
            }
            if t.kind == TokKind::Punct && txt == ":" {
                let after = skip_type(&tokens, src, &tables, i + 1, false, false);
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

fn normalize_rel_path(field: &str, value: &str) -> Result<String, ConfigError> {
    if value.contains('\0') {
        return Err(ConfigError(format!("{field} contains a null byte")));
    }
    let path = Path::new(value);
    if path.is_absolute()
        || value.starts_with('/')
        || value.starts_with('\\')
        || (value.len() >= 2
            && value.as_bytes()[1] == b':'
            && value.as_bytes()[0].is_ascii_alphabetic())
    {
        return Err(ConfigError(format!(
            "{field} must be a relative path: {value}"
        )));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir))
        || value.split(['/', '\\']).any(|seg| seg == "..")
    {
        return Err(ConfigError(format!(
            "{field} must not contain '..': {value}"
        )));
    }
    let normalized: Vec<&str> = value
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if normalized.is_empty() {
        return Err(ConfigError(format!("{field} must not be empty")));
    }
    Ok(normalized.join("/"))
}

fn read_string_field(
    obj: &Object<'_>,
    field: &str,
    allow_null: bool,
) -> Result<Option<String>, ConfigError> {
    let val: Value = obj
        .get(field)
        .map_err(|e| ConfigError(format!("failed reading {field}: {e}")))?;
    if val.is_undefined() || (allow_null && val.is_null()) {
        return Ok(None);
    }
    let expected = if allow_null {
        "a string or null"
    } else {
        "a string"
    };
    let s = val
        .into_string()
        .ok_or_else(|| ConfigError(format!("{field} must be {expected}")))?
        .to_string()
        .map_err(|e| ConfigError(format!("{field} string conversion failed: {e}")))?;
    Ok(Some(s))
}

fn is_reserved_block_name(lower: &str) -> bool {
    RESERVED_BLOCK_NAMES.contains(&lower)
}

fn parse_block_names<'js>(
    ctx: &rquickjs::Ctx<'js>,
    obj: &Object<'js>,
) -> Result<Vec<String>, ConfigError> {
    let blocks_val: Value = obj
        .get("blocks")
        .catch(ctx)
        .map_err(|e| ConfigError(format!("failed reading config.blocks: {e}")))?;
    if blocks_val.is_undefined() || blocks_val.is_null() {
        return Ok(Vec::new());
    }
    let blocks_obj = expect_plain_object(blocks_val, "config.blocks")?;
    let keys: Vec<String> = blocks_obj
        .own_keys::<String>(Filter::new().string())
        .collect::<Result<Vec<_>, _>>()
        .catch(ctx)
        .map_err(|e| ConfigError(format!("failed reading config.blocks keys: {e}")))?;
    let mut names = Vec::with_capacity(keys.len());
    for key in keys {
        let entry: Value = blocks_obj
            .get(key.as_str())
            .catch(ctx)
            .map_err(|e| ConfigError(format!("failed reading config.blocks[\"{key}\"]: {e}")))?;
        if !entry.is_function() {
            return Err(ConfigError(format!(
                "config.blocks[\"{key}\"] must be a function"
            )));
        }
        let lower = key.to_lowercase();
        if is_reserved_block_name(&lower) {
            return Err(ConfigError(format!(
                "config.blocks[\"{key}\"] cannot shadow built-in block \"{lower}\""
            )));
        }
        names.push(lower);
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn parse_vault_config<'js>(
    ctx: &rquickjs::Ctx<'js>,
    obj: &Object<'js>,
) -> Result<VaultConfig, ConfigError> {
    let mut cfg = VaultConfig::default();
    if let Some(v) = read_string_field(obj, "dailyDir", false)? {
        cfg.daily_dir = normalize_rel_path("dailyDir", &v)?;
    }
    if let Some(v) = read_string_field(obj, "dailyFormat", false)? {
        cfg.daily_format = v;
    }
    if let Some(v) = read_string_field(obj, "dailyTemplate", true)? {
        cfg.daily_template = Some(normalize_rel_path("dailyTemplate", &v)?);
    }
    if let Some(v) = read_string_field(obj, "templatesDir", false)? {
        cfg.templates_dir = normalize_rel_path("templatesDir", &v)?;
    }
    if let Some(v) = read_string_field(obj, "attachmentsDir", false)? {
        cfg.attachments_dir = normalize_rel_path("attachmentsDir", &v)?;
    }
    cfg.block_names = parse_block_names(ctx, obj)?;
    Ok(cfg)
}

fn with_config_src<T>(
    src: &str,
    timeout: Duration,
    f: impl for<'js> FnOnce(rquickjs::Ctx<'js>, Object<'js>) -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    if src.len() > MAX_CONFIG_BYTES {
        return Err(ConfigError(format!(
            "config.ts exceeds {MAX_CONFIG_BYTES} byte limit"
        )));
    }
    let rt = Runtime::new().map_err(|e| ConfigError(format!("quickjs init failed: {e}")))?;
    rt.set_memory_limit(JS_MEMORY_LIMIT);
    rt.set_max_stack_size(JS_STACK_LIMIT);
    let deadline = Instant::now() + timeout;
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));

    let context =
        Context::full(&rt).map_err(|e| ConfigError(format!("quickjs context failed: {e}")))?;
    let js = strip_typescript(src);

    context.with(|ctx| {
        ctx.globals()
            .set(DEFAULT_EXPORT_GLOBAL, Value::new_undefined(ctx.clone()))
            .map_err(|e| ConfigError(format!("quickjs global setup failed: {e}")))?;
        let last: Value = ctx
            .eval(js.as_bytes())
            .catch(&ctx)
            .map_err(|e| ConfigError(format!("config.ts execution failed: {e}")))?;
        let exported: Value = ctx
            .globals()
            .get(DEFAULT_EXPORT_GLOBAL)
            .map_err(|e| ConfigError(format!("config.ts export read failed: {e}")))?;
        let target = if !exported.is_undefined() {
            exported
        } else if last.is_object() {
            last
        } else {
            return Err(ConfigError(
                "config.ts must export a default config object".into(),
            ));
        };
        if target.is_array() {
            return Err(ConfigError(
                "config.ts default export must be a plain object".into(),
            ));
        }
        let obj = target
            .into_object()
            .ok_or_else(|| ConfigError("config.ts default export must be an object".into()))?;
        f(ctx, obj)
    })
}

fn read_config_src(vault_root: &Path) -> Result<Option<String>, ConfigError> {
    let rnote_dir = vault_root.join(".rnote");
    match std::fs::symlink_metadata(&rnote_dir) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(ConfigError(format!(
                "refusing symlinked config directory {}",
                rnote_dir.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ConfigError(format!(
                "failed reading {}: {e}",
                rnote_dir.display()
            )));
        }
        Ok(_) => {}
    }
    let config_path = rnote_dir.join("config.ts");
    match std::fs::symlink_metadata(&config_path) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(ConfigError(format!(
                "refusing symlinked config file {}",
                config_path.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ConfigError(format!(
                "failed reading {}: {e}",
                config_path.display()
            )));
        }
        Ok(_) => {}
    }
    let mut file = match std::fs::File::open(&config_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ConfigError(format!(
                "failed reading {}: {e}",
                config_path.display()
            )));
        }
    };
    if let Ok(meta) = file.metadata()
        && meta.len() > MAX_CONFIG_BYTES as u64
    {
        return Err(ConfigError(format!(
            "{} exceeds {} byte limit",
            config_path.display(),
            MAX_CONFIG_BYTES
        )));
    }
    let mut buf = Vec::new();
    file.by_ref()
        .take((MAX_CONFIG_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ConfigError(format!("failed reading {}: {e}", config_path.display())))?;
    if buf.len() > MAX_CONFIG_BYTES {
        return Err(ConfigError(format!(
            "{} exceeds {} byte limit",
            config_path.display(),
            MAX_CONFIG_BYTES
        )));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| ConfigError(format!("failed reading {}: {e}", config_path.display())))
}

/// True for a config that registers through the `rnote` SDK, which only the extension
/// runtime runs. Comments, strings and `import type` do not count.
pub fn is_extension_module_source(src: &str) -> bool {
    let js = strip_typescript(src);
    let code: Vec<&str> = lex(&js)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .map(|t| t.text(&js))
        .collect();
    code.windows(2).any(|w| {
        matches!(
            (w[0], w[1]),
            ("defineConfig" | "defineExtension", "(") | ("from", "\"rnote\"" | "'rnote'")
        )
    })
}

fn with_config_object<T>(
    vault_root: &Path,
    f: impl for<'js> FnOnce(rquickjs::Ctx<'js>, Object<'js>) -> Result<T, ConfigError>,
) -> Result<Option<T>, ConfigError> {
    let Some(src) = read_config_src(vault_root)? else {
        return Ok(None);
    };
    if is_extension_module_source(&src) {
        return Ok(None);
    }
    with_config_src(&src, JS_TIMEOUT, f).map(Some)
}

/// Loads `.rnote/config.ts` from `vault_root`, returning both the parsed config and
/// the exact source text read (or defaults and `None` when absent).
pub fn load_vault_config_with_source(
    vault_root: &Path,
) -> Result<(VaultConfig, Option<String>), ConfigError> {
    let Some(src) = read_config_src(vault_root)? else {
        return Ok((VaultConfig::default(), None));
    };
    if is_extension_module_source(&src) {
        return Ok((VaultConfig::default(), Some(src)));
    }
    let cfg = with_config_src(&src, JS_TIMEOUT, |ctx, obj| parse_vault_config(&ctx, &obj))?;
    Ok((cfg, Some(src)))
}

/// Loads `.rnote/config.ts` from `vault_root`, returning defaults when absent.
pub fn load_vault_config(vault_root: &Path) -> Result<VaultConfig, ConfigError> {
    Ok(load_vault_config_with_source(vault_root)?.0)
}

fn expect_plain_object<'js>(val: Value<'js>, what: &str) -> Result<Object<'js>, ConfigError> {
    if val.is_array() || val.is_function() || val.is_promise() {
        return Err(ConfigError(format!("{what} must be a plain object")));
    }
    val.into_object()
        .ok_or_else(|| ConfigError(format!("{what} must be a plain object")))
}

fn parse_rule_decision(
    val: Value<'_>,
    context: &str,
    action: &str,
) -> Result<Option<RuleDecision>, ConfigError> {
    if val.is_undefined() {
        return Ok(None);
    }
    let s = val
        .into_string()
        .ok_or_else(|| {
            ConfigError(format!(
                "{context}.{action} must be \"allow\", \"ask\", or \"deny\""
            ))
        })?
        .to_string()
        .map_err(|e| ConfigError(format!("{context}.{action} string conversion failed: {e}")))?;
    match s.as_str() {
        "allow" => Ok(Some(RuleDecision::Allow)),
        "ask" => Ok(Some(RuleDecision::Ask)),
        "deny" => Ok(Some(RuleDecision::Deny)),
        _ => Err(ConfigError(format!(
            "{context}.{action} must be \"allow\", \"ask\", or \"deny\", got \"{s}\""
        ))),
    }
}

fn parse_rule_set<'js>(
    ctx: &rquickjs::Ctx<'js>,
    val: Value<'js>,
    context: &str,
) -> Result<RuleSetConfig, ConfigError> {
    let obj = expect_plain_object(val, context)?;
    let keys: Vec<String> = obj
        .own_keys::<String>(Filter::new().string())
        .collect::<Result<Vec<_>, _>>()
        .catch(ctx)
        .map_err(|e| ConfigError(format!("failed reading {context} keys: {e}")))?;
    let mut set = RuleSetConfig::default();
    for key in keys {
        match key.as_str() {
            "read" | "search" | "create" | "edit" | "rename" | "delete" => {}
            _ => {
                return Err(ConfigError(format!(
                    "unknown action \"{key}\" in {context}"
                )));
            }
        }
        let entry: Value = obj
            .get(key.as_str())
            .catch(ctx)
            .map_err(|e| ConfigError(format!("failed reading {context}.{key}: {e}")))?;
        let decision = parse_rule_decision(entry, context, &key)?;
        match key.as_str() {
            "read" => set.read = decision,
            "search" => set.search = decision,
            "create" => set.create = decision,
            "edit" => set.edit = decision,
            "rename" => set.rename = decision,
            "delete" => set.delete = decision,
            _ => unreachable!(),
        }
    }
    Ok(set)
}

fn parse_vault_rules<'js>(
    ctx: &rquickjs::Ctx<'js>,
    obj: &Object<'js>,
) -> Result<Option<VaultRulesConfig>, ConfigError> {
    let rules_val: Value = obj
        .get("rules")
        .catch(ctx)
        .map_err(|e| ConfigError(format!("failed reading config.rules: {e}")))?;
    if rules_val.is_undefined() || rules_val.is_null() {
        return Ok(None);
    }
    let rules_obj = expect_plain_object(rules_val, "config.rules")?;
    let keys: Vec<String> = rules_obj
        .own_keys::<String>(Filter::new().string())
        .collect::<Result<Vec<_>, _>>()
        .catch(ctx)
        .map_err(|e| ConfigError(format!("failed reading config.rules keys: {e}")))?;

    let mut cfg = VaultRulesConfig::default();
    for key in keys {
        match key.as_str() {
            "default" => {
                let val: Value = rules_obj.get("default").catch(ctx).map_err(|e| {
                    ConfigError(format!("failed reading config.rules.default: {e}"))
                })?;
                if !val.is_undefined() {
                    cfg.default = parse_rule_set(ctx, val, "config.rules.default")?;
                }
            }
            "folders" => {
                let val: Value = rules_obj.get("folders").catch(ctx).map_err(|e| {
                    ConfigError(format!("failed reading config.rules.folders: {e}"))
                })?;
                if !val.is_undefined() {
                    let folders_obj = expect_plain_object(val, "config.rules.folders")?;
                    let folder_keys: Vec<String> = folders_obj
                        .own_keys::<String>(Filter::new().string())
                        .collect::<Result<Vec<_>, _>>()
                        .catch(ctx)
                        .map_err(|e| {
                            ConfigError(format!("failed reading config.rules.folders keys: {e}"))
                        })?;
                    for folder in folder_keys {
                        let entry: Value =
                            folders_obj.get(folder.as_str()).catch(ctx).map_err(|e| {
                                ConfigError(format!(
                                    "failed reading config.rules.folders[\"{folder}\"]: {e}"
                                ))
                            })?;
                        if entry.is_undefined() {
                            continue;
                        }
                        let ctx_name = format!("config.rules.folders[\"{folder}\"]");
                        let set = parse_rule_set(ctx, entry, &ctx_name)?;
                        cfg.folders
                            .insert(folder.trim_matches('/').to_lowercase(), set);
                    }
                }
            }
            _ => {
                return Err(ConfigError(format!(
                    "unknown key \"{key}\" in config.rules"
                )));
            }
        }
    }
    Ok(Some(cfg))
}

/// Loads `config.rules` from `.rnote/config.ts` in `vault_root`, returning `None`
/// when the file is missing, is an extension module or has `config.rules` `undefined`
/// or `null`.
pub fn load_vault_rules(vault_root: &Path) -> Result<Option<VaultRulesConfig>, ConfigError> {
    Ok(with_config_object(vault_root, |ctx, obj| parse_vault_rules(&ctx, &obj))?.flatten())
}

fn is_promise_or_thenable<'js>(
    ctx: &rquickjs::Ctx<'js>,
    val: &Value<'js>,
) -> Result<bool, ConfigError> {
    if val.is_promise() {
        return Ok(true);
    }
    if let Some(obj) = val.as_object() {
        let then: Value = obj
            .get("then")
            .catch(ctx)
            .map_err(|e| ConfigError(format!("failed checking var return value: {e}")))?;
        if then.is_function() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn build_js_template_ctx<'js>(
    ctx: &rquickjs::Ctx<'js>,
    tmpl_ctx: &TemplateContext,
) -> Result<Object<'js>, ConfigError> {
    let js_ctx = Object::new(ctx.clone())
        .map_err(|e| ConfigError(format!("js context object failed: {e}")))?;
    let date = format_date(
        "YYYY-MM-DD",
        tmpl_ctx.year,
        tmpl_ctx.month,
        tmpl_ctx.day,
        tmpl_ctx.hour,
        tmpl_ctx.min,
        tmpl_ctx.sec,
    );
    let time = format_date(
        "HH:mm",
        tmpl_ctx.year,
        tmpl_ctx.month,
        tmpl_ctx.day,
        tmpl_ctx.hour,
        tmpl_ctx.min,
        tmpl_ctx.sec,
    );
    js_ctx
        .set("title", tmpl_ctx.title.as_str())
        .and_then(|_| js_ctx.set("folder", tmpl_ctx.folder.as_str()))
        .and_then(|_| js_ctx.set("date", date))
        .and_then(|_| js_ctx.set("time", time))
        .and_then(|_| js_ctx.set("uuid", tmpl_ctx.uuid.as_str()))
        .map_err(|e| ConfigError(format!("js context populate failed: {e}")))?;
    Ok(js_ctx)
}

/// Evaluates `config.vars[name]` in `.rnote/config.ts` against `ctx`.
pub fn eval_template_var(
    vault_root: &Path,
    name: &str,
    ctx: &TemplateContext,
) -> Result<Option<String>, ConfigError> {
    let names = [name.to_string()];
    let mut map = eval_template_vars(vault_root, &names, ctx)?;
    Ok(map.remove(name))
}

/// Evaluates all requested `names` from `config.vars` in `.rnote/config.ts`
/// in a single QuickJS runtime sharing one timeout budget.
pub fn eval_template_vars(
    vault_root: &Path,
    names: &[String],
    ctx: &TemplateContext,
) -> Result<HashMap<String, String>, ConfigError> {
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let result = with_config_object(vault_root, |js_ctx, obj| {
        let _ = parse_vault_config(&js_ctx, &obj)?;
        let vars_val: Value = obj
            .get("vars")
            .catch(&js_ctx)
            .map_err(|e| ConfigError(format!("failed reading vars: {e}")))?;
        if vars_val.is_undefined() || vars_val.is_null() {
            return Ok(HashMap::new());
        }
        if vars_val.is_array() {
            return Err(ConfigError("config.vars must be a plain object".into()));
        }
        let vars = vars_val
            .into_object()
            .ok_or_else(|| ConfigError("config.vars must be an object".into()))?;
        let own_keys: HashSet<String> = vars
            .own_keys::<String>(Filter::new().string())
            .collect::<Result<_, _>>()
            .map_err(|e| ConfigError(format!("failed reading vars keys: {e}")))?;

        let mut out = HashMap::new();
        let mut seen = HashSet::new();
        for name in names {
            if !seen.insert(name.as_str()) || !own_keys.contains(name.as_str()) {
                continue;
            }
            let entry: Value = vars
                .get(name.as_str())
                .catch(&js_ctx)
                .map_err(|e| ConfigError(format!("failed reading vars[{name}]: {e}")))?;
            if entry.is_undefined() || entry.is_null() {
                continue;
            }
            if let Some(s) = entry.as_string() {
                let text = s
                    .to_string()
                    .map_err(|e| ConfigError(format!("vars[{name}] string failed: {e}")))?;
                out.insert(name.clone(), text);
                continue;
            }
            if let Some(func) = entry.into_function() {
                let js_tmpl_ctx = build_js_template_ctx(&js_ctx, ctx)?;
                let ret: Value = Function::call(&func, (js_tmpl_ctx,))
                    .catch(&js_ctx)
                    .map_err(|e| ConfigError(format!("vars[{name}] call failed: {e}")))?;
                if ret.is_undefined() || ret.is_null() {
                    continue;
                }
                if is_promise_or_thenable(&js_ctx, &ret)? {
                    return Err(ConfigError(format!(
                        "vars[{name}]: async vars are not supported"
                    )));
                }
                let Coerced(s) = Coerced::<String>::from_js(&js_ctx, ret)
                    .catch(&js_ctx)
                    .map_err(|e| {
                        ConfigError(format!("vars[{name}] return conversion failed: {e}"))
                    })?;
                out.insert(name.clone(), s);
                continue;
            }
            return Err(ConfigError(format!(
                "config.vars[{name}] must be a string or function"
            )));
        }
        Ok(out)
    })?;
    Ok(result.unwrap_or_default())
}

fn truncate_utf8(mut s: String, max_bytes: usize) -> String {
    if s.len() > max_bytes {
        s.truncate(s.floor_char_boundary(max_bytes));
    }
    s
}

fn js_scalar_string<'js>(
    ctx: &rquickjs::Ctx<'js>,
    val: Value<'js>,
    what: &str,
) -> Result<String, ConfigError> {
    if val.is_null() || val.is_undefined() {
        return Ok(String::new());
    }
    if let Some(s) = val.as_string() {
        return s
            .to_string()
            .map_err(|e| ConfigError(format!("{what} string conversion failed: {e}")));
    }
    if val.is_number() || val.is_bool() {
        let Coerced(s) = Coerced::<String>::from_js(ctx, val)
            .catch(ctx)
            .map_err(|e| ConfigError(format!("{what} string conversion failed: {e}")))?;
        return Ok(s);
    }
    Err(ConfigError(format!(
        "{what} must be a string, number, boolean, or null"
    )))
}

fn build_js_block_ctx<'js>(
    ctx: &rquickjs::Ctx<'js>,
    block_ctx: &CustomBlockCtx<'_>,
) -> Result<Object<'js>, ConfigError> {
    let js_ctx = Object::new(ctx.clone())
        .map_err(|e| ConfigError(format!("js block context object failed: {e}")))?;
    let notes_arr = rquickjs::Array::new(ctx.clone())
        .map_err(|e| ConfigError(format!("js block notes array failed: {e}")))?;
    for (idx, note) in block_ctx
        .notes
        .iter()
        .take(MAX_CUSTOM_BLOCK_NOTES)
        .enumerate()
    {
        let note_obj = Object::new(ctx.clone())
            .map_err(|e| ConfigError(format!("js note object failed: {e}")))?;
        let tags_arr = rquickjs::Array::new(ctx.clone())
            .map_err(|e| ConfigError(format!("js note tags array failed: {e}")))?;
        for (ti, tag) in note.tags.iter().enumerate() {
            tags_arr
                .set(ti, tag.as_str())
                .map_err(|e| ConfigError(format!("js note tag set failed: {e}")))?;
        }
        let props_obj = Object::new(ctx.clone())
            .map_err(|e| ConfigError(format!("js note props object failed: {e}")))?;
        for (k, v) in &note.props {
            if k == "__proto__" {
                continue;
            }
            props_obj
                .set(k.as_str(), v.as_str())
                .map_err(|e| ConfigError(format!("js note prop set failed: {e}")))?;
        }
        note_obj
            .set("path", note.path.as_str())
            .and_then(|_| note_obj.set("title", note.title.as_str()))
            .and_then(|_| note_obj.set("tags", tags_arr))
            .and_then(|_| note_obj.set("props", props_obj))
            .map_err(|e| ConfigError(format!("js note populate failed: {e}")))?;
        notes_arr
            .set(idx, note_obj)
            .map_err(|e| ConfigError(format!("js note push failed: {e}")))?;
    }
    js_ctx
        .set("notePath", block_ctx.note_path)
        .and_then(|_| js_ctx.set("notes", notes_arr))
        .map_err(|e| ConfigError(format!("js block context populate failed: {e}")))?;
    Ok(js_ctx)
}

fn js_array_len<'js>(
    ctx: &rquickjs::Ctx<'js>,
    arr: &rquickjs::Array<'js>,
    what: &str,
) -> Result<usize, ConfigError> {
    let len_val: Value = arr
        .as_object()
        .get("length")
        .catch(ctx)
        .map_err(|e| ConfigError(format!("{what} length read failed: {e}")))?;
    if let Some(n) = len_val.as_int() {
        return Ok(n.max(0) as usize);
    }
    if let Some(f) = len_val.as_float()
        && f.is_finite()
        && f >= 0.0
    {
        return Ok(f.min(usize::MAX as f64) as usize);
    }
    Err(ConfigError(format!("{what} has invalid array length")))
}

fn parse_custom_block_output<'js>(
    ctx: &rquickjs::Ctx<'js>,
    name: &str,
    val: Value<'js>,
) -> Result<CustomBlockOutput, ConfigError> {
    if is_promise_or_thenable(ctx, &val)? {
        return Err(ConfigError(format!(
            "blocks[{name}]: async blocks are not supported"
        )));
    }
    if let Some(s) = val.as_string() {
        let text = s
            .to_string()
            .map_err(|e| ConfigError(format!("blocks[{name}] string failed: {e}")))?;
        return Ok(CustomBlockOutput::Text(truncate_utf8(
            text,
            MAX_BLOCK_TEXT_BYTES,
        )));
    }
    let obj = expect_plain_object(val, &format!("blocks[{name}] return value"))?;
    let kind = read_string_field(&obj, "kind", false)?
        .ok_or_else(|| ConfigError(format!("blocks[{name}] return object missing kind")))?;
    match kind.as_str() {
        "text" => {
            let text = read_string_field(&obj, "text", false)?.ok_or_else(|| {
                ConfigError(format!("blocks[{name}] text output requires text string"))
            })?;
            Ok(CustomBlockOutput::Text(truncate_utf8(
                text,
                MAX_BLOCK_TEXT_BYTES,
            )))
        }
        "list" => {
            let items_val: Value = obj
                .get("items")
                .catch(ctx)
                .map_err(|e| ConfigError(format!("blocks[{name}].items read failed: {e}")))?;
            let arr = items_val.into_array().ok_or_else(|| {
                ConfigError(format!("blocks[{name}] list output requires items array"))
            })?;
            let count = js_array_len(ctx, &arr, &format!("blocks[{name}].items"))?
                .min(MAX_BLOCK_LIST_ITEMS);
            let mut items = Vec::with_capacity(count);
            for i in 0..count {
                let item_val: Value = arr.get(i).catch(ctx).map_err(|e| {
                    ConfigError(format!("blocks[{name}].items[{i}] read failed: {e}"))
                })?;
                let s = js_scalar_string(ctx, item_val, &format!("blocks[{name}].items[{i}]"))?;
                items.push(truncate_utf8(s, MAX_BLOCK_LIST_ITEM_BYTES));
            }
            Ok(CustomBlockOutput::List(items))
        }
        "kv" => {
            let items_val: Value = obj
                .get("items")
                .catch(ctx)
                .map_err(|e| ConfigError(format!("blocks[{name}].items read failed: {e}")))?;
            if !items_val.is_undefined() && !items_val.is_null() {
                let arr = items_val
                    .into_array()
                    .ok_or_else(|| ConfigError(format!("blocks[{name}].items must be an array")))?;
                let count = js_array_len(ctx, &arr, &format!("blocks[{name}].items"))?
                    .min(MAX_BLOCK_KV_PAIRS);
                let mut pairs = Vec::with_capacity(count);
                for i in 0..count {
                    let pair_val: Value = arr.get(i).catch(ctx).map_err(|e| {
                        ConfigError(format!("blocks[{name}].items[{i}] read failed: {e}"))
                    })?;
                    let pair = pair_val.into_array().ok_or_else(|| {
                        ConfigError(format!(
                            "blocks[{name}].items[{i}] must be a [key, value] array"
                        ))
                    })?;
                    if js_array_len(ctx, &pair, &format!("blocks[{name}].items[{i}]"))? != 2 {
                        return Err(ConfigError(format!(
                            "blocks[{name}].items[{i}] must have 2 elements"
                        )));
                    }
                    let k_val: Value = pair.get(0).catch(ctx).map_err(|e| {
                        ConfigError(format!("blocks[{name}].items[{i}][0] read failed: {e}"))
                    })?;
                    let v_val: Value = pair.get(1).catch(ctx).map_err(|e| {
                        ConfigError(format!("blocks[{name}].items[{i}][1] read failed: {e}"))
                    })?;
                    let k = js_scalar_string(ctx, k_val, &format!("blocks[{name}].items[{i}][0]"))?;
                    let v = js_scalar_string(ctx, v_val, &format!("blocks[{name}].items[{i}][1]"))?;
                    pairs.push((
                        truncate_utf8(k, MAX_BLOCK_KV_KEY_BYTES),
                        truncate_utf8(v, MAX_BLOCK_KV_VALUE_BYTES),
                    ));
                }
                return Ok(CustomBlockOutput::Kv(pairs));
            }
            let entries_val: Value = obj
                .get("entries")
                .catch(ctx)
                .map_err(|e| ConfigError(format!("blocks[{name}].entries read failed: {e}")))?;
            if !entries_val.is_undefined() && !entries_val.is_null() {
                let entries = expect_plain_object(entries_val, &format!("blocks[{name}].entries"))?;
                let keys: Vec<String> = entries
                    .own_keys::<String>(Filter::new().string())
                    .take(MAX_BLOCK_KV_PAIRS)
                    .collect::<Result<Vec<_>, _>>()
                    .catch(ctx)
                    .map_err(|e| {
                        ConfigError(format!("blocks[{name}].entries keys read failed: {e}"))
                    })?;
                let mut pairs = Vec::with_capacity(keys.len());
                for key in keys {
                    let v_val: Value = entries.get(key.as_str()).catch(ctx).map_err(|e| {
                        ConfigError(format!(
                            "blocks[{name}].entries[\"{key}\"] read failed: {e}"
                        ))
                    })?;
                    let v = js_scalar_string(
                        ctx,
                        v_val,
                        &format!("blocks[{name}].entries[\"{key}\"]"),
                    )?;
                    pairs.push((
                        truncate_utf8(key, MAX_BLOCK_KV_KEY_BYTES),
                        truncate_utf8(v, MAX_BLOCK_KV_VALUE_BYTES),
                    ));
                }
                return Ok(CustomBlockOutput::Kv(pairs));
            }
            Err(ConfigError(format!(
                "blocks[{name}] kv output requires items or entries"
            )))
        }
        "table" => {
            let cols_val: Value = obj
                .get("columns")
                .catch(ctx)
                .map_err(|e| ConfigError(format!("blocks[{name}].columns read failed: {e}")))?;
            let cols_arr = cols_val.into_array().ok_or_else(|| {
                ConfigError(format!(
                    "blocks[{name}] table output requires columns array"
                ))
            })?;
            let col_count = js_array_len(ctx, &cols_arr, &format!("blocks[{name}].columns"))?
                .min(MAX_BLOCK_TABLE_COLS);
            let mut columns = Vec::with_capacity(col_count);
            for i in 0..col_count {
                let c_val: Value = cols_arr.get(i).catch(ctx).map_err(|e| {
                    ConfigError(format!("blocks[{name}].columns[{i}] read failed: {e}"))
                })?;
                let c = js_scalar_string(ctx, c_val, &format!("blocks[{name}].columns[{i}]"))?;
                columns.push(truncate_utf8(c, MAX_BLOCK_TABLE_CELL_BYTES));
            }

            let rows_val: Value = obj
                .get("rows")
                .catch(ctx)
                .map_err(|e| ConfigError(format!("blocks[{name}].rows read failed: {e}")))?;
            let rows_arr = rows_val.into_array().ok_or_else(|| {
                ConfigError(format!("blocks[{name}] table output requires rows array"))
            })?;
            let row_count = js_array_len(ctx, &rows_arr, &format!("blocks[{name}].rows"))?
                .min(MAX_BLOCK_TABLE_ROWS);
            let mut rows = Vec::with_capacity(row_count);
            for r in 0..row_count {
                let row_val: Value = rows_arr.get(r).catch(ctx).map_err(|e| {
                    ConfigError(format!("blocks[{name}].rows[{r}] read failed: {e}"))
                })?;
                let row_arr = row_val.into_array().ok_or_else(|| {
                    ConfigError(format!("blocks[{name}].rows[{r}] must be an array"))
                })?;
                let mut cells = Vec::with_capacity(col_count);
                let present = js_array_len(ctx, &row_arr, &format!("blocks[{name}].rows[{r}]"))?
                    .min(col_count);
                for c in 0..present {
                    let cell_val: Value = row_arr.get(c).catch(ctx).map_err(|e| {
                        ConfigError(format!("blocks[{name}].rows[{r}][{c}] read failed: {e}"))
                    })?;
                    let cell =
                        js_scalar_string(ctx, cell_val, &format!("blocks[{name}].rows[{r}][{c}]"))?;
                    cells.push(truncate_utf8(cell, MAX_BLOCK_TABLE_CELL_BYTES));
                }
                cells.resize(col_count, String::new());
                rows.push(cells);
            }

            let links_val: Value = obj
                .get("links")
                .catch(ctx)
                .map_err(|e| ConfigError(format!("blocks[{name}].links read failed: {e}")))?;
            let mut links = Vec::with_capacity(row_count);
            if !links_val.is_undefined() && !links_val.is_null() {
                let links_arr = links_val
                    .into_array()
                    .ok_or_else(|| ConfigError(format!("blocks[{name}].links must be an array")))?;
                let present =
                    js_array_len(ctx, &links_arr, &format!("blocks[{name}].links"))?.min(row_count);
                for r in 0..present {
                    let l_val: Value = links_arr.get(r).catch(ctx).map_err(|e| {
                        ConfigError(format!("blocks[{name}].links[{r}] read failed: {e}"))
                    })?;
                    if l_val.is_null() || l_val.is_undefined() {
                        links.push(None);
                    } else {
                        let s = l_val
                            .into_string()
                            .ok_or_else(|| {
                                ConfigError(format!(
                                    "blocks[{name}].links[{r}] must be a string or null"
                                ))
                            })?
                            .to_string()
                            .map_err(|e| {
                                ConfigError(format!(
                                    "blocks[{name}].links[{r}] string conversion failed: {e}"
                                ))
                            })?;
                        links.push(Some(truncate_utf8(s, MAX_BLOCK_TABLE_LINK_BYTES)));
                    }
                }
            }
            links.resize(row_count, None);

            Ok(CustomBlockOutput::Table {
                columns,
                rows,
                links,
            })
        }
        other => Err(ConfigError(format!(
            "blocks[{name}] returned unsupported kind \"{other}\""
        ))),
    }
}

/// Evaluates `config.blocks[name](source, ctx)` from `config_ts` in a
/// sandboxed QuickJS runtime with a 150 ms timeout and capped output sizes.
pub fn eval_custom_block(
    config_ts: &str,
    name: &str,
    source: &str,
    ctx: &CustomBlockCtx<'_>,
) -> Result<CustomBlockOutput, ConfigError> {
    let target_lower = name.to_lowercase();
    if is_reserved_block_name(&target_lower) {
        return Err(ConfigError(format!(
            "cannot evaluate reserved built-in block \"{target_lower}\""
        )));
    }
    with_config_src(config_ts, CUSTOM_BLOCK_JS_TIMEOUT, |js_ctx, obj| {
        let _ = parse_block_names(&js_ctx, &obj)?;
        let blocks_val: Value = obj
            .get("blocks")
            .catch(&js_ctx)
            .map_err(|e| ConfigError(format!("failed reading config.blocks: {e}")))?;
        if blocks_val.is_undefined() || blocks_val.is_null() {
            return Err(ConfigError(format!("unknown custom block \"{name}\"")));
        }
        let blocks_obj = expect_plain_object(blocks_val, "config.blocks")?;
        let own_keys: Vec<String> = blocks_obj
            .own_keys::<String>(Filter::new().string())
            .collect::<Result<Vec<_>, _>>()
            .catch(&js_ctx)
            .map_err(|e| ConfigError(format!("failed reading config.blocks keys: {e}")))?;
        let key = own_keys
            .iter()
            .find(|k| k.as_str() == name)
            .or_else(|| own_keys.iter().find(|k| k.to_lowercase() == target_lower))
            .ok_or_else(|| ConfigError(format!("unknown custom block \"{name}\"")))?;
        let entry: Value = blocks_obj
            .get(key.as_str())
            .catch(&js_ctx)
            .map_err(|e| ConfigError(format!("failed reading config.blocks[\"{key}\"]: {e}")))?;
        let func = entry
            .into_function()
            .ok_or_else(|| ConfigError(format!("config.blocks[\"{key}\"] must be a function")))?;
        let js_block_ctx = build_js_block_ctx(&js_ctx, ctx)?;
        let ret: Value = Function::call(&func, (source, js_block_ctx))
            .catch(&js_ctx)
            .map_err(|e| ConfigError(format!("blocks[{name}] call failed: {e}")))?;
        parse_custom_block_output(&js_ctx, name, ret)
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    struct TempVault {
        root: PathBuf,
    }

    impl TempVault {
        fn new(files: &[(&str, &str)]) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "rnote_core_cfg_test_{}_{}",
                std::process::id(),
                id
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            for (rel, body) in files {
                let path = root.join(rel);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(path, body).unwrap();
            }
            Self { root }
        }
    }

    impl Drop for TempVault {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn sample_ctx() -> TemplateContext {
        TemplateContext {
            title: "Daily Note".into(),
            folder: "journal".into(),
            year: 2026,
            month: 12,
            day: 20,
            hour: 14,
            min: 30,
            sec: 5,
            uuid: "uuid-123".into(),
        }
    }

    #[test]
    fn format_date_replaces_tokens() {
        assert_eq!(
            format_date("YYYY-MM-DD HH:mm:ss", 2026, 3, 7, 9, 5, 2),
            "2026-03-07 09:05:02"
        );
        assert_eq!(
            format_date("YYYY/MM/YYYY-MM-DD", 2026, 12, 20, 0, 0, 0),
            "2026/12/2026-12-20"
        );
    }

    #[test]
    fn strip_typescript_handles_types_annotations_strings_and_ternaries() {
        let ts = r#"
import type { VaultConfig, TemplateContext } from "rnote";

interface Extra {
  dailyDir?: string;
}

type CustomFn = (ctx: { title: string; date: string }) => string;

const prefix: string = "Note: ";
const { a, b: renamed }: { a: number; b: string } = { a: 1, b: "ok" };

function greet<T extends string>(name: T, count?: number = 1): { msg: string } {
  const label = (count > 0 ? (name as string) : "guest") satisfies string;
  return { msg: `${prefix}${label} : kept` };
}

export default {
  dailyDir: "journal",
  vars: {
    greeting: (ctx: TemplateContext): string => greet(ctx.title).msg,
    re: () => /a: string as number/.source,
  },
} as VaultConfig;
"#;
        let js = strip_typescript(ts);
        assert!(!js.contains("interface Extra"));
        assert!(!js.contains("type CustomFn"));
        assert!(!js.contains("import type"));
        assert!(js.contains("globalThis.__rnote_default ="));
        assert!(js.contains("b: renamed"));
        assert!(js.contains("`${prefix}${label} : kept`"));
        assert!(js.contains("/a: string as number/"));

        // Verify stripped JS actually executes cleanly in QuickJS.
        let rt = rquickjs::Runtime::new().unwrap();
        let ctx = rquickjs::Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            ctx.eval::<rquickjs::Value, _>(js.as_bytes()).unwrap();
            let obj: rquickjs::Object = ctx.globals().get("__rnote_default").unwrap();
            let daily: String = obj.get("dailyDir").unwrap();
            assert_eq!(daily, "journal");
        });
    }

    #[test]
    fn load_vault_config_defaults_when_missing_and_reads_fields() {
        let empty = TempVault::new(&[]);
        assert_eq!(
            load_vault_config(&empty.root).unwrap(),
            VaultConfig::default()
        );

        let custom = TempVault::new(&[(
            ".rnote/config.ts",
            r#"
interface Config { dailyDir?: string; }
export default {
  dailyDir: "journal/days",
  dailyFormat: "YYYY/MM/YYYY-MM-DD",
  dailyTemplate: "templates/daily.md",
  attachmentsDir: "assets",
} as Config;
"#,
        )]);
        assert_eq!(
            load_vault_config(&custom.root).unwrap(),
            VaultConfig {
                daily_dir: "journal/days".into(),
                daily_format: "YYYY/MM/YYYY-MM-DD".into(),
                daily_template: Some("templates/daily.md".into()),
                templates_dir: "templates".into(),
                attachments_dir: "assets".into(),
                block_names: Vec::new(),
            }
        );
    }

    #[test]
    fn load_vault_config_rejects_traversal_absolute_paths_and_infinite_loops() {
        for bad in [
            r#"export default { dailyDir: "../outside" };"#,
            r#"export default { templatesDir: "a/../b" };"#,
            r#"export default { attachmentsDir: "/etc" };"#,
            r#"export default { dailyTemplate: "..\\secret.md" };"#,
        ] {
            let v = TempVault::new(&[(".rnote/config.ts", bad)]);
            assert!(
                load_vault_config(&v.root).is_err(),
                "expected error for {bad}"
            );
        }

        let looping =
            TempVault::new(&[(".rnote/config.ts", "while (true) {}\nexport default {};\n")]);
        let err = load_vault_config(&looping.root).unwrap_err();
        assert!(!err.0.is_empty());

        let oom = TempVault::new(&[(
            ".rnote/config.ts",
            "const a = []; while (true) { a.push(new Array(10000).fill('x')); }\nexport default {};\n",
        )]);
        assert!(load_vault_config(&oom.root).is_err());
    }

    #[test]
    fn eval_template_var_evaluates_strings_functions_and_missing_vars() {
        let missing = TempVault::new(&[]);
        assert_eq!(
            eval_template_var(&missing.root, "author", &sample_ctx()).unwrap(),
            None
        );

        let vault = TempVault::new(&[(
            ".rnote/config.ts",
            r#"
interface Ctx { title: string; folder: string; date: string; time: string; uuid: string; }
export default {
  vars: {
    author: "Ray",
    summary: (ctx: Ctx): string => `${ctx.folder}/${ctx.title}@${ctx.date} ${ctx.time} (${ctx.uuid})`,
    num: (): number => 42,
    empty: (): string | null => null,
    undef: () => undefined,
  },
};
"#,
        )]);
        let ctx = sample_ctx();
        assert_eq!(
            eval_template_var(&vault.root, "author", &ctx)
                .unwrap()
                .as_deref(),
            Some("Ray")
        );
        assert_eq!(
            eval_template_var(&vault.root, "summary", &ctx)
                .unwrap()
                .as_deref(),
            Some("journal/Daily Note@2026-12-20 14:30 (uuid-123)")
        );
        assert_eq!(
            eval_template_var(&vault.root, "num", &ctx)
                .unwrap()
                .as_deref(),
            Some("42")
        );
        assert_eq!(eval_template_var(&vault.root, "empty", &ctx).unwrap(), None);
        assert_eq!(eval_template_var(&vault.root, "undef", &ctx).unwrap(), None);
        assert_eq!(
            eval_template_var(&vault.root, "missing", &ctx).unwrap(),
            None
        );
    }

    #[test]
    fn strip_typescript_handles_methods_generics_and_asi() {
        let ts = r#"
export interface Helper { ok: boolean }
export type Wrap<T> = { item: T }

function id<T>(x: T): T { return x }
const helper = {
  build(x: string): { text: string } {
    return { text: id<string>(x) }
  },
  pick: (flag: boolean): { a: number } => (flag ? { a: 1 } : { a: 2 }),
}

export default {
  dailyDir: helper.build("daily").text,
  dailyFormat: helper.pick(true).a === 1 ? "YYYY-MM-DD" : "YYYY",
} as const
"#;
        let js = strip_typescript(ts);
        let rt = rquickjs::Runtime::new().unwrap();
        let ctx = rquickjs::Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            ctx.eval::<rquickjs::Value, _>(js.as_bytes()).unwrap();
            let obj: rquickjs::Object = ctx.globals().get("__rnote_default").unwrap();
            assert_eq!(obj.get::<_, String>("dailyDir").unwrap(), "daily");
            assert_eq!(obj.get::<_, String>("dailyFormat").unwrap(), "YYYY-MM-DD");
        });
    }

    #[test]
    fn load_vault_config_rejects_non_object_export_and_wrong_field_types() {
        for bad in [
            "export default 42;",
            "export default ['a'];",
            "export default { dailyDir: 123 };",
            "export default { dailyTemplate: false };",
            "const x = 1;",
        ] {
            let v = TempVault::new(&[(".rnote/config.ts", bad)]);
            assert!(
                load_vault_config(&v.root).is_err(),
                "expected error for {bad}"
            );
        }
    }

    #[test]
    fn eval_template_var_enforces_timeout_on_infinite_loop() {
        let vault = TempVault::new(&[(
            ".rnote/config.ts",
            "export default { vars: { spin: () => { while (true) {} } } };",
        )]);
        assert!(eval_template_var(&vault.root, "spin", &sample_ctx()).is_err());
    }

    #[test]
    fn strip_typescript_preserves_comparisons_and_strips_generics() {
        let src = r#"
function id<T>(x: T): T { return x; }
const a: Array<string> = [];
const ok1 = hour < noon && hour > (noon - 6);
const ok2 = f < 10 || 20 > (3);
const ok3 = a <= b && c >= (d);
const ok4 = a < b == c > (d);
const ok5 = a < b != c > (d);
const ok6 = a < (b + 1) && c > (d);
const ok7 = a << b >> (d);
const call1 = id<string>("hi");
const call2 = id<Array<string>>(a);
"#;
        let js = strip_typescript(src);
        assert!(js.contains("hour < noon && hour > (noon - 6)"), "got: {js}");
        assert!(js.contains("f < 10 || 20 > (3)"), "got: {js}");
        assert!(js.contains("a <= b && c >= (d)"), "got: {js}");
        assert!(js.contains("a < b == c > (d)"), "got: {js}");
        assert!(js.contains("a < b != c > (d)"), "got: {js}");
        assert!(js.contains("a < (b + 1) && c > (d)"), "got: {js}");
        assert!(js.contains("a << b >> (d)"), "got: {js}");
        assert!(js.contains("function id(x) { return x; }"), "got: {js}");
        assert!(js.contains("const a = [];"), "got: {js}");
        assert!(js.contains("const call1 = id(\"hi\");"), "got: {js}");
        assert!(js.contains("const call2 = id(a);"), "got: {js}");
    }

    #[test]
    fn strip_typescript_handles_20k_nested_brackets_quickly() {
        for (open, close) in [("(", ")"), ("[", "]"), ("{", "}"), ("<", ">")] {
            let input = format!("{}{}", open.repeat(20_000), close.repeat(20_000));
            let start = Instant::now();
            let _ = strip_typescript(&input);
            let elapsed = start.elapsed();
            assert!(
                elapsed < Duration::from_millis(200),
                "20k nested {open}{close} took {elapsed:?}"
            );
        }
    }

    #[test]
    fn strip_typescript_and_load_handle_utf8_bom_and_size_limit() {
        let with_bom = "\u{feff}export default { dailyDir: \"notes\" };";
        let js = strip_typescript(with_bom);
        assert!(!js.starts_with('\u{feff}'));

        let vault = TempVault::new(&[(".rnote/config.ts", with_bom)]);
        assert_eq!(load_vault_config(&vault.root).unwrap().daily_dir, "notes");

        let mut exact = String::from("export default {}; // ");
        exact.push_str(&"a".repeat(256 * 1024 - exact.len()));
        assert_eq!(exact.len(), 256 * 1024);
        let exact_vault = TempVault::new(&[(".rnote/config.ts", &exact)]);
        assert!(load_vault_config(&exact_vault.root).is_ok());

        let mut big = exact;
        big.push('a');
        assert_eq!(big.len(), 256 * 1024 + 1);
        let big_vault = TempVault::new(&[(".rnote/config.ts", &big)]);
        assert!(load_vault_config(&big_vault.root).is_err());
    }

    #[test]
    fn eval_template_vars_ignores_inherited_props_and_rejects_async() {
        let vault = TempVault::new(&[(
            ".rnote/config.ts",
            r#"
export default {
  vars: {},
};
"#,
        )]);
        let ctx = sample_ctx();
        for prop in ["constructor", "toString", "__proto__"] {
            assert_eq!(
                eval_template_var(&vault.root, prop, &ctx).unwrap(),
                None,
                "expected None for inherited prop {prop}"
            );
        }
        let batch = eval_template_vars(
            &vault.root,
            &["constructor".into(), "toString".into(), "__proto__".into()],
            &ctx,
        )
        .unwrap();
        assert!(batch.is_empty());

        let async_vault = TempVault::new(&[(
            ".rnote/config.ts",
            r#"export default { vars: { p: async () => "x" } };"#,
        )]);
        let err = eval_template_var(&async_vault.root, "p", &ctx).unwrap_err();
        assert!(err.0.contains("async vars are not supported"), "got: {err}");

        let thenable_vault = TempVault::new(&[(
            ".rnote/config.ts",
            r#"export default { vars: { t: () => ({ then: () => {} }) } };"#,
        )]);
        let err = eval_template_var(&thenable_vault.root, "t", &ctx).unwrap_err();
        assert!(err.0.contains("async vars are not supported"), "got: {err}");
    }

    #[test]
    fn eval_template_vars_evaluates_multiple_vars_in_one_call() {
        let vault = TempVault::new(&[(
            ".rnote/config.ts",
            r#"
export default {
  vars: {
    author: "Ray",
    greeting: (ctx) => `hi ${ctx.title}`,
    empty: () => null,
  },
};
"#,
        )]);
        let names = vec![
            "author".to_string(),
            "greeting".to_string(),
            "empty".to_string(),
            "missing".to_string(),
            "toString".to_string(),
        ];
        let map = eval_template_vars(&vault.root, &names, &sample_ctx()).unwrap();
        assert_eq!(map.get("author").map(String::as_str), Some("Ray"));
        assert_eq!(
            map.get("greeting").map(String::as_str),
            Some("hi Daily Note")
        );
        assert!(!map.contains_key("empty"));
        assert!(!map.contains_key("missing"));
        assert!(!map.contains_key("toString"));
    }

    #[test]
    fn load_vault_config_normalizes_dot_slash_and_rejects_empty() {
        let vault = TempVault::new(&[(
            ".rnote/config.ts",
            r#"
export default {
  dailyDir: "./journal/",
  templatesDir: "././templates/",
  attachmentsDir: "./assets",
  dailyTemplate: "./templates/daily.md",
};
"#,
        )]);
        let cfg = load_vault_config(&vault.root).unwrap();
        assert_eq!(cfg.daily_dir, "journal");
        assert_eq!(cfg.templates_dir, "templates");
        assert_eq!(cfg.attachments_dir, "assets");
        assert_eq!(cfg.daily_template.as_deref(), Some("templates/daily.md"));

        for bad in [
            r#"export default { dailyDir: "" };"#,
            r#"export default { attachmentsDir: "./" };"#,
            r#"export default { templatesDir: "." };"#,
        ] {
            let v = TempVault::new(&[(".rnote/config.ts", bad)]);
            assert!(load_vault_config(&v.root).is_err(), "expected err: {bad}");
        }
    }

    #[test]
    fn extension_modules_are_not_run_by_the_sync_loaders() {
        let src =
            "import { defineConfig } from \"rnote\";\nexport default defineConfig((app) => {});";
        let vault = TempVault::new(&[(".rnote/config.ts", src)]);
        assert_eq!(load_vault_rules(&vault.root).unwrap(), None);
        assert_eq!(
            load_vault_config(&vault.root).unwrap(),
            VaultConfig::default()
        );
        let names = ["x".to_string()];
        let vars = eval_template_vars(&vault.root, &names, &sample_ctx()).unwrap();
        assert!(vars.is_empty());

        for extension in [
            "import { defineConfig as d } from 'rnote';",
            "export default defineExtension<Settings>((app) => {});",
        ] {
            assert!(is_extension_module_source(extension), "{extension}");
        }
        for plain in [
            "import type { VaultConfig } from \"rnote\";\nexport default {};",
            "// defineConfig( from \"rnote\"\nexport default {};",
            "export default { dailyDir: \"defineConfig(\" };",
        ] {
            assert!(!is_extension_module_source(plain), "{plain}");
        }
    }

    #[test]
    fn load_vault_rules_returns_none_when_missing_or_unset() {
        let missing = TempVault::new(&[]);
        assert_eq!(load_vault_rules(&missing.root).unwrap(), None);

        for src in [
            r#"export default { dailyDir: "daily" };"#,
            r#"export default { rules: undefined };"#,
            r#"export default { rules: null };"#,
        ] {
            let vault = TempVault::new(&[(".rnote/config.ts", src)]);
            assert_eq!(
                load_vault_rules(&vault.root).unwrap(),
                None,
                "expected None for {src}"
            );
        }
    }

    #[test]
    fn load_vault_rules_evaluates_programmatic_rules_and_normalizes_folders() {
        let vault = TempVault::new(&[(
            ".rnote/config.ts",
            r#"
type Decision = "allow" | "ask" | "deny";
const locked = (read: Decision): { read: Decision; edit: Decision; delete: Decision } => ({
  read,
  edit: "deny",
  delete: "deny",
});
const readonlyFolders = ["Projects/Archive", "/Private/Keys/"];
const folders: Record<string, Record<string, Decision>> = Object.fromEntries(
  readonlyFolders.map((name) => [name, locked(name.includes("Private") ? "deny" : "allow")]),
);
folders["/Journal/"] = { create: "allow", search: "ask", rename: "ask" };

export default {
  dailyDir: "journal",
  rules: {
    default: {
      read: "allow",
      search: "allow",
      create: "allow",
      edit: "ask",
      rename: "ask",
      delete: "deny",
    },
    folders,
  },
};
"#,
        )]);
        let rules = load_vault_rules(&vault.root).unwrap().unwrap();
        assert_eq!(
            rules.default,
            RuleSetConfig {
                read: Some(RuleDecision::Allow),
                search: Some(RuleDecision::Allow),
                create: Some(RuleDecision::Allow),
                edit: Some(RuleDecision::Ask),
                rename: Some(RuleDecision::Ask),
                delete: Some(RuleDecision::Deny),
            }
        );
        assert_eq!(
            rules.folders.get("projects/archive"),
            Some(&RuleSetConfig {
                read: Some(RuleDecision::Allow),
                edit: Some(RuleDecision::Deny),
                delete: Some(RuleDecision::Deny),
                ..RuleSetConfig::default()
            })
        );
        assert_eq!(
            rules.folders.get("private/keys"),
            Some(&RuleSetConfig {
                read: Some(RuleDecision::Deny),
                edit: Some(RuleDecision::Deny),
                delete: Some(RuleDecision::Deny),
                ..RuleSetConfig::default()
            })
        );
        assert_eq!(
            rules.folders.get("journal"),
            Some(&RuleSetConfig {
                search: Some(RuleDecision::Ask),
                create: Some(RuleDecision::Allow),
                rename: Some(RuleDecision::Ask),
                ..RuleSetConfig::default()
            })
        );
    }

    #[test]
    fn load_vault_rules_rejects_invalid_keys_actions_and_values() {
        for bad in [
            r#"export default { rules: "allow" };"#,
            r#"export default { rules: [] };"#,
            r#"export default { rules: () => ({}) };"#,
            r#"export default { rules: { extra: {} } };"#,
            r#"export default { rules: { default: "allow" } };"#,
            r#"export default { rules: { default: null } };"#,
            r#"export default { rules: { folders: "Secret" } };"#,
            r#"export default { rules: { folders: null } };"#,
            r#"export default { rules: { folders: { Secret: "deny" } } };"#,
            r#"export default { rules: { folders: { Secret: null } } };"#,
            r#"export default { rules: { default: { move: "allow" } } };"#,
            r#"export default { rules: { default: { edit: "maybe" } } };"#,
            r#"export default { rules: { default: { edit: 123 } } };"#,
            r#"export default { rules: { default: { edit: null } } };"#,
            r#"export default { rules: { folders: { Secret: { move: "deny" } } } };"#,
            r#"export default { rules: { folders: { Secret: { read: "ALLOW" } } } };"#,
        ] {
            let v = TempVault::new(&[(".rnote/config.ts", bad)]);
            assert!(
                load_vault_rules(&v.root).is_err(),
                "expected error for {bad}"
            );
        }
    }

    fn sample_query_notes() -> Vec<crate::QueryNote> {
        vec![
            crate::QueryNote {
                path: "projects/alpha.md".into(),
                title: "Alpha".into(),
                props: vec![
                    ("status".into(), "active".into()),
                    ("priority".into(), "1".into()),
                ],
                tags: vec!["proj".into(), "rust".into()],
                ..Default::default()
            },
            crate::QueryNote {
                path: "daily/2026-12-21.md".into(),
                title: "Today".into(),
                props: vec![("status".into(), "open".into())],
                tags: vec!["daily".into()],
                ..Default::default()
            },
        ]
    }

    #[test]
    fn load_vault_config_discovers_block_names_and_rejects_invalid_entries() {
        let missing = TempVault::new(&[(".rnote/config.ts", "export default {};")]);
        assert!(
            load_vault_config(&missing.root)
                .unwrap()
                .block_names
                .is_empty()
        );

        let valid = TempVault::new(&[(
            ".rnote/config.ts",
            r#"
export default {
  blocks: {
    Summary: () => "ok",
    stats: (src: string) => src,
    SUMMARY: () => "dup",
  },
};
"#,
        )]);
        assert_eq!(
            load_vault_config(&valid.root).unwrap().block_names,
            vec!["stats".to_string(), "summary".to_string()]
        );

        for bad in [
            r#"export default { blocks: "nope" };"#,
            r#"export default { blocks: [] };"#,
            r#"export default { blocks: () => ({}) };"#,
            r#"export default { blocks: { ok: 123 } };"#,
            r#"export default { blocks: { ok: "text" } };"#,
            r#"export default { blocks: { mermaid: () => "x" } };"#,
            r#"export default { blocks: { QUERY: () => "x" } };"#,
            r#"export default { blocks: { base: () => "x" } };"#,
            r#"export default { blocks: { typst: () => "x" } };"#,
        ] {
            let v = TempVault::new(&[(".rnote/config.ts", bad)]);
            assert!(
                load_vault_config(&v.root).is_err(),
                "expected error for {bad}"
            );
        }
    }

    #[test]
    fn eval_custom_block_supports_text_list_kv_and_table_outputs() {
        let ts = r#"
export default {
  blocks: {
    Echo: (src: string, ctx) => `${ctx.notePath}: ${src} (${ctx.notes.length})`,
    textobj: (src: string) => ({ kind: "text", text: `wrapped:${src}` }),
    tags: (_src: string, ctx) => ({
      kind: "list",
      items: ctx.notes.map((n) => `${n.title}: ${n.tags.join(",")}`),
    }),
    kvitems: (_src: string, ctx) => ({
      kind: "kv",
      items: [
        ["note", ctx.notePath],
        ["count", ctx.notes.length],
      ],
    }),
    kventries: (_src: string, ctx) => ({
      kind: "kv",
      entries: {
        first: ctx.notes[0].title,
        status: ctx.notes[0].props.status,
      },
    }),
    tbl: (_src: string, ctx) => ({
      kind: "table",
      columns: ["Title", "Status", "Extra"],
      rows: [
        [ctx.notes[0].title, ctx.notes[0].props.status],
        [ctx.notes[1].title, ctx.notes[1].props.status, "x", "dropped"],
      ],
      links: [ctx.notes[0].path],
    }),
  },
};
"#;
        let notes = sample_query_notes();
        let ctx = CustomBlockCtx {
            note_path: "index.md",
            notes: &notes,
        };

        assert_eq!(
            eval_custom_block(ts, "echo", "hello", &ctx).unwrap(),
            CustomBlockOutput::Text("index.md: hello (2)".into())
        );
        assert_eq!(
            eval_custom_block(ts, "textobj", "hi", &ctx).unwrap(),
            CustomBlockOutput::Text("wrapped:hi".into())
        );
        assert_eq!(
            eval_custom_block(ts, "tags", "", &ctx).unwrap(),
            CustomBlockOutput::List(vec!["Alpha: proj,rust".into(), "Today: daily".into()])
        );
        assert_eq!(
            eval_custom_block(ts, "kvitems", "", &ctx).unwrap(),
            CustomBlockOutput::Kv(vec![
                ("note".into(), "index.md".into()),
                ("count".into(), "2".into()),
            ])
        );
        assert_eq!(
            eval_custom_block(ts, "kventries", "", &ctx).unwrap(),
            CustomBlockOutput::Kv(vec![
                ("first".into(), "Alpha".into()),
                ("status".into(), "active".into()),
            ])
        );
        assert_eq!(
            eval_custom_block(ts, "tbl", "", &ctx).unwrap(),
            CustomBlockOutput::Table {
                columns: vec!["Title".into(), "Status".into(), "Extra".into()],
                rows: vec![
                    vec!["Alpha".into(), "active".into(), "".into()],
                    vec!["Today".into(), "open".into(), "x".into()],
                ],
                links: vec![Some("projects/alpha.md".into()), None],
            }
        );
    }

    #[test]
    fn eval_custom_block_enforces_timeout_caps_and_error_cases() {
        let notes = sample_query_notes();
        let ctx = CustomBlockCtx {
            note_path: "a.md",
            notes: &notes,
        };

        let loop_ts = "export default { blocks: { spin: () => { while (true) {} } } };";
        assert!(eval_custom_block(loop_ts, "spin", "", &ctx).is_err());

        let caps_ts = r#"
export default {
  blocks: {
    bigtext: () => "é".repeat(20000),
    biglist: () => ({
      kind: "list",
      items: Array.from({ length: 500 }, (_, i) => `${i}:` + "é".repeat(400)),
    }),
    bigkv: () => ({
      kind: "kv",
      items: Array.from({ length: 150 }, (_, i) => [`k${i}:` + "x".repeat(200), "v".repeat(600)]),
    }),
    bigtbl: () => ({
      kind: "table",
      columns: Array.from({ length: 20 }, (_, i) => `c${i}`),
      rows: Array.from({ length: 250 }, () => Array.from({ length: 20 }, () => "z".repeat(400))),
      links: Array.from({ length: 250 }, (_, i) => `n${i}.md`),
    }),
  },
};
"#;
        match eval_custom_block(caps_ts, "bigtext", "", &ctx).unwrap() {
            CustomBlockOutput::Text(s) => assert!(s.len() <= 32 * 1024 && s.len() > 30 * 1024),
            other => panic!("expected Text, got {other:?}"),
        }
        match eval_custom_block(caps_ts, "biglist", "", &ctx).unwrap() {
            CustomBlockOutput::List(items) => {
                assert_eq!(items.len(), 200);
                assert!(items.iter().all(|s| s.len() <= 512));
            }
            other => panic!("expected List, got {other:?}"),
        }
        match eval_custom_block(caps_ts, "bigkv", "", &ctx).unwrap() {
            CustomBlockOutput::Kv(pairs) => {
                assert_eq!(pairs.len(), 100);
                assert!(pairs.iter().all(|(k, v)| k.len() <= 128 && v.len() <= 512));
            }
            other => panic!("expected Kv, got {other:?}"),
        }
        match eval_custom_block(caps_ts, "bigtbl", "", &ctx).unwrap() {
            CustomBlockOutput::Table {
                columns,
                rows,
                links,
            } => {
                assert_eq!(columns.len(), 16);
                assert_eq!(rows.len(), 200);
                assert_eq!(links.len(), 200);
                assert!(
                    rows.iter()
                        .all(|r| r.len() == 16 && r.iter().all(|c| c.len() <= 256))
                );
            }
            other => panic!("expected Table, got {other:?}"),
        }

        let err_ts = r#"
export default {
  blocks: {
    boom: () => { throw new Error("kaboom"); },
    badnum: () => 42,
    badkind: () => ({ kind: "chart" }),
    badlist: () => ({ kind: "list", items: "nope" }),
    badkv: () => ({ kind: "kv" }),
    badtext: () => ({ kind: "text", text: 123 }),
    badasync: async () => "later",
  },
};
"#;
        for name in [
            "missing", "toString", "boom", "badnum", "badkind", "badlist", "badkv", "badtext",
            "badasync",
        ] {
            assert!(
                eval_custom_block(err_ts, name, "", &ctx).is_err(),
                "expected error for block {name}"
            );
        }

        assert!(eval_custom_block("export default { broken( }", "x", "", &ctx).is_err());

        let reserved_ts = "export default { blocks: { mermaid: () => 'x' } };";
        assert!(eval_custom_block(reserved_ts, "mermaid", "", &ctx).is_err());

        let huge_arr_ts = r#"
export default {
  blocks: {
    hugelist: () => ({ kind: "list", items: new Array(3000000000) }),
    hugetable: () => ({ kind: "table", columns: new Array(4294967295), rows: [] }),
  },
};
"#;
        let out_list = eval_custom_block(huge_arr_ts, "hugelist", "", &ctx).unwrap();
        assert!(matches!(out_list, CustomBlockOutput::List(v) if v.len() == MAX_BLOCK_LIST_ITEMS));
        let out_table = eval_custom_block(huge_arr_ts, "hugetable", "", &ctx).unwrap();
        assert!(
            matches!(out_table, CustomBlockOutput::Table { columns, .. } if columns.len() == MAX_BLOCK_TABLE_COLS)
        );
    }
}
