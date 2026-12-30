//! The Keyboard page: the keys of each command, and new ones by pressing them.

use gpui_kit::component::h_flex;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, Focusable, Keystroke,
    SharedString, Stateful, Subscription, Window, div, px,
};
use rnote_client::script::config_edit::{Change, Current, Found};
use rnote_client::script::settings::Page;
use rnote_client::script::{CommandKeys, ConfigScope, is_key};
use serde_json::Value;

use super::SettingsView;
use super::draw::{Cards, press};
use super::rows::{Act, Item, Link};
use crate::commands;
use crate::key_list::{
    GROUPS, Holder, KeyLine, KeyNow, holder, is_same_key, key_list, key_text, starts_with,
    usual_keys,
};
use crate::style::MEDIUM;
use crate::theme::{Skin, fill};

/// The call of `config.ts` with the keys.
const KEYS: &str = "keys";
const FIND: &str = "Find a command, or press its keys";

pub(super) struct Keys {
    /// The field over the list.
    pub find: Entity<InputState>,
    /// Its text in lower case.
    text: String,
    /// The keys that someone pressed in the field, as `config.ts` writes them.
    pressed: Option<String>,
    only_changed: bool,
    ask: Option<Ask>,
}

/// The command that waits for new keys.
struct Ask {
    command: SharedString,
    /// Its key that the new one replaces. `None` adds one.
    at: Option<usize>,
    pressed: Option<Pressed>,
}

/// Keys that need an answer first.
struct Pressed {
    key: String,
    text: SharedString,
    why: Why,
}

enum Why {
    /// It cannot have them.
    Refused(String),
    /// These commands have them, by their names in the scripts and on the page.
    Taken(Vec<(SharedString, SharedString)>),
}

pub(super) struct KeyRow {
    line: KeyLine,
    /// The file of the scope sets the keys.
    own: bool,
    /// The button that takes them out of the file.
    back: &'static str,
    link: Option<Link>,
    first: bool,
    last: bool,
}

impl Keys {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        Self {
            find: cx.new(|cx| InputState::new(window, cx).placeholder(FIND)),
            text: String::new(),
            pressed: None,
            only_changed: false,
            ask: None,
        }
    }

    #[cfg(test)]
    pub fn waits(&self) -> bool {
        self.ask.is_some()
    }

    /// The page goes away.
    pub fn forget(&mut self) {
        self.ask = None;
        self.only_changed = false;
    }
}

impl KeyRow {
    fn has(&self, key: &str, cx: &App) -> bool {
        self.line.keys.iter().any(|k| starts_with(&k.key, key, cx))
    }

    fn finds(&self, query: &str, cx: &App) -> bool {
        let is_key = |k: &KeyNow| {
            let spelled = commands::spell(&commands::main_key(&k.key), cx);
            k.text.to_lowercase() == query || spelled.to_lowercase() == query
        };
        let name = self.line.name.to_lowercase();
        query.is_empty() || name.contains(query) || self.line.keys.iter().any(is_key)
    }

    #[cfg(test)]
    pub fn says(&self) -> String {
        let key = |k: &KeyNow| match &k.taken_by {
            Some(by) => format!("({} {by})", k.text),
            None => k.text.to_string(),
        };
        let keys: Vec<String> = self.line.keys.iter().map(key).collect();
        let link = self.link.as_ref().map_or("", |link| &link.0);
        format!(
            "{}{}{link}",
            keys.join(" "),
            if self.own { "*" } else { "" }
        )
    }

    #[cfg(test)]
    pub fn name(&self) -> &str {
        &self.line.name
    }
}

/// The keys in a value of `keys`. `None` for what is no list of texts.
fn read_keys(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(key) => Some(vec![key.clone()]),
        Value::Array(all) => all.iter().map(|k| Some(k.as_str()?.to_string())).collect(),
        _ => None,
    }
}

fn path(command: &str) -> String {
    format!("{KEYS}.{command}")
}

