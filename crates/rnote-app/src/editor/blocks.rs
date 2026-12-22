use std::ops::Range;
use std::path::{Path, PathBuf};

/// Token category for syntax-highlighted code lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    String,
    Comment,
    Number,
    Type,
}

/// Byte range and token category within one source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// Standalone embed parsed from a single line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbedKind {
    Image {
        alt: String,
        path: String,
    },
    Note {
        target: String,
    },
    /// A `![[name.rboard]]` embed: a miniature of the board.
    Board {
        target: String,
    },
    /// A `![[file.pdf#hl-x]]` embed: one highlight of the PDF.
    Highlight {
        target: String,
    },
}

/// Callout block category parsed from a `> [!kind]` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Warning,
    Important,
    Caution,
}

/// Parsed callout header kind and display label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalloutHead {
    pub kind: CalloutKind,
    pub label: String,
}

/// Completion item offered by the `/` command menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashItem {
    pub name: &'static str,
    pub label: &'static str,
    pub insert: String,
    pub caret_back: usize,
}

/// Extracts the language token from an opening code fence line.
pub fn fence_language(opening_line: &str) -> Option<&str> {
    let lead = opening_line
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    if lead > 3 {
        return None;
    }
    let rest = &opening_line[lead..];
    let fence = rest.as_bytes().first().copied()?;
    if fence != b'`' && fence != b'~' {
        return None;
    }
    let fence_len = rest.bytes().take_while(|&b| b == fence).count();
    if fence_len < 3 {
        return None;
    }
    let info = &rest[fence_len..];
    if fence == b'`' && info.contains('`') {
        return None;
    }
    info.split_whitespace()
        .next()
        .and_then(|tok| tok.split([',', '{']).next())
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Python,
    Js,
    C,
    Go,
    Shell,
    Json,
    Yaml,
    Toml,
    Sql,
}

impl Lang {
    fn parse(lang: &str) -> Option<Self> {
        match lang.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Some(Self::Rust),
            "python" | "py" => Some(Self::Python),
            "js" | "javascript" | "ts" | "typescript" | "jsx" | "tsx" => Some(Self::Js),
            "c" | "cpp" | "c++" | "h" | "hpp" => Some(Self::C),
            "go" => Some(Self::Go),
            "sh" | "bash" | "zsh" | "shell" => Some(Self::Shell),
            "json" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "sql" => Some(Self::Sql),
            _ => None,
        }
    }

    fn line_comment(self) -> Option<&'static str> {
        match self {
            Self::Rust | Self::Js | Self::C | Self::Go => Some("//"),
            Self::Python | Self::Shell | Self::Yaml | Self::Toml => Some("#"),
            Self::Sql => Some("--"),
            Self::Json => None,
        }
    }
}

/// Returns sorted, non-overlapping UTF-8 byte spans for highlighted tokens in `line`.
pub fn highlight_code_line(lang: &str, line: &str) -> Vec<CodeSpan> {
    let Some(lang) = Lang::parse(lang) else {
        return Vec::new();
    };
    let comment = lang.line_comment();
    let b = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    let mut prev_ident = false;

    while i < b.len() {
        if let Some(prefix) = comment
            && line[i..].starts_with(prefix)
        {
            spans.push(CodeSpan {
                range: i..line.len(),
                kind: TokenKind::Comment,
            });
            break;
        }

        if b[i] == b'"' {
            let end = scan_quoted_string(line, i, b'"');
            spans.push(CodeSpan {
                range: i..end,
                kind: TokenKind::String,
            });
            i = end;
            prev_ident = false;
            continue;
        }

        if b[i] == b'\'' && lang != Lang::Json {
            let end = if lang == Lang::Rust {
                scan_rust_char_literal(line, i)
            } else {
                Some(scan_quoted_string(line, i, b'\''))
            };
            if let Some(end) = end {
                spans.push(CodeSpan {
                    range: i..end,
                    kind: TokenKind::String,
                });
                i = end;
                prev_ident = false;
                continue;
            }
        }

        if b[i].is_ascii_digit() && !prev_ident {
            let end = scan_number(b, i);
            spans.push(CodeSpan {
                range: i..end,
                kind: TokenKind::Number,
            });
            i = end;
            prev_ident = false;
            continue;
        }

        let ch = line[i..].chars().next().unwrap();
        if ch.is_alphabetic() || ch == '_' {
            let end = scan_ident(line, i);
            let word = &line[i..end];
            let kind = if is_keyword(lang, word) {
                Some(TokenKind::Keyword)
            } else if is_known_type(lang, word) || is_pascal_case(word) {
                Some(TokenKind::Type)
            } else {
                None
            };
            if let Some(kind) = kind {
                spans.push(CodeSpan {
                    range: i..end,
                    kind,
                });
            }
            i = end;
            prev_ident = true;
            continue;
        }

        i += ch.len_utf8();
        prev_ident = false;
    }

    spans
}

fn scan_quoted_string(line: &str, start: usize, quote: u8) -> usize {
    let b = line.as_bytes();
    let mut i = start + 1;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 1;
            if let Some(c) = line[i..].chars().next() {
                i += c.len_utf8();
            }
            continue;
        }
        if b[i] == quote {
            return i + 1;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    line.len()
}

// Distinguish `'a` lifetimes from `'x'` / `'\n'` character literals in Rust.
fn scan_rust_char_literal(line: &str, start: usize) -> Option<usize> {
    let rest = &line[start + 1..];
    let mut chars = rest.chars();
    let first = chars.next()?;
    if first == '\'' {
        return None;
    }
    if first == '\\' {
        let mut offset = 1;
        let esc = chars.next()?;
        offset += esc.len_utf8();
        for c in chars {
            if c == '\'' {
                return Some(start + 1 + offset + 1);
            }
            if c.is_whitespace() || offset > 10 {
                return None;
            }
            offset += c.len_utf8();
        }
        return None;
    }
    let after = start + 1 + first.len_utf8();
    (line.as_bytes().get(after) == Some(&b'\'')).then_some(after + 1)
}

