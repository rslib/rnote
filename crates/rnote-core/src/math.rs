//! Pure-Rust LaTeX math AST parser and inline Unicode formatter.

const MAX_DEPTH: usize = 32;
const MAX_TOKENS: usize = 4_096;

/// Parsed LaTeX math expression.
#[derive(Debug, Clone, PartialEq)]
pub struct MathExpr {
    pub nodes: Vec<MathNode>,
}

/// Font style applied by commands such as `\mathbb` or `\mathbf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathStyle {
    Normal,
    Bold,
    Blackboard,
    Calligraphic,
    Sans,
    Mono,
}

/// Diacritical or bar accent applied to a math sub-expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentKind {
    Hat,
    Bar,
    Overline,
    Underline,
    Vec,
    Tilde,
    Dot,
    Ddot,
}

/// Environment kind for matrices and aligned multi-row blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixKind {
    Plain,
    Paren,
    Bracket,
    Brace,
    Pipe,
    DoublePipe,
    Cases,
    Aligned,
}

/// Node in a parsed LaTeX math AST.
#[derive(Debug, Clone, PartialEq)]
pub enum MathNode {
    Ident(String),
    Number(String),
    Op(String),
    Punct(String),
    Symbol(String),
    Text(String),
    Styled {
        style: MathStyle,
        body: Vec<MathNode>,
    },
    Frac {
        num: Vec<MathNode>,
        den: Vec<MathNode>,
        bar: bool,
    },
    Sqrt {
        index: Option<Vec<MathNode>>,
        radicand: Vec<MathNode>,
    },
    Script {
        base: Box<MathNode>,
        sub: Option<Vec<MathNode>>,
        sup: Option<Vec<MathNode>>,
    },
    BigOp {
        symbol: String,
        limits: bool,
        sub: Option<Vec<MathNode>>,
        sup: Option<Vec<MathNode>>,
    },
    Accent {
        kind: AccentKind,
        body: Vec<MathNode>,
    },
    Delimited {
        left: String,
        right: String,
        body: Vec<MathNode>,
    },
    Matrix {
        kind: MatrixKind,
        rows: Vec<Vec<Vec<MathNode>>>,
    },
    Space(f32),
    Group(Vec<MathNode>),
}

/// Parses LaTeX math source into a bounded AST without panicking on malformed input.
pub fn parse_math(latex: &str) -> MathExpr {
    let mut parser = Parser::new(latex);
    MathExpr {
        nodes: parser.parse_nodes(Stop::None),
    }
}

