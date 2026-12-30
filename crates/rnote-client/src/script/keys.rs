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

/// True for a key such as `cmd-shift-y`, or more of them with spaces between.
pub fn is_key(key: &str) -> bool {
    !key.trim().is_empty() && key.split_whitespace().all(is_stroke)
}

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
    let is_name = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric());
    stroke == "-" || modifiers_fit && (is_name || key.chars().count() == 1)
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

/// What does not work in the keys of `loaded`, as sentences for the user.
pub fn key_problems(loaded: &ExtManifest) -> Vec<String> {
    let mut out = Vec::new();
    let mut taken: Vec<(String, &str)> = Vec::new();
    for CommandKeys { command, keys } in &loaded.keys {
        match command.strip_prefix("ext:") {
            Some(own) if !loaded.commands.iter().any(|name| name == own) => {
                out.push(format!(
                    "keys: there is no command {own:?} here, so the owner must have it"
                ));
            }
            None if !COMMANDS.contains(&command.as_str()) => {
                let near = nearest(command, COMMANDS.iter());
                out.push(format!("keys: rnote has no command {command:?}.{near}"));
            }
            _ => {}
        }
        for key in keys {
            if !is_key(key) {
                out.push(format!(
                    "keys: {key:?} is not a key; write it such as cmd-shift-y"
                ));
                continue;
            }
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
        let good = "cmd-shift-y|ctrl-up|f5|cmd--|-|cmd-,|Cmd-Shift-Y|secondary-k|cmd-j r";
        for good in good.split('|') {
            assert!(is_key(good), "{good}");
        }
        for bad in "cmd+y|y-cmd|-a|--|cmd--a|meh-y|cmd-||  |cmd-j cmd-".split('|') {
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
        let [name, own, two] = &key_problems(&loaded)[..] else {
            panic!("{:?}", key_problems(&loaded));
        };
        assert!(name.contains("\"new-nte\"") && name.contains("new-note"));
        assert!(own.contains("\"mine\""));
        assert!(two.contains("bold and ext:mine have the same key"));
        loaded.commands = vec!["mine".into()];
        loaded.keys.truncate(1);
        assert!(key_problems(&loaded).is_empty());
    }
}
