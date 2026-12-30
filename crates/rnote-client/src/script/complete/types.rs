//! Reads `rnote.d.ts` into the names that a config can use, with their types and help.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::script::lex::{TokKind, Token, lex};

const DTS: &str = include_str!("../../../../rnote-ext/assets/rnote.d.ts");
/// The most aliases that one type goes through.
const MAX_ALIASES: usize = 8;

/// Starts the types of a skin, which a config cannot import.
const SKIN: &str = "\ndeclare module \"rnote/skin\"";
/// The one type of a skin that a config uses.
const COMMAND: &str = "Command";

pub static API: LazyLock<Api> = LazyLock::new(|| {
    let (config, skin) = DTS.split_once(SKIN).unwrap_or((DTS, ""));
    let mut api = Reader::new(config).read();
    let mut skin = Reader::new(skin).read();
    let command = skin.types.remove_entry(COMMAND);
    api.types.extend(command);
    api.open_keyed();
    api
});

#[derive(Debug, Default)]
pub struct Api {
    /// What a config can import, in the order of the file.
    pub names: Vec<Name>,
    types: HashMap<&'static str, Type>,
}

#[derive(Debug)]
pub struct Name {
    pub name: &'static str,
    pub help: String,
    /// The arguments as the file has them, or the type of a value.
    pub shape: String,
    /// `None` for a value.
    pub params: Option<Vec<Field>>,
    /// The type of the value or of what the function gives.
    pub gives: Type,
}

/// A field of an object or a parameter of a function.
#[derive(Debug)]
pub struct Field {
    pub name: &'static str,
    pub help: String,
    pub shape: String,
    pub optional: bool,
    pub rest: bool,
    pub kind: Type,
}

#[derive(Debug)]
pub enum Type {
    /// This text and no other.
    Text(&'static str),
    Object(Vec<Field>),
    /// Another type, or one of the language such as `string`.
    Named(&'static str),
    Function,
    /// An object with a field for each text of this type.
    Keyed(&'static str),
    Any(Vec<Type>),
    Other,
}

impl Api {
    pub fn name(&self, name: &str) -> Option<&Name> {
        self.names.iter().find(|n| n.name == name)
    }

    /// The types that `kind` can be, with no alias and no union left.
    pub fn each<'a>(&'a self, kind: &'a Type) -> Vec<&'a Type> {
        let mut out = Vec::new();
        self.add_each(kind, MAX_ALIASES, &mut out);
        out
    }

    fn add_each<'a>(&'a self, kind: &'a Type, left: usize, out: &mut Vec<&'a Type>) {
        match kind {
            Type::Any(all) => all.iter().for_each(|k| self.add_each(k, left, out)),
            Type::Named(name) => match self.types.get(name) {
                Some(kind) if left > 0 => self.add_each(kind, left - 1, out),
                _ => out.push(kind),
            },
            _ => out.push(kind),
        }
    }

    /// Gives each `Keyed` parameter its fields.
    fn open_keyed(&mut self) {
        let types = &self.types;
        let params = self.names.iter_mut().flat_map(|name| &mut name.params);
        for param in params.flatten() {
            let Type::Keyed(name) = param.kind else {
                continue;
            };
            let texts = match types.get(name) {
                Some(Type::Any(all)) => all.as_slice(),
                _ => &[],
            };
            let field = |kind: &Type| match kind {
                Type::Text(name) => Some(Field {
                    name,
                    help: String::new(),
                    shape: "string | readonly string[]".into(),
                    optional: true,
                    rest: false,
                    kind: Type::Named("string"),
                }),
                _ => None,
            };
            param.kind = Type::Object(texts.iter().filter_map(field).collect());
        }
    }

    pub fn fields<'a>(&'a self, kind: &'a Type) -> Vec<&'a Field> {
        let of = |kind: &'a Type| match kind {
            Type::Object(fields) => fields.as_slice(),
            _ => &[],
        };
        self.each(kind).into_iter().flat_map(of).collect()
    }
}

struct Reader {
    src: &'static str,
    /// With no spaces and no comments.
    tokens: Vec<Token>,
    /// The help before the token at this place.
    help: HashMap<usize, String>,
    at: usize,
}

impl Reader {
    fn new(src: &'static str) -> Self {
        let (mut tokens, mut help) = (Vec::new(), HashMap::new());
        for token in lex(src) {
            if token.kind == TokKind::BlockComment {
                help.insert(tokens.len(), plain_help(token.text(src)));
            } else if !token.is_trivia() {
                tokens.push(token);
            }
        }
        Self {
            src,
            tokens,
            help,
            at: 0,
        }
    }