fn scan_number(b: &[u8], start: usize) -> usize {
    let mut i = start;
    if b[i] == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')) {
        let base = b[i + 1] | 0x20;
        i += 2;
        while i < b.len()
            && (b[i] == b'_'
                || match base {
                    b'x' => b[i].is_ascii_hexdigit(),
                    b'b' => matches!(b[i], b'0' | b'1'),
                    _ => matches!(b[i], b'0'..=b'7'),
                })
        {
            i += 1;
        }
    } else {
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
            i += 1;
        }
        if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            i += 1;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                i += 1;
            }
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            let mut exp = i + 1;
            if matches!(b.get(exp), Some(b'+' | b'-')) {
                exp += 1;
            }
            if b.get(exp).is_some_and(u8::is_ascii_digit) {
                i = exp + 1;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                    i += 1;
                }
            }
        }
    }
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
        i += 1;
    }
    i
}

fn scan_ident(line: &str, start: usize) -> usize {
    let mut i = start;
    for (rel, c) in line[start..].char_indices() {
        if !(c.is_alphanumeric() || c == '_') {
            return start + rel;
        }
        i = start + rel + c.len_utf8();
    }
    i
}

fn is_pascal_case(word: &str) -> bool {
    let b = word.as_bytes();
    b.first().is_some_and(u8::is_ascii_uppercase)
        && b.iter().all(u8::is_ascii_alphanumeric)
        && b.iter().any(u8::is_ascii_lowercase)
}

fn is_keyword(lang: Lang, word: &str) -> bool {
    if lang == Lang::Sql {
        const SQL: &[&str] = &[
            "select",
            "from",
            "where",
            "insert",
            "into",
            "values",
            "update",
            "set",
            "delete",
            "create",
            "table",
            "drop",
            "alter",
            "join",
            "inner",
            "left",
            "right",
            "on",
            "as",
            "and",
            "or",
            "not",
            "null",
            "is",
            "in",
            "order",
            "by",
            "group",
            "having",
            "limit",
            "offset",
            "distinct",
            "union",
            "case",
            "when",
            "then",
            "else",
            "end",
            "primary",
            "key",
            "foreign",
            "references",
            "index",
            "true",
            "false",
        ];
        return SQL.iter().any(|k| word.eq_ignore_ascii_case(k));
    }

    let list: &[&str] = match lang {
        Lang::Rust => &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
            "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
            "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
            "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
        Lang::Python => &[
            "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
            "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
            "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise",
            "return", "try", "while", "with", "yield",
        ],
        Lang::Js => &[
            "as",
            "async",
            "await",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "default",
            "delete",
            "do",
            "else",
            "enum",
            "export",
            "extends",
            "false",
            "finally",
            "for",
            "from",
            "function",
            "if",
            "implements",
            "import",
            "in",
            "instanceof",
            "interface",
            "let",
            "new",
            "null",
            "of",
            "return",
            "static",
            "super",
            "switch",
            "this",
            "throw",
            "true",
            "try",
            "type",
            "typeof",
            "undefined",
            "var",
            "void",
            "while",
            "yield",
        ],
        Lang::C => &[
            "auto",
            "break",
            "case",
            "class",
            "const",
            "constexpr",
            "continue",
            "default",
            "do",
            "else",
            "enum",
            "extern",
            "false",
            "for",
            "goto",
            "if",
            "inline",
            "namespace",
            "new",
            "nullptr",
            "override",
            "private",
            "protected",
            "public",
            "return",
            "sizeof",
            "static",
            "struct",
            "switch",
            "template",
            "this",
            "true",
            "typedef",
            "typename",
            "union",
            "unsigned",
            "using",
            "virtual",
            "volatile",
            "while",
        ],
        Lang::Go => &[
            "break",
            "case",
            "chan",
            "const",
            "continue",
            "default",
            "defer",
            "else",
            "fallthrough",
            "false",
            "for",
            "func",
            "go",
            "goto",
            "if",
            "import",
            "interface",
            "map",
            "nil",
            "package",
            "range",
            "return",
            "select",
            "struct",
            "switch",
            "true",
            "type",
            "var",
        ],
        Lang::Shell => &[
            "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if",
            "in", "local", "readonly", "return", "select", "then", "until", "while",
        ],
        Lang::Json => &["true", "false", "null"],
        Lang::Yaml => &["true", "false", "null", "yes", "no"],
        Lang::Toml => &["true", "false"],
        Lang::Sql => &[],
    };
    list.contains(&word)
}

fn is_known_type(lang: Lang, word: &str) -> bool {
    if lang == Lang::Sql {
        const SQL_TYPES: &[&str] = &[
            "int",
            "integer",
            "bigint",
            "smallint",
            "text",
            "varchar",
            "char",
            "boolean",
            "bool",
            "blob",
            "real",
            "float",
            "double",
            "numeric",
            "decimal",
            "date",
            "timestamp",
        ];
        return SQL_TYPES.iter().any(|t| word.eq_ignore_ascii_case(t));
    }

    let list: &[&str] = match lang {
        Lang::Rust => &[
            "bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32",
            "u64", "u128", "usize", "f32", "f64", "String", "Vec", "Option", "Result", "Box", "Rc",
            "Arc",
        ],
        Lang::Python => &[
            "int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes", "object",
        ],
        Lang::Js => &[
            "number", "string", "boolean", "never", "unknown", "any", "object", "symbol", "bigint",
        ],
        Lang::C => &[
            "void", "int", "char", "short", "long", "float", "double", "bool", "size_t", "ssize_t",
            "int8_t", "int16_t", "int32_t", "int64_t", "uint8_t", "uint16_t", "uint32_t",
            "uint64_t", "string", "vector",
        ],
        Lang::Go => &[
            "bool",
            "string",
            "int",
            "int8",
            "int16",
            "int32",
            "int64",
            "uint",
            "uint8",
            "uint16",
            "uint32",
            "uint64",
            "uintptr",
            "byte",
            "rune",
            "float32",
            "float64",
            "complex64",
            "complex128",
            "error",
            "any",
        ],
        Lang::Shell | Lang::Json | Lang::Yaml | Lang::Toml | Lang::Sql => &[],
    };
    list.contains(&word)
}

