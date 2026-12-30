//! The window's side of the vault's scripts: the connection to the script program, the answers
//! about which code may run and the canvas blocks.

use rnote_client::script::theme::ThemeValues;
use rnote_client::script::{CommandKeys, ScriptEvent, ScriptState, ToScript};

use super::*;
use crate::editor::canvas::CanvasRuntime;
use crate::engine::ScriptFeed;

type Trust = (CodeTrust, CommandTrust, Option<TrustStore>);

/// Which code and which commands of the vault may run, and which vaults may use the network.
#[cfg(not(test))]
pub(super) fn trust(_root: &std::path::Path, _cx: &mut App) -> Trust {
    (
        CodeTrust::new(CodeTrust::default_path()),
        CommandTrust::new(CommandTrust::default_path()),
        TrustStore::default_path().map(TrustStore::new),
    )
}

#[cfg(test)]
pub(super) use in_process::trust;

/// What the loaded scripts gave, for the settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptFacts {
    /// The rest is what the files give now. False when the last load failed or none ran.
    pub loaded: bool,
    /// The texts of the settings that the last load read.
    pub configs: ConfigHashes,
    /// Why the last load failed.
    pub problem: Option<String>,
    pub config: VaultConfig,
    pub daily_by_code: bool,
    pub attachments_by_code: bool,
    /// The folders that agents cannot see.
    pub hidden: Vec<String>,
    pub keys: Vec<CommandKeys>,
    pub commands: Vec<String>,
    /// The theme of the last load. `None` while its functions run.
    pub theme: Option<ThemeValues>,
    /// What is wrong in the theme, each with its file and line.
    pub theme_problems: Vec<String>,
    /// The scripts of the vault wait for the answer of the user.
    pub waits: bool,
    /// The vault has scripts that may run.
    pub runs: bool,
}

