//! What can come next at a place in the text of a `config.ts`.

use std::ops::Range;

use types::{API, Field, Name, Type};

use super::config_edit;
use super::lex::{TokKind, Token, closes};
use super::settings::{self, setting};
use super::theme::{BASES, COLOR_COUNT, Color, ColorName, Kind, TABLE, ThemeCall, ThemeValues};

mod types;

#[cfg(test)]
mod tests;

/// The items for the text at `range`, which an item replaces.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub range: Range<usize>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub label: String,
    /// Its type, on one line.
    pub kind: String,
    pub help: String,
    pub color: Option<Color>,
    insert: String,
    /// The place of the caret in `insert`.
    caret: usize,
    /// The name that the file must import for it.
    import: Option<&'static str>,
}

/// One change of the text, with the caret after it.
#[derive(Debug, PartialEq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub caret: usize,
}

impl Item {
    fn new(label: &str, kind: &str, help: &str) -> Self {
        Self {
            label: label.into(),
            kind: kind.into(),
            help: help.into(),
            color: None,
            insert: label.into(),
            caret: label.len(),
            import: None,
        }
    }

    fn of_name(name: &Name) -> Self {
        Self::new(name.name, &name.shape, help(name.name, &name.help))
    }

    fn insert(&mut self, text: String, caret: usize) {
        (self.insert, self.caret) = (text, caret);
    }
}

/// A config can import `name` from "rnote".
pub fn is_api(name: &str) -> bool {
    API.name(name).is_some()
}

/// The items at the byte `at` of `src`. `None` when there is nothing to add. `tokens` is what
/// `lex` gives for `src`, and `fonts` are the ones of this device.
pub fn complete(
    src: &str,
    tokens: &[Token],
    at: usize,
    fonts: &[impl AsRef<str>],
) -> Option<Found> {
    let place = Place::read(src, tokens, at)?;
    let mut items = place.items(fonts)?;
    let typed = src[place.range.start..at].trim_start_matches(['"', '\'']);
    let typed = typed.to_lowercase();
    items.retain(|item| starts_a_word(&item.label.to_lowercase(), &typed));
    items.sort_by_cached_key(|item| {
        let label = item.label.to_lowercase();
        (label != typed, !label.starts_with(&typed))
    });
    let is_done = match &items[..] {
        [] => true,
        [item] => item.insert == src[place.range.clone()],
        _ => false,
    };
    (!is_done).then_some(Found {
        range: place.range,
        items,
    })
}

/// The change that puts `item` at `range`, with its import.
pub fn take(src: &str, range: &Range<usize>, item: &Item) -> Edit {
    let import = item.import.and_then(|name| {
        let edit = config_edit::import(src, name)?;
        (edit.0.end <= range.start).then_some(edit)
    });
    let (start, mut text) = match import {
        Some((at, line)) => (at.start, line + &src[at.end..range.start]),
        None => (range.start, String::new()),
    };
    let caret = start + text.len() + item.caret;
    text.push_str(&item.insert);
    Edit {
        range: start..range.end,
        text,
        caret,
    }
}

/// `typed` starts `label` or a later word of it.
fn starts_a_word(label: &str, typed: &str) -> bool {
    label.starts_with(typed) || label.split(' ').any(|word| word.starts_with(typed))
}

/// The help of the types, or that of the settings when they say nothing.
fn help<'a>(path: &str, own: &'a str) -> &'a str {
    match setting(path) {
        Some(setting) if own.is_empty() => setting.help,
        _ => own,
    }
}

/// A bracket around the place that is still open there.
#[derive(Clone, Copy)]
struct Open {
    /// Its place in [`Place::tokens`].
    at: usize,
    commas: usize,
}

struct Place<'a> {
    src: &'a str,
    /// With no spaces and no comments.
    tokens: Vec<Token>,
    /// The brackets around the place, the inner one last.
    open: Vec<Open>,
    /// How many tokens come before the text that an item replaces.
    before: usize,
    range: Range<usize>,
    /// The quote of the string around the place.
    quote: Option<char>,
}

