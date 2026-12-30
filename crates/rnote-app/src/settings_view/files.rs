//! The files behind the settings: what the pane reads and writes.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use gpui_kit::{App, Context, EntityId, Window};
use rnote_client::proto::{SettingsOutcome, SettingsSuggestion};
use rnote_client::script::config_edit::{self, Change, Config, Current};
use rnote_client::script::settings::Setting;
use rnote_client::script::skins::{self, Skin};
use rnote_client::script::theme::Part;
use rnote_client::script::{
    ConfigAnswer, ConfigChange, ConfigHashes, ConfigScope, Script, read_global_config,
    read_vault_config, write_global_config,
};
use rnote_core::Hash;

use super::SettingsView;
use super::appearance::{Before, Undo};
use crate::style::home_short;
use crate::workspace::ensure_config;

/// What a `config.ts` says. `text` is `None` when there is no file.
pub(super) struct ConfigText {
    pub text: Result<Option<String>, String>,
    pub config: Config,
    hash: Option<Hash>,
}

impl ConfigText {
    fn new(text: Result<Option<String>, String>) -> Self {
        let config = match &text {
            Ok(Some(text)) => config_edit::read(text),
            _ => Config::default(),
        };
        let hash = match &text {
            Ok(Some(text)) => Some(rnote_core::hash(text.as_bytes())),
            _ => None,
        };
        Self { text, config, hash }
    }

    /// `old` again when it has the same text, which saves the work to read its settings.
    fn renew(old: Option<Arc<Self>>, text: Result<Option<String>, String>) -> Arc<Self> {
        match old {
            Some(old) if old.text == text => old,
            _ => Arc::new(Self::new(text)),
        }
    }
}

/// What the pane reads from the disk.
pub(super) struct Files {
    pub vault: Arc<ConfigText>,
    pub global: Arc<ConfigText>,
    /// The skins in the folder of the vault, then in the one of all vaults.
    skins: [Vec<Skin>; 2],
    /// The scripts of the vault may run after each change.
    pub always: bool,
    /// They may use the internet.
    pub network: bool,
}

impl Files {
    pub fn skins(&self, scope: ConfigScope) -> &[Skin] {
        match scope {
            ConfigScope::Vault => &self.skins[0],
            ConfigScope::Global => &self.skins[1],
        }
    }

    pub fn hashes(&self) -> ConfigHashes {
        ConfigHashes {
            vault: self.vault.hash,
            global: self.global.hash,
        }
    }
}

/// One write.
pub(super) struct Edit {
    pub scope: ConfigScope,
    pub changes: Vec<Change>,
    pub kind: EditKind,
    /// Writes it, also after the window left the vault.
    pub script: Option<Script>,
}

pub(super) enum EditKind {
    Setting(&'static Setting),
    /// A change of the theme, with what to say after it and what takes it back.
    Theme {
        said: String,
        undo: Option<Undo>,
        /// The suggestion of an agent that it writes.
        offer: Option<SettingsSuggestion>,
    },
    /// Takes the last change of the theme back. It gets its changes when it is next.
    Undo(Option<Before>),
    /// The whole text, as it was typed on the page of the file.
    Code {
        text: String,
        /// The text that the typed one starts from.
        base: Option<Hash>,
        is_new: bool,
        id: (EntityId, u64),
    },
}

#[cfg(not(test))]
pub(crate) fn own_config_dir(_: &App) -> Option<PathBuf> {
    rnote_client::safe_fs::default_config_dir()
}

/// Tests never touch the config of the person who runs them.
#[cfg(test)]
pub(crate) fn own_config_dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<super::tests::OwnDir>()
        .map(|dir| dir.0.clone())
}

impl SettingsView {
    pub(super) fn file(&self, scope: ConfigScope) -> Option<&ConfigText> {
        self.files.as_ref().map(|files| match scope {
            ConfigScope::Vault => files.vault.as_ref(),
            ConfigScope::Global => files.global.as_ref(),
        })
    }

