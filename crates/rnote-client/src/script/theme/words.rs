//! The words that the scripts give a look of their own, from `highlight` in the config.

use std::ops::Range;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::nearest;
use super::style::{COLOR, Ink, between, number, wrong};

/// The most rules that count.
pub const MOST_RULES: usize = 100;
const LONGEST_WHAT: usize = 1000;
/// The most memory of one pattern, in bytes.
const PATTERN_ROOM: usize = 1 << 20;
/// Rules look at this many bytes from the start of a line.
const LINE_ROOM: usize = 10_000;
const ROUND: (f32, f32) = (0.0, 40.0);
const NAMES: [&str; 6] = ["color", "fill", "border", "round", "bold", "italic"];

/// One call of `highlight`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HighlightCall {
    /// The words as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The source of a JavaScript RegExp, and its flags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub flags: String,
    #[serde(default)]
    pub look: Value,
    /// What JavaScript says is wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The line of the call.
    pub at: String,
}

/// How the words of a rule look. None leaves what they have.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WordLook {
    pub color: Option<Ink>,
    pub fill: Option<Ink>,
    pub border: Option<Ink>,
    pub round: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
}

#[derive(Debug, Clone)]
enum What {
    Text(String),
    Pattern(Regex),
}

/// The rules of the config that work, in order.
#[derive(Debug, Clone, Default)]
pub struct WordRules {
    rules: Vec<(What, WordLook)>,
    /// The calls that made them, with no lines.
    calls: Vec<HighlightCall>,
}

impl PartialEq for WordRules {
    fn eq(&self, other: &Self) -> bool {
        self.calls == other.calls
    }
}

impl Eq for WordRules {}

