//! Reads the settings of a `config.ts` and changes them in its text, without running it. What
//! this reader does not know for sure counts as code, which it shows and never changes.

use std::fmt;
use std::ops::Range;

use serde_json::{Map, Value};

use super::lex::{MAX_NESTING_DEPTH, TokKind, Token, closes, lex};
use file::File;

mod change;
mod file;
mod paste;
mod skin;

pub use paste::{Pasted, read_pasted};
pub use skin::{BUILT_IN, Choice, FOLDER, Made, SKIN, skins_in};

/// The text of a new `config.ts`, for the first [`set`].
pub const STARTER: &str =
    "import { config } from \"rnote\";\n\nexport default config(function* () {\n});\n";

const BOM: char = '\u{feff}';
const MODULE: &str = "rnote";
/// Stands for no enclosing bracket.
const TOP: usize = usize::MAX;
/// The largest number that JavaScript and JSON both hold exactly.
const MAX_EXACT: f64 = 9_007_199_254_740_992.0;

/// Why an edit is not possible, as a sentence for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn refuse<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(why.into()))
}

/// The settings in the text of a `config.ts`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    /// In the order of the text. A name counts only when it comes from "rnote".
    pub calls: Vec<Call>,
    /// Why no edit of this file is possible.
    pub refused: Option<Refused>,
    skin: Current,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub name: String,
    pub line: usize,
    pub found: Found,
}

/// What a call gives.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// The arguments, all plain.
    Values(Vec<Value>),
    /// The fields of `theme`, `daily`, `encryption` and `keys`.
    Fields(Vec<Field>),
    Function,
    Code,
    /// A setting inside other code, such as an `if` or a helper, so its order is not known.
    Nested,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Inside the call, such as `light.page`.
    pub path: String,
    pub line: usize,
    /// `None` when code gives it.
    pub value: Option<Value>,
}

/// The value that counts in the end, as far as the text of one file tells.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Current {
    #[default]
    Unset,
    Plain {
        value: Value,
        line: usize,
    },
    Code {
        line: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    Theme,
    Daily,
    Encryption,
    Keys,
    Templates,
    Attachments,
}

impl Setting {
    const ALL: [Setting; 6] = [
        Self::Theme,
        Self::Daily,
        Self::Encryption,
        Self::Keys,
        Self::Templates,
        Self::Attachments,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Daily => "daily",
            Self::Encryption => "encryption",
            Self::Keys => "keys",
            Self::Templates => "templates",
            Self::Attachments => "attachments",
        }
    }

    fn of(name: &str) -> Option<Setting> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// All calls count together, field by field. Of the others only the last call counts.
    fn merges(self) -> bool {
        matches!(self, Self::Theme | Self::Daily | Self::Keys)
    }

    fn has_fields(self) -> bool {
        self.merges() || self == Self::Encryption
    }

    fn is_group(self, field: &str) -> bool {
        self == Self::Theme && matches!(field, "light" | "dark")
    }
}

/// A setting with its fields, such as `theme.light.page`.
struct Path<'a> {
    text: &'a str,
    setting: Setting,
    fields: Vec<&'a str>,
}

impl<'a> Path<'a> {
    fn parse(text: &'a str) -> Result<Self, Refused> {
        let mut parts = text.split('.');
        let setting = parts.next().and_then(Setting::of);
        let fields: Vec<&str> = parts.collect();
        if let Some(setting) = setting {
            let known = match fields[..] {
                [] => !setting.merges(),
                [field] => setting.has_fields() && !setting.is_group(field),
                [group, _] => setting.is_group(group),
                _ => false,
            };
            if known && !fields.iter().any(|f| f.is_empty() || *f == "__proto__") {
                return Ok(Self {
                    text,
                    setting,
                    fields,
                });
            }
        }
        refuse(format!("rnote cannot change `{text}` in config.ts."))
    }

    fn covers(&self, entry: &str) -> bool {
        entry
            .strip_prefix(self.text)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    }
}