    /// The name of the file of `scope` for a person.
    pub(super) fn place(&self, scope: ConfigScope) -> String {
        match (scope, &self.own_dir) {
            (ConfigScope::Global, Some(dir)) => {
                let home = std::env::var("HOME").ok();
                home_short(&dir.join("config.ts").to_string_lossy(), home.as_deref())
            }
            _ => ".rnote/config.ts".into(),
        }
    }

    /// Reads the files. `facts` is true when the facts of now come from what is on the disk.
    pub(super) fn read(&mut self, facts: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            self.read_again = Some(facts || self.read_again == Some(true));
            return;
        }
        self.reading = true;
        if let Some(open) = &self.open {
            open.vault
                .read(cx)
                .remember
                .refresh(open.vault.downgrade(), cx);
        }
        let (writes, own_dir) = (self.writes, self.own_dir.clone());
        let vault = self.open.as_ref().map(|open| {
            let (code, network) = open.workspace.read(cx).trust_stores();
            (open.root.clone(), code, network)
        });
        let old = self.files.as_ref();
        let old = old.map(|files| (files.vault.clone(), files.global.clone()));
        let (old_vault, old_global) = old.unzip();
        let read = cx.background_executor().spawn(async move {
            let of_vault = vault.as_ref().map(|(root, ..)| skins::in_vault(root));
            let own = own_dir.as_deref().map(skins::in_folder);
            let skins = [of_vault, own].map(Option::unwrap_or_default);
            let global = own_dir.map_or(Ok(None), |dir| read_global_config(&dir));
            let (config, always, network) = match vault {
                Some((root, code, network)) => (
                    read_vault_config(&root),
                    code.always_allows(&root),
                    network.is_some_and(|n| n.is_trusted(&root)),
                ),
                None => (Ok(None), false, false),
            };
            Files {
                vault: ConfigText::renew(old_vault, config),
                global: ConfigText::renew(old_global, global),
                skins,
                always,
                network,
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let files = read.await;
            this.update_in(cx, |this, window, cx| {
                this.reading = false;
                let old = writes != this.writes;
                if !old {
                    this.take_files(files, facts, window, cx);
                }
                let again = this.read_again.take();
                if old || again.is_some() {
                    this.read((old && facts) || again == Some(true), window, cx);
                }
                this.write_next(window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn take_files(
        &mut self,
        files: Files,
        facts: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.files.replace(files);
        let new = self.files.as_ref().expect("the files that came");
        let changed = |of: fn(&Files) -> &ConfigText| {
            old.as_ref().is_some_and(|old| of(old).text != of(new).text)
        };
        let (vault, global) = (changed(|f| &f.vault), changed(|f| &f.global));
        let same = old.as_ref().is_some_and(|old| {
            let is_same = !vault && !global && old.skins == new.skins;
            is_same && (old.always, old.network) == (new.always, new.network)
        });
        let scopes = [(vault, ConfigScope::Vault), (global, ConfigScope::Global)];
        let settled = facts || (self.settled && !vault && !global);
        if same && settled == self.settled {
            return;
        }
        self.settled = settled;
        for (_, scope) in scopes.into_iter().filter(|(changed, _)| *changed) {
            // The read can see the text of our own write before its answer comes.
            let is_own = self.writing.as_ref().is_some_and(|(at, text)| {
                *at == scope
                    && self
                        .file(scope)
                        .is_some_and(|f| f.text.as_ref() == Ok(&Some(text.clone())))
            });
            if !is_own {
                self.forget_undo(scope);
            }
        }
        self.show(window, cx);
    }

    /// Starts the write of the first edit, unless one is on its way.
    pub(super) fn write_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An odd number is a write on its way.
        if self.writes % 2 == 1 || self.reading {
            return;
        }
        if self.files.is_none() {
            return;
        }
        self.fill_undo();
        let Some(edit) = self.edits.front() else {
            return;
        };
        let typed = match &edit.kind {
            EditKind::Code {
                text, base, is_new, ..
            } => Some((text, *base, *is_new)),
            _ => None,
        };
        // An undo with no step left.
        if edit.changes.is_empty() && typed.is_none() {
            return self.wrote(Ok(None), window, cx);
        }
        let scope = edit.scope;
        let Some(file) = self.file(scope) else {
            return;
        };
        let text = match &file.text {
            Ok(text) => text.as_deref(),
            Err(why) => {
                let why = why.clone();
                return self.wrote(Err(why), window, cx);
            }
        };
        let adds = edit.changes.iter().any(|(_, value)| value.is_some());
        let start = if adds { config_edit::STARTER } else { "" };
        let before = match &edit.kind {
            EditKind::Undo(Some(before)) => before.text(file.hash),
            _ => None,
        };
        let new = match (typed, before) {
            (Some((typed, ..)), _) => Ok(typed.clone()),
            (_, Some(before)) => Ok(before.to_string()),
            _ => config_edit::change(text.unwrap_or(start), &edit.changes),
        };
        let new = match new {
            Ok(new) if Some(new.as_str()) == text => return self.wrote(Ok(None), window, cx),
            Ok(new) => new,
            Err(why) => return self.wrote(Err(why.0), window, cx),
        };
        let change = ConfigChange {
            scope,
            base: typed.map_or(file.hash, |(_, base, _)| base),
            is_new: typed.map_or(file.hash.is_none(), |(.., is_new)| is_new),
            text: new.clone(),
        };
        let script = edit.script.clone().or_else(|| self.script(cx));
        let before = text.map(|text| Before::new(text, &new));
        let back = Undo::new(scope, &file.config, &edit.changes, before);
        if let Some(EditKind::Theme { undo, .. }) = self.edits.front_mut().map(|e| &mut e.kind) {
            *undo = Some(back);
        }
        self.writes += 1;
        self.writing = Some((scope, new.clone()));
        let write = self.write(change, script, cx);
        // The view must live until the answer comes, also when the pane closes.
        let me = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let done = write.await;
            me.update_in(cx, |this, window, cx| {
                this.writes += 1;
                this.writing = None;
                this.wrote(done.map(|()| Some(new)), window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The program that writes for this vault, when it runs.
    pub(super) fn script(&self, cx: &App) -> Option<Script> {
        let open = self.open.as_ref()?;
        open.workspace.read(cx).script().ok()
    }

    fn write(
        &self,
        change: ConfigChange,
        script: Option<Script>,
        cx: &App,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>>>> {
        let script = script.map(Ok).or_else(|| {
            let open = self.open.as_ref()?;
            Some(open.workspace.read(cx).script())
        });
        match (script, &self.own_dir) {
            (_, Some(dir)) if change.scope == ConfigScope::Global => {
                let dir = dir.clone();
                let write = async move {
                    #[cfg(test)]
                    rnote_ext::program::config_problem(&change.text).map_or(Ok(()), Err)?;
                    #[cfg(not(test))]
                    rnote_client::script::check_own_config(&change.text)?;
                    write_global_config(&dir, &change)
                };
                Box::pin(cx.background_executor().spawn(write))
            }
            (_, None) if change.scope == ConfigScope::Global => {
                Box::pin(async { Err("There is no config folder.".into()) })
            }
            (Some(Ok(script)), _) => {
                let answer = script.change_config(change);
                Box::pin(async move {
                    match answer.await {
                        Ok(ConfigAnswer::Written { .. }) => Ok(()),
                        Ok(ConfigAnswer::Refused { why }) => Err(why),
                        Err(e) => Err(format!("rnote cannot write config.ts: {e}.")),
                    }
                })
            }
            (Some(Err(why)), _) => Box::pin(async move { Err(why) }),
            (None, _) => Box::pin(async { Err("There is no config folder.".into()) }),
        }
    }

    /// The first edit is done: `done` is the new text of its file, if it has one.
    fn wrote(
        &mut self,
        done: Result<Option<String>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.edits.pop_front() else {
            return;
        };
        if let EditKind::Theme {
            offer: Some(offer), ..
        } = &edit.kind
        {
            let outcome = match done {
                Ok(_) => SettingsOutcome::Kept,
                Err(_) => SettingsOutcome::Failed,
            };
            self.answer_offer(offer, outcome, cx);
        }
        let is_setting = matches!(edit.kind, EditKind::Setting(_) | EditKind::Code { .. });
        let sets_mode = edit.changes.iter().any(|c| c.0 == Part::Mode.path());
        match done {
            Ok(None) => self.show(window, cx),
            Ok(Some(text)) => {
                let file = Arc::new(ConfigText::new(Ok(Some(text))));
                // A read may have seen this text before the answer came.
                self.settled &= self
                    .file(edit.scope)
                    .is_some_and(|old| old.text == file.text);
                let config = file.clone();
                if let Some(files) = &mut self.files {
                    match edit.scope {
                        ConfigScope::Vault => files.vault = file,
                        ConfigScope::Global => files.global = file,
                    }
                }
                let said = match edit.kind {
                    EditKind::Setting(setting) => {
                        let line = match config.config.get(setting.path) {
                            Current::Plain { line, .. }
                                if edit.changes.iter().any(|(_, v)| v.is_some()) =>
                            {
                                format!(", line {line}")
                            }
                            _ => String::new(),
                        };
                        format!("Saved in {}{line}", self.place(edit.scope))
                    }
                    EditKind::Theme { said, undo, .. } => {
                        undo.into_iter().for_each(|undo| self.keep_undo(undo));
                        said
                    }
                    EditKind::Undo(_) => {
                        // The change shows where it was made.
                        self.scope = edit.scope;
                        self.menu = None;
                        "Undone".into()
                    }
                    EditKind::Code { text, id, .. } => {
                        self.wrote_code(edit.scope, id, Ok(text), window, cx);
                        format!("Saved in {}", self.place(edit.scope))
                    }
                };
                let offers_undo = !is_setting && self.can_undo();
                self.show(window, cx);
                if sets_mode {
                    self.follow_mode(window, cx);
                }
                self.say_with(said, false, offers_undo, cx);
                if edit.scope == ConfigScope::Global {
                    cx.defer(crate::shell::reload_scripts);
                }
            }
            Err(why) => {
                self.show(window, cx);
                if sets_mode {
                    self.follow_mode(window, cx);
                }
                match edit.kind {
                    EditKind::Setting(setting) => self.put_back(setting, window, cx),
                    EditKind::Theme { .. } => {
                        // The undo behind it was for this change, not for the one before.
                        (self.edits).pop_front_if(|next| matches!(next.kind, EditKind::Undo(_)));
                    }
                    EditKind::Undo(before) => self.keep_undo(Undo {
                        scope: edit.scope,
                        changes: edit.changes,
                        before,
                    }),
                    EditKind::Code { id, .. } => {
                        self.wrote_code(edit.scope, id, Err(why), window, cx);
                        self.end_close(window, cx);
                        return self.read(false, window, cx);
                    }
                }
                self.refuse(why, cx);
                self.end_close(window, cx);
                // The edits that wait go on after it.
                return self.read(false, window, cx);
            }
        }
        self.end_close(window, cx);
        self.write_next(window, cx);
    }

    /// Opens the file of `scope` in the system's editor, made first when it is not there.
    pub(super) fn open_file(
        &mut self,
        scope: ConfigScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let made = match (scope, &self.open, &self.own_dir) {
            (ConfigScope::Vault, Some(open), _) => {
                let root = open.root.clone();
                cx.background_executor()
                    .spawn(async move { ensure_config(&root).map_err(|e| e.to_string()) })
            }
            (ConfigScope::Global, _, Some(dir)) => {
                let dir = dir.clone();
                cx.background_executor().spawn(async move {
                    if read_global_config(&dir)?.is_none() {
                        let starter = ConfigChange {
                            scope: ConfigScope::Global,
                            base: None,
                            is_new: true,
                            text: config_edit::STARTER.into(),
                        };
                        write_global_config(&dir, &starter)?;
                    }
                    Ok(dir.join("config.ts"))
                })
            }
            _ => return,
        };
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            this.update_in(cx, |this, window, cx| match made {
                Ok(path) => {
                    #[cfg(not(test))]
                    crate::theme::open_path_in_editor(&path);
                    #[cfg(test)]
                    cx.set_global(super::tests::OpenedFile(path));
                    this.read(false, window, cx);
                }
                Err(why) => this.say(why, true, cx),
            })
            .ok();
        })
        .detach();
    }
}