impl Workspace {
    /// Connects to the scripts of the vault, once the engine knows its name. `again` also
    /// starts a program that crashed too often.
    pub(super) fn link_scripts(&mut self, again: bool, cx: &mut Context<Self>) {
        if self.ext.left {
            return;
        }
        #[cfg(not(test))]
        let link = {
            let name = self.vault.read(cx).name.clone();
            let engine = cx.global::<crate::vault::EngineHandle>().0.clone();
            name.map(|name| engine.scripts(&name, again))
        };
        #[cfg(test)]
        let link = in_process::link(&self.vault_root(cx), again, cx);
        let Some((watch, mut feed)) = link else {
            // A test vault with no scripts has nothing to wait for.
            if cfg!(test) {
                self.ext.code_read = true;
            }
            // Neither has a vault that did not open.
            if cfg!(test) || self.vault.read(cx).error.is_some() {
                self.ext.ready.send_replace(true);
            }
            return;
        };
        self.ext.ready.send_replace(false);
        self.ext.code_read = false;
        self.ext.down = None;
        self.ext.script = None;
        self.ext.loaded = false;
        self.ext.link = Some(cx.spawn(async move |this, cx| {
            let _watch = watch;
            while let Some(told) = feed.recv().await {
                if this.update(cx, |w, cx| w.on_script(told, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    pub(super) fn unlink_scripts(&mut self) {
        self.ext.link = None;
        self.ext.script = None;
        self.ext.pdf_hook = None;
        self.ext.load = None;
        self.ext.down = None;
    }

    pub(super) fn tell_shown(&self) {
        self.tell(ToScript::Window {
            note: self.ext.note.clone(),
            state: self.ext.panes.clone(),
        });
    }

    /// Takes what the windows could not tell. A revoke wins over a later answer.
    fn take_untold(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        let mut all = None;
        self.each_window(cx, |w, _| all = all.max(w.ext.untold.take()));
        all
    }

    pub(super) fn tell(&self, what: ToScript) {
        if let Some(script) = &self.ext.script {
            script.tell(what);
        }
    }

    /// Tells the program of the vault through any window that has a connection. False when
    /// none has one.
    pub(super) fn tell_program(&mut self, what: ToScript, cx: &mut Context<Self>) -> bool {
        let mut what = Some(what);
        self.each_window(cx, |w, _| {
            if let Some(script) = &w.ext.script
                && let Some(what) = what.take()
            {
                script.tell(what);
            }
        });
        what.is_none()
    }

    pub(super) fn on_script(&mut self, told: ScriptFeed, cx: &mut Context<Self>) {
        if self.ext.left {
            return;
        }
        match told {
            ScriptFeed::Connected(script) => {
                self.drawn
                    .update(cx, |d, cx| d.set_script(Some(script.clone()), cx));
                self.ext.script = Some(script);
                self.tell_shown();
                if let Some(revoked) = self.take_untold(cx) {
                    self.tell(ToScript::Trust { revoked });
                }
                self.tell_refused(cx);
            }
            ScriptFeed::Event(event) => match *event {
                ScriptEvent::State(state) => self.on_script_state(*state, cx),
                ScriptEvent::Revoked => {
                    self.ext.code_trust.end_epoch();
                    self.forget_code(cx);
                }
                ScriptEvent::Ui(command) => self.on_ext_command(command, cx),
                ScriptEvent::Canvas { run, event } => {
                    if run == self.ext.canvas_stops
                        && let Some(all) = &self.ext.blocks.canvases
                    {
                        all.on_event(event, cx);
                        self.redraw_blocks(cx);
                    }
                }
            },
            ScriptFeed::Dropped => {
                self.drawn.update(cx, |d, cx| d.set_script(None, cx));
                self.take_command(None, cx);
                self.ext.script = None;
                self.ext.load = None;
                self.ext.code = None;
                self.ext.code_read = false;
                self.ext.loaded = false;
                self.stop_canvases();
                self.ext.ready.send_replace(false);
            }
            ScriptFeed::Failed(why) => {
                self.drawn.update(cx, |d, cx| d.set_script(None, cx));
                self.take_command(None, cx);
                self.ext.script = None;
                self.ext.load = None;
                self.ext.waiting_code = None;
                self.ext.code_card = None;
                self.clear_ext(cx);
                let problem = format!("Scripts do not run: {why}");
                self.set_notice(problem.clone(), cx);
                self.ext.down = Some(why);
                self.ext.code_read = false;
                self.ext.loaded = false;
                self.take_code(None, cx);
                self.ext.ready.send_replace(true);
                let problem = Some(problem);
                self.ext.problem = problem.clone();
                cx.emit(WorkspaceEvent::Scripts { problem });
            }
        }
    }

    fn on_script_state(&mut self, state: ScriptState, cx: &mut Context<Self>) {
        self.ext.loaded = !state.failed;
        self.ext.configs = state.configs;
        self.ext.scripts = state.scripts;
        let problem = state.notice.clone().filter(|_| state.failed);
        self.ext.problem = problem.clone();
        if let Some(notice) = state.notice {
            self.set_notice(notice, cx);
        }
        if self.ext.waiting_code != state.waiting {
            self.ext.waiting_code = state.waiting;
            self.ext.code_card = None;
            if state.code.is_some() && state.waiting.is_none() {
                self.ext.reviewed_code = None;
            }
            cx.notify();
        }
        if self.ext.pictures != state.pictures {
            self.ext.pictures = state.pictures;
            self.drawn.update(cx, |d, cx| d.draw_again(cx));
            // A style can have a picture too.
            self.run_theme(cx);
        }
        self.take_command(state.command, cx);
        self.take_code(state.code, cx);
        if self.ext.load.replace(state.load) != Some(state.load) {
            if state.manifest == ExtManifest::default() {
                self.clear_ext(cx);
            } else {
                let remember = &self.vault.read(cx).remember;
                remember.loaded_config(state.configs.global);
                self.take_manifest(state.manifest, cx);
            }
        }
        self.ext.ready.send_replace(true);
        cx.emit(WorkspaceEvent::Scripts { problem });
    }

    fn clear_ext(&mut self, cx: &mut Context<Self>) {
        self.ext.theme_problems.clear();
        let had_any =
            self.ext.blocks.config_ts.is_some() || self.ext_manifest != ExtManifest::default();
        if !had_any {
            return;
        }
        self.ext.requests = None;
        self.ext.blocks = BlockConfig {
            canvases: self.ext.blocks.canvases.take(),
            ..BlockConfig::default()
        };
        self.ext_manifest = ExtManifest::default();
        self.ext.slashes = Arc::default();
        self.ext.words = Arc::default();
        self.ext_gen = self.ext_gen.wrapping_add(1);
        let root = self.vault_root(cx);
        crate::theme::clear_theme(cx, &root);
        crate::actions::clear_ext_keymap_for(cx, &root);
        self.vault
            .update(cx, |v, cx| v.set_config(VaultConfig::default(), cx));
        self.redraw_blocks(cx);
    }

    /// Loads the extensions again, their imports and the commands of their load included.
    pub fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        self.load_scripts(ToScript::Reload { fresh: true }, true, cx);
    }

    /// `again` also starts a program that crashed too often.
    pub fn load_scripts(&mut self, what: ToScript, again: bool, cx: &mut Context<Self>) {
        self.tell_program(what, cx);
        self.each_window(cx, |w, cx| {
            if w.ext.script.is_none() {
                w.link_scripts(again, cx);
            }
        });
        cx.notify();
    }

    pub fn script_facts(&self, cx: &App) -> ScriptFacts {
        let manifest = &self.ext_manifest;
        ScriptFacts {
            loaded: self.ext.loaded,
            configs: self.ext.configs,
            problem: self.ext.problem.clone(),
            config: self.vault.read(cx).config.clone(),
            daily_by_code: manifest.has_daily_note,
            attachments_by_code: manifest.has_attachments_dir,
            hidden: manifest.rules.hide.clone(),
            keys: manifest.keys.clone(),
            commands: manifest.commands.clone(),
            theme: match manifest.has_theme {
                true => crate::theme::given_theme(cx, &self.vault_root(cx), self.ext.theme_seq),
                false => Some(ThemeValues::default()),
            },
            theme_problems: self.ext.theme_problems.clone(),
            waits: self.ext.waiting_code.is_some(),
            runs: self.ext.code.is_some(),
        }
    }

    /// The scripts did not load yet, or something of them that shows is on its way.
    pub fn is_script_busy(&self, cx: &App) -> bool {
        let has_theme = self.script_facts(cx).theme.is_some();
        let canvases = self.ext.blocks.canvases.as_ref();
        !(*self.ext.ready.borrow() && (has_theme || !self.ext.theme_problems.is_empty()))
            || self.drawn.read(cx).is_busy(cx)
            || canvases.is_some_and(|all| all.is_busy())
    }

    /// The connection to the scripts, or why there is none.
    pub fn script(&self) -> Result<Script, String> {
        match (&self.ext.script, &self.ext.down) {
            (Some(script), _) => Ok(script.clone()),
            (None, Some(why)) => Err(format!("Scripts do not run: {why}")),
            (None, None) => {
                Err("The scripts of this vault are not ready yet. Try it again.".into())
            }
        }
    }

    /// What says which scripts of the vault may run and if they may use the network.
    pub fn trust_stores(&self) -> (CodeTrust, Option<TrustStore>) {
        (self.ext.code_trust.clone(), self.ext.trust_store.clone())
    }

    /// True once the scripts of the vault registered something.
    #[cfg(test)]
    pub fn has_extensions(&self) -> bool {
        self.ext.blocks.config_ts.is_some()
    }

    #[cfg(test)]
    pub(crate) fn vault_network_trusted(&self, cx: &App) -> bool {
        let root = self.vault_root(cx);
        let store = self.ext.trust_store.as_ref();
        store.is_some_and(|store| store.is_trusted(&root))
    }

    /// Lets the scripts of this vault use the network (`Http`). False when the answer is not
    /// saved.
    pub fn trust_vault_network(&mut self, cx: &mut Context<Self>) -> bool {
        let done = "Network access (Http) enabled for this vault.";
        self.set_network(TrustStore::trust, done, cx)
    }

    /// Takes the network (`Http`) away from the scripts of this vault.
    pub fn untrust_vault_network(&mut self, cx: &mut Context<Self>) -> bool {
        let done = "Network access (Http) disabled for this vault.";
        self.set_network(TrustStore::untrust, done, cx)
    }

    fn set_network(
        &mut self,
        change: impl FnOnce(&TrustStore, &std::path::Path) -> Result<(), ExtError>,
        done: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let root = self.vault_root(cx);
        let saved = match &self.ext.trust_store {
            // The script program reads the file for each request.
            Some(store) => change(store, &root),
            None => Err(ExtError::Io("there is no config folder".into())),
        };
        let is_saved = saved.is_ok();
        match saved {
            Ok(()) => self.set_notice(done.into(), cx),
            Err(e) => self.set_notice(format!("Could not save the answer: {e}"), cx),
        }
        is_saved
    }

    #[cfg(test)]
    pub(crate) fn code_waits(&self) -> bool {
        self.ext.waiting_code.is_some()
    }

    pub(super) fn review_vault_code(
        &mut self,
        code: rnote_core::Hash,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        if self.ext.waiting_code != Some(code) {
            return None;
        }
        self.ext.reviewed_code = Some(code);
        cx.notify();
        Some(self.vault_root(cx).join(".rnote"))
    }

    pub fn allow_vault_code(&mut self, always: bool, cx: &mut Context<Self>) {
        if let Some(code) = self.ext.waiting_code {
            self.answer_vault_code(code, always, cx);
        } else if always {
            let saved = self.ext.code_trust.allow_always(&self.vault_root(cx));
            self.after_code_answer(saved, "This vault's scripts may run.", false, cx);
        }
    }

    pub(super) fn answer_vault_code(
        &mut self,
        code: rnote_core::Hash,
        always: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ext.waiting_code != Some(code)
            || self.ext.reviewed_code.is_some_and(|hash| hash != code)
        {
            self.set_notice("The scripts changed. Review them again.".into(), cx);
            return;
        }
        if !self
            .ext
            .code_card
            .as_ref()
            .is_some_and(|card| card.key == code && card.settled(cx))
        {
            self.set_notice(
                "Wait for the scripts question to show for half a second.".into(),
                cx,
            );
            return;
        }
        let root = self.vault_root(cx);
        let trust = &self.ext.code_trust;
        let saved = if always {
            trust.allow_always(&root)
        } else {
            trust.allow(&root, &code)
        };
        self.after_code_answer(saved, "This vault's scripts may run.", false, cx);
    }

    /// Stops the vault's scripts until the user allows them again.
    pub fn revoke_vault_code(&mut self, cx: &mut Context<Self>) -> bool {
        let root = self.vault_root(cx);
        self.each_window(cx, |w, _| w.ext.code_trust.end_epoch());
        self.vault.read(cx).remember.cancel_read();
        let commands = self.ext.command_trust.revoke(&root);
        let saved = self.ext.code_trust.revoke(&root);
        let is_saved = saved.is_ok();
        if is_saved {
            self.each_window(cx, Self::forget_code);
        }
        self.after_code_answer(saved, "This vault's scripts no longer run.", true, cx);
        if let Err(e) = commands {
            let why = format!("Could not forget the commands that you allowed: {e}");
            self.set_notice(why, cx);
        }
        is_saved
    }

    fn forget_code(&mut self, cx: &mut Context<Self>) {
        self.ext.load = None;
        self.take_command(None, cx);
        self.clear_ext(cx);
        self.halt_canvases();
    }

    fn after_code_answer(
        &mut self,
        saved: Result<(), ExtError>,
        done: &str,
        revoked: bool,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = saved {
            self.set_notice(format!("Could not save the answer: {e}"), cx);
            return;
        }
        self.set_notice(done.into(), cx);
        let trust = self.ext.code_trust.clone();
        self.each_window(cx, |w, cx| {
            w.ext.code_trust.end_epoch();
            w.ext.code_trust = trust.clone();
            if w.ext.down.is_some() {
                w.take_code(None, cx);
            } else if let Some(all) = &w.ext.blocks.canvases
                && w.ext.waiting_code.is_none()
            {
                all.reopen(true);
            }
        });
        let revoked = self.take_untold(cx).unwrap_or(false) || revoked;
        let told = self.tell_program(ToScript::Trust { revoked }, cx);
        if !told {
            // In each window, as this one can close first.
            self.each_window(cx, |w, _| w.ext.untold = Some(revoked));
        }
        if !told && self.ext.down.is_some() {
            self.link_scripts(false, cx);
        }
    }

    /// Runs `f` in each window of this vault, this one included.
    pub(super) fn each_window(
        &mut self,
        cx: &mut Context<Self>,
        mut f: impl FnMut(&mut Workspace, &mut Context<Workspace>),
    ) {
        let others: Vec<Entity<Workspace>> = self
            .vault
            .read(cx)
            .windows()
            .filter(|w| w.entity_id() != self.id)
            .collect();
        for other in others {
            other.update(cx, &mut f);
        }
        f(self, cx);
    }

    /// Takes the version of the vault's scripts that may run. Canvas blocks import from them.
    fn take_code(&mut self, code: Option<rnote_core::Hash>, cx: &mut Context<Self>) {
        let first = !std::mem::replace(&mut self.ext.code_read, true);
        let is_new = self.ext.code != code;
        self.ext.code = code;
        let Some(all) = self.ext.blocks.canvases.clone() else {
            return;
        };
        if is_new {
            self.stop_canvases();
        }
        all.reopen(!first && !is_new);
        self.redraw_blocks(cx);
    }

    fn stop_canvases(&mut self) {
        self.ext.canvas_stops += 1;
        if let Some(all) = &self.ext.blocks.canvases {
            all.set_runtime(None);
        }
    }

    pub(super) fn halt_canvases(&mut self) {
        self.stop_canvases();
        self.ext.code = None;
        self.ext.code_read = false;
        if let Some(all) = &self.ext.blocks.canvases {
            all.halt();
        }
    }

    pub(super) fn on_canvas_ask(&mut self, ask: CanvasAsk, cx: &mut Context<Self>) {
        if let CanvasAsk::Full(flame) = ask {
            if let Some(flame) = flame.upgrade() {
                cx.emit(WorkspaceEvent::FullFlame(Some(flame)));
            }
            return;
        }
        // The first read of the scripts asks for each block again, but not for its layout.
        let is_layout = matches!(ask, CanvasAsk::Layout(_));
        if self.ext.left || (!self.ext.code_read && !is_layout) {
            return;
        }
        let Some(all) = self.ext.blocks.canvases.clone() else {
            return;
        };
        let (id, shown) = match ask {
            CanvasAsk::Open(id) => (id, None),
            CanvasAsk::Allow(id, hash) => (id, Some(hash)),
            CanvasAsk::Full(_) => return,
            CanvasAsk::Layout(job) => {
                let work = cx.background_executor().clone();
                cx.spawn(async move |this, cx| {
                    let mut laid = work.spawn(async move { job.run() }).await;
                    let drawing = match laid.ask().and_then(|ask| all.draw(ask)) {
                        Some(drawing) => drawing.await,
                        None => None,
                    };
                    if let Some(drawing) = drawing {
                        laid = work.spawn(async move { laid.fill(drawing) }).await;
                    }
                    this.update(cx, |w, cx| {
                        all.on_laid_out(laid);
                        w.redraw_blocks(cx);
                    })
                    .ok();
                })
                .detach();
                return;
            }
        };
        let Some((note_path, source)) = all.block(id, shown) else {
            return;
        };
        if let Some(NoteBody::Text(text, _)) = self.vault.read(cx).notes.get(&note_path) {
            all.drop_old(&note_path, text);
        }
        let root = self.vault_root(cx);
        let trust = self.ext.code_trust.clone();
        let Some(source) = source else {
            self.run_canvas(id, cx);
            self.redraw_blocks(cx);
            return;
        };
        let needed = all.needed(&source);
        let allow = shown.is_some();
        let stops = self.ext.canvas_stops;
        let epoch = trust.epoch();
        let check = cx.background_executor().spawn(async move {
            let since = trust.since(&root, epoch);
            let was_empty = needed.contains(&source_hash(""));
            let ok = allow || was_empty || trust.allows_any(&root, &needed);
            // The version that runs stays allowed after a restart.
            let from = (!allow && !was_empty).then_some(&needed[..]);
            let saved = if ok {
                since.and_then(|since| trust.follow(&root, &needed[0], from, since))
            } else {
                Ok(())
            };
            (ok, saved)
        });
        cx.spawn(async move |this, cx| {
            let (ok, saved) = check.await;
            this.update(cx, |w, cx| {
                if w.ext.left || w.ext.canvas_stops != stops {
                    return;
                }
                if let Err(e) = saved {
                    w.set_notice(format!("Could not save the answer: {e}"), cx);
                }
                if allow && all.block(id, shown).is_none() {
                    return;
                }
                if !ok {
                    all.wait_for_user(id);
                } else {
                    w.run_canvas(id, cx);
                }
                w.redraw_blocks(cx);
                if allow && ok {
                    w.each_window(cx, |w, _| {
                        if let Some(all) = &w.ext.blocks.canvases {
                            all.reopen(true);
                        }
                    });
                }
            })
            .ok();
        })
        .detach();
    }

    /// Runs the block.
    fn run_canvas(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(all) = self.ext.blocks.canvases.clone() else {
            return;
        };
        if self.ext.waiting_code.is_some() && all.uses_lib(id) {
            let why = "This uses a script of .rnote/lib, so allow this vault's scripts first";
            return all.fail(id, why.into());
        }
        if !all.has_runtime() {
            if let Some(why) = &self.ext.down {
                return all.fail(id, format!("scripts do not run: {why}"));
            }
            let Some(script) = self.ext.script.clone() else {
                // The first state of the scripts asks for each block again.
                self.ext.code_read = false;
                if self.ext.link.is_none() {
                    self.link_scripts(true, cx);
                }
                return;
            };
            let run = self.ext.canvas_stops;
            all.set_runtime(Some(CanvasRuntime { script, run }));
        }
        all.run(id);
    }
}

/// The scripts of a test, which run in its process.
#[cfg(test)]
pub(crate) mod in_process {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use rnote_client::script::Script;
    use rnote_ext::{ExtError, HostFuture, Server, ServerConfig, VaultBackend};
    use tokio::net::UnixStream;
    use tokio::sync::mpsc::UnboundedReceiver;

    use super::*;
    use crate::engine::Watch;
    use crate::vault::EngineHandle;

    #[derive(Default)]
    pub struct TestScripts(HashMap<PathBuf, Program>);

    impl gpui_kit::Global for TestScripts {}

    pub struct Program {
        pub code: CodeTrust,
        pub commands: CommandTrust,
        /// Holds the home folder and what the scripts save.
        pub dir: PathBuf,
        pub network: Option<TrustStore>,
        pub global_dir: Option<PathBuf>,
        /// Why the engine does not start the program.
        pub refused: Arc<Mutex<Option<String>>>,
        server: Arc<Mutex<Option<Server>>>,
    }

    impl Program {
        pub fn crash(&self) {
            self.server.lock().unwrap().take();
        }

        /// A connection of another app.
        pub fn open(&self) -> (Script, UnboundedReceiver<ScriptEvent>) {
            let server = self.server.lock().unwrap();
            let (ours, theirs) = UnixStream::pair().unwrap();
            server.as_ref().unwrap().serve(theirs);
            Script::open(ours)
        }
    }

    struct NoVault;

    impl VaultBackend for NoVault {
        fn read(&self, path: String) -> HostFuture<'_, String> {
            Box::pin(async { Err(ExtError::NotFound(path)) })
        }

        fn write(&self, path: String, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Err(ExtError::NotFound(path)) })
        }

        fn create(&self, path: String, _: String) -> HostFuture<'_, ()> {
            Box::pin(async { Err(ExtError::NotFound(path)) })
        }

        fn list(&self, _: Option<String>) -> HostFuture<'_, Vec<String>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn query(&self, _: Option<Value>) -> HostFuture<'_, Value> {
            Box::pin(async { Ok(json!([])) })
        }
    }

    pub fn program<'a>(root: &Path, cx: &'a mut App) -> &'a mut Program {
        let all = &mut cx.default_global::<TestScripts>().0;
        all.entry(root.into()).or_insert_with(|| {
            let code = CodeTrust::new(None);
            code.allow_always(root).ok();
            Program {
                code,
                commands: CommandTrust::default(),
                dir: crate::test_dir(),
                network: None,
                global_dir: None,
                refused: Arc::default(),
                server: Arc::default(),
            }
        })
    }