impl<'a> Place<'a> {
    /// `None` inside a comment, a template, a pattern and a number.
    fn read(src: &'a str, all: &[Token], at: usize) -> Option<Self> {
        if !src.is_char_boundary(at) {
            return None;
        }
        let i = all.partition_point(|t| t.end < at);
        let here = all.get(i).filter(|t| t.start < at);
        let (mut range, mut quote) = (at..at, None);
        if let Some(token) = here {
            let text = token.text(src);
            let ends_here = token.end == at;
            match token.kind {
                TokKind::Ident => range = token.start..token.end,
                TokKind::String if !ends_here || !closes(text) => {
                    let rest = &src[at..token.end];
                    let line = rest.find(['\n', '\r']).unwrap_or(rest.len());
                    // With no end on this line, the text after the place is not of the string.
                    let is_whole = closes(text) && line == rest.len();
                    let end = if is_whole { token.end } else { at };
                    if src[token.start..at].contains(['\n', '\r']) {
                        return None;
                    }
                    range = token.start..end;
                    quote = text.chars().next();
                }
                TokKind::Whitespace | TokKind::Newline => {}
                TokKind::BlockComment if ends_here && text.ends_with("*/") => {}
                TokKind::Punct if ends_here => {}
                _ => return None,
            }
        }
        let tokens: Vec<Token> = all.iter().filter(|t| !t.is_trivia()).copied().collect();
        let before = tokens.partition_point(|t| t.start < range.start);
        let mut place = Self {
            src,
            tokens,
            open: Vec::new(),
            before,
            range,
            quote,
        };
        place.open = place.open_brackets();
        Some(place)
    }

    fn open_brackets(&self) -> Vec<Open> {
        let mut open: Vec<Open> = Vec::new();
        for at in 0..self.before {
            match (self.tokens[at].kind, self.text(at)) {
                (TokKind::TemplateHead, _) | (TokKind::Punct, "(" | "[" | "{") => {
                    open.push(Open { at, commas: 0 });
                }
                (TokKind::TemplateTail, _) | (TokKind::Punct, ")" | "]" | "}") => {
                    open.pop();
                }
                (TokKind::Punct, ",") => {
                    if let Some(open) = open.last_mut() {
                        open.commas += 1;
                    }
                }
                _ => {}
            }
        }
        open
    }

