//! The files behind the settings: what the pane reads and writes.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use gpui_kit::{App, Context, Window};
use rnote_client::script::config_edit::{self, Config, Current};
use rnote_client::script::settings::Setting;
use rnote_client::script::{
    ConfigAnswer, ConfigChange, ConfigScope, Script, read_global_config, read_vault_config,
    write_global_config,
};
use rnote_core::Hash;
use serde_json::Value;

use super::SettingsView;
use crate::style::home_short;
use crate::workspace::ensure_config;

/// What a `config.ts` says. `text` is `None` when there is no file.
pub(super) struct ConfigText {
    pub text: Result<Option<String>, String>,
    pub config: Config,
}

impl ConfigText {
    fn new(text: Result<Option<String>, String>) -> Self {
        let config = match &text {
            Ok(Some(text)) => config_edit::read(text),
            _ => Config::default(),
        };
        Self { text, config }
    }

    /// `old` again when it has the same text, which saves the work to read its settings.
    fn renew(old: Option<Arc<Self>>, text: Result<Option<String>, String>) -> Arc<Self> {
        match old {
            Some(old) if old.text == text => old,
            _ => Arc::new(Self::new(text)),
        }
    }

    fn hash(&self) -> Option<Hash> {
        let text = self.text.as_ref().ok()?.as_ref()?;
        Some(rnote_core::hash(text.as_bytes()))
    }
}

/// What the pane reads from the disk.
pub(super) struct Files {
    pub vault: Arc<ConfigText>,
    pub global: Arc<ConfigText>,
    /// The scripts of the vault may run after each change.
    pub always: bool,
    /// They may use the internet.
    pub network: bool,
}

pub(super) struct Edit {
    pub scope: ConfigScope,
    pub setting: &'static Setting,
    /// `None` takes the value out.
    pub value: Option<Value>,
    /// Writes it, also after the window left the vault.
    pub script: Option<Script>,
}

#[cfg(not(test))]
pub(super) fn own_config_dir(_: &App) -> Option<PathBuf> {
    rnote_client::safe_fs::default_config_dir()
}

/// Tests never touch the config of the person who runs them.
#[cfg(test)]
pub(super) fn own_config_dir(cx: &App) -> Option<PathBuf> {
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
    fn place(&self, scope: ConfigScope) -> String {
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
        let (writes, own_dir) = (self.writes, self.own_dir.clone());
        let vault = self.open.as_ref().map(|open| {
            let (code, network) = open.workspace.read(cx).trust_stores();
            (open.root.clone(), code, network)
        });
        let old = self.files.as_ref();
        let old = old.map(|files| (files.vault.clone(), files.global.clone()));
        let (old_vault, old_global) = old.unzip();
        let read = cx.background_executor().spawn(async move {
            let link = |dir: &PathBuf| dir.join("config.ts").is_symlink();
            let linked = own_dir.as_ref().is_some_and(link);
            let global = own_dir.map_or(Ok(None), |dir| read_global_config(&dir));
            let (config, always, network) = match vault {
                Some((root, code, network)) => (
                    read_vault_config(&root),
                    code.always_allows(&root),
                    network.is_some_and(|n| n.is_trusted(&root)),
                ),
                None => (Ok(None), false, false),
            };
            let files = Files {
                vault: ConfigText::renew(old_vault, config),
                global: ConfigText::renew(old_global, global),
                always,
                network,
            };
            (files, linked)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (files, linked) = read.await;
            this.update_in(cx, |this, window, cx| {
                this.reading = false;
                let old = writes != this.writes;
                if !old {
                    this.take_files(files, linked, facts, window, cx);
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
        linked: bool,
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
            !vault && !global && (old.always, old.network) == (new.always, new.network)
        });
        let settled = facts || (self.settled && !vault && !global);
        if same && settled == self.settled {
            return;
        }
        self.settled = settled;
        self.show(window, cx);
        if global && linked {
            cx.defer(crate::shell::reload_scripts);
        }
    }

    /// Starts the write of the first edit, unless one is on its way.
    pub(super) fn write_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An odd number is a write on its way.
        if self.writes % 2 == 1 || self.reading {
            return;
        }
        let Some(edit) = self.edits.front() else {
            return;
        };
        let (scope, path) = (edit.scope, edit.setting.path);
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
        let new = match &edit.value {
            Some(value) => config_edit::set(text.unwrap_or(config_edit::STARTER), path, value),
            None => config_edit::unset(text.unwrap_or_default(), path),
        };
        let new = match new {
            Ok(new) if Some(new.as_str()) == text => return self.wrote(Ok(None), window, cx),
            Ok(new) => new,
            Err(why) => return self.wrote(Err(why.0), window, cx),
        };
        let change = ConfigChange {
            scope,
            base: file.hash(),
            text: new.clone(),
        };
        self.writes += 1;
        let script = edit.script.clone().or_else(|| self.script(cx));
        let write = self.write(change, script, cx);
        // The view must live until the answer comes, also when the pane closes.
        let me = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let done = write.await;
            me.update_in(cx, |this, window, cx| {
                this.writes += 1;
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
            (_, Some(dir)) if change.scope == ConfigScope::Global => {
                let dir = dir.clone();
                let write = async move { write_global_config(&dir, &change) };
                Box::pin(cx.background_executor().spawn(write))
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
        match done {
            Ok(None) => self.show(window, cx),
            Ok(Some(text)) => {
                let file = Arc::new(ConfigText::new(Ok(Some(text))));
                let line = match file.config.get(edit.setting.path) {
                    Current::Plain { line, .. } if edit.value.is_some() => {
                        format!(", line {line}")
                    }
                    _ => String::new(),
                };
                // A read may have seen this text before the answer came.
                self.settled &= self
                    .file(edit.scope)
                    .is_some_and(|old| old.text == file.text);
                if let Some(files) = &mut self.files {
                    match edit.scope {
                        ConfigScope::Vault => files.vault = file,
                        ConfigScope::Global => files.global = file,
                    }
                }
                let saved = format!("Saved in {}{line}", self.place(edit.scope));
                self.show(window, cx);
                self.say(saved, false, cx);
                if edit.scope == ConfigScope::Global {
                    cx.defer(crate::shell::reload_scripts);
                }
            }
            Err(why) => {
                self.show(window, cx);
                self.put_back(edit.setting, window, cx);
                self.refuse(why, cx);
                // The edits that wait go on after it.
                return self.read(false, window, cx);
            }
        }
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
