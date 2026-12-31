//! The bridge to the engine: a small tokio runtime that owns the socket, so the
//! UI thread never waits on it. Calls and event streams hand results back
//! through futures and channels that the UI executor awaits.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use rnote_client::proto::{ErrorKind, Event, Op, ScriptReply};
use rnote_client::script::{Script, ScriptEvent};
use rnote_client::{CallError, Client};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::runtime::Runtime;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

/// How long a dropped event stream waits before it connects again.
const RESUBSCRIBE_AFTER: Duration = Duration::from_secs(1);
/// How long a window waits before it connects to the scripts again, and how often.
const RESCRIPT_AFTER: Duration = Duration::from_millis(200);
const RESCRIPT_TRIES: usize = 10;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{}", self.shown())]
pub struct EngineError {
    /// None when the connection failed after the request went out.
    pub kind: Option<ErrorKind>,
    pub message: String,
}

impl EngineError {
    /// The message with no name of its kind in front, for a line that says what failed.
    fn shown(&self) -> &str {
        let kinds = [
            "conflict: ",
            "io: ",
            "sqlite: ",
            "bad request: ",
            "denied: ",
            "needs approval: ",
        ];
        let kind = kinds.iter().find_map(|k| self.message.strip_prefix(k));
        kind.unwrap_or(&self.message)
    }
}

