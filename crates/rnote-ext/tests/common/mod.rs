use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rnote_ext::{ExtError, ExtHost, HostFuture, HttpRequest, HttpResponse, WorkspaceAction};
use serde_json::{Value, json};

#[derive(Default)]
pub struct MockHost {
    pub http_calls: AtomicUsize,
    pub fail_http_before: usize,
    pub http_body: String,
    pub notices: Mutex<Vec<String>>,
    pub notes: Mutex<BTreeMap<String, String>>,
    pub storage: Mutex<BTreeMap<String, Value>>,
    pub workspace_snapshot: Mutex<Value>,
    pub workspace_actions: Mutex<Vec<WorkspaceAction>>,
}

impl ExtHost for MockHost {
    fn vault_read(&self, path: String) -> HostFuture<'_, String> {
        let res = self
            .notes
            .lock()
            .unwrap()
            .get(&path)
            .cloned()
            .ok_or_else(|| ExtError::NotFound(format!("missing {path}")));
        Box::pin(async move {
            if path.starts_with("slow") {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            res
        })
    }

    fn vault_write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.notes.lock().unwrap().insert(path, text);
        Box::pin(async { Ok(()) })
    }

    fn vault_create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.notes.lock().unwrap().insert(path, text);
        Box::pin(async { Ok(()) })
    }

    fn vault_query(&self, _filter: Option<Value>) -> HostFuture<'_, Value> {
        let list: Vec<Value> = self
            .notes
            .lock()
            .unwrap()
            .keys()
            .map(|p| json!({ "path": p }))
            .collect();
        Box::pin(async move { Ok(Value::Array(list)) })
    }

    fn vault_list(&self, _folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        let list = self.notes.lock().unwrap().keys().cloned().collect();
        Box::pin(async move { Ok(list) })
    }

    fn editor_open(&self, _window: u64, _path: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn editor_insert(&self, _window: u64, _text: String) -> HostFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn editor_active_note(&self, _window: u64) -> HostFuture<'_, Option<String>> {
        Box::pin(async { Ok(Some("notes/index.md".into())) })
    }

    fn http_request(&self, _req: HttpRequest) -> HostFuture<'_, HttpResponse> {
        let n = self.http_calls.fetch_add(1, Ordering::SeqCst);
        let fail_before = self.fail_http_before;
        let body = self.http_body.clone();
        Box::pin(async move {
            if n < fail_before {
                return Err(ExtError::Host(format!("transient failure #{n}")));
            }
            Ok(HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body,
            })
        })
    }

    fn ui_notice(&self, _window: u64, message: String) -> HostFuture<'_, ()> {
        self.notices.lock().unwrap().push(message);
        Box::pin(async { Ok(()) })
    }

    fn storage_get(&self, _mixed: bool, key: String) -> HostFuture<'_, Option<Value>> {
        let v = self.storage.lock().unwrap().get(&key).cloned();
        Box::pin(async move { Ok(v) })
    }

    fn storage_set(&self, _mixed: bool, key: String, value: Value) -> HostFuture<'_, ()> {
        Box::pin(async move {
            if key.starts_with("state:slow") {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            self.storage.lock().unwrap().insert(key, value);
            Ok(())
        })
    }

    fn storage_delete(&self, _mixed: bool, key: String) -> HostFuture<'_, ()> {
        self.storage.lock().unwrap().remove(&key);
        Box::pin(async { Ok(()) })
    }

    fn workspace_state(&self, _window: u64) -> HostFuture<'_, Value> {
        let state = self.workspace_snapshot.lock().unwrap().clone();
        Box::pin(async move { Ok(state) })
    }

    fn workspace_dispatch(&self, _window: u64, action: WorkspaceAction) -> HostFuture<'_, ()> {
        self.workspace_actions.lock().unwrap().push(action);
        Box::pin(async { Ok(()) })
    }
}
