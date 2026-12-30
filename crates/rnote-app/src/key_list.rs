//! The commands with their keys: what the Keyboard page shows, and who has a key.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::{App, KeyBinding, Keystroke, SharedString};
use rnote_client::script::{CommandKeys, has_command, is_key};

use crate::actions::{RunExtCommand, base_keys, hides, in_use, key_bindings, named};
use crate::commands::{self, COMMANDS, Listed, Row, TREE};
use crate::editor::EDITOR_CONTEXT;

/// The groups of the page, in their order.
pub const GROUPS: [&str; 9] = [
    "File", "Edit", "Format", "View", "Window", "More", "rnote", "Help", YOURS,
];
const YOURS: &str = "From your scripts";
/// Where the text fields of the component library have their keys.
const INPUT_CONTEXT: &str = "Input";

/// One key of a command.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyNow {
    /// As `config.ts` writes it.
    pub key: String,
    /// As the page shows it.
    pub text: SharedString,
    /// The command that has it now, when it is another one.
    pub taken_by: Option<SharedString>,
}

/// One command and its keys.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyLine {
    pub name: SharedString,
    pub group: &'static str,
    /// Its name in the scripts. `None` for one whose keys stay.
    pub command: Option<SharedString>,
    pub keys: Vec<KeyNow>,
}

/// Who has a key that someone pressed for a command.
#[derive(Debug, PartialEq)]
pub enum Holder {
    /// A command whose keys stay.
    Fixed(SharedString),
    /// The text fields.
    Text,
    /// Commands by their names in the scripts and on the page.
    Commands(Vec<(SharedString, SharedString)>),
}

/// The commands of the app and of the scripts with the keys that `set` gives them.
pub fn key_list(commands: &[String], set: &[CommandKeys], cx: &App) -> Vec<KeyLine> {
    let set: Vec<(&CommandKeys, Vec<KeyBinding>)> = in_use(set)
        .filter(|entry| has_command(&entry.command, commands))
        .map(|entry| {
            let keys = entry.keys.iter();
            let on = keys.flat_map(|key| key_bindings(&entry.command, key, cx));
            (entry, on.collect())
        })
        .collect();
    let line = |name: SharedString, group, command: Option<SharedString>, usual: &[&str]| {
        let at = set.iter().position(|(entry, _)| {
            (command.as_ref()).is_some_and(|name| is_same(&entry.command, name))
        });
        let (keys, later) = match at {
            Some(at) => (set[at].0.keys.clone(), &set[at + 1..]),
            None => (usual.iter().map(ToString::to_string).collect(), &set[..]),
        };
        let key = |key: String| {
            let on = match &command {
                Some(command) => key_bindings(command, &key, cx),
                None => usual_bindings(&name, &key, cx),
            };
            let takes = |(_, theirs): &&(&CommandKeys, Vec<KeyBinding>)| {
                theirs.iter().any(|set| on.iter().any(|b| hides(set, b)))
            };
            let taken_by = later.iter().rev().find(takes);
            KeyNow {
                text: key_text(&key, cx),
                taken_by: taken_by.map(|(entry, _)| name_of(&entry.command)),
                key,
            }
        };
        let keys = keys.into_iter().filter(|k| is_key(k)).map(key).collect();
        KeyLine {
            name: name.clone(),
            group,
            command,
            keys,
        }
    };
    let listed = COMMANDS.iter().filter(|row| {
        row.listed != Listed::Nowhere && (row.script.is_some() || !row.keys_on(cx).is_empty())
    });
    let own = listed.map(|row| {
        let command = row.script.map(SharedString::from);
        line(row.name.into(), group_of(row), command, row.keys_on(cx))
    });
    let scripts = commands.iter().map(|name| {
        let command = format!("ext:{name}").into();
        line(name.clone().into(), YOURS, Some(command), &[])
    });
    own.chain(scripts).collect()
}

fn group_of(row: &Row) -> &'static str {
    match (&row.menu, row.listed) {
        (Some(place), _) => place.bar.title(),
        (None, Listed::Keys) => "Window",
        (None, _) => "More",
    }
}