/// Formats LaTeX math source into a single-line Unicode string for inline display.
pub fn format_inline_math(latex: &str) -> String {
    let expr = parse_math(latex);
    format_nodes(&expr.nodes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    None,
    BraceClose,
    BracketClose,
    Right,
    MatrixCell,
}

enum MatrixBreak {
    Cell,
    Row,
    End,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    tokens: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            tokens: 0,
            depth: 0,
        }
    }

    fn exhausted(&self) -> bool {
        self.pos >= self.src.len() || self.tokens >= MAX_TOKENS
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek_char() {
            if ch.is_ascii_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn tick(&mut self) -> bool {
        if self.tokens >= MAX_TOKENS {
            return false;
        }
        self.tokens += 1;
        true
    }

    fn peek_command(&self) -> Option<&'a str> {
        let rest = self.src.get(self.pos..)?.strip_prefix('\\')?;
        let alpha_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        if alpha_len > 0 {
            Some(&rest[..alpha_len])
        } else {
            let ch = rest.chars().next()?;
            Some(&rest[..ch.len_utf8()])
        }
    }

    fn read_command(&mut self) -> Option<&'a str> {
        let cmd = self.peek_command()?;
        self.pos += 1 + cmd.len();
        Some(cmd)
    }

    fn skip_balanced_braces(&mut self) {
        let mut level = 1usize;
        while !self.exhausted() && level > 0 {
            match self.next_char() {
                Some('{') => level += 1,
                Some('}') => level -= 1,
                Some('\\') => {
                    let _ = self.next_char();
                }
                Some(_) => {}
                None => break,
            }
            self.tokens = self.tokens.saturating_add(1);
        }
    }

    fn parse_nodes(&mut self, stop: Stop) -> Vec<MathNode> {
        let mut out = Vec::new();
        while !self.exhausted() {
            self.skip_ws();
            if self.exhausted() {
                break;
            }

            match self.peek_char() {
                Some('}') => {
                    if matches!(stop, Stop::BraceClose) {
                        self.pos += 1;
                    } else if matches!(stop, Stop::None | Stop::Right | Stop::MatrixCell) {
                        self.pos += 1;
                        let _ = self.tick();
                        continue;
                    }
                    break;
                }
                Some(']') if matches!(stop, Stop::BracketClose) => {
                    self.pos += 1;
                    break;
                }
                Some('&') if matches!(stop, Stop::MatrixCell) => break,
                Some('\\') => {
                    if let Some(cmd) = self.peek_command() {
                        if cmd == "right" && matches!(stop, Stop::Right) {
                            break;
                        }
                        if matches!(cmd, "\\" | "end") && matches!(stop, Stop::MatrixCell) {
                            break;
                        }
                    }
                }
                None => break,
                _ => {}
            }

            if self.depth >= MAX_DEPTH {
                // Consume flatly without recursing so deeply nested input cannot overflow.
                if self.next_char() == Some('{') {
                    self.skip_balanced_braces();
                }
                let _ = self.tick();
                continue;
            }

            let prev_pos = self.pos;
            if let Some(node) = self.parse_atom_with_scripts() {
                out.push(node);
            } else if self.pos == prev_pos {
                self.next_char();
                let _ = self.tick();
            }
        }
        out
    }

    fn parse_atom_with_scripts(&mut self) -> Option<MathNode> {
        self.skip_ws();
        if self.exhausted() {
            return None;
        }

        let mut base = match self.peek_char()? {
            '_' | '^' | '\'' => MathNode::Group(Vec::new()),
            _ => self.parse_atom()?,
        };

        loop {
            self.skip_ws();
            if self.exhausted() {
                break;
            }

            if let MathNode::BigOp { limits, .. } = &mut base
                && let Some(cmd) = self.peek_command()
            {
                if cmd == "limits" {
                    self.read_command();
                    if !self.tick() {
                        break;
                    }
                    *limits = true;
                    continue;
                }
                if cmd == "nolimits" {
                    self.read_command();
                    if !self.tick() {
                        break;
                    }
                    *limits = false;
                    continue;
                }
            }

            match self.peek_char() {
                Some('_') => {
                    self.pos += 1;
                    if !self.tick() {
                        break;
                    }
                    let arg = self.parse_arg();
                    attach_script(&mut base, Some(arg), None);
                }
                Some('^') => {
                    self.pos += 1;
                    if !self.tick() {
                        break;
                    }
                    let arg = self.parse_arg();
                    attach_script(&mut base, None, Some(arg));
                }
                Some('\'') => {
                    let count = self.consume_primes();
                    let sym = prime_symbol(count);
                    attach_script(&mut base, None, Some(vec![MathNode::Symbol(sym)]));
                }
                _ => break,
            }
        }

        Some(base)
    }

    fn consume_primes(&mut self) -> usize {
        let mut count = 0usize;
        while self.peek_char() == Some('\'') && self.tick() {
            self.pos += 1;
            count += 1;
        }
        count
    }

    fn parse_atom(&mut self) -> Option<MathNode> {
        self.skip_ws();
        if self.exhausted() {
            return None;
        }

        let ch = self.peek_char()?;
        match ch {
            '{' => {
                self.pos += 1;
                if !self.tick() {
                    return None;
                }
                self.depth += 1;
                let inner = self.parse_nodes(Stop::BraceClose);
                self.depth -= 1;
                Some(MathNode::Group(inner))
            }
            '\\' => self.parse_backslash(),
            '0'..='9' => {
                if !self.tick() {
                    return None;
                }
                Some(MathNode::Number(self.read_number()))
            }
            '.' => {
                if !self.tick() {
                    return None;
                }
                if self.src[self.pos + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
                {
                    Some(MathNode::Number(self.read_number()))
                } else {
                    self.pos += 1;
                    Some(MathNode::Punct(".".into()))
                }
            }
            '+' | '=' | '<' | '>' | '*' | '/' => {
                if !self.tick() {
                    return None;
                }
                self.pos += 1;
                Some(MathNode::Op(ch.to_string()))
            }
            '-' => {
                if !self.tick() {
                    return None;
                }
                self.pos += 1;
                Some(MathNode::Op("\u{2212}".into()))
            }
            ',' | ';' | ':' | '(' | ')' | '[' | ']' | '!' | '|' => {
                if !self.tick() {
                    return None;
                }
                self.pos += 1;
                Some(MathNode::Punct(ch.to_string()))
            }
            '&' => {
                if !self.tick() {
                    return None;
                }
                self.pos += 1;
                None
            }
            c if c.is_alphabetic() => {
                if !self.tick() {
                    return None;
                }
                self.pos += c.len_utf8();
                Some(MathNode::Ident(c.to_string()))
            }
            c => {
                if !self.tick() {
                    return None;
                }
                self.pos += c.len_utf8();
                Some(MathNode::Symbol(c.to_string()))
            }
        }
    }

    fn read_number(&mut self) -> String {
        let start = self.pos;
        let mut seen_dot = false;
        while let Some(ch) = self.peek_char() {
            if ch.is_ascii_digit() {
                self.pos += 1;
            } else if ch == '.' && !seen_dot {
                let next = self.src[self.pos + 1..].chars().next();
                if next.is_some_and(|c| c.is_ascii_digit()) {
                    seen_dot = true;
                    self.pos += 1;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        self.src[start..self.pos].to_string()
    }

    fn parse_arg(&mut self) -> Vec<MathNode> {
        self.skip_ws();
        if self.exhausted() {
            return Vec::new();
        }
        if self.depth >= MAX_DEPTH {
            if self.next_char() == Some('{') {
                self.skip_balanced_braces();
            }
            let _ = self.tick();
            return Vec::new();
        }
        if self.peek_char() == Some('{') {
            self.pos += 1;
            if !self.tick() {
                return Vec::new();
            }
            self.depth += 1;
            let inner = self.parse_nodes(Stop::BraceClose);
            self.depth -= 1;
            inner
        } else {
            self.depth += 1;
            let atom = self.parse_atom();
            self.depth -= 1;
            atom.into_iter().collect()
        }
    }

    fn parse_optional_bracket(&mut self) -> Option<Vec<MathNode>> {
        self.skip_ws();
        if self.exhausted() || self.peek_char() != Some('[') {
            return None;
        }
        self.pos += 1;
        if !self.tick() {
            return None;
        }
        if self.depth >= MAX_DEPTH {
            return Some(Vec::new());
        }
        self.depth += 1;
        let inner = self.parse_nodes(Stop::BracketClose);
        self.depth -= 1;
        Some(inner)
    }

    fn read_raw_braced_text(&mut self) -> String {
        self.skip_ws();
        if self.exhausted() {
            return String::new();
        }
        if self.peek_char() != Some('{') {
            return self.next_char().map(|c| c.to_string()).unwrap_or_default();
        }
        self.pos += 1;
        let start = self.pos;
        let mut level = 1usize;
        while !self.exhausted() && level > 0 {
            match self.next_char() {
                Some('{') => level += 1,
                Some('}') => {
                    level -= 1;
                    if level == 0 {
                        return self.src[start..self.pos - 1].to_string();
                    }
                }
                Some('\\') => {
                    let _ = self.next_char();
                }
                Some(_) => {}
                None => break,
            }
            self.tokens = self.tokens.saturating_add(1);
        }
        self.src[start..self.pos].to_string()
    }

    fn parse_delimiter(&mut self) -> String {
        self.skip_ws();
        if self.exhausted() {
            return String::new();
        }
        if self.peek_char() == Some('\\') {
            if let Some(cmd) = self.read_command() {
                let _ = self.tick();
                return match cmd {
                    "{" => "{".into(),
                    "}" => "}".into(),
                    "|" => "\u{2016}".into(),
                    "langle" => "\u{27e8}".into(),
                    "rangle" => "\u{27e9}".into(),
                    "lfloor" => "\u{230a}".into(),
                    "rfloor" => "\u{230b}".into(),
                    "lceil" => "\u{2308}".into(),
                    "rceil" => "\u{2309}".into(),
                    "backslash" => "\\".into(),
                    "." => String::new(),
                    other => format!("\\{other}"),
                };
            }
            return String::new();
        }
        let Some(ch) = self.next_char() else {
            return String::new();
        };
        let _ = self.tick();
        if ch == '.' {
            String::new()
        } else {
            ch.to_string()
        }
    }

    fn parse_backslash(&mut self) -> Option<MathNode> {
        if !self.tick() {
            return None;
        }
        let Some(cmd) = self.read_command() else {
            self.pos += 1;
            return Some(MathNode::Symbol("\\".into()));
        };

        if let Some(width) = space_command(cmd) {
            return Some(MathNode::Space(width));
        }

        if let Some(style) = style_command(cmd) {
            let body = self.parse_arg();
            return Some(MathNode::Styled { style, body });
        }

        if let Some(kind) = accent_command(cmd) {
            let body = self.parse_arg();
            return Some(MathNode::Accent { kind, body });
        }

        if let Some((symbol, limits)) = big_op_command(cmd) {
            return Some(MathNode::BigOp {
                symbol: symbol.into(),
                limits,
                sub: None,
                sup: None,
            });
        }

        match cmd {
            "frac" | "dfrac" | "tfrac" => {
                let num = self.parse_arg();
                let den = self.parse_arg();
                Some(MathNode::Frac {
                    num,
                    den,
                    bar: true,
                })
            }
            "binom" | "dbinom" | "tbinom" => {
                let num = self.parse_arg();
                let den = self.parse_arg();
                Some(MathNode::Delimited {
                    left: "(".into(),
                    right: ")".into(),
                    body: vec![MathNode::Frac {
                        num,
                        den,
                        bar: false,
                    }],
                })
            }
            "sqrt" => {
                let index = self.parse_optional_bracket();
                let radicand = self.parse_arg();
                Some(MathNode::Sqrt { index, radicand })
            }
            "text" | "mathrm" => Some(MathNode::Text(self.read_raw_braced_text())),
            "operatorname" => {
                self.skip_ws();
                if self.peek_char() == Some('*') {
                    self.pos += 1;
                }
                Some(MathNode::Text(self.read_raw_braced_text()))
            }
            "left" => {
                let left = self.parse_delimiter();
                if self.depth >= MAX_DEPTH {
                    return Some(MathNode::Delimited {
                        left,
                        right: String::new(),
                        body: Vec::new(),
                    });
                }
                self.depth += 1;
                let body = self.parse_nodes(Stop::Right);
                self.depth -= 1;
                let right = if self.peek_command() == Some("right") {
                    self.read_command();
                    let _ = self.tick();
                    self.parse_delimiter()
                } else {
                    String::new()
                };
                Some(MathNode::Delimited { left, right, body })
            }
            "right" => {
                let _ = self.parse_delimiter();
                None
            }
            "begin" => Some(self.parse_matrix()),
            "end" => {
                let _ = self.read_raw_braced_text();
                None
            }
            "limits" | "nolimits" => None,
            "\\" => Some(MathNode::Space(1.0)),
            _ => {
                if let Some(name) = text_operator_command(cmd) {
                    Some(MathNode::Text(name.into()))
                } else if let Some(op) = op_command(cmd) {
                    Some(MathNode::Op(op.into()))
                } else if let Some(sym) = symbol_command(cmd) {
                    Some(MathNode::Symbol(sym.into()))
                } else {
                    Some(MathNode::Symbol(format!("\\{cmd}")))
                }
            }
        }
    }

    fn parse_matrix(&mut self) -> MathNode {
        let env = self.read_raw_braced_text();
        let kind = match env.trim() {
            "pmatrix" => MatrixKind::Paren,
            "bmatrix" => MatrixKind::Bracket,
            "Bmatrix" => MatrixKind::Brace,
            "vmatrix" => MatrixKind::Pipe,
            "Vmatrix" => MatrixKind::DoublePipe,
            "cases" => MatrixKind::Cases,
            "aligned" | "align" | "align*" => MatrixKind::Aligned,
            _ => MatrixKind::Plain,
        };

        if self.depth >= MAX_DEPTH {
            return MathNode::Matrix {
                kind,
                rows: Vec::new(),
            };
        }

        self.depth += 1;
        const MAX_MATRIX_ROWS: usize = 32;
        const MAX_MATRIX_COLS: usize = 32;
        let mut rows = Vec::new();
        let mut current_row = Vec::new();

        while !self.exhausted() {
            let cell = self.parse_nodes(Stop::MatrixCell);
            if rows.len() < MAX_MATRIX_ROWS && current_row.len() < MAX_MATRIX_COLS {
                current_row.push(cell);
            }
            match self.consume_matrix_break() {
                MatrixBreak::Cell => {}
                MatrixBreak::Row => {
                    if rows.len() < MAX_MATRIX_ROWS {
                        rows.push(std::mem::take(&mut current_row));
                    } else {
                        current_row.clear();
                    }
                }
                MatrixBreak::End => break,
            }
        }
        self.depth -= 1;

        if rows.len() < MAX_MATRIX_ROWS
            && !(current_row.is_empty()
                || (current_row.len() == 1 && current_row[0].is_empty() && !rows.is_empty()))
        {
            rows.push(current_row);
        }

        MathNode::Matrix { kind, rows }
    }

    fn consume_matrix_break(&mut self) -> MatrixBreak {
        self.skip_ws();
        if self.exhausted() {
            return MatrixBreak::End;
        }
        if self.peek_char() == Some('&') {
            self.pos += 1;
            let _ = self.tick();
            return MatrixBreak::Cell;
        }
        match self.peek_command() {
            Some("\\") => {
                self.read_command();
                let _ = self.tick();
                MatrixBreak::Row
            }
            Some("end") => {
                self.read_command();
                let _ = self.tick();
                let _ = self.read_raw_braced_text();
                MatrixBreak::End
            }
            _ => MatrixBreak::End,
        }
    }
}

fn attach_script(base: &mut MathNode, sub: Option<Vec<MathNode>>, sup: Option<Vec<MathNode>>) {
    match base {
        MathNode::BigOp {
            sub: op_sub,
            sup: op_sup,
            ..
        } => {
            if let Some(new_sub) = sub {
                op_sub.get_or_insert_with(Vec::new).extend(new_sub);
            }
            if let Some(new_sup) = sup {
                op_sup.get_or_insert_with(Vec::new).extend(new_sup);
            }
        }
        MathNode::Script {
            sub: s_sub,
            sup: s_sup,
            ..
        } => {
            if let Some(new_sub) = sub {
                s_sub.get_or_insert_with(Vec::new).extend(new_sub);
            }
            if let Some(new_sup) = sup {
                s_sup.get_or_insert_with(Vec::new).extend(new_sup);
            }
        }
        _ => {
            let owned = std::mem::replace(base, MathNode::Group(Vec::new()));
            *base = MathNode::Script {
                base: Box::new(owned),
                sub,
                sup,
            };
        }
    }
}

fn prime_symbol(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "\u{2032}".into(),
        2 => "\u{2033}".into(),
        3 => "\u{2034}".into(),
        n => "\u{2032}".repeat(n),
    }
}

fn space_command(cmd: &str) -> Option<f32> {
    match cmd {
        "," => Some(0.2),
        ":" => Some(0.25),
        ";" => Some(0.3),
        " " => Some(0.35),
        "quad" => Some(1.0),
        "qquad" => Some(2.0),
        "!" => Some(-0.15),
        _ => None,
    }
}

fn style_command(cmd: &str) -> Option<MathStyle> {
    match cmd {
        "mathbf" | "boldsymbol" => Some(MathStyle::Bold),
        "mathbb" => Some(MathStyle::Blackboard),
        "mathcal" => Some(MathStyle::Calligraphic),
        "mathsf" => Some(MathStyle::Sans),
        "mathtt" => Some(MathStyle::Mono),
        "mathit" => Some(MathStyle::Normal),
        _ => None,
    }
}

fn accent_command(cmd: &str) -> Option<AccentKind> {
    match cmd {
        "hat" | "widehat" => Some(AccentKind::Hat),
        "bar" => Some(AccentKind::Bar),
        "overline" => Some(AccentKind::Overline),
        "underline" => Some(AccentKind::Underline),
        "vec" => Some(AccentKind::Vec),
        "tilde" | "widetilde" => Some(AccentKind::Tilde),
        "dot" => Some(AccentKind::Dot),
        "ddot" => Some(AccentKind::Ddot),
        _ => None,
    }
}

fn big_op_command(cmd: &str) -> Option<(&'static str, bool)> {
    match cmd {
        "sum" => Some(("\u{2211}", true)),
        "prod" => Some(("\u{220f}", true)),
        "coprod" => Some(("\u{2210}", true)),
        "bigcup" => Some(("\u{22c3}", true)),
        "bigcap" => Some(("\u{22c2}", true)),
        "bigoplus" => Some(("\u{2a01}", true)),
        "bigotimes" => Some(("\u{2a02}", true)),
        "lim" => Some(("lim", true)),
        "sup" => Some(("sup", true)),
        "inf" => Some(("inf", true)),
        "min" => Some(("min", true)),
        "max" => Some(("max", true)),
        "int" => Some(("\u{222b}", false)),
        "iint" => Some(("\u{222c}", false)),
        "iiint" => Some(("\u{222d}", false)),
        "oint" => Some(("\u{222e}", false)),
        _ => None,
    }
}

fn text_operator_command(cmd: &str) -> Option<&'static str> {
    match cmd {
        "sin" => Some("sin"),
        "cos" => Some("cos"),
        "tan" => Some("tan"),
        "cot" => Some("cot"),
        "sec" => Some("sec"),
        "csc" => Some("csc"),
        "arcsin" => Some("arcsin"),
        "arccos" => Some("arccos"),
        "arctan" => Some("arctan"),
        "sinh" => Some("sinh"),
        "cosh" => Some("cosh"),
        "tanh" => Some("tanh"),
        "log" => Some("log"),
        "ln" => Some("ln"),
        "exp" => Some("exp"),
        "det" => Some("det"),
        "Pr" => Some("Pr"),
        "arg" => Some("arg"),
        "ker" => Some("ker"),
        "dim" => Some("dim"),
        "deg" => Some("deg"),
        "gcd" => Some("gcd"),
        "hom" => Some("hom"),
        _ => None,
    }
}

fn op_command(cmd: &str) -> Option<&'static str> {
    match cmd {
        "pm" => Some("\u{00b1}"),
        "mp" => Some("\u{2213}"),
        "times" => Some("\u{00d7}"),
        "cdot" => Some("\u{00b7}"),
        "div" => Some("\u{00f7}"),
        "ast" => Some("\u{2217}"),
        "star" => Some("\u{22c6}"),
        "oplus" => Some("\u{2295}"),
        "otimes" => Some("\u{2297}"),
        "ominus" => Some("\u{2296}"),
        "oslash" => Some("\u{2298}"),
        "odot" => Some("\u{2299}"),
        "circ" => Some("\u{2218}"),
        "bullet" => Some("\u{2022}"),
        "le" | "leq" => Some("\u{2264}"),
        "ge" | "geq" => Some("\u{2265}"),
        "ne" | "neq" => Some("\u{2260}"),
        "approx" => Some("\u{2248}"),
        "equiv" => Some("\u{2261}"),
        "sim" => Some("\u{223c}"),
        "simeq" => Some("\u{2243}"),
        "cong" => Some("\u{2245}"),
        "propto" => Some("\u{221d}"),
        "ll" => Some("\u{226a}"),
        "gg" => Some("\u{226b}"),
        "to" | "rightarrow" => Some("\u{2192}"),
        "leftarrow" | "gets" => Some("\u{2190}"),
        "Rightarrow" | "implies" => Some("\u{21d2}"),
        "Leftarrow" | "impliedby" => Some("\u{21d0}"),
        "leftrightarrow" => Some("\u{2194}"),
        "Leftrightarrow" | "iff" => Some("\u{21d4}"),
        "mapsto" => Some("\u{21a6}"),
        "hookrightarrow" => Some("\u{21aa}"),
        "in" => Some("\u{2208}"),
        "notin" => Some("\u{2209}"),
        "ni" => Some("\u{220b}"),
        "subset" => Some("\u{2282}"),
        "subseteq" => Some("\u{2286}"),
        "supset" => Some("\u{2283}"),
        "supseteq" => Some("\u{2287}"),
        "subsetneq" => Some("\u{228a}"),
        "supsetneq" => Some("\u{228b}"),
        "cup" => Some("\u{222a}"),
        "cap" => Some("\u{2229}"),
        "setminus" => Some("\u{2216}"),
        "land" | "wedge" => Some("\u{2227}"),
        "lor" | "vee" => Some("\u{2228}"),
        "mid" => Some("\u{2223}"),
        "nmid" => Some("\u{2224}"),
        "vdash" => Some("\u{22a2}"),
        "models" => Some("\u{22a8}"),
        _ => None,
    }
}

