//! The `Storage` service: a small JSON file for each vault, outside the vault.

use std::path::Path;
use std::sync::Arc;

use rnote_client::script::ExtError;
use rnote_client::trust::JsonStore;
use serde_json::{Map, Value};
use tokio::sync::Mutex;

const MAX_STORAGE_KEY_BYTES: usize = 256;
const MAX_STORAGE_KEYS: usize = 1000;
const MAX_STORAGE_JSON_DEPTH: usize = 32;

fn validate_storage_key(key: &str) -> Result<(), ExtError> {
    if key.is_empty() || key.len() > MAX_STORAGE_KEY_BYTES || key.contains('\0') {
        return Err(ExtError::Host(format!(
            "storage key must be 1..={MAX_STORAGE_KEY_BYTES} bytes without NUL"
        )));
    }
    Ok(())
}

fn json_depth_exceeds(value: &Value, max_depth: usize) -> bool {
    let mut stack = vec![(value, 0usize)];
    while let Some((node, depth)) = stack.pop() {
        match node {
            Value::Array(items) => {
                let next = depth + 1;
                if next > max_depth {
                    return true;
                }
                for item in items {
                    stack.push((item, next));
                }
            }
            Value::Object(map) => {
                let next = depth + 1;
                if next > max_depth {
                    return true;
                }
                for v in map.values() {
                    stack.push((v, next));
                }
            }
            _ => {}
        }
    }
    false
}

/// The values of the scripts in one vault, in a JSON file of the config folder. A vault from
/// someone else cannot bring values this way.
pub struct ExtStorage {
    /// `None` when there is no config folder.
    file: Option<JsonStore>,
    lock: Arc<Mutex<()>>,
}

impl ExtStorage {
    /// `dir` has a file for each vault, and one more for what the vault can change.
    pub fn new(dir: Option<&Path>, vault_root: &Path, mixed: bool) -> Self {
        let root = vault_root.canonicalize().ok();
        let file = dir.zip(root).map(|(dir, root)| {
            let name = rnote_core::hash(root.as_os_str().as_encoded_bytes());
            let end = if mixed { "-vault" } else { "" };
            JsonStore {
                path: dir.join(format!("{name}{end}.json")),
            }
        });
        Self {
            file,
            lock: Arc::default(),
        }
    }