/// Returns true when the trimmed line starts with `|` and holds at least two `|` characters.
pub fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.bytes().filter(|&b| b == b'|').count() >= 2
}

/// Returns true for Markdown pipe-table separator rows such as `| --- | :---: | ---: |`.
pub fn is_table_separator(line: &str) -> bool {
    if !is_table_row(line) {
        return false;
    }
    let t = line.trim();
    let inner = t.strip_prefix('|').unwrap_or(t);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut any_cell = false;
    for cell in inner.split('|') {
        any_cell = true;
        let c = cell.trim();
        let mid = c.strip_prefix(':').unwrap_or(c);
        let mid = mid.strip_suffix(':').unwrap_or(mid);
        if mid.is_empty() || !mid.bytes().all(|b| b == b'-') {
            return false;
        }
    }
    any_cell
}

/// Finds the start byte of the next or previous pipe-table cell's text relative to `col_byte`.
pub fn next_table_cell(line: &str, col_byte: usize, backward: bool) -> Option<usize> {
    if !is_table_row(line) {
        return None;
    }
    let pipes = unescaped_pipes(line);
    if pipes.len() < 2 {
        return None;
    }

    let mut cells: Vec<(usize, usize, usize)> = Vec::new();
    for (idx, &start_pipe) in pipes.iter().enumerate() {
        let end_col = if let Some(&next_pipe) = pipes.get(idx + 1) {
            next_pipe
        } else if line[start_pipe + 1..].trim().is_empty() {
            break;
        } else {
            line.len()
        };
        let cell_start = start_pipe + 1;
        let slice = &line[cell_start..end_col];
        let text_start = match slice.find(|c: char| !c.is_whitespace()) {
            Some(rel) => cell_start + rel,
            None if slice.starts_with(' ') => cell_start + 1,
            None => cell_start,
        };
        cells.push((start_pipe, end_col, text_start));
    }

    if cells.is_empty() {
        return None;
    }

    let col = col_byte.min(line.len());
    if col <= cells[0].0 {
        return (!backward).then_some(cells[0].2);
    }

    for (idx, &(start_pipe, end_col, _)) in cells.iter().enumerate() {
        if col > start_pipe && col <= end_col {
            return if backward {
                idx.checked_sub(1).map(|prev| cells[prev].2)
            } else {
                cells.get(idx + 1).map(|next| next.2)
            };
        }
    }

    backward.then(|| cells.last().unwrap().2)
}

fn unescaped_pipes(line: &str) -> Vec<usize> {
    let b = line.as_bytes();
    let mut pipes = Vec::new();
    for (i, &byte) in b.iter().enumerate() {
        if byte == b'|' {
            let backslashes = b[..i].iter().rev().take_while(|&&c| c == b'\\').count();
            if backslashes % 2 == 0 {
                pipes.push(i);
            }
        }
    }
    pipes
}

/// Parses a standalone image `![alt](path)` or note embed `![[target]]` line.
pub fn parse_standalone_embed(line: &str) -> Option<EmbedKind> {
    let t = line.trim();
    if let Some(inner) = t.strip_prefix("![[").and_then(|s| s.strip_suffix("]]")) {
        if inner.trim().is_empty() || inner.contains("[[") || inner.contains("]]") {
            return None;
        }
        let file = inner.split(['|', '#']).next().unwrap_or("").trim();
        let is_image = Path::new(file)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(is_image_ext);
        return Some(if is_image {
            EmbedKind::Image {
                alt: String::new(),
                path: file.to_string(),
            }
        } else if rnote_core::is_board_path(file) {
            EmbedKind::Board {
                target: inner.to_string(),
            }
        } else if names_highlight(inner) {
            EmbedKind::Highlight {
                target: inner.to_string(),
            }
        } else {
            EmbedKind::Note {
                target: inner.to_string(),
            }
        });
    }

    let rest = t.strip_prefix("![")?;
    let mut depth = 1usize;
    let mut i = 0;
    let b = rest.as_bytes();
    let alt_end = loop {
        match *b.get(i)? {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break i;
                }
            }
            _ => {}
        }
        i += 1;
    };

    if b.get(alt_end + 1) != Some(&b'(') {
        return None;
    }
    let path_start = alt_end + 2;
    let mut paren_depth = 0usize;
    let mut j = path_start;
    let path_end = loop {
        match *b.get(j)? {
            b'\\' => j += 1,
            b'(' => paren_depth += 1,
            b')' if paren_depth == 0 => break j,
            b')' => paren_depth -= 1,
            _ => {}
        }
        j += 1;
    };

    if path_end + 1 != b.len() {
        return None;
    }

    let alt = rest[..alt_end].to_string();
    let path = rest[path_start..path_end].trim();
    if path.is_empty() || is_http_scheme(path) {
        return None;
    }
    Some(EmbedKind::Image {
        alt,
        path: path.to_string(),
    })
}

/// True for the inside of `![[...]]` that names a highlight of a PDF.
fn names_highlight(inner: &str) -> bool {
    let target = inner.split('|').next().unwrap_or("");
    target.split_once('#').is_some_and(|(file, sub)| {
        rnote_pdf::is_pdf_path(file.trim())
            && matches!(
                rnote_pdf::parse_pdf_subpath(sub),
                Some(rnote_pdf::PdfTarget::Highlight(_))
            )
    })
}

fn is_http_scheme(path: &str) -> bool {
    super::layout::is_http_url(path)
        || path.eq_ignore_ascii_case("http://")
        || path.eq_ignore_ascii_case("https://")
}

/// Resolves a relative vault image path against `note_path`'s folder or `vault_root`.
pub fn resolve_vault_image(vault_root: &Path, note_path: &str, rel_path: &str) -> Option<PathBuf> {
    if rel_path.is_empty() || Path::new(rel_path).is_absolute() {
        return None;
    }
    let canon_root = std::fs::canonicalize(vault_root).ok()?;
    let note_rel = note_path.trim_start_matches(['/', '\\']);

    let mut candidates = Vec::with_capacity(2);
    if let Some(parent) = Path::new(note_rel)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        candidates.push(canon_root.join(parent).join(rel_path));
    }
    candidates.push(canon_root.join(rel_path));

    for cand in candidates {
        let Ok(canon) = std::fs::canonicalize(&cand) else {
            continue;
        };
        if canon.starts_with(&canon_root)
            && canon.is_file()
            && canon
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(is_image_ext)
        {
            return Some(canon);
        }
    }
    None
}

fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tiff"
    )
}

/// Parses a `> [!kind] Optional title` callout header line.
pub fn parse_callout_head(line: &str) -> Option<CalloutHead> {
    let after_quote = line.trim_start().strip_prefix('>')?.trim_start();
    let after_bang = after_quote.strip_prefix("[!")?;
    let close = after_bang.find(']')?;
    let tag = &after_bang[..close];
    let (kind, default_label) = match tag.to_ascii_lowercase().as_str() {
        "note" | "info" => (CalloutKind::Note, "Note"),
        "tip" | "hint" => (CalloutKind::Tip, "Tip"),
        "warning" | "warn" => (CalloutKind::Warning, "Warning"),
        "important" => (CalloutKind::Important, "Important"),
        "caution" | "danger" | "bug" => (CalloutKind::Caution, "Caution"),
        _ => return None,
    };

    let mut rest = &after_bang[close + 1..];
    if let Some(after_fold) = rest.strip_prefix('+').or_else(|| rest.strip_prefix('-'))
        && (after_fold.is_empty() || after_fold.starts_with(char::is_whitespace))
    {
        rest = after_fold;
    }
    let title = rest.trim();
    let label = if title.is_empty() {
        default_label.to_string()
    } else {
        title.to_string()
    };
    Some(CalloutHead { kind, label })
}

/// Returns the ATX heading level `1..=6` for `# `..`###### ` lines.
pub fn heading_level(line: &str) -> Option<u8> {
    let lead = line.bytes().take_while(|&b| b == b' ').count();
    if lead > 3 {
        return None;
    }
    let rest = &line[lead..];
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    matches!(rest.as_bytes().get(hashes), Some(b' ' | b'\t')).then_some(hashes as u8)
}

/// Returns the foldable line range `heading_line + 1 .. end` beneath a heading.
pub fn heading_fold_range(
    lines: &[&str],
    heading_line: usize,
    verbatim: &[Range<usize>],
) -> Option<Range<usize>> {
    if heading_line >= lines.len() || in_ranges(heading_line, verbatim) {
        return None;
    }
    let this_level = heading_level(lines[heading_line])?;
    let mut end = lines.len();
    for (ix, &line) in lines.iter().enumerate().skip(heading_line + 1) {
        if !in_ranges(ix, verbatim)
            && let Some(level) = heading_level(line)
            && level <= this_level
        {
            end = ix;
            break;
        }
    }
    (end > heading_line + 1).then_some(heading_line + 1..end)
}

fn in_ranges(at: usize, ranges: &[Range<usize>]) -> bool {
    ranges.iter().any(|r| r.contains(&at))
}

/// Returns the callout kinds as `(name, label)`, filtered case-insensitively by `query`.
pub fn callout_items(query: &str) -> Vec<(&'static str, &'static str)> {
    let mut items = vec![
        ("note", "Note"),
        ("tip", "Tip"),
        ("important", "Important"),
        ("warning", "Warning"),
        ("caution", "Caution"),
    ];
    let q = query.to_ascii_lowercase();
    items.retain(|(name, _)| name.contains(&q));
    items.sort_by_key(|(name, _)| !name.starts_with(&q));
    items
}

/// Returns slash commands filtered case-insensitively by `query`, using `today` for `date`.
pub fn slash_items(query: &str, today: &str) -> Vec<SlashItem> {
    let mut items = vec![
        SlashItem {
            name: "h1",
            label: "Heading 1",
            insert: "# ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "h2",
            label: "Heading 2",
            insert: "## ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "h3",
            label: "Heading 3",
            insert: "### ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "task",
            label: "Task list",
            insert: "- [ ] ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "bullet",
            label: "Bullet list",
            insert: "- ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "numbered",
            label: "Numbered list",
            insert: "1. ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "quote",
            label: "Quote",
            insert: "> ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "callout",
            label: "Callout",
            insert: "> [!note]\n> ".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "code",
            label: "Code block",
            insert: "```\n\n```".to_string(),
            caret_back: 4,
        },
        SlashItem {
            name: "mermaid",
            label: "Mermaid diagram",
            insert: "```mermaid\nflowchart TD\n    A[Start] --> B[End]\n```".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "query",
            label: "Query table",
            insert: "```query\ncolumns: title, status\n```".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "typst",
            label: "Typst block",
            insert: "```typst\n\n```".to_string(),
            caret_back: 4,
        },
        SlashItem {
            name: "table",
            label: "Table",
            insert: "| Col 1 | Col 2 |\n| --- | --- |\n|  |  |".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "divider",
            label: "Divider",
            insert: "---".to_string(),
            caret_back: 0,
        },
        SlashItem {
            name: "math",
            label: "Math block",
            insert: "$$\n\n$$".to_string(),
            caret_back: 3,
        },
        SlashItem {
            name: "embed",
            label: "Note embed",
            insert: "![[]]".to_string(),
            caret_back: 2,
        },
        SlashItem {
            name: "date",
            label: "Today's date",
            insert: today.to_string(),
            caret_back: 0,
        },
    ];

    if query.is_empty() {
        return items;
    }
    let q = query.to_ascii_lowercase();
    items.retain(|item| {
        item.name.to_ascii_lowercase().contains(&q) || item.label.to_ascii_lowercase().contains(&q)
    });
    items.sort_by_key(|item| {
        let name_prefix = item.name.to_ascii_lowercase().starts_with(&q);
        let label_prefix = item.label.to_ascii_lowercase().starts_with(&q);
        !(name_prefix || label_prefix)
    });
    items
}