fn symbol_command(cmd: &str) -> Option<&'static str> {
    match cmd {
        "alpha" => Some("\u{03b1}"),
        "beta" => Some("\u{03b2}"),
        "gamma" => Some("\u{03b3}"),
        "delta" => Some("\u{03b4}"),
        "epsilon" => Some("\u{03f5}"),
        "varepsilon" => Some("\u{03b5}"),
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
        "phi" => Some("\u{03d5}"),
        "varphi" => Some("\u{03c6}"),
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
        "partial" => Some("\u{2202}"),
        "nabla" => Some("\u{2207}"),
        "infty" => Some("\u{221e}"),
        "forall" => Some("\u{2200}"),
        "exists" => Some("\u{2203}"),
        "nexists" => Some("\u{2204}"),
        "emptyset" | "varnothing" => Some("\u{2205}"),
        "dots" | "ldots" => Some("\u{2026}"),
        "cdots" => Some("\u{22ef}"),
        "vdots" => Some("\u{22ee}"),
        "ddots" => Some("\u{22f1}"),
        "neg" | "lnot" => Some("\u{00ac}"),
        "hbar" => Some("\u{210f}"),
        "ell" => Some("\u{2113}"),
        "Re" => Some("\u{211c}"),
        "Im" => Some("\u{2111}"),
        "aleph" => Some("\u{2135}"),
        "angle" => Some("\u{2220}"),
        "perp" => Some("\u{22a5}"),
        "parallel" => Some("\u{2225}"),
        "therefore" => Some("\u{2234}"),
        "because" => Some("\u{2235}"),
        "langle" => Some("\u{27e8}"),
        "rangle" => Some("\u{27e9}"),
        "lfloor" => Some("\u{230a}"),
        "rfloor" => Some("\u{230b}"),
        "lceil" => Some("\u{2308}"),
        "rceil" => Some("\u{2309}"),
        "backslash" => Some("\\"),
        "{" => Some("{"),
        "}" => Some("}"),
        "|" => Some("\u{2016}"),
        "%" => Some("%"),
        "$" => Some("$"),
        "_" => Some("_"),
        "&" => Some("&"),
        "#" => Some("#"),
        _ => None,
    }
}