    fn text(&self, i: usize) -> &'a str {
        self.tokens.get(i).map_or("", |t| t.text(self.src))
    }

    /// The text of the token `back` places before the token `i`.
    fn text_before(&self, i: usize, back: usize) -> &'a str {
        i.checked_sub(back).map_or("", |i| self.text(i))
    }

    fn items(&self, fonts: &[impl AsRef<str>]) -> Option<Vec<Item>> {
        let last = self.text_before(self.before, 1);
        if self.quote.is_none() && last == "*" && self.text_before(self.before, 2) == "yield" {
            return Some(self.calls());
        }
        let around = *self.open.last()?;
        let bracket = self.text(around.at);
        if self.quote.is_none() && bracket == "{" && matches!(last, "{" | ",") {
            return self.imports(around.at).or_else(|| self.fields(around.at));
        }
        let value = match (bracket, last) {
            ("{", ":") => {
                let field = self.field_of(self.before - 1, self.open.len() - 1)?;
                let is_dark = self.text_before(around.at, 2) == "dark";
                self.values(field, is_dark, fonts)
            }
            ("(", "(" | ",") => self.values(self.param(around)?, false, fonts),
            _ => return None,
        };
        Some(value)
    }

    /// The names that an import can still take.
    fn imports(&self, brace: usize) -> Option<Vec<Item>> {
        let is_import = match self.text_before(brace, 1) {
            "type" => self.text_before(brace, 2) == "import",
            word => word == "import",
        };
        if !is_import {
            return None;
        }
        let close = (self.before..self.tokens.len()).find(|i| self.text(*i) == "}");
        if let Some(close) = close
            && self.text(close + 1) == "from"
            && !matches!(self.text(close + 2), "\"rnote\"" | "'rnote'")
        {
            return Some(Vec::new());
        }
        let listed = self.keys(brace, |_| true);
        let names = API.names.iter().filter(|n| !listed.contains(&n.name));
        Some(names.map(Item::of_name).collect())
    }

    /// The names in the braces at `brace` without the one at the place, where `counts` says so
    /// for the token after a name.
    fn keys(&self, brace: usize, counts: impl Fn(&str) -> bool) -> Vec<&'a str> {
        let (mut depth, mut all) = (0, Vec::new());
        for i in brace + 1..self.tokens.len() {
            match self.text(i) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" if depth == 0 => break,
                ")" | "]" | "}" => depth -= 1,
                name if depth == 0
                    && self.tokens[i].start != self.range.start
                    && matches!(self.text(i - 1), "{" | ",")
                    && counts(self.text(i + 1)) =>
                {
                    all.push(name.trim_matches(['"', '\'']));
                }
                _ => {}
            }
        }
        all
    }

    /// The calls that a `yield*` can have here.
    fn calls(&self) -> Vec<Item> {
        let functions = self.open.iter().filter(|o| self.is_function(o.at)).count();
        // The first function is the setup of the config, and one inside it runs later.
        let is_setup = functions < 2;
        let fits = |name: &&Name| match name.gives {
            Type::Named("Part") => is_setup,
            Type::Named("Context.Service" | "Effect.Effect") => !is_setup,
            _ => false,
        };
        let has_args = self.src[self.range.end..].starts_with(['(', '.']);
        let line = self.src[self.range.end..].lines().next().unwrap_or("");
        let end = if line.trim().is_empty() { ";" } else { "" };
        let item = |name: &'static Name| {
            let mut item = Item::of_name(name);
            item.import = Some(name.name);
            if let Some(params) = name.params.as_ref().filter(|_| !has_args) {
                let (args, caret) = arguments(params);
                let text = format!("{}({args}){end}", name.name);
                let caret = caret.map_or(text.len(), |at| name.name.len() + 1 + at);
                item.insert(text, caret);
            }
            item
        };
        API.names.iter().filter(fits).map(item).collect()
    }

    /// The `{` at `brace` starts the body of a function.
    fn is_function(&self, brace: usize) -> bool {
        match self.text_before(brace, 1) {
            "=>" => true,
            ")" => {
                let mut depth = 0;
                let open = (0..brace).rev().find(|i| {
                    depth += match self.text(*i) {
                        ")" => 1,
                        "(" => -1,
                        _ => 0,
                    };
                    depth == 0
                });
                let word = self.text_before(open.unwrap_or(0), 1);
                !matches!(word, "if" | "for" | "while" | "switch" | "catch" | "with")
            }
            _ => false,
        }
    }

    /// The fields that the object at `brace` does not have yet.
    fn fields(&self, brace: usize) -> Option<Vec<Item>> {
        let depth = self.open.len() - 1;
        let set = self.keys(brace, |after| matches!(after, ":" | "," | "}" | "("));
        let has_value = {
            let next = self.before + usize::from(!self.range.is_empty());
            self.text(next) == ":"
        };
        let call = self.call_around(depth);
        let mut items = Vec::new();
        for field in self.object(depth)? {
            if set.contains(&field.name) || items.iter().any(|i: &Item| i.label == field.name) {
                continue;
            }
            let path = format!("{}.{}", call.unwrap_or_default(), field.name);
            let mut item = Item::new(field.name, &field.shape, help(&path, &field.help));
            if !has_value {
                let (value, caret) = blank(&field.kind);
                let text = config_edit::property(field.name, value);
                let caret = text.len() - value.len() + caret;
                item.insert(text, caret);
            }
            items.push(item);
        }
        Some(items)
    }

    /// The name of the function whose argument is the bracket at `depth` of [`Place::open`].
    fn call_around(&self, depth: usize) -> Option<&'a str> {
        let paren = depth.checked_sub(1)?;
        let paren = self.open[paren].at;
        (self.text(paren) == "(").then(|| self.text_before(paren, 1))
    }

    /// The fields of the object at `depth` of [`Place::open`].
    fn object(&self, depth: usize) -> Option<Vec<&'static Field>> {
        let brace = self.open[depth].at;
        let field = match self.text_before(brace, 1) {
            ":" => self.field_of(brace - 1, depth.checked_sub(1)?)?,
            "(" | "," => self.param(self.open[depth.checked_sub(1)?])?,
            _ => return None,
        };
        Some(API.fields(&field.kind)).filter(|fields| !fields.is_empty())
    }

    /// The field before the `:` at `colon` in the object at `depth` of [`Place::open`].
    fn field_of(&self, colon: usize, depth: usize) -> Option<&'static Field> {
        let name = self.text_before(colon, 1).trim_matches(['"', '\'']);
        if !matches!(self.text_before(colon, 2), "{" | ",") {
            return None;
        }
        self.object(depth)?.into_iter().find(|f| f.name == name)
    }

    /// The parameter of a call at the place in its parentheses.
    fn param(&self, paren: Open) -> Option<&'static Field> {
        if self.text(paren.at) != "(" || self.text_before(paren.at, 2) == "." {
            return None;
        }
        let params = API.name(self.text_before(paren.at, 1))?.params.as_ref()?;
        let last = params.last().filter(|p| p.rest);
        params.get(paren.commas).or(last)
    }

    fn values(&self, field: &'static Field, is_dark: bool, fonts: &[impl AsRef<str>]) -> Vec<Item> {
        let kind = TABLE.iter().find(|s| s.name == field.name).map(|s| s.kind);
        let quote = self.quote.unwrap_or('"');
        let text = |text: &str, kind: &str, help: &str| {
            let mut item = Item::new(text, kind, help);
            let text = if text.contains([quote, '\\', '\n', '\r', '\u{2028}', '\u{2029}']) {
                config_edit::literal(&text.into())
            } else {
                format!("{quote}{text}{quote}")
            };
            item.insert(text.clone(), text.len());
            item
        };
        let is_theme = field.help.is_empty() || TABLE.iter().any(|s| field.help.starts_with(s.doc));
        match kind.filter(|_| is_theme) {
            Some(Kind::Font(..)) => {
                let system = text("System", "font", "The font of the system.");
                let device = fonts.iter().map(|name| text(name.as_ref(), "font", ""));
                return std::iter::once(system).chain(device).collect();
            }
            Some(Kind::Color(name, _)) if field.shape == "string" => {
                let item = |(color, themes): (Color, String)| {
                    let mut item = text(&color.hex(), "color", &themes);
                    item.color = Some(color);
                    item
                };
                return colors(name, is_dark).into_iter().map(item).collect();
            }
            _ => {}
        }
        let mut items = Vec::new();
        for kind in API.each(&field.kind) {
            match kind {
                Type::Text(value) => items.push(text(value, "string", "")),
                Type::Named("Duration.Input") => {
                    let times = setting(settings::LOCK_AFTER).map(|s| s.kind);
                    if let Some(settings::Kind::Choice(times)) = times {
                        items.extend(times.iter().map(|time| text(time, "time", "")));
                    }
                }
                Type::Named("boolean") if self.quote.is_none() => {
                    items.extend(["true", "false"].map(|b| Item::new(b, "boolean", "")));
                }
                _ => {}
            }
        }
        items
    }
}

