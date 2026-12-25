//! Reads one call out of a text that someone pasted. The text never runs.

use super::file::File;
use super::*;

/// One call from a pasted text.
#[derive(Debug, Clone, PartialEq)]
pub struct Pasted {
    pub found: Found,
    /// The names of the other calls, or `other code`.
    pub left_out: Vec<String>,
}

/// The first `yield* name(...)` of `text`, which is a whole config or only its lines.
pub fn read_pasted(text: &str, name: &str) -> Option<Pasted> {
    let whole = File::read(text).ok();
    if let Some(pasted) = whole.and_then(|file| one_call(&file, name, None)) {
        return Some(pasted);
    }
    let lines = |text: &str| {
        format!(
            "import {{ config, {name} }} from \"{MODULE}\";\nexport default config(function* () {{\n{text}\n}});\n"
        )
    };
    let around = File::read(&lines("")).ok()?.tokens.len();
    one_call(&File::read(&lines(text)).ok()?, name, Some(around))
}

/// `around` is the number of tokens that are not from the user.
fn one_call(file: &File, name: &str, around: Option<usize>) -> Option<Pasted> {
    let (open, close) = file.body().ok()?;
    let site = file.sites.iter().find(|site| site.name == name)?;
    let is_other = |i: &usize| !(site.first..=site.close).contains(i);
    let calls = (0..file.tokens.len()).filter(is_other).filter(|&i| {
        file.is(i, "yield") && file.is(i + 1, "*") && file.is_word(i + 2) && file.is(i + 3, "(")
    });
    let mut left_out: Vec<String> = Vec::new();
    for call in calls {
        let name = file.text(call + 2).to_string();
        if !left_out.contains(&name) {
            left_out.push(name);
        }
    }
    let end = usize::from(file.is(site.close + 1, ";"));
    let mine = site.close + 1 + end - site.first;
    let all = around.map_or(close - open - 1, |around| file.tokens.len() - around);
    if left_out.is_empty() && all > mine {
        left_out.push("other code".into());
    }
    Some(Pasted {
        found: file.found(site),
        left_out,
    })
}