fn format_nodes(nodes: &[MathNode]) -> String {
    let mut out = String::new();
    let mut prev: Option<&MathNode> = None;
    let mut prev_was_unary_minus = false;

    for node in nodes {
        let is_op = matches!(node, MathNode::Op(_));
        let prev_is_op = matches!(prev, Some(MathNode::Op(_)));
        let prev_is_open = matches!(prev, Some(MathNode::Punct(p)) if p == "(" || p == "[");
        let prev_is_comma =
            matches!(prev, Some(MathNode::Punct(p)) if p == "," || p == ";" || p == ":");

        let is_unary_minus = matches!(node, MathNode::Op(o) if o == "\u{2212}")
            && (prev.is_none() || prev_is_op || prev_is_open || prev_is_comma);

        let needs_leading_space = if is_op {
            if is_unary_minus {
                prev_is_op || prev_is_comma
            } else {
                prev.is_some() && !prev_is_op && !prev_is_open
            }
        } else if prev_is_op {
            !prev_was_unary_minus
                && !matches!(node, MathNode::Punct(p) if p == "," || p == ";" || p == ")" || p == "]")
        } else {
            prev_is_comma
                && !matches!(node, MathNode::Punct(p) if p == ")" || p == "]" || p == "," || p == ";")
        };

        if needs_leading_space && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }

        let piece = format_node(node);
        if piece.starts_with(' ') && out.ends_with(' ') {
            out.push_str(&piece[1..]);
        } else {
            out.push_str(&piece);
        }

        if !matches!(node, MathNode::Space(w) if *w <= 0.0) {
            prev = Some(node);
            prev_was_unary_minus = is_unary_minus;
        }
    }

    out
}