impl Config {
    /// The value of `path`, such as `theme.light.page` or `templates`.
    pub fn get(&self, path: &str) -> Current {
        if path == SKIN {
            return self.skin.clone();
        }
        let (name, rest) = path.split_once('.').unwrap_or((path, ""));
        let calls = || self.calls.iter().filter(|c| c.name == name);
        if let Some(call) = calls().find(|c| c.found == Found::Nested) {
            return Current::Code { line: call.line };
        }
        let setting = Setting::of(name);
        for (from_end, call) in calls().rev().enumerate() {
            let line = call.line;
            match &call.found {
                // A plain `daily` after a function turns the function off.
                Found::Function if setting == Some(Setting::Daily) && from_end > 0 => {}
                Found::Function | Found::Code | Found::Nested => return Current::Code { line },
                Found::Values(values) => {
                    return match &values[..] {
                        [value] if rest.is_empty() => Current::Plain {
                            value: value.clone(),
                            line,
                        },
                        _ => Current::Code { line },
                    };
                }
                Found::Fields(fields) if rest.is_empty() => {
                    let all = fields
                        .iter()
                        .map(|f| Some((f.path.clone(), f.value.clone()?)));
                    return match all.collect::<Option<Map<_, _>>>() {
                        Some(all) => Current::Plain {
                            value: Value::Object(all),
                            line,
                        },
                        None => Current::Code { line },
                    };
                }
                Found::Fields(fields) => {
                    let group = rest.split_once('.').map(|(group, _)| group);
                    let at = |f: &&Field| f.path == rest || Some(f.path.as_str()) == group;
                    match fields.iter().find(at) {
                        Some(Field {
                            path,
                            line,
                            value: Some(value),
                        }) if path == rest => {
                            let (value, line) = (value.clone(), *line);
                            return Current::Plain { value, line };
                        }
                        Some(field) => return Current::Code { line: field.line },
                        None => {}
                    }
                }
            }
            if !setting.is_some_and(Setting::merges) {
                break;
            }
        }
        Current::Unset
    }

    /// Each value with its path. A call of `theme` or `daily` with no field gives none.
    fn entries(&self) -> Vec<(String, Found)> {
        let mut all = Vec::new();
        match &self.skin {
            Current::Unset => {}
            Current::Plain { value, .. } => {
                all.push((SKIN.into(), Found::Values(vec![value.clone()])));
            }
            Current::Code { .. } => all.push((SKIN.into(), Found::Code)),
        }
        for call in &self.calls {
            let Found::Fields(fields) = &call.found else {
                all.push((call.name.clone(), call.found.clone()));
                continue;
            };
            if call.name == Setting::Encryption.name() {
                all.push((call.name.clone(), Found::Values(Vec::new())));
            }
            for field in fields {
                let value = field.value.clone();
                let found = value.map_or(Found::Code, |v| Found::Values(vec![v]));
                all.push((format!("{}.{}", call.name, field.path), found));
            }
        }
        all
    }
}

/// Lists the settings in `src`.
pub fn read(src: &str) -> Config {
    match File::read(src) {
        Ok(file) => file.config(),
        Err(why) => Config {
            refused: Some(why),
            ..Config::default()
        },
    }
}

/// The text of `src` with `value` at `path`, such as `theme.light.page` or `templates`.
pub fn set(src: &str, path: &str, value: &Value) -> Result<String, Refused> {
    let path = Path::parse(path)?;
    if path.text == super::settings::PASSWORD
        || path.setting == Setting::Encryption
            && path.fields.is_empty()
            && value.get("password").is_some()
    {
        return refuse("Only you can set the main password in config.ts.");
    }
    let value = exact(value)?;
    let file = File::read(src)?;
    let out = apply(src, file.set(&path, &value)?);
    check(&file, &out, &path, Some(&value))?;
    Ok(out)
}