/// `A`, `A and B` or `A, B and C`.
fn names(all: &[(SharedString, SharedString)]) -> String {
    let names: Vec<&str> = all.iter().map(|(_, name)| name.as_ref()).collect();
    match names.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

impl SettingsView {
    /// Why the pressed keys do not work.
    #[cfg(test)]
    pub fn refused_keys(&self) -> Option<String> {
        match &self.keys.ask.as_ref()?.pressed.as_ref()?.why {
            Why::Refused(why) => Some(why.clone()),
            Why::Taken(_) => None,
        }
    }

    /// Waits for a new key of `command`, then presses `pressed`.
    #[cfg(all(test, target_os = "macos"))]
    pub fn press_for(
        &mut self,
        command: &'static str,
        pressed: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = self.focus.clone();
        self.ask_keys(command.into(), Some(0), &focus, window, cx);
        if let Some(pressed) = pressed {
            self.take_new(&Keystroke::parse(pressed).unwrap(), window, cx);
        }
    }

    pub(super) fn key_events(
        keys: &Keys,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        let typed = cx.subscribe_in(&keys.find, window, |this, input, ev, window, cx| {
            if let InputEvent::Change = ev {
                let text = input.read(cx).value().trim().to_lowercase();
                this.keys.pressed.take_if(|_| text != this.keys.text);
                this.keys.text = text;
                this.show(window, cx);
            }
        });
        let (me, own) = (cx.weak_entity(), window.window_handle());
        // Before the shortcuts, as the keys that someone presses here can be one of them.
        let pressed = cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() != own {
                return;
            }
            let stroke = &ev.keystroke;
            let took = me.update(cx, |this, cx| this.take_stroke(stroke, window, cx));
            if took.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        [typed, pressed]
    }

    pub(super) fn clear_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_text("", window, cx);
    }

    fn find_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.keys.text = text.to_lowercase();
        self.keys.pressed = None;
        let find = self.keys.find.clone();
        find.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx);
        });
    }

    /// The keys that the file of `scope` gives to `command`.
    fn said_keys(&self, scope: ConfigScope, command: &str) -> Option<Vec<String>> {
        match self.current(scope, &path(command))? {
            Current::Plain { value, .. } => read_keys(&value),
            _ => None,
        }
    }

    /// The keys that the files give, in the order that decides who gets a key of two.
    fn keys_of_files(&self) -> Vec<CommandKeys> {
        let mut all: Vec<CommandKeys> = Vec::new();
        for scope in [ConfigScope::Global, ConfigScope::Vault] {
            if scope == ConfigScope::Vault && self.scope != scope {
                break;
            }
            let calls = self.file(scope).into_iter().flat_map(|f| &f.config.calls);
            let fields = calls.filter(|call| call.name == KEYS).flat_map(|call| {
                let fields = match &call.found {
                    Found::Fields(fields) => fields.as_slice(),
                    _ => &[],
                };
                fields.iter().map(|field| field.path.clone())
            });
            let edits = self.edits.iter().filter(|edit| edit.scope == scope);
            let edits = edits.flat_map(|edit| &edit.changes);
            let edits = edits.filter_map(|(path, _)| Some(path.strip_prefix("keys.")?.to_string()));
            for command in fields.chain(edits) {
                if let Some(keys) = self.said_keys(scope, &command) {
                    all.retain(|entry| entry.command != command);
                    all.push(CommandKeys { command, keys });
                }
            }
        }
        all
    }

    /// Each command with its keys in the scope that shows.
    fn all_key_rows(&self, cx: &App) -> Vec<KeyRow> {
        let of_files = self.keys_of_files();
        // The scripts know more than the text of the files, such as the value of a variable.
        let given = self.knows_facts().then_some(&self.facts.keys);
        let set = given.unwrap_or(&of_files);
        let keys_in = |set: &[CommandKeys], command: &str| {
            let entry = set.iter().rfind(|entry| entry.command == command);
            entry.map(|entry| entry.keys.clone())
        };
        let row = |line: KeyLine| {
            let command = line.command.clone();
            let command = command.as_deref();
            let own = command.is_some_and(|c| self.said_keys(self.scope, c).is_some());
            let is_vault = self.scope == ConfigScope::Vault;
            let of_all = is_vault
                && command.is_some_and(|c| self.said_keys(ConfigScope::Global, c).is_some());
            let link = command.and_then(|command| {
                let code = self.keys_by_code(command);
                let differs = keys_in(set, command) != keys_in(&of_files, command);
                code.or_else(|| differs.then_some((self.scope, None)))
            });
            KeyRow {
                line,
                own,
                back: match of_all {
                    true => "Use the keys of all vaults",
                    false => "Back to normal",
                },
                link: link.map(|(scope, line)| (self.code_text(scope, line), scope, line)),
                first: false,
                last: false,
            }
        };
        let lines = key_list(&self.facts.commands, set, cx);
        lines.into_iter().map(row).collect()
    }

    /// The file and the line of the code that gives the keys of `command`.
    fn keys_by_code(&self, command: &str) -> Option<(ConfigScope, Option<usize>)> {
        let path = path(command);
        for scope in [self.scope, ConfigScope::Global] {
            match self.current(scope, &path) {
                None => return Some((scope, None)),
                Some(Current::Code { line }) => return Some((scope, Some(line))),
                Some(Current::Plain { value, line }) if read_keys(&value).is_none() => {
                    return Some((scope, Some(line)));
                }
                Some(Current::Plain { .. }) => return None,
                Some(Current::Unset) => {}
            }
        }
        None
    }

    pub(super) fn add_keys(&self, out: &mut Vec<Item>, cx: &App) {
        let is_page = self.query.is_empty();
        let mut rows = self.all_key_rows(cx);
        if is_page {
            out.push(Item::KeyTools(rows.iter().filter(|row| row.own).count()));
        }
        let pressed = self.keys.pressed.as_ref().filter(|_| is_page);
        let query = if is_page {
            &self.keys.text
        } else {
            &self.query
        };
        let title = Page::Keyboard.title().to_lowercase();
        let all = !is_page && title.contains(query.as_str());
        rows.retain(|row| {
            let has_change = !is_page || !self.keys.only_changed || row.own;
            let finds = || match pressed {
                Some(key) => row.has(key, cx),
                None => row.finds(query, cx),
            };
            has_change && (all || finds())
        });
        let has_none = rows.is_empty();
        for group in GROUPS {
            let (of_group, rest): (Vec<_>, Vec<_>) =
                rows.into_iter().partition(|row| row.line.group == group);
            rows = rest;
            let last = of_group.len();
            if last > 0 {
                out.extend(self.title(Page::Keyboard, group).map(Item::Title));
            }
            out.extend(of_group.into_iter().enumerate().map(|(i, row)| {
                Item::Key(KeyRow {
                    first: i == 0,
                    last: i + 1 == last,
                    ..row
                })
            }));
        }
        if is_page && has_none {
            let text = match self.keys.text.is_empty() {
                true => "You changed no keys here.".to_string(),
                false => format!("Nothing found for \"{}\"", self.keys.find.read(cx).value()),
            };
            out.push(Item::Nothing(text.into()));
        }
    }

    /// Stops the wait for keys when its command does not show any more.
    pub(super) fn keep_ask(&mut self, items: &[Item]) {
        let has = |ask: &mut Ask| {
            !items.iter().any(|item| match item {
                Item::Key(row) => row.line.command.as_ref() == Some(&ask.command),
                _ => false,
            })
        };
        self.keys.ask.take_if(has);
    }

    fn ask_keys(
        &mut self,
        command: SharedString,
        at: Option<usize>,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keys.ask = Some(Ask {
            command,
            at,
            pressed: None,
        });
        window.focus(focus, cx);
        cx.notify();
    }

    fn stop_ask(&mut self, cx: &mut Context<Self>) {
        self.keys.ask = None;
        cx.notify();
    }

    /// True when the page took the keys, so that they run nothing.
    fn take_stroke(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if stroke.is_modifier_key() {
            return false;
        }
        if let Some(ask) = &self.keys.ask {
            // Such as the search, which the menu opens over the settings, or a field for text.
            let is_field = |field: &Entity<InputState>| field.focus_handle(cx).is_focused(window);
            let types = is_field(&self.keys.find) || is_field(&self.search);
            if types || !self.focus.contains_focused(window, cx) {
                self.stop_ask(cx);
                return false;
            }
            let mods = stroke.modifiers;
            let is_plain = !mods.control && !mods.alt && !mods.platform;
            let moves = matches!(stroke.key.as_str(), "tab" | "enter" | "space");
            // These go to the buttons of the question.
            if ask.pressed.is_some() && is_plain && moves {
                return false;
            }
            self.take_new(stroke, window, cx);
            return true;
        }
        let in_find = self.page == Page::Keyboard
            && self.query.is_empty()
            && self.keys.find.focus_handle(cx).is_focused(window);
        in_find && self.find_stroke(stroke, window, cx)
    }

    /// Shows the command that has the keys, for keys that mean nothing to the field.
    fn find_stroke(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mods = stroke.modifiers;
        if !mods.modified() && stroke.key == "escape" && !self.keys.text.is_empty() {
            self.clear_find(window, cx);
            self.show(window, cx);
            return true;
        }
        let key = commands::key_of(stroke, cx);
        let rows = self.all_key_rows(cx);
        let mut on = rows.iter().filter(|row| row.line.command.is_some());
        if !on.any(|row| row.has(&key, cx)) {
            return false;
        }
        self.find_text(&key_text(&key, cx), window, cx);
        self.keys.pressed = Some(key);
        self.show(window, cx);
        true
    }

    /// Takes the keys that someone pressed for the command that waits.
    fn take_new(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let mods = stroke.modifiers;
        if !mods.modified() && stroke.key == "escape" {
            return self.stop_ask(cx);
        }
        let Some(ask) = &self.keys.ask else {
            return;
        };
        let command = ask.command.clone();
        let key = commands::key_of(stroke, cx);
        let text = key_text(&key, cx);
        let is_f_key = |name: &str| {
            let number = name.strip_prefix('f').map(str::parse::<u8>);
            matches!(number, Some(Ok(_)))
        };
        let has_mod = mods.platform || mods.control || mods.alt;
        let rows = self.all_key_rows(cx);
        let own = rows
            .iter()
            .find(|row| row.line.command.as_ref() == Some(&command));
        let has_it = own.is_some_and(|row| {
            let mut keys = row.line.keys.iter().filter(|k| k.taken_by.is_none());
            keys.any(|k| is_same_key(&k.key, &key, cx))
        });
        if has_it {
            return self.stop_ask(cx);
        }
        let by_code = rows.iter().filter(|row| row.link.is_some());
        let by_code: Vec<_> = by_code.filter_map(|row| row.line.command.clone()).collect();
        let lines: Vec<KeyLine> = rows.into_iter().map(|row| row.line).collect();
        let why = match holder(&key, &command, &lines, cx) {
            _ if !has_mod && !is_f_key(&stroke.key) => {
                let mods = match cx.platform_info().is_mac() {
                    true => "\u{2318}, \u{2303} or \u{2325}",
                    false => "Ctrl or Alt",
                };
                Why::Refused(format!("{text} types in a note. Press it with {mods}."))
            }
            _ if !is_key(&key) => {
                Why::Refused(format!("{text} does not work here. Press other keys."))
            }
            None => return self.give_key(key, &[], false, window, cx),
            Some(Holder::Fixed(name)) => {
                Why::Refused(format!("{name} always has {text}. Press other keys."))
            }
            Some(Holder::Text) => {
                Why::Refused(format!("Text fields use {text}. Press other keys."))
            }
            Some(Holder::Commands(all)) => {
                match all.iter().find(|(name, _)| by_code.contains(name)) {
                    Some((_, name)) => Why::Refused(format!(
                        "{name} has {text} by code in config.ts. Press other keys, or change the code."
                    )),
                    None => Why::Taken(all),
                }
            }
        };
        if let Some(ask) = &mut self.keys.ask {
            ask.pressed = Some(Pressed { key, text, why });
        }
        cx.notify();
    }

    /// The keys that `command` has now, with those that another one took.
    fn keys_now(&self, command: &str, cx: &App) -> Vec<String> {
        let rows = self.all_key_rows(cx);
        let row = (rows.into_iter()).find(|row| row.line.command.as_deref() == Some(command));
        let keys = row.map(|row| row.line.keys).unwrap_or_default();
        keys.into_iter().map(|k| k.key).collect()
    }

    /// Gives `key` to the command that waits. `others` lose it, and get `swap` for it.
    fn give_key(
        &mut self,
        key: String,
        others: &[SharedString],
        swap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = self.keys.ask.take() else {
            return;
        };
        let mut keys = self.keys_now(&ask.command, cx);
        let old = match ask.at.filter(|at| *at < keys.len()) {
            Some(at) => Some(std::mem::replace(&mut keys[at], key.clone())),
            None => {
                keys.push(key.clone());
                None
            }
        };
        // A command of this file that lost the key before must not get it back now.
        let lost = self.all_key_rows(cx).into_iter().filter(|row| {
            let has_lost = |k: &KeyNow| k.taken_by.is_some() && is_same_key(&k.key, &key, cx);
            row.own && row.link.is_none() && row.line.keys.iter().any(has_lost)
        });
        let lost: Vec<_> = lost.filter_map(|row| row.line.command).collect();
        let lost = lost.iter().filter(|name| **name != ask.command);
        let mut all = vec![(ask.command.clone(), keys)];
        for other in others.iter().chain(lost) {
            let mut theirs = self.keys_now(other, cx);
            let at = theirs.iter().position(|k| is_same_key(k, &key, cx));
            let old = old.clone().filter(|_| swap && others.contains(other));
            match (at, old) {
                (Some(at), Some(old)) => theirs[at] = old,
                (Some(at), None) => {
                    theirs.remove(at);
                }
                (None, _) => {}
            }
            all.push((other.clone(), theirs));
        }
        self.change_keys(all, window, cx);
    }

    /// Takes away the key that waits for a new one.
    fn remove_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.keys.ask.take() else {
            return;
        };
        let mut keys = self.keys_now(&ask.command, cx);
        if let Some(at) = ask.at.filter(|at| *at < keys.len()) {
            keys.remove(at);
        }
        self.change_keys(vec![(ask.command, keys)], window, cx);
    }

    /// Writes the keys of commands, or takes a line out when they have them without it.
    fn change_keys(
        &mut self,
        all: Vec<(SharedString, Vec<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let change = |(command, keys): (SharedString, Vec<String>)| -> Option<Change> {
            let is_vault = self.scope == ConfigScope::Vault;
            let of_all = is_vault.then(|| self.said_keys(ConfigScope::Global, &command));
            let below = of_all.flatten().unwrap_or_else(|| usual_keys(&command, cx));
            let is_same = below.len() == keys.len()
                && below.iter().zip(&keys).all(|(a, b)| is_same_key(a, b, cx));
            let own = self.said_keys(self.scope, &command).is_some();
            let value = match &keys[..] {
                _ if is_same && !own => return None,
                _ if is_same => None,
                [key] => Some(Value::from(key.as_str())),
                keys => Some(Value::from(keys.to_vec())),
            };
            Some((path(&command), value))
        };
        let changes = all.into_iter().filter_map(change).collect();
        self.change_theme(changes, "Saved".into(), window, cx);
    }

    fn keys_back(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.keys.ask = None;
        self.change_theme(vec![(path(command), None)], "Saved".into(), window, cx);
    }

    /// The field that finds a command, and the filter for the changed ones.
    pub(super) fn key_tools(
        &self,
        count: usize,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = tones.finder(&self.keys.find, None, p, cx).flex_1();
        let field = field.debug_selector(|| "keys-find".into());
        let on = self.keys.only_changed;
        let changed = (on || count > 0).then(|| {
            let name = format!("Changed: {count}");
            let button = tones.segment(name, || "keys-changed".into(), on, p);
            let button = button.border_color(fill(if on { p.accent } else { p.line }));
            press(button.h(px(28.)), cx, |this, window, cx| {
                this.keys.only_changed = !this.keys.only_changed;
                this.show(window, cx);
            })
        });
        h_flex()
            .mb(px(16.))
            .gap(px(8.))
            .child(field)
            .children(changed)
    }

    pub(super) fn key_row(
        &self,
        i: usize,
        row: &KeyRow,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let command = row.line.command.clone();
        let ask = self.keys.ask.as_ref();
        let ask = ask.filter(|ask| command.as_ref() == Some(&ask.command));
        let name = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(7.))
            .when(!tones.has_row_weight(), |d| d.font_weight(MEDIUM))
            .when(row.own, |d| {
                d.child(div().size(px(6.)).rounded_full().bg(fill(p.accent)))
            })
            .child(div().min_w_0().truncate().child(row.line.name.clone()));
        let head = h_flex()
            .w_full()
            .min_h(px(tones.height(42.)))
            .px(px(14.))
            .py(px(6.))
            .gap(px(8.))
            .child(name)
            .children(self.key_controls(i, row, ask, p, cx));
        let note = ask.and_then(|ask| self.pressed_note(ask, row, p, tones, cx));
        let is_fixed = command.is_none();
        div()
            .id(("key-row", i))
            .debug_selector(move || format!("row-{}", command.as_deref().unwrap_or("fixed")))
            .group(ROW)
            .when(is_fixed, |d| {
                d.track_focus(&self.handles[i])
                    .focus_visible(|d| d.bg(fill(tones.on)))
            })
            .flex_none()
            .w_full()
            .map(|d| tones.row(d, row.first, row.last, p))
            .map(|d| tones.hover(d))
            .child(head)
            .children(note)
            .when(ask.is_some(), |d| {
                d.on_mouse_down_out(cx.listener(|this, _, _, cx| this.stop_ask(cx)))
            })
    }

    fn key_controls(
        &self,
        i: usize,
        row: &KeyRow,
        ask: Option<&Ask>,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let handle = self.handles[i].clone().tab_stop(true);
        let mut out: Vec<AnyElement> = Vec::new();
        let command = row.line.command.clone().filter(|_| row.link.is_none());
        let words = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .tab_stop(true)
                .focusable()
                .flex_none()
                .text_size(px(p.sizes.ui(12.)))
                .text_color(fill(p.muted))
                .hover(|d| d.text_color(fill(p.text)))
                .focus_visible(|d| d.text_color(fill(p.text)).underline())
                .child(text)
        };
        let mut only = None;
        // Before all else, so that it leaves no gap while it is hidden.
        if let Some(command) = command.clone().filter(|_| ask.is_none()) {
            let is_first = row.line.keys.is_empty();
            let text = if is_first { "Add a key" } else { "+" };
            let name = format!("key-{command}-add");
            let add = key_box("key-add", text.into(), p)
                .debug_selector(move || name)
                .border_dashed()
                .text_color(fill(p.muted))
                .hover(|d| d.border_color(fill(p.accent)).text_color(fill(p.text)))
                .focus_visible(|d| d.border_color(fill(p.text)));
            let add = match is_first {
                true => add.track_focus(&handle),
                false => add
                    .tab_stop(true)
                    .focusable()
                    .opacity(0.)
                    .group_hover(ROW, |d| d.opacity(1.))
                    .focus(|d| d.opacity(1.))
                    .tooltip(|window, cx| crate::dress::hint("Add one more key", window, cx)),
            };
            let focus = handle.clone();
            let add = press(add, cx, move |this, window, cx| {
                this.ask_keys(command.clone(), None, &focus, window, cx);
            });
            match is_first {
                true => only = Some(add.into_any_element()),
                false => out.push(add.into_any_element()),
            }
        }
        if let Some((text, scope, line)) = row.link.clone() {
            let link = div()
                .id("keys-link")
                .debug_selector(|| "keys-link".into())
                .track_focus(&handle)
                .flex_none()
                .text_size(px(p.sizes.ui(12.)))
                .text_color(fill(p.muted))
                .hover(|d| d.text_color(fill(p.text)).underline())
                .focus_visible(|d| d.underline())
                .child(text);
            let link = press(link, cx, move |this, window, cx| {
                this.act(&Act::Code(scope, line), window, cx);
            });
            out.push(link.into_any_element());
        } else if let Some(ask) = ask {
            if ask.at.is_some() {
                let remove = words("keys-remove", "Remove");
                let remove = press(remove, cx, |this, window, cx| this.remove_key(window, cx));
                out.push(remove.into_any_element());
            }
            if ask.pressed.is_none() {
                let cancel = words("keys-cancel", "Cancel");
                let cancel = press(cancel, cx, |this, _, cx| this.stop_ask(cx));
                out.push(cancel.into_any_element());
            }
        } else if let Some(command) = command.clone().filter(|_| row.own) {
            let back = words("keys-back", row.back);
            let back = press(back, cx, move |this, window, cx| {
                this.keys_back(&command, window, cx);
            });
            out.push(back.into_any_element());
        }
        let waits = |ask: &Ask| {
            let text = ask.pressed.as_ref().map(|pressed| pressed.text.clone());
            let text = text.unwrap_or_else(|| "Press the new keys".into());
            key_box("keys-press", text, p)
                .debug_selector(|| "keys-press".into())
                .border_color(fill(p.accent))
                .text_color(fill(p.accent))
                .track_focus(&handle)
                .into_any_element()
        };
        let taken = row.line.keys.iter().find_map(|key| key.taken_by.clone());
        if let Some(by) = taken.filter(|_| ask.is_none()) {
            let why = div()
                .min_w_0()
                .truncate()
                .text_size(px(p.sizes.ui(12.)))
                .text_color(fill(p.muted))
                .child(format!("{by} has it"));
            out.push(why.into_any_element());
        }
        let keys = row.line.keys.iter().enumerate();
        for (at, key) in keys {
            if let Some(ask) = ask.filter(|ask| ask.at == Some(at)) {
                out.push(waits(ask));
                continue;
            }
            let text = key.text.clone();
            let el = key_box(("key", at), text, p).when(key.taken_by.is_some(), |d| {
                d.line_through().text_color(fill(p.muted))
            });
            let Some(command) = command.clone() else {
                out.push(el.text_color(fill(p.muted)).into_any_element());
                continue;
            };
            let name = format!("key-{command}-{at}");
            let el = el.debug_selector(move || name);
            let el = match at {
                // The box that waits has this handle then.
                0 if ask.is_none() => el.track_focus(&handle),
                _ => el.tab_stop(true).focusable(),
            };
            let el = el
                .hover(|d| d.border_color(fill(p.accent)))
                .focus_visible(|d| d.border_color(fill(p.text)));
            let focus = handle.clone();
            let el = press(el, cx, move |this, window, cx| {
                this.ask_keys(command.clone(), Some(at), &focus, window, cx);
            });
            out.push(el.into_any_element());
        }
        let adds = ask.is_some_and(|ask| ask.at.is_none_or(|at| at >= row.line.keys.len()));
        if let Some(ask) = ask.filter(|_| adds) {
            out.push(waits(ask));
        }
        out.extend(only);
        out
    }

    /// Why the pressed keys do not work yet, with the ways to go on.
    fn pressed_note(
        &self,
        ask: &Ask,
        row: &KeyRow,
        p: Skin,
        tones: &Cards,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let pressed = ask.pressed.as_ref()?;
        let text = match &pressed.why {
            Why::Refused(why) => why.clone(),
            Why::Taken(all) => {
                let has = if all.len() == 1 { "has" } else { "have" };
                format!("{} {has} {} now.", names(all), pressed.text)
            }
        };
        let button = |id: &'static str, text: &'static str| {
            let el = div().id(id).debug_selector(move || id.into());
            let el = el.tab_stop(true).focusable().flex_none();
            tones.button(el, &text.into(), 28., p)
        };
        let cancel = press(button("keys-cancel", "Cancel"), cx, |this, _, cx| {
            this.stop_ask(cx);
        });
        let mut buttons = vec![cancel];
        if let Why::Taken(all) = &pressed.why {
            let others: Vec<SharedString> = all.iter().map(|(name, _)| name.clone()).collect();
            let give = |swap: bool, cx: &mut Context<Self>, el: Stateful<Div>| {
                let (key, others) = (pressed.key.clone(), others.clone());
                press(el, cx, move |this, window, cx| {
                    this.give_key(key.clone(), &others, swap, window, cx);
                })
            };
            let old = ask.at.and_then(|at| row.line.keys.get(at));
            // A key that another command took is not there to give.
            if old.is_some_and(|k| k.taken_by.is_none()) && others.len() == 1 {
                buttons.push(give(true, cx, button("keys-swap", "Swap the two")));
            }
            let take = button("keys-take", "Take it").border_color(fill(p.accent));
            buttons.push(give(false, cx, take));
        }
        let note = h_flex()
            .debug_selector(|| "keys-note".into())
            .w_full()
            .flex_wrap()
            .justify_end()
            .gap(px(8.))
            .px(px(14.))
            .py(px(9.))
            .border_t_1()
            .border_color(fill(p.line))
            .text_size(px(p.sizes.ui(12.)))
            .line_height(px(p.sizes.ui(18.)))
            .child(div().flex_1().min_w(px(200.)).child(text))
            .children(buttons);
        Some(note)
    }
}

/// The group of a row, so that `+` shows under the pointer.
const ROW: &str = "key-row";

fn key_box(id: impl Into<ElementId>, text: SharedString, p: Skin) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(26.))
        .min_w(px(26.))
        .px(px(9.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(p.sizes.corner(6.)))
        .border_1()
        .border_color(fill(p.line))
        .bg(fill(p.page))
        .text_color(fill(p.text))
        .text_size(px(p.sizes.ui(12.)))
        .child(text)
}