fn format_node(node: &MathNode) -> String {
    match node {
        MathNode::Ident(s)
        | MathNode::Number(s)
        | MathNode::Op(s)
        | MathNode::Punct(s)
        | MathNode::Symbol(s)
        | MathNode::Text(s) => s.clone(),
        MathNode::Styled { style, body } => format_styled(*style, body),
        MathNode::Frac { num, den, bar } => {
            let num_s = format_fraction_part(num);
            let den_s = format_fraction_part(den);
            if *bar {
                format!("{num_s}/{den_s}")
            } else {
                format!("{num_s} choose {den_s}")
            }
        }
        MathNode::Sqrt { index, radicand } => {
            let body = if needs_parens(radicand) {
                format!("({})", format_nodes(radicand))
            } else {
                format_nodes(radicand)
            };
            match index {
                None => format!("\u{221a}{body}"),
                Some(idx) => {
                    let idx_s = format_nodes(idx);
                    match idx_s.as_str() {
                        "3" => format!("\u{221b}{body}"),
                        "4" => format!("\u{221c}{body}"),
                        _ => format!("{}\u{221a}{body}", format_script_sup(&idx_s)),
                    }
                }
            }
        }
        MathNode::Script { base, sub, sup } => {
            let mut out = format_script_base(base);
            if let Some(s) = sub {
                out.push_str(&format_script_sub(&format_nodes(s)));
            }
            if let Some(s) = sup {
                out.push_str(&format_script_sup(&format_nodes(s)));
            }
            out
        }
        MathNode::BigOp {
            symbol,
            limits: _,
            sub,
            sup,
        } => {
            let mut out = symbol.clone();
            if let Some(s) = sub {
                out.push_str(&format_script_sub(&format_nodes(s)));
            }
            if let Some(s) = sup {
                out.push_str(&format_script_sup(&format_nodes(s)));
            }
            out
        }
        MathNode::Accent { kind, body } => format_accent(*kind, &format_nodes(body)),
        MathNode::Delimited { left, right, body } => {
            format!("{left}{}{right}", format_nodes(body))
        }
        MathNode::Matrix { kind, rows } => format_matrix(*kind, rows),
        MathNode::Space(w) => {
            if *w > 0.0 {
                " ".into()
            } else {
                String::new()
            }
        }
        MathNode::Group(nodes) => format_nodes(nodes),
    }
}

fn format_fraction_part(nodes: &[MathNode]) -> String {
    let text = format_nodes(nodes);
    if needs_parens(nodes) {
        format!("({text})")
    } else {
        text
    }
}

fn format_script_base(base: &MathNode) -> String {
    let text = format_node(base);
    let mut inner = base;
    while let MathNode::Group(nodes) = inner {
        match nodes.as_slice() {
            [node] => inner = node,
            _ => break,
        }
    }
    let is_open = match inner {
        // These styles are for names, such as `\mathsf{Enc}`.
        MathNode::Styled {
            style: MathStyle::Sans | MathStyle::Mono,
            ..
        } => false,
        MathNode::Group(nodes) | MathNode::Styled { body: nodes, .. } => {
            needs_parens(nodes) && !is_in_parens(&text)
        }
        MathNode::Frac { .. } | MathNode::Sqrt { .. } => true,
        MathNode::Script { sup, .. } => sup.is_some(),
        _ => false,
    };
    if is_open { format!("({text})") } else { text }
}

/// True when the first `(` closes at the end.
fn is_in_parens(text: &str) -> bool {
    let mut depth = 0usize;
    let closed = text.char_indices().find(|&(_, c)| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => (),
        }
        depth == 0
    });
    text.starts_with('(') && closed.is_some_and(|(i, _)| i + 1 == text.len())
}

fn needs_parens(nodes: &[MathNode]) -> bool {
    let meaningful: Vec<&MathNode> = nodes
        .iter()
        .filter(|n| !matches!(n, MathNode::Space(_)))
        .collect();
    match meaningful.as_slice() {
        [] => false,
        [MathNode::Group(inner)] => needs_parens(inner),
        [MathNode::Frac { .. } | MathNode::Op(_)] => true,
        [_] => false,
        _ => true,
    }
}

fn format_styled(style: MathStyle, body: &[MathNode]) -> String {
    let text = format_nodes(body);
    match style {
        MathStyle::Blackboard => text.chars().map(blackboard_char).collect(),
        MathStyle::Normal
        | MathStyle::Bold
        | MathStyle::Calligraphic
        | MathStyle::Sans
        | MathStyle::Mono => text,
    }
}

fn blackboard_char(ch: char) -> char {
    match ch {
        'R' => '\u{211d}',
        'N' => '\u{2115}',
        'Z' => '\u{2124}',
        'Q' => '\u{211a}',
        'C' => '\u{2102}',
        'P' => '\u{2119}',
        'E' => '\u{1d53c}',
        'F' => '\u{1d53d}',
        'H' => '\u{210d}',
        other => other,
    }
}

fn is_combining_mark(ch: char) -> bool {
    matches!(ch, '\u{0300}'..='\u{036f}' | '\u{20d0}'..='\u{20ff}')
}