/// The text of `src` with no plain value at `path`. The text stays when there is none.
pub fn unset(src: &str, path: &str) -> Result<String, Refused> {
    let path = Path::parse(path)?;
    let file = File::read(src)?;
    let out = apply(src, file.unset(&path)?);
    check(&file, &out, &path, None)?;
    Ok(out)
}

/// A path with its new value, or `None` to take the value out.
pub type Change = (String, Option<Value>);

/// The text of `src` with all `changes`, in their order. One refused change refuses them all.
pub fn change(src: &str, changes: &[Change]) -> Result<String, Refused> {
    let one = |text: String, (path, value): &Change| match value {
        _ if path == SKIN => skin::put(&text, value.as_ref()),
        Some(value) => set(&text, path, value),
        None => unset(&text, path),
    };
    changes.iter().try_fold(src.to_string(), one)
}

/// The edit that imports `name` from "rnote" in `src`, or `None` when it is there or when the
/// imports are not clear. What comes after them can be half typed.
pub fn import(src: &str, name: &str) -> Option<Edit> {
    let tokens: Vec<Token> = lex(src).into_iter().filter(|t| !t.is_trivia()).collect();
    let is = |i: usize, word: &str| tokens.get(i).is_some_and(|t| t.text(src) == word);
    let end = (0..tokens.len()).find(|i| is(*i, "export") && is(i + 1, "default"));
    let head = &src[..end.map_or(src.len(), |i| tokens[i].start)];
    let file = File::read(head).ok()?;
    if file.imported(name).is_some() {
        return None;
    }
    let edits = file.add_import(name);
    let start = edits.first()?.0.start;
    let end = edits.last()?.0.end;
    let out = apply(&src[..end], edits);
    Some((start..end, out[start..].into()))
}

/// Refuses `out` when it does not say `want` at `path` or changes another setting.
fn check(old: &File, out: &str, path: &Path, want: Option<&Value>) -> Result<(), Refused> {
    let (old, new) = (old.config(), read(out));
    let is_there = match want {
        Some(want) => matches!(new.get(path.text), Current::Plain { value, .. } if value == *want),
        None if path.setting == Setting::Encryption => new.get(path.text) == Current::Unset,
        None => !new.entries().iter().any(|(entry, _)| path.covers(entry)),
    };
    // The first value of `encryption` also adds its call.
    let adds = |entry: &str| {
        want.is_some() && path.setting == Setting::Encryption && entry == path.setting.name()
    };
    let others = |of: &Config| {
        let mut all = of.entries();
        all.retain(|(entry, _)| !path.covers(entry) && !adds(entry));
        all
    };
    if new.refused.is_none() && is_there && others(&old) == others(&new) {
        return Ok(());
    }
    refuse(format!(
        "rnote cannot change `{}` in this config.ts safely, so change it in an editor.",
        path.text
    ))
}

pub type Edit = (Range<usize>, String);

fn apply(src: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(src.len() + 64);
    let mut done = 0;
    for (range, text) in edits {
        out.push_str(&src[done..range.start.max(done)]);
        out.push_str(&text);
        done = range.end.max(done);
    }
    out.push_str(&src[done..]);
    out
}

/// `value` with each number as the reader gives it, so `18.0` is `18`.
fn exact(value: &Value) -> Result<Value, Refused> {
    Ok(match value {
        Value::Number(n) => match n.as_f64().and_then(number) {
            Some(n) => n,
            None => return refuse(format!("config.ts cannot hold the number {n}.")),
        },
        Value::Array(all) => Value::Array(all.iter().map(exact).collect::<Result<_, _>>()?),
        Value::Object(all) => {
            if all.contains_key("__proto__") {
                return refuse("config.ts cannot hold a field with the name `__proto__`.");
            }
            let all = all.iter().map(|(k, v)| Ok((k.clone(), exact(v)?)));
            Value::Object(all.collect::<Result<_, _>>()?)
        }
        plain => plain.clone(),
    })
}

fn number(n: f64) -> Option<Value> {
    if n.fract() == 0.0 && n.abs() <= MAX_EXACT {
        return Some(Value::from(n as i64));
    }
    serde_json::Number::from_f64(n).map(Value::Number)
}