fn is_same(a: &str, b: &str) -> bool {
    a == b || named(a).partial_eq(&*named(b))
}

/// The name of a command for a person.
fn name_of(command: &str) -> SharedString {
    let action = named(command);
    if let Some(own) = action.as_any().downcast_ref::<RunExtCommand>() {
        return own.0.clone().into();
    }
    let row = COMMANDS.iter().find(|row| row.script == Some(command));
    row.map_or(command.to_string().into(), |row| row.name.into())
}

fn usual_bindings(name: &str, key: &str, cx: &App) -> Vec<KeyBinding> {
    let row = COMMANDS.iter().find(|row| row.name == name);
    row.map(|row| commands::bind(key, (row.action)(), row.context, cx))
        .into_iter()
        .collect()
}

/// The keys that `command` has with no config, as `config.ts` writes them.
pub fn usual_keys(command: &str, cx: &App) -> Vec<String> {
    let row = COMMANDS.iter().find(|row| row.script == Some(command));
    let keys = row.map_or(&[][..], |row| row.keys_on(cx));
    let own = |key: &&str| key.replacen("secondary", "cmd", 1);
    keys.iter().map(own).collect()
}

/// `key` of `config.ts` with the signs of this system, such as Cmd and N.
pub fn key_text(key: &str, cx: &App) -> SharedString {
    let stroke = |stroke: &str| {
        let stroke = Keystroke::parse_with_os(stroke, cx.platform_info().os).ok()?;
        Some(Kbd::format(&stroke))
    };
    let strokes: Vec<String> = commands::main_key(key)
        .split_whitespace()
        .filter_map(stroke)
        .collect();
    strokes.join(" ").into()
}

/// Two bindings that one key press can mean at one place.
fn meets(a: &KeyBinding, b: &KeyBinding) -> bool {
    hides(a, b) || hides(b, a)
}

/// Who has `key`, which `command` wants. `lines` is the whole list.
pub fn holder(key: &str, command: &str, lines: &[KeyLine], cx: &App) -> Option<Holder> {
    let new = key_bindings(command, key, cx);
    let takes = |theirs: &KeyBinding| new.iter().any(|b| meets(b, theirs));
    let fixed = COMMANDS.iter().find(|row| {
        let is_fixed = row.script.is_none() && row.context != Some(TREE);
        let keys = || row.keys_on(cx).iter();
        is_fixed && keys().any(|k| takes(&commands::bind(k, (row.action)(), row.context, cx)))
    });
    if let Some(row) = fixed {
        return Some(Holder::Fixed(row.name.into()));
    }
    let others = lines.iter().filter_map(|line| {
        let name = line.command.clone().filter(|name| name != command)?;
        let mut on = line.keys.iter().filter(|k| k.taken_by.is_none());
        let has = on.any(|k| key_bindings(&name, &k.key, cx).iter().any(takes));
        has.then(|| (name, line.name.clone()))
    });
    let others: Vec<_> = others.collect();
    if !others.is_empty() {
        return Some(Holder::Commands(others));
    }
    // Some usual keys of rnote win over the text fields on purpose.
    let is_usual = || commands::bindings(cx).iter().any(takes);
    let of_text = base_keys(cx).into_iter().any(|b| {
        let context = b.predicate().map(|p| p.to_string());
        let is_text = [INPUT_CONTEXT, EDITOR_CONTEXT]
            .map(Some)
            .contains(&context.as_deref());
        is_text && !commands::is_command(b.action()) && takes(&b)
    });
    (of_text && !is_usual()).then_some(Holder::Text)
}

/// True when `key` is the same as `start` or starts with it, as `cmd-j r` does with `cmd-j`.
pub fn starts_with(key: &str, start: &str, cx: &App) -> bool {
    let count = start.split_whitespace().count();
    let head: Vec<&str> = key.split_whitespace().take(count).collect();
    is_same_key(&head.join(" "), start, cx)
}

/// True when `a` and `b` are the same keys.
pub fn is_same_key(a: &str, b: &str, cx: &App) -> bool {
    let of = |key: &str| key_bindings("new-note", key, cx);
    of(a).iter().any(|a| of(b).iter().any(|b| meets(a, b)))
}