fn format_accent(kind: AccentKind, text: &str) -> String {
    let mark = match kind {
        AccentKind::Hat => '\u{0302}',
        AccentKind::Bar | AccentKind::Overline => '\u{0304}',
        AccentKind::Underline => '\u{0332}',
        AccentKind::Vec => '\u{20d7}',
        AccentKind::Tilde => '\u{0303}',
        AccentKind::Dot => '\u{0307}',
        AccentKind::Ddot => '\u{0308}',
    };
    if matches!(kind, AccentKind::Overline | AccentKind::Underline) {
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            out.push(ch);
            if !ch.is_whitespace() && !is_combining_mark(ch) {
                out.push(mark);
            }
        }
        out
    } else {
        let mut out = String::with_capacity(text.len() + mark.len_utf8());
        out.push_str(text);
        if !text.is_empty() {
            out.push(mark);
        }
        out
    }
}

fn format_matrix(kind: MatrixKind, rows: &[Vec<Vec<MathNode>>]) -> String {
    let (left, right, cell_sep) = match kind {
        MatrixKind::Plain => ("", "", ", "),
        MatrixKind::Paren => ("(", ")", ", "),
        MatrixKind::Bracket => ("[", "]", ", "),
        MatrixKind::Brace => ("{", "}", ", "),
        MatrixKind::Pipe => ("|", "|", ", "),
        MatrixKind::DoublePipe => ("\u{2016}", "\u{2016}", ", "),
        MatrixKind::Cases => ("{ ", "", " "),
        MatrixKind::Aligned => ("", "", " "),
    };
    let row_strings: Vec<String> = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| format_nodes(cell))
                .collect::<Vec<_>>()
                .join(cell_sep)
        })
        .collect();
    format!("{left}{}{right}", row_strings.join("; "))
}

fn format_script_sup(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if let Some(mapped) = to_superscript(text) {
        return mapped;
    }
    if is_single_simple_script(text) {
        format!("^{text}")
    } else {
        format!("^({text})")
    }
}

fn format_script_sub(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if let Some(mapped) = to_subscript(text) {
        return mapped;
    }
    if is_single_simple_script(text) {
        format!("_{text}")
    } else {
        format!("_({text})")
    }
}

fn is_single_simple_script(text: &str) -> bool {
    let mut chars = text.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_whitespace())
}