/// Finds single-dollar `$...$` inline math spans outside `code_spans`.
pub fn inline_math_spans(line: &str, code_spans: &[Range<usize>]) -> Vec<Range<usize>> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < b.len() {
        if b[i] != b'$' || in_ranges(i, code_spans) || is_escaped(b, i) {
            i += 1;
            continue;
        }
        let run = b[i..].iter().take_while(|&&c| c == b'$').count();
        if run > 1 {
            i += run;
            continue;
        }
        let after_open = line[i + 1..].chars().next();
        if after_open.is_none_or(char::is_whitespace) {
            i += 1;
            continue;
        }

        let mut j = i + 1;
        let mut closed = None;
        while j < b.len() {
            if in_ranges(j, code_spans) {
                j += 1;
                continue;
            }
            if b[j] == b'$' && !is_escaped(b, j) {
                let close_run = b[j..].iter().take_while(|&&c| c == b'$').count();
                if close_run > 1 {
                    j += close_run;
                    continue;
                }
                let before_close = line[..j].chars().next_back();
                let after_close_digit = b.get(j + 1).is_some_and(u8::is_ascii_digit);
                if j > i + 1
                    && !after_close_digit
                    && before_close.is_some_and(|c| !c.is_whitespace())
                    && !overlaps(i..j + 1, code_spans)
                {
                    closed = Some(j);
                    break;
                }
            }
            j += 1;
        }

        match closed {
            Some(end) => {
                out.push(i..end + 1);
                i = end + 1;
            }
            None => i += 1,
        }
    }

    out
}

fn is_escaped(b: &[u8], pos: usize) -> bool {
    b[..pos].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1
}

fn overlaps(range: Range<usize>, spans: &[Range<usize>]) -> bool {
    spans
        .iter()
        .any(|s| s.start < range.end && range.start < s.end)
}