impl From<CallError> for EngineError {
    fn from(e: CallError) -> Self {
        let kind = match &e {
            CallError::Engine(b) => Some(b.kind),
            CallError::Unsent(e) => {
                return EngineError {
                    kind: Some(ErrorKind::Io),
                    message: format!("The request was not sent. {e}"),
                };
            }
            CallError::Io(_) => None,
        };
        EngineError {
            kind,
            message: e.to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Opened {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NoteText {
    pub text: String,
    /// The hash of the text on disk, as hex: the base of the next write.
    pub hash: String,
    /// Bytes that are not valid UTF-8 became U+FFFD, so `text` does not hash to `hash`.
    /// An older engine sends no such field.
    #[serde(default)]
    pub lossy: Option<bool>,
}

/// The reply of a write: the hash of the new text.
#[derive(Debug, Clone, Deserialize)]
pub struct Written {
    pub hash: Option<String>,
    /// The change record, for a rollback of this very write.
    pub record: Option<i64>,
    #[serde(default)]
    pub purge_pending: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Renamed {
    pub record: i64,
    pub updated: Vec<String>,
    /// The old and new paths of the files in the folder of the note.
    #[serde(default)]
    pub moved: Vec<(String, String)>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Trashed {
    #[serde(default)]
    pub record: Option<i64>,
    /// The files that are in Trash now.
    #[serde(default)]
    pub files: Vec<String>,
}

/// The engine connection and its runtime.
pub struct Engine {
    rt: Runtime,
    client: Arc<Mutex<Option<Client>>>,
    /// Each move holds a clone until its reply arrives.
    moves: Arc<()>,
    #[cfg(test)]
    socket: Option<std::path::PathBuf>,
}

/// An event stream of one vault; dropping it stops the stream.
pub struct Watch {
    task: JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What a change stream from `Engine::subscribe` delivers.
#[derive(Debug)]
pub enum Feed {
    /// The engine registered the stream.
    Connected,
    Event(Event),
    /// The stream ended; no record comes until the next `Connected`.
    Dropped,
}

/// What the connection to the scripts of a vault delivers.
#[derive(Debug)]
pub enum ScriptFeed {
    Connected(Script),
    Event(Box<ScriptEvent>),
    /// The program stopped. A new `Connected` or `Failed` follows.
    Dropped,
    /// Why the scripts do not run. The feed ends.
    Failed(String),
}

type ScriptLine = (Script, mpsc::UnboundedReceiver<ScriptEvent>);
/// An `Ok(Err(_))` is worth another try, such as when the program ended between the answer of
/// the engine and the connection.
type Opening = Result<std::io::Result<ScriptLine>, String>;
pub type OpenScripts = Pin<Box<dyn Future<Output = Opening> + Send>>;

/// Asks the engine for the scripts of `vault` and connects to them.
async fn open_scripts(vault: &str, again: bool) -> Opening {
    let mut engine = match Client::connect_or_spawn().await {
        Ok(engine) => engine,
        Err(e) => return Ok(Err(e)),
    };
    let op = Op::Script { again };
    match engine.call_as::<ScriptReply>(Some(vault), None, &op).await {
        Ok(reply) => Ok(Script::connect(&reply.socket).await),
        Err(e @ CallError::Engine(_)) => Err(EngineError::from(e).to_string()),
        Err(CallError::Unsent(e) | CallError::Io(e)) => Ok(Err(e)),
    }
}

impl Engine {
    pub fn new() -> std::io::Result<Engine> {
        // One async worker handles all socket I/O; tasks here must not block.
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        Ok(Engine {
            rt,
            client: Arc::new(Mutex::new(None)),
            moves: Arc::new(()),
            #[cfg(test)]
            socket: None,
        })
    }

    /// An engine on the socket `sock`, which a test answers.
    #[cfg(test)]
    pub fn connected_to(sock: &std::path::Path) -> Engine {
        let mut engine = Engine::new().unwrap();
        engine.socket = Some(sock.to_owned());
        let client = engine.rt.block_on(Client::connect_to(sock)).unwrap();
        *engine.client.blocking_lock() = Some(client);
        engine
    }

    /// Sends `op` and parses its result. The request starts at once; the future
    /// can be awaited on any executor. A request that never left is sent again
    /// on a new connection, so an engine that restarted does not fail the call.
    pub fn call<T>(
        &self,
        vault: Option<&str>,
        op: Op,
    ) -> impl Future<Output = Result<T, EngineError>> + use<T>
    where
        T: DeserializeOwned + Send + 'static,
    {
        // Writes can wait on the same vault lock as a slow move.
        let moving = matches!(
            op,
            Op::Delete { .. } | Op::Rollback { .. } | Op::AcceptSuggestion { .. }
        )
        .then(|| self.moves.clone());
        let waits = matches!(
            op,
            Op::Write { .. }
                | Op::Create { .. }
                | Op::Rename { .. }
                | Op::RejectSuggestion { .. }
                | Op::SealNote { .. }
                | Op::SealPart { .. }
                | Op::PurgeVersions { .. }
        );
        let client = if moving.is_some() || (waits && Arc::strong_count(&self.moves) > 1) {
            Arc::new(Mutex::new(None))
        } else {
            self.client.clone()
        };
        #[cfg(test)]
        let socket = self.socket.clone();
        let vault = vault.map(str::to_string);
        let task = self.rt.spawn(async move {
            let _moving = moving;
            let mut slot = client.lock().await;
            for attempt in 0..2 {
                if slot.is_none() {
                    #[cfg(test)]
                    let connected = match &socket {
                        Some(path) => Client::connect_to(path).await,
                        None => Err(std::io::Error::other("missing test engine")),
                    };
                    #[cfg(not(test))]
                    let connected = Client::connect_or_spawn().await;
                    *slot = Some(connected.map_err(CallError::Unsent)?);
                }
                let Some(c) = slot.as_mut() else { break };
                match c.call_as::<T>(vault.as_deref(), None, &op).await {
                    Err(CallError::Unsent(_)) if attempt == 0 => *slot = None,
                    Err(e @ (CallError::Unsent(_) | CallError::Io(_))) => {
                        *slot = None;
                        return Err(e);
                    }
                    other => return other,
                }
            }
            Err(CallError::Unsent(std::io::Error::other(
                "no engine connection",
            )))
        });
        #[cfg(test)]
        let is_missing = self.socket.is_none();
        async move {
            // An answer from the thread of the runtime can come after the test looked for it.
            #[cfg(test)]
            if is_missing {
                let missing = std::io::Error::other("missing test engine");
                return Err(CallError::Unsent(missing).into());
            }
            task.await
                .map_err(|e| EngineError {
                    kind: None,
                    message: e.to_string(),
                })?
                .map_err(EngineError::from)
        }
    }

    /// Streams the change events of `vault`. Each time the engine has registered the
    /// stream, the first one included, it sends `Feed::Connected` and then
    /// `Event::Lagged` before any record, so the receiver reads what came before the
    /// stream. `Feed::Dropped` follows when the stream ends; it then subscribes again.
    pub fn subscribe(&self, vault: &str) -> (Watch, mpsc::UnboundedReceiver<Feed>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let vault = vault.to_string();
        let task = self.rt.spawn(async move {
            while !tx.is_closed() {
                if let Ok(c) = Client::connect_or_spawn().await
                    && let Ok(mut sub) = c.subscribe(&vault, None).await
                {
                    if tx.send(Feed::Connected).is_err()
                        || tx.send(Feed::Event(Event::Lagged)).is_err()
                    {
                        return;
                    }
                    while let Ok(Some(ev)) = sub.next().await {
                        if tx.send(Feed::Event(ev)).is_err() {
                            return;
                        }
                    }
                    if tx.send(Feed::Dropped).is_err() {
                        return;
                    }
                }
                tokio::time::sleep(RESUBSCRIBE_AFTER).await;
            }
        });
        (Watch { task }, rx)
    }

    /// Connects a window to the scripts of `vault`, and again each time their program stops.
    /// `again` starts a program that crashed too often.
    #[cfg_attr(test, allow(dead_code))]
    pub fn scripts(
        &self,
        vault: &str,
        again: bool,
    ) -> (Watch, mpsc::UnboundedReceiver<ScriptFeed>) {
        let vault = vault.to_string();
        let mut again = again;
        self.follow_scripts(move || {
            let (vault, again) = (vault.clone(), std::mem::take(&mut again));
            Box::pin(async move { open_scripts(&vault, again).await })
        })
    }

    pub fn follow_scripts(
        &self,
        mut open: impl FnMut() -> OpenScripts + Send + 'static,
    ) -> (Watch, mpsc::UnboundedReceiver<ScriptFeed>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = self.rt.spawn(async move {
            let mut tries = 0;
            loop {
                match open().await {
                    Err(why) => {
                        let _ = tx.send(ScriptFeed::Failed(why));
                        return;
                    }
                    Ok(Err(e)) => {
                        tries += 1;
                        if tries == RESCRIPT_TRIES {
                            let _ = tx.send(ScriptFeed::Failed(e.to_string()));
                            return;
                        }
                    }
                    Ok(Ok((script, mut events))) => {
                        tries = 0;
                        if tx.send(ScriptFeed::Connected(script)).is_err() {
                            return;
                        }
                        while let Some(event) = events.recv().await {
                            if tx.send(ScriptFeed::Event(Box::new(event))).is_err() {
                                return;
                            }
                        }
                        if tx.send(ScriptFeed::Dropped).is_err() {
                            return;
                        }
                    }
                }
                tokio::time::sleep(RESCRIPT_AFTER).await;
            }
        });
        (Watch { task }, rx)
    }
}

/// Stops `engine`, then exits the app with `code`. A scripted run (`--smoke`, `--shot`)
/// owns a private engine, so it must not leave it running; an engine that does not
/// answer in 2 s does not keep the app alive.
pub fn stop_and_exit(engine: &Engine, code: i32, cx: &mut gpui_kit::App) {
    let stop = engine.call::<serde_json::Value>(None, Op::Shutdown);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        std::process::exit(code);
    });
    cx.spawn(async move |_| {
        let _ = stop.await;
        std::process::exit(code);
    })
    .detach();
}

#[cfg(test)]
#[test]
fn a_pending_trash_or_rollback_does_not_block_reads_on_the_main_connection() {
    use std::io::{BufRead, Write};
    use std::os::unix::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    let engine = Engine::connected_to(&path);
    let (mut primary, _) = listener.accept().unwrap();
    primary
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    listener.set_nonblocking(true).unwrap();
    engine.rt.block_on(async {
        let listener = tokio::net::UnixListener::from_std(listener).unwrap();
        for op in [
            Op::Delete {
                path: "a.md".into(),
                base: None,
                with: vec![],
                reason: None,
            },
            Op::Rollback { change: 1 },
            Op::AcceptSuggestion { id: 2 },
        ] {
            let slow = engine.call::<serde_json::Value>(Some("first"), op);
            let (_busy, _) = tokio::time::timeout(Duration::from_secs(1), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut waiting = Vec::new();
            for op in [
                Op::Write {
                    path: "draft.md".into(),
                    text: "typing".into(),
                    base: "h0".into(),
                    reason: None,
                    lossy: false,
                },
                Op::Create {
                    path: "new.md".into(),
                    text: String::new(),
                    reason: None,
                },
                Op::Rename {
                    from: "c.md".into(),
                    to: "d.md".into(),
                    folder: None,
                    reason: None,
                },
                Op::RejectSuggestion { id: 3 },
                Op::SealNote {
                    path: "e.md".into(),
                    base: "h0".into(),
                    armor: String::new().into(),
                },
                Op::SealPart {
                    path: "f.md".into(),
                    base: "h0".into(),
                    text: String::new().into(),
                },
                Op::PurgeVersions { notes: vec![] },
            ] {
                let call = engine.call::<serde_json::Value>(Some("first"), op);
                let (socket, _) = tokio::time::timeout(Duration::from_secs(1), listener.accept())
                    .await
                    .expect("a change must leave the shared connection free")
                    .unwrap();
                waiting.push((call, socket));
            }
            let read = engine.call::<String>(
                Some("second"),
                Op::Read {
                    path: "b.md".into(),
                },
            );
            let mut line = String::new();
            std::io::BufReader::new(&primary)
                .read_line(&mut line)
                .unwrap();
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["op"], "read");
            assert_eq!(req["vault"], "second");
            writeln!(
                primary,
                "{}",
                serde_json::json!({"id": req["id"], "ok": "ready"})
            )
            .unwrap();
            assert_eq!(read.await.unwrap(), "ready");
            drop(waiting);
            drop(slow);
        }
    });
}

#[test]
fn an_engine_error_shows_no_name_of_its_kind() {
    let shown = |message: &str| {
        let message = message.into();
        EngineError {
            kind: None,
            message,
        }
        .to_string()
    };
    assert_eq!(shown("conflict: the note changed"), "the note changed");
    assert_eq!(shown("io: disk full"), "disk full");
    assert_eq!(shown("not found: A.md"), "not found: A.md");
    assert_eq!(shown("a io: b"), "a io: b");
}