fn to_superscript(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let mapped = match ch {
            '0' => '\u{2070}',
            '1' => '\u{00b9}',
            '2' => '\u{00b2}',
            '3' => '\u{00b3}',
            '4' => '\u{2074}',
            '5' => '\u{2075}',
            '6' => '\u{2076}',
            '7' => '\u{2077}',
            '8' => '\u{2078}',
            '9' => '\u{2079}',
            '+' => '\u{207a}',
            '-' | '\u{2212}' => '\u{207b}',
            '=' => '\u{207c}',
            '(' => '\u{207d}',
            ')' => '\u{207e}',
            'n' => '\u{207f}',
            'i' => '\u{2071}',
            '\u{2032}' | '\u{2033}' | '\u{2034}' => ch,
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

fn to_subscript(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let mapped = match ch {
            '0' => '\u{2080}',
            '1' => '\u{2081}',
            '2' => '\u{2082}',
            '3' => '\u{2083}',
            '4' => '\u{2084}',
            '5' => '\u{2085}',
            '6' => '\u{2086}',
            '7' => '\u{2087}',
            '8' => '\u{2088}',
            '9' => '\u{2089}',
            '+' => '\u{208a}',
            '-' | '\u{2212}' => '\u{208b}',
            '=' => '\u{208c}',
            '(' => '\u{208d}',
            ')' => '\u{208e}',
            'a' => '\u{2090}',
            'e' => '\u{2091}',
            'o' => '\u{2092}',
            'x' => '\u{2093}',
            'h' => '\u{2095}',
            'k' => '\u{2096}',
            'l' => '\u{2097}',
            'm' => '\u{2098}',
            'n' => '\u{2099}',
            'p' => '\u{209a}',
            's' => '\u{209b}',
            't' => '\u{209c}',
            'i' => '\u{1d62}',
            'j' => '\u{2c7c}',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fractions_nested_fractions_and_binomials() {
        let frac = parse_math(r"\frac{a+b}{2}");
        assert_eq!(
            frac.nodes,
            vec![MathNode::Frac {
                num: vec![
                    MathNode::Ident("a".into()),
                    MathNode::Op("+".into()),
                    MathNode::Ident("b".into()),
                ],
                den: vec![MathNode::Number("2".into())],
                bar: true,
            }]
        );

        let nested = parse_math(r"\dfrac{1}{1+\tfrac{1}{x}}");
        assert_eq!(
            nested.nodes,
            vec![MathNode::Frac {
                num: vec![MathNode::Number("1".into())],
                den: vec![
                    MathNode::Number("1".into()),
                    MathNode::Op("+".into()),
                    MathNode::Frac {
                        num: vec![MathNode::Number("1".into())],
                        den: vec![MathNode::Ident("x".into())],
                        bar: true,
                    },
                ],
                bar: true,
            }]
        );

        let binom = parse_math(r"\binom{n}{k}");
        assert_eq!(
            binom.nodes,
            vec![MathNode::Delimited {
                left: "(".into(),
                right: ")".into(),
                body: vec![MathNode::Frac {
                    num: vec![MathNode::Ident("n".into())],
                    den: vec![MathNode::Ident("k".into())],
                    bar: false,
                }],
            }]
        );
    }

    #[test]
    fn parses_sqrt_with_and_without_index() {
        assert_eq!(
            parse_math(r"\sqrt{x}").nodes,
            vec![MathNode::Sqrt {
                index: None,
                radicand: vec![MathNode::Ident("x".into())],
            }]
        );

        assert_eq!(
            parse_math(r"\sqrt[3]{x+1}").nodes,
            vec![MathNode::Sqrt {
                index: Some(vec![MathNode::Number("3".into())]),
                radicand: vec![
                    MathNode::Ident("x".into()),
                    MathNode::Op("+".into()),
                    MathNode::Number("1".into()),
                ],
            }]
        );
    }

    #[test]
    fn parses_scripts_groups_and_primes() {
        assert_eq!(
            parse_math("x_i^2").nodes,
            vec![MathNode::Script {
                base: Box::new(MathNode::Ident("x".into())),
                sub: Some(vec![MathNode::Ident("i".into())]),
                sup: Some(vec![MathNode::Number("2".into())]),
            }]
        );

        assert_eq!(
            parse_math("{a+b}^{n+1}").nodes,
            vec![MathNode::Script {
                base: Box::new(MathNode::Group(vec![
                    MathNode::Ident("a".into()),
                    MathNode::Op("+".into()),
                    MathNode::Ident("b".into()),
                ])),
                sub: None,
                sup: Some(vec![
                    MathNode::Ident("n".into()),
                    MathNode::Op("+".into()),
                    MathNode::Number("1".into()),
                ]),
            }]
        );

        assert_eq!(
            parse_math("f'(x)").nodes,
            vec![
                MathNode::Script {
                    base: Box::new(MathNode::Ident("f".into())),
                    sub: None,
                    sup: Some(vec![MathNode::Symbol("\u{2032}".into())]),
                },
                MathNode::Punct("(".into()),
                MathNode::Ident("x".into()),
                MathNode::Punct(")".into()),
            ]
        );

        assert_eq!(
            parse_math("f''(x)").nodes[0],
            MathNode::Script {
                base: Box::new(MathNode::Ident("f".into())),
                sub: None,
                sup: Some(vec![MathNode::Symbol("\u{2033}".into())]),
            }
        );
    }

    #[test]
    fn parses_big_ops_and_limit_modifiers() {
        assert_eq!(
            parse_math(r"\sum_{i=1}^n").nodes,
            vec![MathNode::BigOp {
                symbol: "\u{2211}".into(),
                limits: true,
                sub: Some(vec![
                    MathNode::Ident("i".into()),
                    MathNode::Op("=".into()),
                    MathNode::Number("1".into()),
                ]),
                sup: Some(vec![MathNode::Ident("n".into())]),
            }]
        );

        assert_eq!(
            parse_math(r"\int_0^\infty").nodes,
            vec![MathNode::BigOp {
                symbol: "\u{222b}".into(),
                limits: false,
                sub: Some(vec![MathNode::Number("0".into())]),
                sup: Some(vec![MathNode::Symbol("\u{221e}".into())]),
            }]
        );

        assert_eq!(
            parse_math(r"\int\limits_0^\infty").nodes,
            vec![MathNode::BigOp {
                symbol: "\u{222b}".into(),
                limits: true,
                sub: Some(vec![MathNode::Number("0".into())]),
                sup: Some(vec![MathNode::Symbol("\u{221e}".into())]),
            }]
        );

        assert_eq!(
            parse_math(r"\sum\nolimits_{i=1}^n").nodes,
            vec![MathNode::BigOp {
                symbol: "\u{2211}".into(),
                limits: false,
                sub: Some(vec![
                    MathNode::Ident("i".into()),
                    MathNode::Op("=".into()),
                    MathNode::Number("1".into()),
                ]),
                sup: Some(vec![MathNode::Ident("n".into())]),
            }]
        );

        assert_eq!(
            parse_math(r"\lim_{x \to 0}").nodes,
            vec![MathNode::BigOp {
                symbol: "lim".into(),
                limits: true,
                sub: Some(vec![
                    MathNode::Ident("x".into()),
                    MathNode::Op("\u{2192}".into()),
                    MathNode::Number("0".into()),
                ]),
                sup: None,
            }]
        );
    }

    #[test]
    fn parses_matrices_cases_and_aligned() {
        let pmat = parse_math(r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}");
        assert_eq!(
            pmat.nodes,
            vec![MathNode::Matrix {
                kind: MatrixKind::Paren,
                rows: vec![
                    vec![
                        vec![MathNode::Number("1".into())],
                        vec![MathNode::Number("2".into())],
                    ],
                    vec![
                        vec![MathNode::Number("3".into())],
                        vec![MathNode::Number("4".into())],
                    ],
                ],
            }]
        );

        let bmat = parse_math(r"\begin{bmatrix} a & b \end{bmatrix}");
        assert_eq!(
            bmat.nodes,
            vec![MathNode::Matrix {
                kind: MatrixKind::Bracket,
                rows: vec![vec![
                    vec![MathNode::Ident("a".into())],
                    vec![MathNode::Ident("b".into())],
                ]],
            }]
        );

        let cases = parse_math(r"\begin{cases} x & x > 0 \\ -x & x \le 0 \end{cases}");
        assert_eq!(
            cases.nodes,
            vec![MathNode::Matrix {
                kind: MatrixKind::Cases,
                rows: vec![
                    vec![
                        vec![MathNode::Ident("x".into())],
                        vec![
                            MathNode::Ident("x".into()),
                            MathNode::Op(">".into()),
                            MathNode::Number("0".into()),
                        ],
                    ],
                    vec![
                        vec![MathNode::Op("\u{2212}".into()), MathNode::Ident("x".into())],
                        vec![
                            MathNode::Ident("x".into()),
                            MathNode::Op("\u{2264}".into()),
                            MathNode::Number("0".into()),
                        ],
                    ],
                ],
            }]
        );

        let aligned = parse_math(r"\begin{aligned} a &= 1 \\ b &= 2 \end{aligned}");
        assert_eq!(
            aligned.nodes,
            vec![MathNode::Matrix {
                kind: MatrixKind::Aligned,
                rows: vec![
                    vec![
                        vec![MathNode::Ident("a".into())],
                        vec![MathNode::Op("=".into()), MathNode::Number("1".into())],
                    ],
                    vec![
                        vec![MathNode::Ident("b".into())],
                        vec![MathNode::Op("=".into()), MathNode::Number("2".into())],
                    ],
                ],
            }]
        );
    }

    #[test]
    fn parses_delimited_accents_styles_spaces_and_text() {
        assert_eq!(
            parse_math(r"\left( x + 1 \right)").nodes,
            vec![MathNode::Delimited {
                left: "(".into(),
                right: ")".into(),
                body: vec![
                    MathNode::Ident("x".into()),
                    MathNode::Op("+".into()),
                    MathNode::Number("1".into()),
                ],
            }]
        );

        assert_eq!(
            parse_math(r"\left. f(x) \right|_0^1").nodes,
            vec![MathNode::Script {
                base: Box::new(MathNode::Delimited {
                    left: String::new(),
                    right: "|".into(),
                    body: vec![
                        MathNode::Ident("f".into()),
                        MathNode::Punct("(".into()),
                        MathNode::Ident("x".into()),
                        MathNode::Punct(")".into()),
                    ],
                }),
                sub: Some(vec![MathNode::Number("0".into())]),
                sup: Some(vec![MathNode::Number("1".into())]),
            }]
        );

        assert_eq!(
            parse_math(r"\hat{x} \bar{y} \vec{v} \overline{ab}").nodes,
            vec![
                MathNode::Accent {
                    kind: AccentKind::Hat,
                    body: vec![MathNode::Ident("x".into())],
                },
                MathNode::Accent {
                    kind: AccentKind::Bar,
                    body: vec![MathNode::Ident("y".into())],
                },
                MathNode::Accent {
                    kind: AccentKind::Vec,
                    body: vec![MathNode::Ident("v".into())],
                },
                MathNode::Accent {
                    kind: AccentKind::Overline,
                    body: vec![MathNode::Ident("a".into()), MathNode::Ident("b".into())],
                },
            ]
        );

        assert_eq!(
            parse_math(r"\mathbb{R} \mathbf{x} \text{if }").nodes,
            vec![
                MathNode::Styled {
                    style: MathStyle::Blackboard,
                    body: vec![MathNode::Ident("R".into())],
                },
                MathNode::Styled {
                    style: MathStyle::Bold,
                    body: vec![MathNode::Ident("x".into())],
                },
                MathNode::Text("if ".into()),
            ]
        );

        assert_eq!(
            parse_math(r"\,\:\;\ \quad\qquad\!").nodes,
            vec![
                MathNode::Space(0.2),
                MathNode::Space(0.25),
                MathNode::Space(0.3),
                MathNode::Space(0.35),
                MathNode::Space(1.0),
                MathNode::Space(2.0),
                MathNode::Space(-0.15),
            ]
        );
    }

    #[test]
    fn handles_malformed_and_adversarial_inputs_without_panicking() {
        let deep = "{".repeat(200) + "x" + &"}".repeat(200);
        let _ = parse_math(&deep);
        let _ = format_inline_math(&deep);

        let unclosed_matrix = parse_math(r"\begin{pmatrix} 1 & 2 \\ 3");
        assert!(!unclosed_matrix.nodes.is_empty());

        let stray_right = parse_math(r"x \right) + 1");
        assert!(stray_right.nodes.contains(&MathNode::Ident("x".into())));

        let unclosed_left = parse_math(r"\left( x + 1");
        assert!(!unclosed_left.nodes.is_empty());

        assert_eq!(format_inline_math("caf\u{e9} \\"), "caf\u{e9}\\");

        let unknown = parse_math(r"\unknowncmd + x");
        assert_eq!(unknown.nodes.len(), 3);

        let many = "a + ".repeat(5_000);
        let parsed_many = parse_math(&many);
        assert!(parsed_many.nodes.len() <= MAX_TOKENS);

        assert!(parse_math("").nodes.is_empty());
        assert_eq!(format_inline_math(""), "");
    }

    #[test]
    fn formats_inline_math_expressions() {
        assert_eq!(
            format_inline_math(r"\epsilon\varepsilon\phi\varphi"),
            "\u{03f5}\u{03b5}\u{03d5}\u{03c6}"
        );
        assert_eq!(format_inline_math("{a+b}^2"), "(a + b)\u{00b2}");
        assert_eq!(format_inline_math(r"\frac{a}{b}^2"), "(a/b)\u{00b2}");
        assert_eq!(format_inline_math(r"\sqrt{x}^2"), "(\u{221a}x)\u{00b2}");
        assert_eq!(format_inline_math("{x^2}^3"), "(x\u{00b2})\u{00b3}");
        assert_eq!(format_inline_math("{(a+b)}^2"), "(a + b)\u{00b2}");
        assert_eq!(format_inline_math("{(a)(b)}^2"), "((a)(b))\u{00b2}");
        assert_eq!(format_inline_math(r"\mathbf{AB}^2"), "(AB)\u{00b2}");
        assert_eq!(format_inline_math(r"\mathsf{Enc}^2"), "Enc\u{00b2}");
        assert_eq!(format_inline_math(r"\mathbb{R}^2"), "\u{211d}\u{00b2}");
        assert_eq!(format_inline_math(r"\to^2"), "\u{2192}\u{00b2}");
        assert_eq!(format_inline_math("E = mc^2"), "E = mc\u{00b2}");
        assert_eq!(
            format_inline_math(r"x_i \in \mathbb{R}^d"),
            "x\u{1d62} \u{2208} \u{211d}^d"
        );
        assert_eq!(format_inline_math(r"\frac{a+b}{2}"), "(a + b)/2");
        assert_eq!(
            format_inline_math(r"\sqrt{x^2 + y^2}"),
            "\u{221a}(x\u{00b2} + y\u{00b2})"
        );
        assert_eq!(format_inline_math(r"\sqrt{x}"), "\u{221a}x");
        assert_eq!(
            format_inline_math(r"\alpha + \beta \le \infty"),
            "\u{03b1} + \u{03b2} \u{2264} \u{221e}"
        );
        assert_eq!(
            format_inline_math(r"\forall x \in A \Rightarrow \exists y \notin B"),
            "\u{2200}x \u{2208} A \u{21d2} \u{2203}y \u{2209} B"
        );
        assert_eq!(format_inline_math("f'(x)"), "f\u{2032}(x)");
        assert_eq!(format_inline_math(r"\hat{x}"), "x\u{0302}");
        assert_eq!(format_inline_math(r"\bar{x}"), "x\u{0304}");
        assert_eq!(format_inline_math(r"\vec{v}"), "v\u{20d7}");
        assert_eq!(format_inline_math(r"\tilde{x}"), "x\u{0303}");
        assert_eq!(format_inline_math(r"\dot{x}"), "x\u{0307}");
        assert_eq!(
            format_inline_math(r"a - b + x^{-1}"),
            "a \u{2212} b + x\u{207b}\u{00b9}"
        );
        assert_eq!(format_inline_math(r"\sqrt[3]{x}"), "\u{221b}x");
        assert_eq!(format_inline_math(r"\sqrt[5]{x}"), "\u{2075}\u{221a}x");
        assert_eq!(
            format_inline_math(r"\sum_{i=1}^n"),
            "\u{2211}_(i = 1)\u{207f}"
        );
        assert_eq!(
            format_inline_math(r"\int_0^\infty"),
            "\u{222b}\u{2080}^\u{221e}"
        );
        assert_eq!(format_inline_math(r"\lim_{x \to 0}"), "lim_(x \u{2192} 0)");
        assert_eq!(
            format_inline_math(r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}"),
            "(1, 2; 3, 4)"
        );
        assert_eq!(format_inline_math(r"\binom{n}{k}"), "(n choose k)");
        assert_eq!(format_inline_math(r"\overline{ab}"), "a\u{0304}b\u{0304}");
        assert_eq!(
            format_inline_math(r"\left. f(x) \right|_0^1"),
            "f(x)|\u{2080}\u{00b9}"
        );
        assert_eq!(format_inline_math(r"-x"), "\u{2212}x");
        assert_eq!(format_inline_math(r"a = -b"), "a = \u{2212}b");
        assert_eq!(format_inline_math(r"(-1)"), "(\u{2212}1)");
        assert_eq!(
            format_inline_math(
                r"\mathbb{N}\mathbb{Z}\mathbb{Q}\mathbb{C}\mathbb{P}\mathbb{E}\mathbb{F}\mathbb{H}"
            ),
            "\u{2115}\u{2124}\u{211a}\u{2102}\u{2119}\u{1d53c}\u{1d53d}\u{210d}"
        );
        assert_eq!(format_inline_math(r"\text{if } x > 0"), "if x > 0");
    }

    #[test]
    fn nested_overline_and_huge_matrix_stay_bounded() {
        let mut nested = "x".to_string();
        for _ in 0..25 {
            nested = format!(r"\overline{{{nested}}}");
        }
        let formatted = format_inline_math(&nested);
        assert!(
            formatted.len() < 128,
            "unexpected blowup: {}",
            formatted.len()
        );

        let huge_matrix = format!(
            r"\begin{{matrix}}{}{}\end{{matrix}}",
            "&".repeat(2000),
            r"\\".repeat(1000)
        );
        let expr = parse_math(&huge_matrix);
        let MathNode::Matrix { rows, .. } = &expr.nodes[0] else {
            panic!("expected matrix");
        };
        assert!(rows.len() <= 32);
        assert!(rows.iter().all(|r| r.len() <= 32));
    }
}
