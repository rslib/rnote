//! Finds the settings in the tokens of a `config.ts`.

use std::collections::{HashMap, HashSet};

use super::skin::SkinName;
use super::*;

/// A value in the text. The numbers are places in [`File::tokens`].
#[derive(Debug)]
pub(super) struct Node {
    pub(super) first: usize,
    pub(super) last: usize,
    /// The last token without an `as const`.
    pub(super) end: usize,
    pub(super) kind: Kind,
}

#[derive(Debug)]
pub(super) enum Kind {
    Plain(Value),
    Object(Vec<Prop>),
    Function,
    Code,
}

#[derive(Debug)]
pub(super) struct Prop {
    pub(super) key: String,
    pub(super) first: usize,
    pub(super) node: Node,
}

impl Node {
    pub(super) fn value(&self) -> Option<Value> {
        match &self.kind {
            Kind::Plain(value) => Some(value.clone()),
            Kind::Object(props) => {
                let all = props.iter().map(|p| Some((p.key.clone(), p.node.value()?)));
                Some(Value::Object(all.collect::<Option<_>>()?))
            }
            Kind::Function | Kind::Code => None,
        }
    }

    pub(super) fn look(&self, fields: &[&str]) -> Look<'_> {
        match (fields, &self.kind) {
            ([], _) if self.value().is_some() => Look::Found(self),
            ([field, rest @ ..], Kind::Object(props)) => {
                match props.iter().find(|p| p.key == *field) {
                    Some(prop) => prop.node.look(rest),
                    None => Look::Missing,
                }
            }
            _ => Look::Code(self.first),
        }
    }
}

pub(super) enum Look<'a> {
    Found(&'a Node),
    Missing,
    /// The place of the code that gives the field or can give it.
    Code(usize),
}

/// A `yield* name(...)` that is a statement of the body.
#[derive(Debug)]
pub(super) struct Site<'a> {
    pub(super) name: &'a str,
    /// The place of `yield`.
    pub(super) first: usize,
    pub(super) open: usize,
    pub(super) close: usize,
    /// `None` with a spread.
    pub(super) args: Option<Vec<Node>>,
}

impl Site<'_> {
    /// The object of `theme`, `daily` and `encryption`.
    pub(super) fn object(&self) -> Option<&Node> {
        match self.args.as_deref() {
            Some([node]) if matches!(node.kind, Kind::Object(_)) => Some(node),
            _ => None,
        }
    }

    pub(super) fn has_no_args(&self) -> bool {
        matches!(self.args.as_deref(), Some([]))
    }

    pub(super) fn is_function(&self) -> bool {
        matches!(self.args.as_deref(), Some([node]) if matches!(node.kind, Kind::Function))
    }

    pub(super) fn look(&self, fields: &[&str]) -> Look<'_> {
        match (self.object(), self.args.as_deref()) {
            (Some(object), _) => object.look(fields),
            (None, Some([])) if self.name == Setting::Encryption.name() => Look::Missing,
            (None, Some([node])) if fields.is_empty() => node.look(fields),
            _ => Look::Code(self.first),
        }
    }
}

pub(super) struct Import<'a> {
    pub(super) first: usize,
    pub(super) last: usize,
    /// The place of the `{`.
    pub(super) names: Option<usize>,
    /// From "rnote", and not only types.
    pub(super) of_rnote: bool,
    pub(super) is_type: bool,
    pub(super) module: String,
    pub(super) specs: Vec<Spec<'a>>,
}

pub(super) struct Spec<'a> {
    pub(super) first: usize,
    pub(super) last: usize,
    pub(super) name: &'a str,
    /// The own name of the file for it.
    pub(super) local: &'a str,
    pub(super) is_type: bool,
}

