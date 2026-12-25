//! The settings: a pane over the whole window that shows what `config.ts` sets and changes it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollHandle,
    Subscription, Task, Window,
};
use rnote_client::script::ConfigScope;
use rnote_client::script::settings::{Kind, Page, SETTINGS, Setting};
use serde_json::Value;

use crate::vault::Vault;
use crate::workspace::{ScriptFacts, Workspace, WorkspaceEvent};
use files::{Edit, Files, own_config_dir};
use rows::{Act, Item, Shown};

mod draw;
mod files;
mod rows;
#[cfg(test)]
mod tests;

/// How often the files are read while the pane is open. No watch sees the target of a link.
const READ_EVERY: Duration = Duration::from_secs(1);
const SAVED_FOR: Duration = Duration::from_secs(3);
const DOCS: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/tree/HEAD/docs");

pub enum SettingsEvent {
    Close,
    /// Show the question about the scripts of the vault.
    Review,
    /// Show the page that changes the main password.
    ChangePassword,
    /// A pane that closed could not save a change, for this reason.
    Refused(String),
}

struct Field {
    setting: &'static Setting,
    input: Entity<InputState>,
    /// The value in use, which the field shows until someone types.
    shown: String,
    _events: Subscription,
}

struct Toast {
    text: String,
    refused: bool,
    /// The pane stayed open with it, so it need not show again after the close.
    seen: bool,
    _gone: Option<Task<()>>,
}

/// The open list of a choice: its row and the marked value.
struct Menu {
    item: usize,
    at: usize,
}

struct Open {
    vault: Entity<Vault>,
    workspace: Entity<Workspace>,
    root: PathBuf,
}