    fn text_at(&self, i: usize) -> &'static str {
        self.tokens.get(i).map_or("", |t| &self.src[t.start..t.end])
    }

    fn now(&self) -> &'static str {
        self.text_at(self.at)
    }

    fn next(&mut self) -> &'static str {
        self.at += 1;
        self.text_at(self.at - 1)
    }

    fn take(&mut self, text: &str) -> bool {
        let is_it = self.now() == text;
        self.at += usize::from(is_it);
        is_it
    }

    fn help(&mut self) -> String {
        self.help.remove(&self.at).unwrap_or_default()
    }

    /// The text from the token `first` to the one before this place, on one line.
    fn shape(&self, first: usize) -> String {
        if first >= self.at {
            return String::new();
        }
        let text = &self.src[self.tokens[first].start..self.tokens[self.at - 1].end];
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        // A type on many lines has a mark at the start of the first and the end of the last.
        let text = text
            .replace("( ", "(")
            .replace(", )", ")")
            .replace(" )", ")");
        let text = text.replace(": | ", ": ");
        text.trim_start_matches("| ").into()
    }

    /// Goes over a bracket with all that is in it.
    fn skip_brackets(&mut self) {
        let mut depth = 0;
        while self.at < self.tokens.len() {
            match self.next() {
                "(" | "[" | "{" | "<" => depth += 1,
                ")" | "]" | "}" | ">" => depth -= 1,
                _ => {}
            }
            if depth <= 0 {
                return;
            }
        }
    }

    /// Goes to the end of a statement or a member.
    fn skip_rest(&mut self) {
        while self.at < self.tokens.len() {
            match self.now() {
                "(" | "[" | "{" | "<" => self.skip_brackets(),
                ")" | "]" | "}" => return,
                _ => {
                    if self.next() == ";" {
                        return;
                    }
                }
            }
        }
    }

    fn read(mut self) -> Api {
        let mut api = Api::default();
        while self.at < self.tokens.len() && self.next() != "{" {}
        while self.at < self.tokens.len() && self.now() != "}" {
            let help = self.help();
            self.take("export");
            match self.next() {
                "interface" => {
                    let name = self.next();
                    while self.now() != "{" {
                        self.at += 1;
                    }
                    let kind = Type::Object(self.object());
                    api.types.insert(name, kind);
                }
                "type" => {
                    let name = self.next();
                    if self.now() == "<" {
                        self.skip_brackets();
                    }
                    self.take("=");
                    let kind = self.kind();
                    api.types.insert(name, kind);
                    self.skip_rest();
                }
                word @ ("function" | "const") => {
                    let name = self.next();
                    if self.now() == "<" {
                        self.skip_brackets();
                    }
                    let first = self.at;
                    let params = (word == "function").then(|| self.params());
                    let shape = self.shape(first);
                    self.take(":");
                    let first = self.at;
                    let gives = self.kind();
                    let shape = match params {
                        Some(_) => shape,
                        None => self.shape(first),
                    };
                    // The first form of a function with more than one says enough.
                    if api.name(name).is_none() {
                        api.names.push(Name {
                            name,
                            help,
                            shape,
                            params,
                            gives,
                        });
                    }
                    self.skip_rest();
                }
                _ => self.skip_rest(),
            }
        }
        api
    }

    fn params(&mut self) -> Vec<Field> {
        self.take("(");
        let mut all = Vec::new();
        while self.at < self.tokens.len() && !self.take(")") {
            let rest = self.take("...");
            all.extend(self.field(rest));
            self.take(",");
        }
        all
    }

    fn object(&mut self) -> Vec<Field> {
        self.take("{");
        let mut all = Vec::new();
        while self.at < self.tokens.len() && !self.take("}") {
            all.extend(self.field(false));
            if !self.take(";") {
                self.take(",");
            }
        }
        all
    }

    /// `{ readonly [name in Type]?: ... }`
    fn keyed(&mut self) -> Option<Type> {
        let at = self.at + 1 + usize::from(self.text_at(self.at + 1) == "readonly");
        if (self.text_at(at), self.text_at(at + 2)) != ("[", "in") {
            return None;
        }
        self.skip_brackets();
        Some(Type::Keyed(self.text_at(at + 3)))
    }

    /// A field or a parameter. `None` for one with no plain name.
    fn field(&mut self, rest: bool) -> Option<Field> {
        let help = self.help();
        if self.text_at(self.at + 1) != ":" {
            self.take("readonly");
        }
        if self.tokens[self.at].kind != TokKind::Ident {
            self.skip_member();
            return None;
        }
        let name = self.next();
        let optional = self.take("?");
        if matches!(self.now(), "(" | "<") {
            self.skip_member();
            return None;
        }
        self.take(":");
        let first = self.at;
        let kind = self.kind();
        Some(Field {
            name,
            help,
            shape: self.shape(first),
            optional,
            rest,
            kind,
        })
    }

    fn skip_member(&mut self) {
        while self.at < self.tokens.len() {
            match self.now() {
                "(" | "[" | "{" | "<" => self.skip_brackets(),
                ")" | "}" | ";" | "," => return,
                _ => self.at += 1,
            }
        }
    }

    fn kind(&mut self) -> Type {
        if !self.take("|") {
            self.take("&");
        }
        let mut all = vec![self.one_kind()];
        while self.take("|") || self.take("&") {
            all.push(self.one_kind());
        }
        match all.len() {
            1 => all.remove(0),
            _ => Type::Any(all),
        }
    }

    fn one_kind(&mut self) -> Type {
        let Some(token) = self.tokens.get(self.at).copied() else {
            return Type::Other;
        };
        let text = self.now();
        let kind = match (token.kind, text) {
            (TokKind::String, _) => {
                self.at += 1;
                Type::Text(&text[1..text.len() - 1])
            }
            (_, "{") => self.keyed().unwrap_or_else(|| Type::Object(self.object())),
            (_, "(") => {
                let start = self.at;
                self.skip_brackets();
                if self.take("=>") {
                    self.kind();
                    return Type::Function;
                }
                self.at = start + 1;
                let inner = self.kind();
                self.take(")");
                inner
            }
            (_, "[") => {
                self.skip_brackets();
                Type::Other
            }
            (TokKind::Ident, "readonly" | "keyof" | "typeof" | "unique") => {
                self.at += 1;
                self.one_kind();
                Type::Other
            }
            (TokKind::Ident, _) => {
                self.at += 1;
                while self.take(".") {
                    self.at += 1;
                }
                let name = &self.src[token.start..self.tokens[self.at - 1].end];
                if self.now() == "<" {
                    self.skip_brackets();
                }
                Type::Named(name)
            }
            _ => {
                self.at += 1;
                Type::Other
            }
        };
        while self.now() == "[" {
            self.skip_brackets();
        }
        kind
    }
}

fn plain_help(comment: &str) -> String {
    let inner = comment
        .trim_start_matches("/**")
        .trim_start_matches("/*")
        .trim_end_matches("*/");
    let words = inner
        .lines()
        .flat_map(|line| {
            line.trim()
                .trim_start_matches('*')
                .split_whitespace()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    words.join(" ").replace('`', "")
}
