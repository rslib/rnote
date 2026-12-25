//! The `Vault` service: the notes, through the engine.

use rnote_client::proto::{ErrorKind, Op};
use rnote_client::script::{ExtError, validate_vault_path};
use rnote_client::{CallError, Client};
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::host::HostFuture;

const MAX_QUERY_LIMIT: usize = 200;
const DEFAULT_QUERY_LIMIT: usize = 50;

pub trait VaultBackend: Send + Sync {
    fn read(&self, path: String) -> HostFuture<'_, String>;
    fn write(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn create(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>>;
    fn query(&self, filter: Option<Value>) -> HostFuture<'_, Value>;
}

/// The vault `name` of the engine, on a connection that opens with the first call.
pub struct EngineVault {
    name: String,
    client: Mutex<Option<Client>>,
}

#[derive(Deserialize)]
struct Note {
    text: String,
    hash: String,
}

#[derive(Deserialize)]
struct Row {
    path: String,
}

impl EngineVault {
    pub fn new(name: String) -> Self {
        Self {
            name,
            client: Mutex::new(None),
        }
    }

    /// Sends `op`. One that never left is sent again on a new connection, so an engine that
    /// restarted does not fail the call.
    async fn call<T: DeserializeOwned>(&self, op: Op) -> Result<T, ExtError> {
        let mut slot = self.client.lock().await;
        for attempt in 0..2 {
            // Taken out, so a call that is dropped halfway leaves no answer for the next one.
            let mut client = match slot.take() {
                Some(client) => client,
                None => Client::connect().await.map_err(io_err)?,
            };
            match client.call_as::<T>(Some(&self.name), None, &op).await {
                Err(CallError::Unsent(_)) if attempt == 0 => {}
                Err(CallError::Engine(e)) => {
                    *slot = Some(client);
                    return Err(match e.kind {
                        ErrorKind::NotFound => ExtError::NotFound(e.message),
                        _ => ExtError::Host(e.message),
                    });
                }
                Err(e) => return Err(io_err(e)),
                Ok(value) => {
                    *slot = Some(client);
                    return Ok(value);
                }
            }
        }
        Err(ExtError::Host("no engine connection".into()))
    }

    async fn paths(&self, folder: String) -> Result<Vec<String>, ExtError> {
        if !folder.is_empty() {
            validate_vault_path(&folder)?;
        }
        let rows: Vec<Row> = self.call(Op::List { folder }).await?;
        let mut paths: Vec<String> = rows.into_iter().map(|row| row.path).collect();
        let hidden = |path: &String| path.is_empty() || path.split('/').any(|s| s.starts_with('.'));
        paths.retain(|path| !hidden(path));
        Ok(paths)
    }
}

fn io_err(e: impl std::fmt::Display) -> ExtError {
    ExtError::Host(e.to_string())
}

fn validate_file(path: &str) -> Result<(), ExtError> {
    validate_vault_path(path)?;
    if path.eq_ignore_ascii_case(".rnote/secret-hints.json") || rnote_core::is_sealed_path(path) {
        return Err(ExtError::Security(
            rnote_client::proto::SEALED_DENIAL.into(),
        ));
    }
    Ok(())
}

impl VaultBackend for EngineVault {
    fn read(&self, path: String) -> HostFuture<'_, String> {
        Box::pin(async move {
            validate_file(&path)?;
            let note: Note = self.call(Op::Read { path }).await?;
            Ok(note.text)
        })
    }

    fn write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_file(&path)?;
            let note: Note = self.call(Op::Read { path: path.clone() }).await?;
            let op = Op::Write {
                path,
                base: note.hash,
                text,
                reason: Some("extension".into()),
                lossy: false,
            };
            let _: IgnoredAny = self.call(op).await?;
            Ok(())
        })
    }

    fn create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_file(&path)?;
            let op = Op::Create {
                path,
                text,
                reason: Some("extension".into()),
            };
            let _: IgnoredAny = self.call(op).await?;
            Ok(())
        })
    }

    fn list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        Box::pin(async move { self.paths(folder.unwrap_or_default()).await })
    }

    fn query(&self, filter: Option<Value>) -> HostFuture<'_, Value> {
        Box::pin(async move {
            if let Some(obj) = filter.as_ref().and_then(Value::as_object)
                && let Some(query) = obj.get("query").and_then(Value::as_str)
            {
                let limit = obj
                    .get("limit")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(DEFAULT_QUERY_LIMIT)
                    .min(MAX_QUERY_LIMIT);
                let query = query.to_string();
                return self.call::<Value>(Op::Search { query, limit }).await;
            }
            let folder = filter
                .as_ref()
                .and_then(Value::as_object)
                .and_then(|obj| obj.get("folder"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let paths = self.paths(folder).await?;
            Ok(paths.iter().map(|p| json!({ "path": p })).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sealed_paths_are_refused_before_connecting() {
        let vault = EngineVault::new("test".into());
        let path = "Diary.md.sync-conflict-2.EnC";
        for error in [
            vault.read(path.into()).await.unwrap_err(),
            vault.write(path.into(), "edit".into()).await.unwrap_err(),
            vault.create(path.into(), "new".into()).await.unwrap_err(),
        ] {
            assert!(
                matches!(error, ExtError::Security(ref msg) if msg.contains("encrypted")),
                "{error}"
            );
        }
    }
}

#[test]
fn hints_are_refused_before_connecting() {
    assert!(matches!(
        validate_file(".rnote/secret-hints.json"),
        Err(ExtError::Security(_))
    ));
}
