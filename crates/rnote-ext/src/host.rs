use std::future::Future;
use std::pin::Pin;

use rnote_client::script::{ExtError, HttpRequest, HttpResponse, WorkspaceAction};
use serde_json::Value;

pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ExtError>> + Send + 'a>>;

/// What the services of a script do. `window` is the window whose call runs, and 0 while a
/// config loads.
pub trait ExtHost: Send + Sync {
    fn vault_read(&self, path: String) -> HostFuture<'_, String>;
    fn vault_write(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn vault_create(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn vault_query(&self, filter: Option<Value>) -> HostFuture<'_, Value>;
    fn vault_list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>>;
    fn editor_open(&self, window: u64, path: String) -> HostFuture<'_, ()>;
    fn editor_insert(&self, window: u64, text: String) -> HostFuture<'_, ()>;
    fn editor_active_note(&self, window: u64) -> HostFuture<'_, Option<String>>;
    fn http_request(&self, req: HttpRequest) -> HostFuture<'_, HttpResponse>;
    fn ui_notice(&self, window: u64, message: String) -> HostFuture<'_, ()>;
    /// `mixed` is true for a canvas block and for a load with scripts of the vault. They have
    /// values of their own, because a value can steer a command that runs with no question.
    fn storage_get(&self, mixed: bool, key: String) -> HostFuture<'_, Option<Value>>;
    fn storage_set(&self, mixed: bool, key: String, value: Value) -> HostFuture<'_, ()>;
    fn storage_delete(&self, mixed: bool, key: String) -> HostFuture<'_, ()>;
    /// The state of the scripts changed, so what shows it is old.
    fn refresh(&self) {}
    fn workspace_state(&self, _window: u64) -> HostFuture<'_, Value> {
        Box::pin(async {
            Ok(serde_json::json!({
                "panes": [],
                "sidebarOpen": false,
                "rightPanelOpen": false,
            }))
        })
    }
    fn workspace_dispatch(&self, _window: u64, _action: WorkspaceAction) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Safe default host that denies network and write operations.
#[derive(Debug, Default)]
pub struct NoopHost;

impl ExtHost for NoopHost {
    fn vault_read(&self, path: String) -> HostFuture<'_, String> {
        Box::pin(async move { Err(ExtError::NotFound(format!("note not found: {path}"))) })
    }

    fn vault_write(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Err(ExtError::Host("denied: vault write disabled".into())) })
    }

    fn vault_create(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Err(ExtError::Host("denied: vault write disabled".into())) })
    }

    fn vault_query(&self, _filter: Option<Value>) -> HostFuture<'_, Value> {
        Box::pin(async { Ok(Value::Array(Vec::new())) })
    }

    fn vault_list(&self, _folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn editor_open(&self, _window: u64, _path: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn editor_insert(&self, _window: u64, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn editor_active_note(&self, _window: u64) -> HostFuture<'_, Option<String>> {
        Box::pin(async { Ok(None) })
    }

    fn http_request(&self, _req: HttpRequest) -> HostFuture<'_, HttpResponse> {
        Box::pin(async {
            Err(ExtError::Host(
                "denied: network access disabled for this vault".into(),
            ))
        })
    }

    fn ui_notice(&self, _window: u64, _message: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn storage_get(&self, _mixed: bool, _key: String) -> HostFuture<'_, Option<Value>> {
        Box::pin(async { Ok(None) })
    }

    fn storage_set(&self, _mixed: bool, _key: String, _value: Value) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn storage_delete(&self, _mixed: bool, _key: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn workspace_state(&self, _window: u64) -> HostFuture<'_, Value> {
        Box::pin(async {
            Ok(serde_json::json!({
                "panes": [],
                "sidebarOpen": false,
                "rightPanelOpen": false,
            }))
        })
    }

    fn workspace_dispatch(&self, _window: u64, _action: WorkspaceAction) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}