pub(super) struct File<'a> {
    pub(super) src: &'a str,
    /// With the spaces and the comments.
    pub(super) all: Vec<Token>,
    pub(super) tokens: Vec<Token>,
    /// For an opening bracket the place of its closing one, and the other way round.
    pub(super) pair: Vec<usize>,
    /// The bracket around each token, or [`TOP`].
    pub(super) parent: Vec<usize>,
    pub(super) imports: Vec<Import<'a>>,
    /// The places of the braces of the body, or the place of the wrong `export default`.
    pub(super) body: Result<(usize, usize), Option<usize>>,
    pub(super) sites: Vec<Site<'a>>,
    /// By the own name of the file for each skin.
    pub(super) skins: HashMap<&'a str, SkinName<'a>>,
    /// Each `theme` in a `theme as sea` that is not from rnote. The file has no such name.
    renamed: HashSet<usize>,
    line_starts: Vec<usize>,
    call_names: HashSet<usize>,
    imported: HashMap<&'a str, usize>,
    pub(super) words: HashMap<&'a str, Vec<usize>>,
}

/// Where a file uses a name that is not a setting in the body.
#[derive(Default)]
pub(super) struct Uses {
    pub(super) nested: Vec<usize>,
    /// A use that is no call, so the name can mean something else.
    pub(super) other: Option<usize>,
}

fn is_control(word: &str) -> bool {
    let control = [
        "if", "for", "while", "switch", "catch", "with", "case", "await",
    ];
    control.contains(&word)
}

/// Words that need more after them, so a line end after them ends no statement.
const OPEN_WORDS: [&str; 49] = [
    "abstract",
    "as",
    "async",
    "await",
    "case",
    "catch",
    "class",
    "const",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "finally",
    "for",
    "from",
    "function",
    "get",
    "if",
    "implements",
    "import",
    "in",
    "infer",
    "instanceof",
    "interface",
    "is",
    "keyof",
    "let",
    "namespace",
    "new",
    "of",
    "readonly",
    "return",
    "satisfies",
    "set",
    "static",
    "switch",
    "throw",
    "try",
    "type",
    "typeof",
    "unique",
    "var",
    "void",
    "while",
    "yield",
];

fn is_open_word(word: &str) -> bool {
    OPEN_WORDS.contains(&word)
}

impl<'a> File<'a> {
    pub(super) fn read(src: &'a str) -> Result<Self, Refused> {
        let start = src.strip_prefix(BOM).map_or(0, |_| BOM.len_utf8());
        let mut all = lex(&src[start..]);
        for token in &mut all {
            token.start += start;
            token.end += start;
        }
        let tokens: Vec<Token> = all.iter().filter(|t| !t.is_trivia()).copied().collect();
        let mut words = HashMap::<_, Vec<_>>::new();
        for (i, token) in tokens.iter().enumerate() {
            if token.kind == TokKind::Ident {
                words.entry(token.text(src)).or_default().push(i);
            }
        }
        let mut line_starts = vec![0];
        for (i, byte) in src.bytes().enumerate() {
            if byte == b'\n' || byte == b'\r' && src.as_bytes().get(i + 1) != Some(&b'\n') {
                line_starts.push(i + 1);
            }
        }
        let mut file = File {
            line_starts,
            words,
            skins: HashMap::new(),
            renamed: HashSet::new(),
            imported: HashMap::new(),
            call_names: HashSet::new(),
            src,
            all,
            pair: vec![TOP; tokens.len()],
            parent: vec![TOP; tokens.len()],
            tokens,
            imports: Vec::new(),
            body: Err(None),
            sites: Vec::new(),
        };
        file.check_tokens()?;
        file.pair_brackets()?;
        file.check_slashes()?;
        file.read_top()?;
        file.read_sites();
        Ok(file)
    }

