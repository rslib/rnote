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
    #[serde(default)]
    pub lossy: bool,
}

/// The reply of a delete: the id of its change record.
#[derive(Debug, Clone, Deserialize)]
pub struct Deleted {
    pub record: i64,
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

impl Engine {
    pub fn new() -> std::io::Result<Engine> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        Ok(Engine {
            rt,
            client: Arc::new(Mutex::new(None)),
        })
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
    /// stream, the first one included, it sends `Event::Lagged` before any record, so
    /// the receiver reads what came before the stream.
    pub fn subscribe(&self, vault: &str) -> (Watch, mpsc::UnboundedReceiver<Event>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let vault = vault.to_string();
        let task = self.rt.spawn(async move {
            while !tx.is_closed() {
                if let Ok(c) = Client::connect_or_spawn().await
                    && let Ok(mut sub) = c.subscribe(&vault, None).await
                {
                    if tx.send(Event::Lagged).is_err() {
                        return;
                    }
                    while let Ok(Some(ev)) = sub.next().await {
                        if tx.send(ev).is_err() {
                            return;
                        }
                    }
                }
                tokio::time::sleep(RESUBSCRIBE_AFTER).await;
            }
        });
        (Watch { task }, rx)
    }
}
