//! A script program with its windows, for the tests.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rnote_client::trust::{CodeTrust, CommandTrust, TrustStore};
use rnote_ext::{
    ExtError, HostFuture, Script, ScriptEvent, ScriptState, Server, ServerConfig, VaultBackend,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::UnixStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

pub const WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Notes(Mutex<BTreeMap<String, String>>);

impl VaultBackend for Notes {
    fn read(&self, path: String) -> HostFuture<'_, String> {
        let text = self.0.lock().unwrap().get(&path).cloned();
        Box::pin(async move { text.ok_or(ExtError::NotFound(path)) })
    }

    fn write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.0.lock().unwrap().insert(path, text);
        Box::pin(async { Ok(()) })
    }

    fn create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.write(path, text)
    }

    fn list(&self, _folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        let paths = self.0.lock().unwrap().keys().cloned().collect();
        Box::pin(async { Ok(paths) })
    }

    fn query(&self, _filter: Option<Value>) -> HostFuture<'_, Value> {
        Box::pin(async { Ok(json!([])) })
    }
}

pub struct Program {
    pub vault: TempDir,
    /// Holds the home folder, the user's own scripts and what the scripts save.
    pub dir: TempDir,
    pub trust: CodeTrust,
    pub commands: CommandTrust,
    pub server: Server,
}

/// One window: its connection and what it was told.
pub struct Window {
    pub script: Script,
    pub events: UnboundedReceiver<ScriptEvent>,
    pub last: Option<ScriptState>,
}

/// Writes a file of the vault's scripts.
pub fn write(vault: &Path, name: &str, text: &str) {
    put(&vault.join(".rnote").join(name), text);
}

pub fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl Program {
    /// A vault with `config.ts`, which the user allowed or not.
    pub fn new(config: &str, allowed: bool) -> Self {
        Self::with(&[(".rnote/config.ts", config)], &[], allowed)
    }

    /// The files of the vault, and those next to the user's own `config.ts`.
    pub fn with(files: &[(&str, &str)], own: &[(&str, &str)], allowed: bool) -> Self {
        let (vault, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for (name, text) in files {
            put(&vault.path().join(name), text);
        }
        std::fs::create_dir(dir.path().join("home")).unwrap();
        for (name, text) in own {
            put(&dir.path().join("own").join(name), text);
        }
        let (trust, commands) = (CodeTrust::new(None), CommandTrust::new(None));
        if allowed {
            trust.allow_always(vault.path()).unwrap();
        }
        let server = Self::start(&vault, &dir, &trust, &commands);
        Self {
            vault,
            dir,
            trust,
            commands,
            server,
        }
    }

    fn start(vault: &TempDir, dir: &TempDir, code: &CodeTrust, commands: &CommandTrust) -> Server {
        Server::start(ServerConfig {
            root: vault.path().canonicalize().unwrap(),
            global_dir: Some(dir.path().join("own")),
            code: code.clone(),
            network: Some(TrustStore::new(dir.path().join("net.json"))),
            commands: commands.clone(),
            home: Some(dir.path().join("home")),
            state_dir: Some(dir.path().join("state")),
            vault: Arc::new(Notes::default()),
        })
    }

    pub fn restart(&mut self) {
        self.server = Self::start(&self.vault, &self.dir, &self.trust, &self.commands);
    }

    /// A path next to the user's own `config.ts`.
    pub fn own(&self, name: &str) -> PathBuf {
        self.dir.path().join("own").join(name)
    }

    pub fn open(&self) -> Window {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.server.serve(theirs);
        let (script, events) = Script::open(ours);
        Window {
            script,
            events,
            last: None,
        }
    }
}

impl Window {
    pub async fn next(&mut self) -> ScriptEvent {
        let event = timeout(WAIT, self.events.recv()).await;
        let Ok(event) = event else {
            panic!("no event in time after {:?}", self.last);
        };
        let event = event.expect("a connection");
        if let ScriptEvent::State(state) = &event {
            self.last = Some((**state).clone());
        }
        event
    }

    pub async fn state(&mut self, want: impl Fn(&ScriptState) -> bool) -> ScriptState {
        loop {
            if let ScriptEvent::State(state) = self.next().await
                && want(&state)
            {
                return *state;
            }
        }
    }

    pub async fn loaded(&mut self) -> ScriptState {
        self.state(|s| s.load > 0).await
    }
}