    pub(super) fn text(&self, i: usize) -> &'a str {
        self.tokens.get(i).map_or("", |t| t.text(self.src))
    }

    pub(super) fn kind(&self, i: usize) -> Option<TokKind> {
        self.tokens.get(i).map(|t| t.kind)
    }

    /// True for the mark `text`, which a string or a template cannot be.
    pub(super) fn is(&self, i: usize, text: &str) -> bool {
        self.text(i) == text
    }

    pub(super) fn is_word(&self, i: usize) -> bool {
        self.kind(i) == Some(TokKind::Ident)
    }

    pub(super) fn line_at(&self, at: usize) -> usize {
        self.line_starts.partition_point(|&start| start <= at)
    }

    pub(super) fn line(&self, i: usize) -> usize {
        self.line_at(self.tokens.get(i).map_or(self.src.len(), |t| t.start))
    }

    /// The place after the token `i`, or after its brackets.
    pub(super) fn step(&self, i: usize) -> usize {
        match self.pair[i] {
            close if close != TOP && close > i => match self.kind(close) {
                Some(TokKind::TemplateMid) => close,
                _ => close + 1,
            },
            _ => i + 1,
        }
    }

    fn new_line_before(&self, i: usize) -> bool {
        let (Some(before), Some(token)) = (self.tokens.get(i.wrapping_sub(1)), self.tokens.get(i))
        else {
            return true;
        };
        self.src[before.end..token.start].contains(['\n', '\r'])
    }

    /// Refuses text that this lexer and JavaScript can split in two ways.
    fn check_tokens(&self) -> Result<(), Refused> {
        for (i, token) in self.all.iter().enumerate() {
            let text = token.text(self.src);
            let open = match token.kind {
                TokKind::String | TokKind::Template | TokKind::TemplateTail => !closes(text),
                TokKind::TemplateHead | TokKind::TemplateMid => !text.ends_with("${"),
                TokKind::BlockComment => text.len() < 4 || !text.ends_with("*/"),
                TokKind::Regex => {
                    let body = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                    body.len() < 2 || !body.ends_with('/')
                }
                _ => false,
            };
            let line = || self.line_at(token.start);
            if open {
                return refuse(format!(
                    "The text that starts in line {} has no end.",
                    line()
                ));
            }
            let odd = match token.kind {
                TokKind::String => has_line_end(text),
                TokKind::Ident => !text
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$')),
                TokKind::LineComment => text.contains(['\u{2028}', '\u{2029}']),
                TokKind::Punct => {
                    text.starts_with(|c: char| !c.is_ascii_graphic() || c == '\\')
                        || (i == 0 && text == "#")
                }
                _ => false,
            };
            if odd {
                return refuse(unclear(line()));
            }
        }
        Ok(())
    }

    /// Fills `pair` and `parent`.
    fn pair_brackets(&mut self) -> Result<(), Refused> {
        let mut open: Vec<usize> = Vec::new();
        for i in 0..self.tokens.len() {
            let text = self.text(i);
            let (closes, opens) = match self.tokens[i].kind {
                TokKind::Punct => match text {
                    ")" => (Some("("), false),
                    "]" => (Some("["), false),
                    "}" => (Some("{"), false),
                    "(" | "[" | "{" => (None, true),
                    _ => (None, false),
                },
                TokKind::TemplateHead => (None, true),
                TokKind::TemplateMid => (Some("`"), true),
                TokKind::TemplateTail => (Some("`"), false),
                _ => (None, false),
            };
            if let Some(want) = closes {
                let fits = |at: &usize| match self.tokens[*at].kind {
                    TokKind::Punct => self.text(*at) == want,
                    _ => want == "`",
                };
                let Some(at) = open.pop().filter(fits) else {
                    let line = self.line(i);
                    return refuse(format!("The bracket in line {line} closes nothing."));
                };
                (self.pair[at], self.pair[i]) = (i, at);
            }
            self.parent[i] = open.last().copied().unwrap_or(TOP);
            if opens {
                if self.pair[i] != TOP {
                    self.pair[i] = TOP;
                }
                open.push(i);
            }
        }
        match open.last() {
            Some(at) => {
                let line = self.line(*at);
                refuse(format!("Nothing closes the bracket in line {line}."))
            }
            None => Ok(()),
        }
    }

    /// Refuses a `/` that can be a division and also the start of a pattern.
    fn check_slashes(&self) -> Result<(), Refused> {
        for i in 1..self.tokens.len() {
            let before = self.text(i - 1);
            let after_value =
                i > 1 && (self.is_word(i - 2) || matches!(self.text(i - 2), ")" | "]"));
            let odd = if self.kind(i) == Some(TokKind::Regex) {
                match before {
                    "of" | ">" => true,
                    "!" => after_value && !is_open_word(self.text(i - 2)),
                    _ => self.is_word(i - 1) && i > 1 && matches!(self.text(i - 2), "." | "?."),
                }
            } else {
                self.is(i, "/")
                    && self.kind(i - 1) == Some(TokKind::Punct)
                    && match before {
                        "}" => true,
                        ")" => self.is_control_head(self.pair[i - 1]),
                        "!" => i > 1 && matches!(self.text(i - 2), ")" | "}"),
                        "++" | "--" => self.new_line_before(i),
                        _ => false,
                    }
            };
            if odd {
                return refuse(unclear(self.line(i)));
            }
        }
        Ok(())
    }

    /// True when the `(` at `open` belongs to an `if`, a loop or such.
    pub(super) fn is_control_head(&self, open: usize) -> bool {
        open > 0 && self.is_word(open - 1) && is_control(self.text(open - 1))
    }

    /// Reads the imports and finds the body of the function that the file exports.
    fn read_top(&mut self) -> Result<(), Refused> {
        let (mut i, mut defaults) = (0, Vec::new());
        while i < self.tokens.len() {
            let is_name = i > 0 && matches!(self.text(i - 1), "." | "?.");
            if self.is_word(i)
                && self.is(i, "import")
                && !is_name
                && !matches!(self.text(i + 1), "(" | ".")
            {
                let import = self.read_import(i)?;
                i = import.last + 1;
                if import.of_rnote {
                    for spec in &import.specs {
                        if !spec.is_type && spec.first == spec.last {
                            self.imported.entry(spec.name).or_insert(spec.first);
                        }
                    }
                }
                if !import.of_rnote {
                    let specs = import.specs.iter().filter(|spec| !spec.is_type);
                    let renamed = specs.filter(|spec| spec.first < spec.last);
                    self.renamed.extend(renamed.map(|spec| spec.first));
                }
                self.add_skins(&import);
                self.imports.push(import);
                continue;
            }
            if self.is_word(i) && self.is(i, "export") && self.is(i + 1, "default") {
                defaults.push(i);
            }
            i = self.step(i);
        }
        self.body = match defaults[..] {
            [at] => self.read_body(at + 2).ok_or(Some(at)),
            _ => Err(defaults.last().copied()),
        };
        Ok(())
    }

    fn read_import(&self, first: usize) -> Result<Import<'a>, Refused> {
        let unclear = || Refused(unclear(self.line(first)));
        let mut i = first + 1;
        let only_types = self.is(i, "type") && !matches!(self.text(i + 1), "from" | ",");
        let mut names = None;
        while self.kind(i) != Some(TokKind::String) {
            let known = self.is_word(i) || matches!(self.text(i), "{" | "*" | ",");
            if !known || (i > first + 1 && self.is(i, "import")) {
                return Err(unclear());
            }
            if self.is(i, "{") {
                names = Some(i);
            }
            i = self.step(i);
        }
        let module = decode(self.text(i)).ok_or_else(unclear)?;
        if self.is(i + 1, "with") && self.is(i + 2, "{") {
            i = self.pair[i + 2];
        }
        let last = if self.is(i + 1, ";") { i + 1 } else { i };
        let mut specs = Vec::new();
        if let Some(open) = names {
            let mut at = open + 1;
            while at < self.pair[open] {
                let spec = at;
                while at < self.pair[open] && !self.is(at, ",") {
                    at += 1;
                }
                let words: Vec<&str> = (spec..at).map(|i| self.text(i)).collect();
                let (name, local, is_type) = match words[..] {
                    [name] => (name, name, false),
                    ["type", name] => (name, name, true),
                    [name, "as", local] => (name, local, false),
                    ["type", name, "as", local] => (name, local, true),
                    _ => return Err(unclear()),
                };
                specs.push(Spec {
                    first: spec,
                    last: at - 1,
                    name,
                    local,
                    is_type: is_type || only_types,
                });
                at += 1;
            }
        }
        Ok(Import {
            first,
            last,
            names,
            of_rnote: module == MODULE && !only_types,
            is_type: only_types,
            module,
            specs,
        })
    }

    /// The braces of `config(function* () {...})` or `function* () {...}` at `i`.
    fn read_body(&self, i: usize) -> Option<(usize, usize)> {
        let generator = |mut i: usize| {
            if !(self.is(i, "function") && self.is(i + 1, "*")) {
                return None;
            }
            i += if self.is_word(i + 2) { 3 } else { 2 };
            let mut open = self.is(i, "(").then(|| self.pair[i] + 1)?;
            if self.is(open, ":") {
                // A `{` right after one of these belongs to the type.
                let in_type = |i: usize| matches!(self.text(i), ":" | "|" | "&" | "<" | ",");
                while open < self.tokens.len() && (!self.is(open, "{") || in_type(open - 1)) {
                    open = self.step(open);
                }
            }
            self.is(open, "{").then(|| (open, self.pair[open]))
        };
        if !self.is(i, "config") {
            return generator(i);
        }
        let uses = self.uses("config");
        let known = self.imported("config").is_some() && uses.other.is_none();
        if !known || uses.nested != [i] || !self.is(i + 1, "(") {
            return None;
        }
        let (open, close) = generator(i + 2)?;
        let after = if self.is(close + 1, ",") {
            close + 2
        } else {
            close + 1
        };
        (self.pair[i + 1] == after && self.ends_statement(after + 1)).then_some((open, close))
    }

    /// The place where the file imports `name` from "rnote" as it is.
    pub(super) fn imported(&self, name: &str) -> Option<usize> {
        self.imported.get(name).copied()
    }

    pub(super) fn uses(&self, name: &str) -> Uses {
        let skin = self.skins.get(name).map(|skin| skin.at);
        let imported = self.imported(name).or(skin);
        let mut uses = Uses::default();
        for &i in self.words.get(name).into_iter().flatten() {
            if imported == Some(i) || self.renamed.contains(&i) {
                continue;
            }
            let before = i.checked_sub(1).map_or("", |i| self.text(i));
            let is_key = self.parent[i] != TOP
                && self.is(self.parent[i], "{")
                && matches!(before, "{" | "," | ";" | "readonly")
                && (self.is(i + 1, ":") || self.is(i + 1, "?") && self.is(i + 2, ":"));
            if matches!(before, "." | "?.") || is_key {
                continue;
            }
            if self.call_names.contains(&i) {
                continue;
            }
            let after = match self.is(i + 1, "(") {
                true => self.text(self.pair[i + 1] + 1),
                false => "",
            };
            // `a ? theme() : b` is no method with a type.
            let is_choice = matches!(before, "?" | "*" | "(");
            let declares = before == "function"
                || before == "*" && i > 1 && !self.is(i - 2, "yield")
                || after == "{"
                || after == ":" && !is_choice;
            if self.is(i + 1, "(") && !declares {
                uses.nested.push(i);
            } else {
                uses.other.get_or_insert(i);
            }
        }
        uses
    }

    /// Finds the calls that are statements of the body.
    fn read_sites(&mut self) {
        let Ok((open, close)) = self.body else {
            return;
        };
        let mut sites = Vec::new();
        let mut i = open + 1;
        while i < close {
            let is_call = self.is(i, "yield")
                && self.is_word(i)
                && self.is(i + 1, "*")
                && self.is_word(i + 2)
                && self.is(i + 3, "(");
            if is_call && self.starts_statement(i, open) {
                let (name, end) = (self.text(i + 2), self.pair[i + 3]);
                let is_known = self.imported(name).is_some() || self.skins.contains_key(name);
                if self.ends_statement(end + 1) && is_known {
                    self.call_names.insert(i + 2);
                    sites.push(Site {
                        name,
                        first: i,
                        open: i + 3,
                        close: end,
                        args: self.read_args(i + 3),
                    });
                }
            }
            i = self.step(i);
        }
        self.sites = sites;
    }

    fn starts_statement(&self, i: usize, body: usize) -> bool {
        let before = i - 1;
        if before == body {
            return true;
        }
        if self.kind(before) == Some(TokKind::Punct) {
            return match self.text(before) {
                ";" | "}" => true,
                ")" => self.new_line_before(i) && !self.is_control_head(self.pair[before]),
                // A `yield` cannot follow the operators `>` and `!`, so they end a type or a value.
                "]" | "++" | "--" | "!" | ">" | ">>" | ">>>" => self.new_line_before(i),
                _ => false,
            };
        }
        let is_done = match self.text(before - 1) {
            "." | "?." => true,
            "as" => self.is(before, "const"),
            _ => !(self.is_word(before) && is_open_word(self.text(before))),
        };
        self.new_line_before(i) && is_done
    }

    /// True when nothing at `i` goes on with the expression before it.
    fn ends_statement(&self, i: usize) -> bool {
        match self.kind(i) {
            None => true,
            Some(TokKind::Punct) if matches!(self.text(i), ";" | "}") => true,
            Some(kind) if self.new_line_before(i) => match kind {
                TokKind::Ident => !matches!(
                    self.text(i),
                    "in" | "instanceof" | "of" | "as" | "satisfies"
                ),
                TokKind::String | TokKind::Number => true,
                _ => self.is(i, "{"),
            },
            Some(_) => false,
        }
    }

    fn read_args(&self, open: usize) -> Option<Vec<Node>> {
        let mut args = Vec::new();
        let mut i = open + 1;
        while i < self.pair[open] {
            if matches!(self.text(i), "..." | ",") {
                return None;
            }
            let node = self.read_value(i, self.pair[open], 0);
            i = node.last + 2;
            args.push(node);
        }
        Some(args)
    }

    /// Reads the value that starts at `first` and ends before the next comma or `limit`.
    pub(super) fn read_value(&self, first: usize, limit: usize, depth: usize) -> Node {
        let mut after = first;
        let mut arrow = false;
        while after < limit && !self.is(after, ",") {
            arrow |= self.is(after, "=>");
            after = self.step(after);
        }
        let last = after - 1;
        let has_const = last > first + 1 && self.is(last - 1, "as") && self.is(last, "const");
        let end = if has_const { last - 2 } else { last };
        let kind = if arrow || matches!(self.text(first), "function" | "async") {
            Kind::Function
        } else if depth > MAX_NESTING_DEPTH {
            Kind::Code
        } else {
            self.read_kind(first, end, depth).unwrap_or(Kind::Code)
        };
        Node {
            first,
            last,
            end,
            kind,
        }
    }

    /// `None` when the tokens from `first` to `end` are not one plain value.
    fn read_kind(&self, first: usize, end: usize, depth: usize) -> Option<Kind> {
        let text = self.text(first);
        if first < end {
            return match text {
                "-" if first + 1 == end && self.kind(end) == Some(TokKind::Number) => {
                    Some(Kind::Plain(number(-read_number(self.text(end))?)?))
                }
                "{" if self.pair[first] == end => {
                    Some(Kind::Object(self.read_props(first, depth)?))
                }
                "[" if self.pair[first] == end => {
                    let mut items = Vec::new();
                    let mut i = first + 1;
                    while i < end {
                        if self.is(i, ",") {
                            return None;
                        }
                        let node = self.read_value(i, end, depth + 1);
                        items.push(node.value()?);
                        i = node.last + 2;
                    }
                    Some(Kind::Plain(Value::Array(items)))
                }
                _ => None,
            };
        }
        let value = match self.kind(first)? {
            TokKind::String | TokKind::Template => Value::from(decode(text)?),
            TokKind::Number => number(read_number(text)?)?,
            TokKind::Ident => match text {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "null" => Value::Null,
                _ => return None,
            },
            _ => return None,
        };
        Some(Kind::Plain(value))
    }

    /// `None` when the names of the fields are not all known.
    fn read_props(&self, open: usize, depth: usize) -> Option<Vec<Prop>> {
        let close = self.pair[open];
        let mut props: Vec<Prop> = Vec::new();
        let mut names = HashSet::new();
        let mut i = open + 1;
        while i < close {
            let key = match self.kind(i)? {
                TokKind::Ident => self.text(i).to_string(),
                TokKind::String => decode(self.text(i))?,
                _ => return None,
            };
            // A dot would make two paths the same, and `__proto__` is no field.
            if key == "__proto__" || key.contains('.') || !names.insert(key.clone()) {
                return None;
            }
            let node = if self.is(i + 1, ":") && i + 2 < close && !self.is(i + 2, ",") {
                self.read_value(i + 2, close, depth + 1)
            } else if self.is_word(i) && (self.is(i + 1, ",") || i + 1 == close) {
                Node {
                    first: i,
                    last: i,
                    end: i,
                    kind: Kind::Code,
                }
            } else {
                return None;
            };
            let first = i;
            i = node.last + 2;
            props.push(Prop { key, first, node });
        }
        Some(props)
    }

    pub(super) fn config(&self) -> Config {
        let mut calls: Vec<(usize, Call)> = Vec::new();
        let mut add = |file: &File, at: usize, name: &str, found: Found| {
            let (name, line) = (name.to_string(), file.line(at));
            calls.push((at, Call { name, line, found }));
        };
        let mut by_name = HashMap::new();
        for site in &self.sites {
            if self.skins.contains_key(site.name) {
                continue;
            }
            let uses = by_name
                .entry(site.name)
                .or_insert_with(|| self.uses(site.name));
            if uses.other.is_none() {
                add(self, site.first, site.name, self.found(site));
            }
        }
        for setting in Setting::ALL {
            let name = setting.name();
            let mut places: Vec<usize> = self
                .renamed(setting)
                .map(|(at, _)| at)
                .into_iter()
                .collect();
            // Without an import the name is the file's own.
            if self.imported(name).is_some() {
                let uses = by_name.remove(name).unwrap_or_else(|| self.uses(name));
                places.extend(uses.nested);
                places.extend(uses.other);
            }
            for at in places {
                add(self, at, name, Found::Nested);
            }
        }
        calls.sort_by_key(|(at, _)| *at);
        Config {
            calls: calls.into_iter().map(|(_, call)| call).collect(),
            refused: self.body().err(),
            skin: self.skin(),
        }
    }

    /// The first place where `setting` can come in under another name, and why that is bad.
    fn renamed(&self, setting: Setting) -> Option<(usize, String)> {
        let name = setting.name();
        let imports = self.imports.iter().filter(|i| i.of_rnote);
        for spec in imports.clone().flat_map(|i| &i.specs) {
            if !spec.is_type && spec.first < spec.last && decoded(spec.name) == name {
                let why = format!(
                    "Line {} imports `{name}` as `{}`, so rnote cannot change it.",
                    self.line(spec.first),
                    spec.local
                );
                return Some((spec.first, why));
            }
        }
        let mut checked = HashSet::new();
        for import in imports {
            let star = (import.first..import.last).find(|i| self.is(*i, "*"));
            let Some(all) = star.map(|star| self.text(star + 2)) else {
                continue;
            };
            if !checked.insert(all) {
                continue;
            }
            for &i in self.words.get(all).into_iter().flatten() {
                let is_use = i >= import.last && !self.is(i - 1, ".");
                let elsewhere = matches!(self.text(i + 1), "." | "?.") && !self.is(i + 2, name);
                if is_use && !elsewhere {
                    let why = format!(
                        "Line {} can set `{name}` through `{all}`, so change it there.",
                        self.line(i)
                    );
                    return Some((i, why));
                }
            }
        }
        None
    }

    /// Why no edit can know what sets `setting`.
    pub(super) fn trouble(&self, setting: Setting) -> Option<String> {
        if let Some((_, why)) = self.renamed(setting) {
            return Some(why);
        }
        let name = setting.name();
        let uses = self.uses(name);
        let first = uses.nested.first().copied();
        let other = uses
            .other
            .or(first.filter(|_| self.imported(name).is_none()));
        if let Some(i) = other {
            return Some(self.taken(name, i, "it"));
        }
        let line = self.line(first?);
        Some(format!(
            "Line {line} sets `{name}` inside other code, so change it there."
        ))
    }

    fn taken(&self, name: &str, i: usize, what: &str) -> String {
        let line = self.line(i);
        format!(
            "Line {line} uses the name `{name}` for something else, so rnote cannot change {what}."
        )
    }

    pub(super) fn found(&self, site: &Site) -> Found {
        if site.is_function() {
            return Found::Function;
        }
        let setting = Setting::of(site.name).filter(|s| s.has_fields());
        let Some(setting) = setting else {
            let args = site.args.iter().flatten().map(Node::value);
            let values = args.collect::<Option<Vec<_>>>();
            return match (&site.args, values) {
                (Some(_), Some(values)) => Found::Values(values),
                _ => Found::Code,
            };
        };
        let Some(Node {
            kind: Kind::Object(props),
            ..
        }) = site.object()
        else {
            let is_empty = setting == Setting::Encryption && site.has_no_args();
            return if is_empty {
                Found::Fields(Vec::new())
            } else {
                Found::Code
            };
        };
        let mut fields = Vec::new();
        let mut add = |path: String, prop: &Prop| {
            let line = self.line(prop.first);
            let value = if setting == Setting::Encryption && path == "password" {
                None
            } else {
                prop.node.value()
            };
            fields.push(Field { path, line, value });
        };
        for prop in props {
            match &prop.node.kind {
                Kind::Object(inner) if setting.is_group(&prop.key) => {
                    for part in inner {
                        add(format!("{}.{}", prop.key, part.key), part);
                    }
                }
                _ => add(prop.key.clone(), prop),
            }
        }
        Found::Fields(fields)
    }

    /// The braces of the body, when it is one that an edit can change.
    pub(super) fn body(&self) -> Result<(usize, usize), Refused> {
        let (open, close) = match self.body {
            Ok(body) => body,
            Err(Some(at)) => {
                let uses = self.uses("config");
                let twice = uses.nested.into_iter().find(|i| *i != at + 2);
                if let Some(i) = uses.other.or(twice).filter(|_| self.is(at + 2, "config"))
                    && self.imported("config").is_some()
                {
                    return refuse(self.taken("config", i, "this file"));
                }
                let line = self.line(at);
                return refuse(format!(
                    "Line {line} does not export `config(function* () {{ ... }})`, so rnote cannot change this file."
                ));
            }
            Err(None) => {
                return refuse(
                    "This file has no `export default config(function* () { ... })`, so rnote cannot change it.",
                );
            }
        };
        for i in 0..self.tokens.len() {
            let is_name = i > 0 && matches!(self.text(i - 1), "." | "?.");
            if self.is_word(i) && self.is(i, "import") && self.is(i + 1, "(") && !is_name {
                let line = self.line(i);
                return refuse(format!(
                    "Line {line} imports code while the config runs, so rnote cannot change this file."
                ));
            }
        }
        let mut inside = open;
        for i in open + 1..close {
            if i < inside || !self.is_word(i) || !matches!(self.text(i), "return" | "throw") {
                continue;
            }
            let is_name = matches!(self.text(i - 1), "." | "?.") || self.is(i + 1, ":");
            if is_name {
                continue;
            }
            let mut around = self.parent[i];
            while around != open && !self.is_function_brace(around) {
                around = self.parent[around];
            }
            if around == open {
                return refuse(format!(
                    "Line {} can end the config early with `{}`, so rnote cannot change this file.",
                    self.line(i),
                    self.text(i)
                ));
            }
            inside = self.pair[around];
        }
        Ok((open, close))
    }

    fn is_function_brace(&self, brace: usize) -> bool {
        if !self.is(brace, "{") || brace == 0 {
            return false;
        }
        let is_head = |i: usize| self.is(i, ")") && !self.is_control_head(self.pair[i]);
        let mut i = brace - 1;
        if self.is(i, "=>") {
            return true;
        }
        if self.is(i, ")") {
            // After a call with no `;` the next line can be a block.
            let is_named = || {
                let before = self.pair[i].saturating_sub(3)..self.pair[i];
                before.into_iter().any(|i| self.is(i, "function"))
            };
            return is_head(i) && (!self.new_line_before(brace) || is_named());
        }
        if matches!(self.text(i), "else" | "do" | "try" | "finally") {
            return false;
        }
        // The type of what a function gives is between its `)` and its `{`, on one line.
        while i > 0 && !self.new_line_before(i + 1) {
            if self.is(i, ":") && is_head(i - 1) {
                return true;
            }
            let opener = matches!(self.text(i), "(" | "[" | "{" | ";");
            if opener && self.kind(i) == Some(TokKind::Punct) {
                return false;
            }
            i = match self.pair[i] {
                open if open < i => open,
                _ => i,
            };
            i -= usize::from(i > 0);
        }
        false
    }
}

fn unclear(line: usize) -> String {
    format!("rnote does not understand line {line}, so change this file in an editor.")
}

/// The name in a list of an import, which can have quotes.
pub(super) fn decoded(name: &str) -> String {
    if name.starts_with(['"', '\'']) {
        return decode(name).unwrap_or_default();
    }
    name.to_string()
}

pub(super) fn has_line_end(text: &str) -> bool {
    text.contains(['\n', '\r'])
}