    pub fn trust(root: &Path, cx: &mut App) -> Trust {
        let program = program(root, cx);
        let (code, commands) = (program.code.clone(), program.commands.clone());
        (code, commands, program.network.clone())
    }

    /// `None` for a vault with no scripts, so most tests run no program.
    pub fn link(
        root: &Path,
        again: bool,
        cx: &mut App,
    ) -> Option<(Watch, UnboundedReceiver<ScriptFeed>)> {
        if !again
            && (!root.join(".rnote").exists()
                || !rnote_ext::may_have_scripts(root, program(root, cx).global_dir.as_deref()))
        {
            return None;
        }
        let engine = cx.global::<EngineHandle>().0.clone();
        let (code, commands, network) = trust(root, cx);
        let program = program(root, cx);
        let (refused, server) = (program.refused.clone(), program.server.clone());
        let dir = program.dir.clone();
        let (root, global_dir) = (PathBuf::from(root), program.global_dir.clone());
        Some(engine.follow_scripts(move || {
            let config = ServerConfig {
                root: root.clone(),
                global_dir: global_dir.clone(),
                code: code.clone(),
                network: network.clone(),
                commands: commands.clone(),
                home: Some(dir.clone()),
                state_dir: Some(dir.join("state")),
                vault: Arc::new(NoVault),
            };
            let (refused, server) = (refused.clone(), server.clone());
            Box::pin(async move {
                if let Some(why) = refused.lock().unwrap().clone() {
                    return Err(why);
                }
                let mut server = server.lock().unwrap();
                let server = server.get_or_insert_with(|| Server::start(config));
                Ok(UnixStream::pair().map(|(ours, theirs)| {
                    server.serve(theirs);
                    Script::open(ours)
                }))
            })
        }))
    }

    /// Changes what the scripts of the vault may do and starts them again.
    pub fn change(ws: &Entity<Workspace>, f: impl FnOnce(&mut Program), cx: &mut App) {
        ws.update(cx, |w, cx| {
            let root = w.vault_root(cx);
            let program = program(&root, cx);
            f(program);
            program.server = Arc::default();
            w.each_window(cx, |w, cx| {
                let root = w.vault_root(cx);
                (w.ext.code_trust, w.ext.command_trust, w.ext.trust_store) = trust(&root, cx);
                w.unlink_scripts();
                w.link_scripts(true, cx);
            });
        });
    }
}
