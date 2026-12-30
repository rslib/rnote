//! The keys that the scripts give to commands.

use serde::{Deserialize, Serialize};

use super::ExtManifest;
use super::theme::{COMMANDS, nearest};

/// All keys of one command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandKeys {
    /// A name of [`COMMANDS`], or `ext:` and the name of a command of the scripts.
    pub command: String,
    /// None turns the keys of the command off.
    pub keys: Vec<String>,
}

/// True for a key such as `cmd-shift-y`, or more of them with spaces between. The first one must
/// not be a key that types, as the fields for text would lose it.
pub fn is_key(key: &str) -> bool {
    let first = key.split_whitespace().next();
    first.is_some_and(|first| !types(first)) && key.split_whitespace().all(is_stroke)
}

/// `stroke` has none of Cmd, Ctrl and Alt and is no key such as F5.
fn types(stroke: &str) -> bool {
    let (mods, key) = stroke.rsplit_once('-').unwrap_or(("", stroke));
    let has_mod = mods
        .split('-')
        .any(|m| !matches!(&*m.to_ascii_lowercase(), "" | "shift" | "fn"));
    !has_mod && !is_f_key(key)
}

/// True for `f1` to `f35`.
fn is_f_key(key: &str) -> bool {
    let number = key
        .strip_prefix(['f', 'F'])
        .and_then(|n| n.parse::<u8>().ok());
    number.is_some_and(|n| (1..=35).contains(&n))
}

/// The keys with a name. F1 and the next ones have a number too.
const NAMES: [&str; 18] = [
    "backspace",
    "back",
    "delete",
    "down",
    "end",
    "enter",
    "escape",
    "forward",
    "home",
    "insert",
    "left",
    "menu",
    "pagedown",
    "pageup",
    "right",
    "space",
    "tab",
    "up",
];

fn is_stroke(stroke: &str) -> bool {
    // The last key can be `-` itself.
    let (modifiers, key) = match stroke.strip_suffix("--") {
        Some(modifiers) => (Some(modifiers), "-"),
        None => stroke
            .rsplit_once('-')
            .map_or((None, stroke), |(m, key)| (Some(m), key)),
    };
    let all = [
        "cmd",
        "ctrl",
        "alt",
        "shift",
        "fn",
        "secondary",
        "super",
        "win",
    ];
    let is_modifier = |m: &str| all.iter().any(|name| name.eq_ignore_ascii_case(m));
    let modifiers_fit = modifiers.is_none_or(|m| m.split('-').all(is_modifier));
    let is_name = || NAMES.contains(&&*key.to_ascii_lowercase()) || is_f_key(key);
    stroke == "-" || modifiers_fit && (key.chars().count() == 1 || is_name())
}

/// `key` in one spelling, so that two texts of one key are equal.
fn in_order(key: &str) -> String {
    let stroke = |stroke: &str| {
        let stroke = stroke.to_ascii_lowercase();
        let (mods, key) = match stroke.strip_suffix("--") {
            Some(mods) => (mods, "-"),
            None => stroke.rsplit_once('-').unwrap_or(("", &stroke)),
        };
        let mut mods: Vec<&str> = mods.split('-').filter(|m| !m.is_empty()).collect();
        mods.sort_unstable();
        mods.push(key);
        mods.join("-")
    };
    let strokes: Vec<String> = key.split_whitespace().map(stroke).collect();
    strokes.join(" ")
}

/// True for a command of rnote and for one of `own`, the commands of the scripts.
pub fn has_command(command: &str, own: &[String]) -> bool {
    match command.strip_prefix("ext:") {
        Some(name) => own.iter().any(|own| own == name),
        None => COMMANDS.contains(&command),
    }
}

/// What does not work in the keys of `loaded`, as sentences for the user.
pub fn key_problems(loaded: &ExtManifest) -> Vec<String> {
    let mut out = Vec::new();
    for CommandKeys { command, keys } in &loaded.keys {
        match command.strip_prefix("ext:") {
            Some(own) if !has_command(command, &loaded.commands) => {
                out.push(format!(
                    "keys: there is no command {own:?} here, so the owner must have it"
                ));
            }
            None if !has_command(command, &[]) => {
                let near = nearest(command, COMMANDS.iter());
                out.push(format!("keys: rnote has no command {command:?}.{near}"));
            }
            _ => {}
        }
        let bad = keys.iter().filter(|key| !is_key(key));
        out.extend(bad.map(|key| {
            format!("keys: {key:?} does not work; use a key with cmd, ctrl or alt, such as cmd-shift-y, or one such as f5")
        }));
    }
    out
}

/// The keys that two commands of `loaded` have, as sentences for the user.
pub fn shared_keys(loaded: &ExtManifest) -> Vec<String> {
    let mut out = Vec::new();
    let mut taken: Vec<(String, &str)> = Vec::new();
    let is_there = |entry: &&CommandKeys| has_command(&entry.command, &loaded.commands);
    for CommandKeys { command, keys } in loaded.keys.iter().filter(is_there) {
        for key in keys.iter().filter(|key| is_key(key)) {
            let key = in_order(key);
            if let Some((_, other)) = taken.iter().find(|(k, c)| *k == key && *c != command) {
                out.push(format!(
                    "keys: {other} and {command} have the same key {key}, and {command} gets it"
                ));
            }
            taken.push((key, command));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stroke_has_modifiers_and_one_key() {
        let good = "cmd-shift-y|ctrl-up|f5|shift-F5|cmd--|cmd-,|Cmd-Shift-Y|cmd-Enter|f12|secondary-k|cmd-j r";
        for good in good.split('|') {
            assert!(is_key(good), "{good}");
        }
        for bad in "cmd+y|a|-|shift-a|enter|shift-tab|fn-up|a cmd-b|y-cmd|-a|--|cmd--a|meh-y|cmd-||  |cmd-return|f99|cmd-abc|cmd-j cmd-".split('|') {
            assert!(!is_key(bad), "{bad}");
        }
    }

    #[test]
    fn a_wrong_name_and_a_key_of_two_are_problems() {
        let of = |command: &str, keys: &[&str]| CommandKeys {
            command: command.into(),
            keys: keys.iter().map(ToString::to_string).collect(),
        };
        let mut loaded = ExtManifest {
            keys: vec![
                of("bold", &["cmd-shift-b"]),
                of("new-nte", &[]),
                of("ext:mine", &["Shift-CMD-b"]),
            ],
            ..ExtManifest::default()
        };
        let [name, own] = &key_problems(&loaded)[..] else {
            panic!("{:?}", key_problems(&loaded));
        };
        assert!(shared_keys(&loaded).is_empty(), "nothing has the name mine");
        assert!(name.contains("\"new-nte\"") && name.contains("new-note"));
        assert!(own.contains("\"mine\""));
        loaded.commands = vec!["mine".into()];
        assert!(shared_keys(&loaded)[0].contains("bold and ext:mine have the same key"));
        loaded.keys.truncate(1);
        assert!(key_problems(&loaded).is_empty());
    }
}