impl WordRules {
    /// Reads `calls`. A wrong one is left out, with a sentence for the user.
    pub fn read(calls: &[HighlightCall]) -> (WordRules, Vec<String>) {
        let (mut out, mut problems) = (WordRules::default(), Vec::new());
        if calls.len() > MOST_RULES {
            problems.push(format!("highlight: only the first {MOST_RULES} rules work"));
        }
        for call in calls.iter().take(MOST_RULES) {
            let rule = What::read(call).and_then(|what| Ok((what, WordLook::read(&call.look)?)));
            match rule {
                Ok(rule) => {
                    out.rules.push(rule);
                    out.calls.push(HighlightCall {
                        at: String::new(),
                        ..call.clone()
                    });
                }
                Err(why) => problems.push(format!("{}: {why}", call.at)),
            }
        }
        (out, problems)
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn looks(&self) -> impl Iterator<Item = &WordLook> {
        self.rules.iter().map(|(_, look)| look)
    }

    /// Calls `found` with the number of a rule and each place in `line` that it fits, in the
    /// order of the rules.
    pub fn find(&self, line: &str, mut found: impl FnMut(usize, Range<usize>)) {
        let line = &line[..line.floor_char_boundary(LINE_ROOM)];
        for (i, (what, _)) in self.rules.iter().enumerate() {
            match what {
                What::Text(text) => {
                    let mut from = 0;
                    while let Some(at) = line[from..].find(text.as_str()) {
                        let at = from + at..from + at + text.len();
                        // The next one can start inside one that does not fit.
                        from = line.ceil_char_boundary(at.start + 1);
                        if is_whole(line, &at) {
                            from = at.end;
                            found(i, at);
                        }
                    }
                }
                What::Pattern(pattern) => pattern
                    .find_iter(line)
                    .map(|m| m.range())
                    .filter(|at| !at.is_empty())
                    .for_each(|at| found(i, at)),
            }
        }
    }
}

impl What {
    fn read(call: &HighlightCall) -> Result<What, String> {
        if let Some(why) = &call.problem {
            return Err(format!("highlight: {why}"));
        }
        let (text, is_pattern) = match (&call.text, &call.pattern) {
            (Some(text), _) => (text, false),
            (_, Some(pattern)) => (pattern, true),
            _ => return Err("highlight needs a text or a RegExp first".into()),
        };
        if !is_pattern && text.trim().is_empty() {
            return Err("highlight needs a text that is not empty".into());
        }
        if text.chars().count() > LONGEST_WHAT {
            return Err(format!(
                "highlight: the text has more than {LONGEST_WHAT} letters"
            ));
        }
        if !is_pattern {
            if text.contains(['\n', '\r']) {
                return Err("highlight looks at one line at a time, so its text has one".into());
            }
            return Ok(What::Text(text.clone()));
        }
        let no = |why: &str| format!("highlight: /{text}/ does not work here: {why}");
        if let Some(flag) = call.flags.chars().find(|f| !"igmsu".contains(*f)) {
            return Err(no(&format!("it has the flag {flag}. Use i, or none")));
        }
        let pattern = to_rust(text).map_err(|why| no(&why))?;
        RegexBuilder::new(&pattern)
            .case_insensitive(call.flags.contains('i'))
            .size_limit(PATTERN_ROOM)
            .build()
            .map(What::Pattern)
            .map_err(|e| match e {
                regex::Error::CompiledTooBig(_) => no("it is too big"),
                _ => no("rnote cannot read it"),
            })
    }
}

impl WordLook {
    fn read(look: &Value) -> Result<WordLook, String> {
        let Some(values) = look.as_object().filter(|values| !values.is_empty()) else {
            return Err("highlight needs a look, such as { color: \"#accent\" }".into());
        };
        let mut out = WordLook::default();
        for (name, value) in values {
            let no = |need: &str| wrong("highlight", name, need, value);
            let ink = || Ink::read(value).ok_or_else(|| no(COLOR)).map(Some);
            let flag = || value.as_bool().ok_or_else(|| no("true or false")).map(Some);
            match name.as_str() {
                "color" => out.color = ink()?,
                "fill" => out.fill = ink()?,
                "border" => out.border = ink()?,
                "round" => {
                    let round = number(value, ROUND);
                    out.round = Some(round.ok_or_else(|| no(&between(ROUND)))?);
                }
                "bold" => out.bold = flag()?,
                "italic" => out.italic = flag()?,
                _ => {
                    let near = nearest(name, NAMES.iter());
                    return Err(format!("highlight has no {name:?}.{near}"));
                }
            }
        }
        Ok(out)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// False also for a letter of a script that puts no spaces between words.
fn joins(c: char) -> bool {
    let has_no_spaces = matches!(c,
        '\u{0e00}'..='\u{0eff}' // Thai and Lao
        | '\u{1000}'..='\u{109f}' // Myanmar
        | '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7a3}' // Hangul
        | '\u{1780}'..='\u{17ff}' // Khmer
        | '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9d}' // kana
        | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' // Han
        | '\u{20000}'..='\u{3ffff}');
    is_word(c) && !has_no_spaces
}

/// The text at `at` is no part of a longer word. A tag ends as the tags of a note do.
fn is_whole(line: &str, at: &Range<usize>) -> bool {
    let text = &line[at.clone()];
    let before = line[..at.start].chars().next_back();
    let after = line[at.end..].chars().next();
    let in_tag = |c: char| is_word(c) || matches!(c, '-' | '/');
    if text.len() > 1 && text.starts_with('#') && text.chars().skip(1).all(in_tag) {
        return before.is_none_or(char::is_whitespace) && !after.is_some_and(in_tag);
    }
    let needs = |edge: Option<char>| edge.is_some_and(|c| joins(c) || c == '@');
    // A tag or a name with an @ is a word of its own.
    let token = line[..at.start].rsplit(char::is_whitespace).next();
    let tag = token.and_then(|token| token.strip_prefix('#'));
    let is_led = before == Some('@') || tag.is_some_and(|tag| tag.chars().all(in_tag));
    let first = text.chars().next();
    let is_led = is_led && first.is_some_and(|c| in_tag(c) || c == '@');
    let opens = !is_led && (!needs(first) || !before.is_some_and(joins));
    let closes = !text.chars().next_back().is_some_and(joins) || !after.is_some_and(joins);
    opens && closes
}

/// A JavaScript pattern, read with the flag u, as one of the `regex` crate that finds the same.
fn to_rust(source: &str) -> Result<String, String> {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_set = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let next = chars.next().ok_or("it ends with \\")?;
                match (next, in_set) {
                    ('d', true) => out.push_str("0-9"),
                    ('d', false) => out.push_str("[0-9]"),
                    ('D', _) => out.push_str("[^0-9]"),
                    ('w', true) => out.push_str("0-9A-Za-z_"),
                    ('w', false) => out.push_str("[0-9A-Za-z_]"),
                    ('W', _) => out.push_str("[^0-9A-Za-z_]"),
                    ('b', false) => out.push_str(r"(?-u:\b)"),
                    ('0', _) => out.push_str(r"\x00"),
                    ('b' | 'B' | 'c' | 'k' | '1'..='9', _) => {
                        return Err(format!("it has \\{next}"));
                    }
                    // The crate gives these a meaning, or does not know them.
                    ('<' | '>', _) => out.push(next),
                    _ if !next.is_ascii() => out.push(next),
                    _ => out.extend(['\\', next]),
                }
            }
            '[' if in_set => out.push_str(r"\["),
            '[' => {
                in_set = true;
                out.push('[');
                out.extend(chars.next_if_eq(&'^'));
                if chars.peek() == Some(&']') {
                    return Err("it has an empty []".into());
                }
            }
            ']' => {
                in_set = false;
                out.push(']');
            }
            '&' | '~' | '-' if in_set && chars.peek() == Some(&c) => match c {
                '-' => return Err("it has -- in []".into()),
                _ => out.extend(['\\', c]),
            },
            '(' if !in_set => {
                out.push('(');
                let rest: String = chars.clone().take(3).collect();
                let looks = ["?=", "?!", "?<=", "?<!"];
                if let Some(look) = looks.iter().find(|look| rest.starts_with(**look)) {
                    return Err(format!("it has ({look}"));
                }
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