    /// Runs `work` on the file, one after the other.
    async fn with_file<T: Send + 'static>(
        &self,
        work: impl FnOnce(&JsonStore) -> Result<T, ExtError> + Send + 'static,
    ) -> Result<T, ExtError> {
        let guard = self.lock.clone().lock_owned().await;
        let no_dir = || ExtError::Io("there is no config folder for the values of scripts".into());
        let file = self.file.clone().ok_or_else(no_dir)?;
        let done = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            work(&file)
        });
        done.await.map_err(|e| ExtError::Io(e.to_string()))?
    }

    pub async fn get(&self, key: String) -> Result<Option<Value>, ExtError> {
        validate_storage_key(&key)?;
        self.with_file(move |file| Ok(file.load::<Map<String, Value>>()?.remove(&key)))
            .await
    }

    pub async fn set(&self, key: String, value: Value) -> Result<(), ExtError> {
        validate_storage_key(&key)?;
        if json_depth_exceeds(&value, MAX_STORAGE_JSON_DEPTH) {
            return Err(ExtError::Host(format!(
                "storage value exceeds max nesting depth of {MAX_STORAGE_JSON_DEPTH}"
            )));
        }
        self.with_file(move |file| {
            let mut fits = true;
            file.update(|all: &mut Map<String, Value>| {
                fits = all.contains_key(&key) || all.len() < MAX_STORAGE_KEYS;
                if fits {
                    all.insert(key, value);
                }
                fits
            })?;
            if !fits {
                return Err(ExtError::Host(format!(
                    "storage exceeds {MAX_STORAGE_KEYS} keys"
                )));
            }
            Ok(())
        })
        .await
    }

    pub async fn delete(&self, key: String) -> Result<(), ExtError> {
        validate_storage_key(&key)?;
        self.with_file(move |file| {
            file.update(|all: &mut Map<String, Value>| all.remove(&key).is_some())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn storage_rejects_deep_nesting_and_preserves_concurrent_writes() {
        let (dir, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let storage = Arc::new(ExtStorage::new(Some(dir.path()), vault.path(), false));

        let mut deep = json!(0);
        for _ in 0..33 {
            deep = json!([deep]);
        }
        assert!(
            storage.set("deep".into(), deep).await.is_err(),
            "expected nesting > 32 to be rejected"
        );

        let mut tasks = Vec::new();
        for i in 0..16 {
            let s = storage.clone();
            tasks.push(tokio::spawn(async move {
                s.set(format!("k{i}"), json!(i)).await.unwrap();
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        for i in 0..16 {
            assert_eq!(storage.get(format!("k{i}")).await.unwrap(), Some(json!(i)));
        }

        let mut cross = Vec::new();
        for i in 0..8 {
            let s = ExtStorage::new(Some(dir.path()), vault.path(), false);
            cross.push(tokio::spawn(async move {
                s.set(format!("c{i}"), json!(i)).await.unwrap();
            }));
        }
        for t in cross {
            t.await.unwrap();
        }
        for i in 0..8 {
            assert_eq!(storage.get(format!("c{i}")).await.unwrap(), Some(json!(i)));
        }
    }

    #[tokio::test]
    async fn storage_persists_round_trip_rejects_oversized_and_refuses_symlink() {
        let (dir, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let storage = ExtStorage::new(Some(dir.path()), vault.path(), false);

        assert_eq!(storage.get("k".into()).await.unwrap(), None);
        storage
            .set("k".into(), json!({ "n": 7, "ok": true }))
            .await
            .unwrap();
        assert_eq!(
            storage.get("k".into()).await.unwrap(),
            Some(json!({ "n": 7, "ok": true }))
        );
        storage.delete("k".into()).await.unwrap();
        assert_eq!(storage.get("k".into()).await.unwrap(), None);

        let big = Value::String("a".repeat(1024 * 1024 + 1));
        assert!(storage.set("big".into(), big).await.is_err());
        assert!(storage.set("".into(), json!(1)).await.is_err());
        let full = (0..MAX_STORAGE_KEYS).map(|i| (format!("k{i}"), json!(i)));
        let fill = |all: &mut Map<String, Value>| {
            all.extend(full);
            true
        };
        storage.file.as_ref().unwrap().update(fill).unwrap();
        assert!(storage.set("one more".into(), json!(1)).await.is_err());
        storage.set("k0".into(), json!("new")).await.unwrap();

        #[cfg(unix)]
        {
            let secret = vault.path().join("secret.json");
            std::fs::write(&secret, r#"{"leak":true}"#).unwrap();
            let file = storage.file.clone().unwrap().path;
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&secret, &file).unwrap();
            assert!(matches!(
                storage.get("leak".into()).await,
                Err(ExtError::Security(_))
            ));
            assert!(matches!(
                storage.set("leak".into(), json!(false)).await,
                Err(ExtError::Security(_))
            ));
        }
    }

    #[tokio::test]
    async fn a_vault_brings_no_values_and_shares_none() {
        let (dir, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let other = tempfile::tempdir().unwrap();
        let storage = ExtStorage::new(Some(dir.path()), vault.path(), false);
        let name = storage.file.clone().unwrap().path;
        let theirs = vault.path().join(".rnote/state");
        std::fs::create_dir_all(&theirs).unwrap();
        let theirs = theirs.join(name.file_name().unwrap());
        std::fs::write(&theirs, r#"{"k":"theirs"}"#).unwrap();
        assert_eq!(storage.get("k".into()).await.unwrap(), None);
        storage.set("k".into(), json!("mine")).await.unwrap();
        let elsewhere = ExtStorage::new(Some(dir.path()), other.path(), false);
        assert_eq!(elsewhere.get("k".into()).await.unwrap(), None);
        let left = std::fs::read_to_string(&theirs).unwrap();
        assert_eq!(left, r#"{"k":"theirs"}"#);

        let nowhere = ExtStorage::new(None, vault.path(), false);
        assert!(nowhere.set("k".into(), json!(1)).await.is_err());
    }
}
