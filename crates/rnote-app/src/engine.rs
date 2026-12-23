//! The bridge to the engine: a small tokio runtime that owns the socket, so the
//! UI thread never waits on it. Calls and event streams hand results back
//! through futures and channels that the UI executor awaits.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rnote_client::proto::{ErrorKind, Event, Op};
use rnote_client::{CallError, Client};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::runtime::Runtime;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

/// How long a dropped event stream waits before it connects again.
const RESUBSCRIBE_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct EngineError {
    /// Set when the engine answered with an error; none when it did not answer.
    pub kind: Option<ErrorKind>,
    pub message: String,
}

impl From<CallError> for EngineError {
    fn from(e: CallError) -> Self {
        let kind = match &e {
            CallError::Engine(b) => Some(b.kind),
            _ => None,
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
}

#[derive(Debug, Clone, Deserialize)]
pub struct Renamed {
    pub group: i64,
    pub updated: Vec<String>,
}

/// A change record in `history`; the app looks for the one of a rename group.
#[derive(Debug, Clone, Deserialize)]
pub struct HistoryRow {
    pub id: i64,
    pub group: Option<i64>,
}

/// The engine connection and its runtime.
pub struct Engine {
    rt: Runtime,
    client: Arc<Mutex<Option<Client>>>,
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
        })
    }

    /// An engine on the socket `sock`, which a test answers.
    #[cfg(test)]
    pub fn connected_to(sock: &std::path::Path) -> Engine {
        let engine = Engine::new().unwrap();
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
        let client = self.client.clone();
        let vault = vault.map(str::to_string);
        let task = self.rt.spawn(async move {
            let mut slot = client.lock().await;
            for attempt in 0..2 {
                if slot.is_none() {
                    *slot = Some(Client::connect_or_spawn().await.map_err(CallError::Io)?);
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
            Err(CallError::Io(std::io::Error::other("no engine connection")))
        });
        async move {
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