pub(super) fn literal(value: &Value) -> String {
    match value {
        Value::Array(all) => {
            let all: Vec<String> = all.iter().map(literal).collect();
            format!("[{}]", all.join(", "))
        }
        Value::Object(all) if all.is_empty() => "{}".into(),
        Value::Object(all) => {
            let all: Vec<String> = all.iter().map(|(k, v)| property(k, &literal(v))).collect();
            format!("{{ {} }}", all.join(", "))
        }
        // JavaScript once ended a string at these two, and some tools still do.
        plain => plain
            .to_string()
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029"),
    }
}

pub(super) fn property(key: &str, value: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    if !key.is_empty() && !key.starts_with(|c: char| c.is_ascii_digit()) && key.chars().all(word) {
        return format!("{key}: {value}");
    }
    format!("{}: {value}", literal(&Value::from(key)))
}

/// The value at `fields` as the argument of a call, such as `{ light: { page: "#fff" } }`.
fn wrapped(fields: &[&str], value: &str) -> String {
    let wrap = |inner: String, field: &&str| format!("{{ {} }}", property(field, &inner));
    fields.iter().rev().fold(value.to_string(), wrap)
}

/// The value of a string with its quotes. `None` for what is no text in Rust.
fn decode(quoted: &str) -> Option<String> {
    let mut chars = quoted[1..quoted.len() - 1].chars().peekable();
    let mut out = String::new();
    let mut high = None;
    while let Some(c) = chars.next() {
        let unit = match c {
            '\\' => match chars.next()? {
                'n' => '\n' as u32,
                't' => '\t' as u32,
                'r' => '\r' as u32,
                'b' => 8,
                'f' => 12,
                'v' => 11,
                '0' if !chars.peek().is_some_and(char::is_ascii_digit) => 0,
                '0'..='9' => return None,
                'x' => hex(&mut chars, 2)?,
                'u' if chars.next_if_eq(&'{').is_some() => {
                    let digits: String =
                        std::iter::from_fn(|| chars.next_if(|c| *c != '}')).collect();
                    chars.next()?;
                    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return None;
                    }
                    u32::from_str_radix(&digits, 16).ok()?
                }
                'u' => hex(&mut chars, 4)?,
                '\r' => {
                    chars.next_if_eq(&'\n');
                    continue;
                }
                '\n' | '\u{2028}' | '\u{2029}' => continue,
                c => c as u32,
            },
            // A template has each line end as `\n`.
            '\r' => {
                chars.next_if_eq(&'\n');
                '\n' as u32
            }
            c => c as u32,
        };
        match (high.take(), unit) {
            (None, 0xd800..=0xdbff) => high = Some(unit),
            (Some(high), 0xdc00..=0xdfff) => {
                let whole = 0x10000 + ((high - 0xd800) << 10) + (unit - 0xdc00);
                out.push(char::from_u32(whole)?);
            }
            (None, unit) => out.push(char::from_u32(unit)?),
            (Some(_), _) => return None,
        }
    }
    high.is_none().then_some(out)
}

fn hex(chars: &mut impl Iterator<Item = char>, count: usize) -> Option<u32> {
    (0..count).try_fold(0, |sum, _| Some(sum * 16 + chars.next()?.to_digit(16)?))
}

fn read_number(text: &str) -> Option<f64> {
    let text = text.replace('_', "");
    let radix = match text.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => {
            let old_octal = text.len() > 1 && text.bytes().all(|b| b.is_ascii_digit());
            if old_octal && text.starts_with('0') {
                return None;
            }
            return text.parse().ok().filter(|n: &f64| n.is_finite());
        }
    };
    let whole = u64::from_str_radix(&text[2..], radix).ok()? as f64;
    (whole <= MAX_EXACT).then_some(whole)
}

#[cfg(test)]
mod skin_tests;
#[cfg(test)]
mod tests;