/// The colors that the built-in themes have at `name`, each with its themes.
fn colors(name: ColorName, is_dark: bool) -> Vec<(Color, String)> {
    let mut all: Vec<(Color, Vec<&str>)> = Vec::new();
    for base in &BASES {
        let call = ThemeCall {
            at: String::new(),
            global: false,
            values: serde_json::json!({ "base": base.name }),
            problem: None,
            skin: None,
            part: None,
            draw: None,
        };
        let colors: [Color; COLOR_COUNT] = ThemeValues::read(&[call]).0.colors(is_dark);
        let color = colors[name as usize];
        match all.iter_mut().find(|(c, _)| *c == color) {
            Some((_, themes)) => themes.push(base.name),
            None => all.push((color, vec![base.name])),
        }
    }
    let named = |themes: Vec<&str>| match themes.len() {
        n if n == BASES.len() => "All themes".into(),
        _ => themes.join(", "),
    };
    all.into_iter().map(|(c, t)| (c, named(t))).collect()
}

/// The text of a value of `kind` with nothing in it yet, and the place to type in it.
fn blank(kind: &'static Type) -> (&'static str, usize) {
    let all = API.each(kind);
    let first = all.iter().find_map(|kind| match kind {
        Type::Text(_) | Type::Named("string" | "Duration.Input") => Some(("\"\"", 1)),
        Type::Object(_) => Some(("{  }", 2)),
        Type::Function => Some(("function* () {}", "function* () {".len())),
        _ => None,
    });
    first.unwrap_or_default()
}

/// The arguments that a call must have and the place to type first. `None` for no arguments.
fn arguments(params: &'static [Field]) -> (String, Option<usize>) {
    let needs = |(i, p): &(usize, &Field)| *i == 0 && p.rest || !p.optional && !p.rest;
    let needed = params.iter().enumerate().filter(needs);
    let mut all = needed.map(|(_, param)| blank(&param.kind));
    let Some((first, caret)) = all.next() else {
        return (String::new(), None);
    };
    let rest = all.map(|(text, _)| if text == "{  }" { "{}" } else { text });
    let text = std::iter::once(first).chain(rest).collect::<Vec<_>>();
    (text.join(", "), Some(caret))
}