/// Substitutes common LaTeX commands with readable Unicode symbols.
pub fn pretty_math(latex: &str) -> String {
    let mut out = String::with_capacity(latex.len());
    let mut i = 0;

    while i < latex.len() {
        let rest = &latex[i..];
        if let Some(after_slash) = rest.strip_prefix('\\') {
            let cmd_len = after_slash
                .bytes()
                .take_while(u8::is_ascii_alphabetic)
                .count();
            if cmd_len > 0 {
                let cmd = &after_slash[..cmd_len];
                if let Some(sym) = latex_symbol(cmd) {
                    out.push_str(sym);
                } else {
                    out.push('\\');
                    out.push_str(cmd);
                }
                i += 1 + cmd_len;
                continue;
            }
            out.push('\\');
            i += 1;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn latex_symbol(cmd: &str) -> Option<&'static str> {
    match cmd {
        "alpha" => Some("\u{03b1}"),
        "beta" => Some("\u{03b2}"),
        "gamma" => Some("\u{03b3}"),
        "delta" => Some("\u{03b4}"),
        "epsilon" | "varepsilon" => Some("\u{03b5}"),
        "zeta" => Some("\u{03b6}"),
        "eta" => Some("\u{03b7}"),
        "theta" => Some("\u{03b8}"),
        "vartheta" => Some("\u{03d1}"),
        "iota" => Some("\u{03b9}"),
        "kappa" => Some("\u{03ba}"),
        "lambda" => Some("\u{03bb}"),
        "mu" => Some("\u{03bc}"),
        "nu" => Some("\u{03bd}"),
        "xi" => Some("\u{03be}"),
        "omicron" => Some("\u{03bf}"),
        "pi" => Some("\u{03c0}"),
        "varpi" => Some("\u{03d6}"),
        "rho" => Some("\u{03c1}"),
        "varrho" => Some("\u{03f1}"),
        "sigma" => Some("\u{03c3}"),
        "varsigma" => Some("\u{03c2}"),
        "tau" => Some("\u{03c4}"),
        "upsilon" => Some("\u{03c5}"),
        "phi" | "varphi" => Some("\u{03c6}"),
        "chi" => Some("\u{03c7}"),
        "psi" => Some("\u{03c8}"),
        "omega" => Some("\u{03c9}"),
        "Alpha" => Some("\u{0391}"),
        "Beta" => Some("\u{0392}"),
        "Gamma" => Some("\u{0393}"),
        "Delta" => Some("\u{0394}"),
        "Epsilon" => Some("\u{0395}"),
        "Zeta" => Some("\u{0396}"),
        "Eta" => Some("\u{0397}"),
        "Theta" => Some("\u{0398}"),
        "Iota" => Some("\u{0399}"),
        "Kappa" => Some("\u{039a}"),
        "Lambda" => Some("\u{039b}"),
        "Mu" => Some("\u{039c}"),
        "Nu" => Some("\u{039d}"),
        "Xi" => Some("\u{039e}"),
        "Omicron" => Some("\u{039f}"),
        "Pi" => Some("\u{03a0}"),
        "Rho" => Some("\u{03a1}"),
        "Sigma" => Some("\u{03a3}"),
        "Tau" => Some("\u{03a4}"),
        "Upsilon" => Some("\u{03a5}"),
        "Phi" => Some("\u{03a6}"),
        "Chi" => Some("\u{03a7}"),
        "Psi" => Some("\u{03a8}"),
        "Omega" => Some("\u{03a9}"),
        "sum" => Some("\u{2211}"),
        "prod" => Some("\u{220f}"),
        "int" => Some("\u{222b}"),
        "partial" => Some("\u{2202}"),
        "nabla" => Some("\u{2207}"),
        "infty" => Some("\u{221e}"),
        "pm" => Some("\u{00b1}"),
        "mp" => Some("\u{2213}"),
        "times" => Some("\u{00d7}"),
        "cdot" => Some("\u{00b7}"),
        "div" => Some("\u{00f7}"),
        "le" | "leq" => Some("\u{2264}"),
        "ge" | "geq" => Some("\u{2265}"),
        "ne" | "neq" => Some("\u{2260}"),
        "approx" => Some("\u{2248}"),
        "equiv" => Some("\u{2261}"),
        "to" | "rightarrow" => Some("\u{2192}"),
        "leftarrow" => Some("\u{2190}"),
        "Rightarrow" => Some("\u{21d2}"),
        "Leftarrow" => Some("\u{21d0}"),
        "leftrightarrow" => Some("\u{2194}"),
        "Leftrightarrow" | "iff" => Some("\u{21d4}"),
        "mapsto" => Some("\u{21a6}"),
        "in" => Some("\u{2208}"),
        "notin" => Some("\u{2209}"),
        "subset" => Some("\u{2282}"),
        "subseteq" => Some("\u{2286}"),
        "supset" => Some("\u{2283}"),
        "supseteq" => Some("\u{2287}"),
        "cup" => Some("\u{222a}"),
        "cap" => Some("\u{2229}"),
        "forall" => Some("\u{2200}"),
        "exists" => Some("\u{2203}"),
        "emptyset" | "varnothing" => Some("\u{2205}"),
        "sqrt" => Some("\u{221a}"),
        "dots" | "ldots" => Some("\u{2026}"),
        "cdots" => Some("\u{22ef}"),
        "neg" | "lnot" => Some("\u{00ac}"),
        "land" | "wedge" => Some("\u{2227}"),
        "lor" | "vee" => Some("\u{2228}"),
        "propto" => Some("\u{221d}"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span_texts<'a>(line: &'a str, spans: &[CodeSpan]) -> Vec<(&'a str, TokenKind)> {
        spans
            .iter()
            .map(|s| (&line[s.range.clone()], s.kind))
            .collect()
    }

    #[test]
    fn fence_language_parses_backticks_and_tildes() {
        assert_eq!(fence_language("```rust"), Some("rust"));
        assert_eq!(fence_language("~~~python"), Some("python"));
        assert_eq!(fence_language("  ````ts title=\"demo\""), Some("ts"));
        assert_eq!(fence_language("```c++\r\n"), Some("c++"));
        assert_eq!(fence_language("```"), None);
        assert_eq!(fence_language("~~~   "), None);
        assert_eq!(fence_language("    ```rust"), None);
        assert_eq!(fence_language("```inline```"), None);
        assert_eq!(fence_language("plain text"), None);
    }

    #[test]
    fn highlight_code_line_covers_languages_and_utf8() {
        let rust = "let count: usize = 42; // caf\u{e9} \"hi\\\"\"";
        let spans = highlight_code_line("rust", rust);
        assert_eq!(
            span_texts(rust, &spans),
            vec![
                ("let", TokenKind::Keyword),
                ("usize", TokenKind::Type),
                ("42", TokenKind::Number),
                ("// caf\u{e9} \"hi\\\"\"", TokenKind::Comment),
            ]
        );

        let range_expr = "for i in 0..10 { let x = 0xff_u32; }";
        assert_eq!(
            span_texts(range_expr, &highlight_code_line("rs", range_expr)),
            vec![
                ("for", TokenKind::Keyword),
                ("in", TokenKind::Keyword),
                ("0", TokenKind::Number),
                ("10", TokenKind::Number),
                ("let", TokenKind::Keyword),
                ("0xff_u32", TokenKind::Number),
            ]
        );

        let py = "def f(x: int) -> str: # note";
        assert_eq!(
            span_texts(py, &highlight_code_line("py", py)),
            vec![
                ("def", TokenKind::Keyword),
                ("int", TokenKind::Type),
                ("str", TokenKind::Type),
                ("# note", TokenKind::Comment),
            ]
        );

        let js = "const msg = 'caf\u{e9}'; // ok";
        assert_eq!(
            span_texts(js, &highlight_code_line("ts", js)),
            vec![
                ("const", TokenKind::Keyword),
                ("'caf\u{e9}'", TokenKind::String),
                ("// ok", TokenKind::Comment),
            ]
        );

        let sql = "SELECT id FROM users WHERE n = 1 -- end";
        assert_eq!(
            span_texts(sql, &highlight_code_line("sql", sql)),
            vec![
                ("SELECT", TokenKind::Keyword),
                ("FROM", TokenKind::Keyword),
                ("WHERE", TokenKind::Keyword),
                ("1", TokenKind::Number),
                ("-- end", TokenKind::Comment),
            ]
        );

        let json = "{\"ok\": true, \"n\": 3.14}";
        assert_eq!(
            span_texts(json, &highlight_code_line("json", json)),
            vec![
                ("\"ok\"", TokenKind::String),
                ("true", TokenKind::Keyword),
                ("\"n\"", TokenKind::String),
                ("3.14", TokenKind::Number),
            ]
        );

        for lang in [
            "c", "cpp", "c++", "h", "hpp", "go", "sh", "bash", "zsh", "shell", "yaml", "yml",
            "toml",
        ] {
            assert!(!highlight_code_line(lang, "123 \"a\"").is_empty(), "{lang}");
        }
        assert!(highlight_code_line("unknown_lang", "let x = 1;").is_empty());

        let rust_life = "fn f<'a, 'b>(s: &'a MyType) -> 'c'";
        let life_spans = highlight_code_line("rs", rust_life);
        for pair in life_spans.windows(2) {
            assert!(pair[0].range.end <= pair[1].range.start);
        }
        for s in &life_spans {
            assert!(rust_life.is_char_boundary(s.range.start));
            assert!(rust_life.is_char_boundary(s.range.end));
        }
        assert!(
            life_spans
                .iter()
                .any(|s| &rust_life[s.range.clone()] == "MyType" && s.kind == TokenKind::Type)
        );
        assert!(
            life_spans
                .iter()
                .any(|s| &rust_life[s.range.clone()] == "'c'" && s.kind == TokenKind::String)
        );
        assert!(
            !life_spans
                .iter()
                .any(|s| &rust_life[s.range.clone()] == "'a, '")
        );

        let utf8_edge = "\"caf\u{e9}\\\"\" caf\u{e9}1 \\";
        let edge_spans = highlight_code_line("python", utf8_edge);
        for s in &edge_spans {
            assert!(utf8_edge.is_char_boundary(s.range.start));
            assert!(utf8_edge.is_char_boundary(s.range.end));
        }
    }

    #[test]
    fn table_row_separator_and_navigation() {
        assert!(is_table_row("| a | b |"));
        assert!(is_table_row("  | a |"));
        assert!(!is_table_row("| only one"));
        assert!(!is_table_row("plain | text |"));

        assert!(is_table_separator("| --- | :---: | ---: |"));
        assert!(is_table_separator("| - | :-- |"));
        assert!(!is_table_separator("| a | b |"));
        assert!(!is_table_separator("| :: |"));
        assert!(!is_table_separator("not a table"));

        let row = "| alpha | beta |  |";
        assert_eq!(next_table_cell(row, 0, false), Some(2));
        assert_eq!(next_table_cell(row, 2, false), Some(10));
        assert_eq!(next_table_cell(row, 10, false), Some(17));
        assert_eq!(next_table_cell(row, 17, false), None);

        assert_eq!(next_table_cell(row, 17, true), Some(10));
        assert_eq!(next_table_cell(row, 10, true), Some(2));
        assert_eq!(next_table_cell(row, 2, true), None);
        assert_eq!(next_table_cell(row, row.len(), true), Some(17));
        assert_eq!(next_table_cell("not a table", 0, false), None);

        let no_trail = "| a | b";
        assert_eq!(next_table_cell(no_trail, 2, false), Some(6));
        assert_eq!(next_table_cell(no_trail, 6, true), Some(2));

        let utf8_row = "| caf\u{e9} | \u{65e5}\u{672c} |";
        let c2 = next_table_cell(utf8_row, 2, false).unwrap();
        assert_eq!(&utf8_row[c2..c2 + 3], "\u{65e5}");
    }

    #[test]
    fn board_embed_is_parsed_by_extension() {
        assert_eq!(
            parse_standalone_embed("![[arch.rboard]]"),
            Some(EmbedKind::Board {
                target: "arch.rboard".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![[docs/ARCH.RBOARD|x]]"),
            Some(EmbedKind::Board {
                target: "docs/ARCH.RBOARD|x".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![[arch.rboard.md]]"),
            Some(EmbedKind::Note {
                target: "arch.rboard.md".to_string(),
            })
        );
    }

    #[test]
    fn standalone_embeds_and_vault_image_resolution() {
        for target in ["a/Paper.PDF#hl-1", "paper.pdf#^hl-1|x", "paper.pdf#hl=hl-1"] {
            assert_eq!(
                parse_standalone_embed(&format!("![[{target}]]")),
                Some(EmbedKind::Highlight {
                    target: target.into()
                })
            );
        }
        for target in ["paper.pdf", "paper.pdf#page=2", "note#hl-1"] {
            assert_eq!(
                parse_standalone_embed(&format!("![[{target}]]")),
                Some(EmbedKind::Note {
                    target: target.into()
                })
            );
        }
        assert_eq!(
            parse_standalone_embed("  ![Diagram](assets/fig.png)  "),
            Some(EmbedKind::Image {
                alt: "Diagram".to_string(),
                path: "assets/fig.png".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![alt](a_(1).png)"),
            Some(EmbedKind::Image {
                alt: "alt".to_string(),
                path: "a_(1).png".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![[Other Note]]"),
            Some(EmbedKind::Note {
                target: "Other Note".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![[attachments/pic.png]]"),
            Some(EmbedKind::Image {
                alt: String::new(),
                path: "attachments/pic.png".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![[a/B.JPEG|300]]"),
            Some(EmbedKind::Image {
                alt: String::new(),
                path: "a/B.JPEG".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![[notes.png.md]]"),
            Some(EmbedKind::Note {
                target: "notes.png.md".to_string(),
            })
        );
        assert_eq!(
            parse_standalone_embed("![alt](https://example.com/a.png)"),
            None
        );
        assert_eq!(
            parse_standalone_embed("![alt](http://example.com/a.png)"),
            None
        );
        assert_eq!(parse_standalone_embed("![alt]()"), None);
        assert_eq!(parse_standalone_embed("![[]]"), None);
        assert_eq!(parse_standalone_embed("![[a]] ![[b]]"), None);
        assert_eq!(parse_standalone_embed("text ![alt](a.png)"), None);
        assert_eq!(parse_standalone_embed("![a](b.png) extra"), None);

        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        let outside = dir.path().join("outside.png");
        std::fs::create_dir_all(vault.join("notes/assets")).unwrap();
        std::fs::create_dir_all(vault.join("assets")).unwrap();
        std::fs::write(&outside, b"png").unwrap();
        let local = vault.join("notes/assets/pic.PNG");
        let root_img = vault.join("assets/shared.webp");
        let not_img = vault.join("notes/secret.txt");
        std::fs::write(&local, b"png").unwrap();
        std::fs::write(&root_img, b"webp").unwrap();
        std::fs::write(&not_img, b"txt").unwrap();

        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", "assets/pic.PNG"),
            Some(local.canonicalize().unwrap())
        );
        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", "assets/shared.webp"),
            Some(root_img.canonicalize().unwrap())
        );
        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", "../assets/shared.webp"),
            Some(root_img.canonicalize().unwrap())
        );
        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", "../../outside.png"),
            None
        );
        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", "../../../outside.png"),
            None
        );
        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", outside.to_str().unwrap()),
            None
        );
        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", "secret.txt"),
            None
        );
        assert_eq!(
            resolve_vault_image(&vault, "notes/daily.md", "assets"),
            None
        );
        assert_eq!(resolve_vault_image(&vault, "notes/daily.md", ""), None);
    }

    #[test]
    fn callouts_and_heading_folding() {
        assert_eq!(
            parse_callout_head("> [!NOTE]"),
            Some(CalloutHead {
                kind: CalloutKind::Note,
                label: "Note".to_string(),
            })
        );
        assert_eq!(
            parse_callout_head("> [!info]"),
            Some(CalloutHead {
                kind: CalloutKind::Note,
                label: "Note".to_string(),
            })
        );
        assert_eq!(
            parse_callout_head("> [!hint]+ Quick tip"),
            Some(CalloutHead {
                kind: CalloutKind::Tip,
                label: "Quick tip".to_string(),
            })
        );
        assert_eq!(
            parse_callout_head("> [!warn] Watch out"),
            Some(CalloutHead {
                kind: CalloutKind::Warning,
                label: "Watch out".to_string(),
            })
        );
        assert_eq!(
            parse_callout_head("> [!important]"),
            Some(CalloutHead {
                kind: CalloutKind::Important,
                label: "Important".to_string(),
            })
        );
        assert_eq!(
            parse_callout_head("> [!danger]"),
            Some(CalloutHead {
                kind: CalloutKind::Caution,
                label: "Caution".to_string(),
            })
        );
        assert_eq!(parse_callout_head("> plain quote"), None);
        assert_eq!(parse_callout_head("> [!unknown]"), None);

        assert_eq!(heading_level("# Title"), Some(1));
        assert_eq!(heading_level("   ###### Deep"), Some(6));
        assert_eq!(heading_level("####### Too deep"), None);
        assert_eq!(heading_level("#tag"), None);
        assert_eq!(heading_level("    # Indented"), None);

        let lines = [
            "# Top",
            "intro",
            "```",
            "# not a heading",
            "```",
            "## Sub",
            "body",
            "# Next",
        ];
        let verbatim = std::slice::from_ref(&(2..5));
        assert_eq!(heading_fold_range(&lines, 0, verbatim), Some(1..7));
        assert_eq!(heading_fold_range(&lines, 5, verbatim), Some(6..7));
        assert_eq!(heading_fold_range(&lines, 3, verbatim), None);
        assert_eq!(heading_fold_range(&lines, 7, verbatim), None);
    }

    #[test]
    fn slash_commands_and_math_helpers() {
        let all = slash_items("", "2026-12-16");
        assert_eq!(all.len(), 17);
        let mermaid = all.iter().find(|i| i.name == "mermaid").unwrap();
        assert_eq!(mermaid.label, "Mermaid diagram");
        assert_eq!(
            mermaid.insert,
            "```mermaid\nflowchart TD\n    A[Start] --> B[End]\n```"
        );
        assert_eq!(mermaid.caret_back, 0);
        let query = all.iter().find(|i| i.name == "query").unwrap();
        assert_eq!(query.label, "Query table");
        assert_eq!(query.insert, "```query\ncolumns: title, status\n```");
        let typst = all.iter().find(|i| i.name == "typst").unwrap();
        assert_eq!(typst.label, "Typst block");
        assert_eq!(typst.insert, "```typst\n\n```");
        assert_eq!(typst.caret_back, 4);
        assert_eq!(slash_items("merm", "")[0].name, "mermaid");
        let embed = all.iter().find(|i| i.name == "embed").unwrap();
        assert_eq!(embed.insert, "![[]]");
        assert_eq!(embed.caret_back, 2);
        let divider = slash_items("divide", "2026-12-16");
        assert_eq!(divider[0].insert, "---");
        let code = all.iter().find(|i| i.name == "code").unwrap();
        assert_eq!(code.insert, "```\n\n```");
        assert_eq!(code.caret_back, 4);
        let math = all.iter().find(|i| i.name == "math").unwrap();
        assert_eq!(math.insert, "$$\n\n$$");
        assert_eq!(math.caret_back, 3);
        let date = all.iter().find(|i| i.name == "date").unwrap();
        assert_eq!(date.insert, "2026-12-16");

        let filtered = slash_items("cal", "2026-12-16");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "callout");

        let h_filtered = slash_items("H", "2026-12-16");
        assert_eq!(h_filtered[0].name, "h1");
        assert!(h_filtered.iter().any(|i| i.name == "math"));

        let line = "see $x + \\alpha$ and `$ignored$` and $$y$$";
        let code_spans = std::slice::from_ref(&(21..32));
        assert_eq!(inline_math_spans(line, code_spans), vec![4..16]);
        assert_eq!(
            inline_math_spans("$5 and $10", &[]),
            Vec::<Range<usize>>::new()
        );
        assert_eq!(inline_math_spans("\\$x$", &[]), Vec::<Range<usize>>::new());
        assert_eq!(inline_math_spans("$ a$", &[]), Vec::<Range<usize>>::new());
        assert_eq!(inline_math_spans("$a $", &[]), Vec::<Range<usize>>::new());
        assert_eq!(inline_math_spans("$$", &[]), Vec::<Range<usize>>::new());
        assert_eq!(
            inline_math_spans("$a$ + $\u{03b1}$", &[]),
            vec![0..3, 6..10]
        );

        assert_eq!(
            pretty_math("\\alpha + \\beta \\le \\infty"),
            "\u{03b1} + \u{03b2} \u{2264} \u{221e}"
        );
        assert_eq!(
            pretty_math("\\forall x \\in A \\Rightarrow \\exists y \\notin B"),
            "\u{2200} x \u{2208} A \u{21d2} \u{2203} y \u{2209} B"
        );
        assert_eq!(
            pretty_math(
                "\\sum \\prod \\int \\partial \\nabla \\pm \\mp \\times \\cdot \\div \\ge \\ne \\approx \\equiv \\to \\leftarrow \\iff \\subset \\subseteq \\cup \\cap \\emptyset \\sqrt \\dots \\ldots \\Alpha \\Omega"
            ),
            "\u{2211} \u{220f} \u{222b} \u{2202} \u{2207} \u{00b1} \u{2213} \u{00d7} \u{00b7} \u{00f7} \u{2265} \u{2260} \u{2248} \u{2261} \u{2192} \u{2190} \u{21d4} \u{2282} \u{2286} \u{222a} \u{2229} \u{2205} \u{221a} \u{2026} \u{2026} \u{0391} \u{03a9}"
        );
        assert_eq!(pretty_math("caf\u{e9} \\"), "caf\u{e9} \\");
    }

    #[test]
    fn callout_items_list_the_five_kinds_and_filter() {
        let names = |q: &str| callout_items(q).iter().map(|i| i.0).collect::<Vec<_>>();
        assert_eq!(
            names(""),
            ["note", "tip", "important", "warning", "caution"]
        );
        assert_eq!(names("TI"), ["tip", "caution"]);
        assert_eq!(names("warn"), ["warning"]);
        assert!(names("zzz").is_empty());
        for (name, label) in callout_items("") {
            let head = parse_callout_head(&format!("> [!{name}]")).unwrap();
            assert_eq!(head.label, label);
        }
    }
}