pub struct SettingsView {
    open: Option<Open>,
    /// The folder of the user's own `config.ts`.
    own_dir: Option<PathBuf>,
    page: Page,
    scope: ConfigScope,
    search: Entity<InputState>,
    /// The search text in lower case.
    query: String,
    files: Option<Files>,
    facts: ScriptFacts,
    agents: Vec<String>,
    /// `facts` come from the texts in `files`, so a difference comes from code.
    settled: bool,
    /// The first one is on its way to the disk.
    edits: VecDeque<Edit>,
    /// Goes up when a write starts or ends. A read from before it is old.
    writes: u64,
    reading: bool,
    /// Something asked for a read while one ran, and if new facts came with it.
    read_again: Option<bool>,
    fields: Vec<Field>,
    items: Vec<Item>,
    /// The focus of each item, for the ones with no text field.
    handles: Vec<FocusHandle>,
    menu: Option<Menu>,
    toast: Option<Toast>,
    closed: bool,
    /// A change was refused since the last `commit_all`.
    failed: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _events: Vec<Subscription>,
    _reads: Task<()>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(
        open: Option<(Entity<Vault>, Entity<Workspace>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let open = open.map(|(vault, workspace)| Open {
            root: PathBuf::from(&vault.read(cx).path),
            vault,
            workspace,
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let mut events = vec![cx.subscribe_in(
            &search,
            window,
            |this, input, ev: &InputEvent, window, cx| {
                if let InputEvent::Change = ev {
                    this.query = input.read(cx).value().trim().to_lowercase();
                    this.show(window, cx);
                }
            },
        )];
        events.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.read(false, window, cx);
            }
        }));
        if let Some(open) = &open {
            events.push(cx.subscribe_in(&open.workspace, window, Self::on_workspace));
            events.push(cx.observe_in(&open.vault, window, |this, _, window, cx| {
                this.take_facts(window, cx);
            }));
        }
        let fields = SETTINGS.iter().filter_map(|setting| {
            let Kind::Text { hint } = setting.kind else {
                return None;
            };
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            let events = cx.subscribe_in(&input, window, move |this, _, ev, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit(setting, window, cx);
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.mark_seen();
                    }
                }
            });
            Some(Field {
                setting,
                input,
                shown: String::new(),
                _events: events,
            })
        });
        let fields = fields.collect();
        let reads = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(READ_EVERY).await;
                let read = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() {
                        this.read(false, window, cx);
                    }
                });
                if read.is_err() {
                    return;
                }
            }
        });
        let mut this = Self {
            scope: match open {
                Some(_) => ConfigScope::Vault,
                None => ConfigScope::Global,
            },
            open,
            own_dir: own_config_dir(cx),
            page: Page::Notes,
            search,
            query: String::new(),
            files: None,
            facts: ScriptFacts::default(),
            agents: Vec::new(),
            settled: false,
            edits: VecDeque::new(),
            writes: 0,
            reading: false,
            read_again: None,
            fields,
            items: Vec::new(),
            handles: Vec::new(),
            menu: None,
            toast: None,
            closed: false,
            failed: false,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _events: events,
            _reads: reads,
        };
        this.take_facts(window, cx);
        this.read(true, window, cx);
        this
    }

    /// Writes what is still in a field. The caller keeps the pane while it is saving.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closed = true;
        if let Some(toast) = self.toast.take_if(|toast| toast.refused && !toast.seen) {
            cx.emit(SettingsEvent::Refused(toast.text));
        }
        self.commit_all(window, cx);
        self._reads = Task::ready(());
        self._events.clear();
    }

    fn on_workspace(
        &mut self,
        _: &Entity<Workspace>,
        ev: &WorkspaceEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let WorkspaceEvent::Scripts { problem } = ev else {
            return;
        };
        self.settled = false;
        self.take_facts(window, cx);
        match problem {
            Some(problem) => {
                // The rows of a vault start with it.
                if self.scope == ConfigScope::Global {
                    self.say(problem.clone(), true, cx);
                }
                self.read(false, window, cx);
            }
            None => self.read(true, window, cx),
        }
    }

    fn take_facts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let facts = open.workspace.read(cx).script_facts(cx);
        let agents = open.vault.read(cx).agents();
        if self.facts != facts || self.agents != agents {
            (self.facts, self.agents) = (facts, agents.to_vec());
            self.show(window, cx);
        }
    }

    /// The field of `setting` shows its value again, whatever was typed.
    fn put_back(&mut self, setting: &Setting, window: &mut Window, cx: &mut Context<Self>) {
        for field in &self.fields {
            if field.setting.path == setting.path {
                let shown = field.shown.clone();
                field
                    .input
                    .update(cx, |input, cx| input.set_value(shown, window, cx));
            }
        }
    }

    /// Takes the text of the field of `setting`, when it is another one than the value in use.
    fn commit(&mut self, setting: &'static Setting, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.fields.iter().find(|f| f.setting.path == setting.path) else {
            return;
        };
        let typed = field.input.read(cx).value();
        if typed.as_str() == field.shown {
            return;
        }
        let Shown::Text { own, base, .. } = self.shown(setting) else {
            return self.put_back(setting, window, cx);
        };
        let text = match setting.check(&typed) {
            Ok(text) => text,
            Err(why) => {
                self.put_back(setting, window, cx);
                return self.refuse(why, cx);
            }
        };
        if text == field.shown || (!own && (text.is_empty() || text == base)) {
            return self.put_back(setting, window, cx);
        }
        let shown = if text.is_empty() { &base } else { &text };
        if *shown != typed {
            let (input, shown) = (field.input.clone(), shown.clone());
            input.update(cx, |input, cx| input.set_value(shown, window, cx));
        }
        let value = (!text.is_empty() && text != base).then(|| Value::from(text));
        self.change(setting, value, window, cx);
    }

    /// Some edit is not on the disk yet.
    pub fn is_saving(&self) -> bool {
        !self.edits.is_empty()
    }

    pub fn edits_left(&self) -> usize {
        self.edits.len()
    }

    /// A change since the last `commit_all` was refused, and the pane or the note says why.
    pub fn has_failed(&self) -> bool {
        self.failed
    }

    fn refuse(&mut self, why: String, cx: &mut Context<Self>) {
        self.failed = true;
        if self.closed {
            cx.emit(SettingsEvent::Refused(why.clone()));
        }
        self.say(why, true, cx);
    }

    pub fn commit_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.failed = false;
        for setting in SETTINGS.iter() {
            self.commit(setting, window, cx);
        }
    }

    /// Writes `value`, or takes the value out with `None`. The control shows it at once.
    fn change(
        &mut self,
        setting: &'static Setting,
        value: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.scope;
        self.edits.push_back(Edit {
            script: self.script(cx),
            scope,
            setting,
            value,
        });
        self.toast = None;
        self.show(window, cx);
        if self.edits.len() == 1 {
            self.write_next(window, cx);
        }
    }

    /// Shows `text` at the bottom. A refusal stays until the next change.
    pub fn say(&mut self, text: String, refused: bool, cx: &mut Context<Self>) {
        let gone = (!refused).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SAVED_FOR).await;
                this.update(cx, |this, cx| {
                    this.toast = None;
                    cx.notify();
                })
                .ok();
            })
        });
        self.toast = Some(Toast {
            seen: false,
            text,
            refused,
            _gone: gone,
        });
        cx.notify();
    }

    /// The pane stays open, so the user can read what it says at the bottom.
    pub fn mark_seen(&mut self) {
        if let Some(toast) = &mut self.toast {
            toast.seen = true;
        }
    }

    /// A refusal stays: the click that leaves a field is also the one that refuses its text.
    fn drop_saved(&mut self) {
        self.toast.take_if(|toast| !toast.refused);
    }

    fn go_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_all(window, cx);
        self.page = page;
        self.drop_saved();
        self.clear_search(window, cx);
        self.scroll = ScrollHandle::new();
        self.show(window, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.clear();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn set_scope(&mut self, scope: ConfigScope, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_all(window, cx);
        self.scope = scope;
        self.drop_saved();
        self.show(window, cx);
    }

    /// Makes the rows again after something that they show changed.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.items = self.make_items(cx);
        while self.handles.len() < self.items.len() {
            self.handles.push(cx.focus_handle());
        }
        self.menu = None;
        for i in 0..self.fields.len() {
            let field = &self.fields[i];
            let Shown::Text { text, .. } = self.shown(field.setting) else {
                continue;
            };
            let input = field.input.clone();
            // Typed text stays until it is saved, also when the file changes.
            let typing = input.focus_handle(cx).is_focused(window)
                && input.read(cx).value().as_str() != field.shown;
            if !typing && input.read(cx).value().as_str() != text {
                let text = text.clone();
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
            self.fields[i].shown = text;
        }
        cx.notify();
    }

    fn act(&mut self, act: &Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Set(setting, value) => self.change(setting, value.clone(), window, cx),
            Act::OpenFile(scope) => self.open_file(*scope, window, cx),
            Act::ShowAll => self.set_scope(ConfigScope::Global, window, cx),
            Act::ChangePassword => cx.emit(SettingsEvent::ChangePassword),
            Act::Review => cx.emit(SettingsEvent::Review),
            Act::StopScripts => self.answer(window, cx, |w, cx| w.revoke_vault_code(cx)),
            Act::Internet(true) => self.answer(window, cx, |w, cx| w.trust_vault_network(cx)),
            Act::Internet(false) => self.answer(window, cx, |w, cx| w.untrust_vault_network(cx)),
            Act::Docs => cx.open_url(DOCS),
        }
    }

    /// Runs `f`, which keeps an answer on this Mac, and shows what it says.
    fn answer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> bool,
    ) {
        let Some(open) = &self.open else {
            return;
        };
        let said = open.workspace.update(cx, |w, cx| {
            let saved = f(w, cx);
            w.notice(cx)
                .map(|(text, problem)| (text, problem || !saved))
        });
        if let Some((text, refused)) = said {
            self.say(text, refused, cx);
        }
        self.read(false, window, cx);
    }

    /// True while the keyboard is in a text field.
    fn typing(&self, window: &Window, cx: &App) -> bool {
        let inputs = self.fields.iter().map(|f| &f.input);
        inputs
            .chain([&self.search])
            .any(|input| input.focus_handle(cx).is_focused(window))
    }

    /// The focus of the item `i`. `None` for a title.
    fn handle(&self, i: usize, cx: &App) -> Option<FocusHandle> {
        let Item::Row(row) = self.items.get(i)? else {
            return None;
        };
        let field = row
            .field()
            .and_then(|path| self.fields.iter().find(|f| f.setting.path == path));
        Some(match field {
            Some(field) => field.input.focus_handle(cx),
            None => self.handles[i].clone().tab_stop(row.has_control()),
        })
    }

    fn focused_item(&self, window: &Window, cx: &App) -> Option<usize> {
        (0..self.items.len()).find(|&i| {
            self.handle(i, cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
    }

    /// Moves the keyboard to the row above or below. Above the first row is the search.
    fn step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut rows = (0..self.items.len()).filter(|&i| matches!(self.items[i], Item::Row(_)));
        let next = match (self.focused_item(window, cx), down) {
            (Some(now), true) => rows.find(|&i| i > now),
            (Some(now), false) => rows.rfind(|&i| i < now),
            (None, true) => rows.next(),
            (None, false) => None,
        };
        match next.and_then(|i| self.handle(i, cx)) {
            Some(handle) => {
                window.focus(&handle, cx);
                self.scroll_to_focus(window, cx);
            }
            None if !down => self.focus_search(window, cx),
            None => {}
        }
        cx.notify();
    }

    fn scroll_to_focus(&self, window: &Window, cx: &App) {
        if let Some(i) = self.focused_item(window, cx) {
            self.scroll.scroll_to_item(i);
        }
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, mods) = (ev.keystroke.key.as_str(), ev.keystroke.modifiers);
        let plain = !mods.modified();
        if !plain && self.menu.take().is_some() {
            cx.notify();
        }
        if self.menu.is_some() && plain && self.menu_key(key, window, cx) {
            return cx.stop_propagation();
        }
        match key {
            "escape" if plain => {
                if self.query.is_empty() && self.search.read(cx).value().is_empty() {
                    cx.emit(SettingsEvent::Close);
                } else {
                    self.clear_search(window, cx);
                    self.show(window, cx);
                }
            }
            "f" if mods.secondary(cx) && !mods.shift && !mods.alt => self.focus_search(window, cx),
            "/" if plain && !self.typing(window, cx) => self.focus_search(window, cx),
            "tab" if !mods.control && !mods.alt && !mods.platform => {
                if mods.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                self.scroll_to_focus(window, cx);
            }
            "up" | "down" if plain => self.step(key == "down", window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// True when the open list took `key`.
    fn menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &mut self.menu else {
            return false;
        };
        let Some(Item::Row(row)) = self.items.get(menu.item) else {
            return false;
        };
        let Some((setting, values)) = row.choice() else {
            return false;
        };
        match key {
            "up" => menu.at = menu.at.saturating_sub(1),
            "down" => menu.at = (menu.at + 1).min(values.len() - 1),
            "enter" | "space" => {
                let value = values[menu.at].clone();
                self.pick(setting, &value, window, cx);
            }
            "escape" => self.menu = None,
            _ => {
                self.menu = None;
                cx.notify();
                return false;
            }
        }
        cx.notify();
        true
    }

    /// Takes a value of a choice.
    fn pick(
        &mut self,
        setting: &'static Setting,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if let Shown::Text { text, own, base } = self.shown(setting)
            && text != value
        {
            let same = value == base;
            if own || !same {
                let value = (!same).then(|| Value::from(value));
                self.change(setting, value, window, cx);
            }
        }
        cx.notify();
    }
}
