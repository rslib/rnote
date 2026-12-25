//! The `Storage` service: a small JSON file in the vault.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rnote_client::safe_fs::{
    RNOTE_DIR, lock_file_in_dir, open_rnote_dir_nofollow, read_file_capped_in_dir,
    write_file_atomic_in_dir,
};
use rnote_client::script::ExtError;
use serde_json::{Map, Value};
use tokio::sync::Mutex;

#[cfg(unix)]
use crate::discover::ensure_gitignore;

pub(crate) const EXT_STATE_FILE: &str = "ext-state.json";
const EXT_STATE_LOCK_FILE: &str = "ext-state.json.lock";
const MAX_STORAGE_KEY_BYTES: usize = 256;
const MAX_STORAGE_KEYS: usize = 1000;
const MAX_STORAGE_BYTES: usize = 1024 * 1024;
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

fn parse_storage_map(bytes: &[u8]) -> Result<Map<String, Value>, ExtError> {
    if bytes.len() > MAX_STORAGE_BYTES {
        return Err(ExtError::Host(format!(
            "storage file exceeds {MAX_STORAGE_BYTES} bytes"
        )));
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|e| ExtError::Io(format!("invalid extension state JSON: {e}")))?;
    let map = match value {
        Value::Object(m) => m,
        _ => {
            return Err(ExtError::Io(
                "invalid extension state JSON: expected object".into(),
            ));
        }
    };
    if map.len() > MAX_STORAGE_KEYS {
        return Err(ExtError::Host(format!(
            "storage exceeds {MAX_STORAGE_KEYS} keys"
        )));
    }
    Ok(map)
}

fn serialize_storage_map(map: &Map<String, Value>) -> Result<Vec<u8>, ExtError> {
    if map.len() > MAX_STORAGE_KEYS {
        return Err(ExtError::Host(format!(
            "storage exceeds {MAX_STORAGE_KEYS} keys"
        )));
    }
    let bytes =
        serde_json::to_vec(&Value::Object(map.clone())).map_err(|e| ExtError::Io(e.to_string()))?;
    if bytes.len() > MAX_STORAGE_BYTES {
        return Err(ExtError::Host(format!(
            "storage payload exceeds {MAX_STORAGE_BYTES} bytes"
        )));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn read_storage_in_dir(dir_fd: &std::os::fd::OwnedFd) -> Result<Map<String, Value>, ExtError> {
    match read_file_capped_in_dir(
        dir_fd,
        EXT_STATE_FILE,
        &format!("{RNOTE_DIR}/{EXT_STATE_FILE}"),
        MAX_STORAGE_BYTES,
    )? {
        Some(bytes) => parse_storage_map(&bytes),
        None => Ok(Map::new()),
    }
}

fn read_storage_sync(vault_root: &Path) -> Result<Map<String, Value>, ExtError> {
    #[cfg(unix)]
    {
        let Some(dir_fd) = open_rnote_dir_nofollow(vault_root, false)? else {
            return Ok(Map::new());
        };
        read_storage_in_dir(&dir_fd)
    }
    #[cfg(not(unix))]
    {
        let path = vault_root.join(RNOTE_DIR).join(EXT_STATE_FILE);
        match fs::read(&path) {
            Ok(bytes) => parse_storage_map(&bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(err) => Err(ExtError::Io(err.to_string())),
        }
    }
}

#[cfg(not(unix))]
fn write_storage_sync(vault_root: &Path, map: &Map<String, Value>) -> Result<(), ExtError> {
    let bytes = serialize_storage_map(map)?;
    let dir = vault_root.join(RNOTE_DIR);
    fs::create_dir_all(&dir).map_err(|e| ExtError::Io(e.to_string()))?;
    let tmp = dir.join(tmp_name("ext-state"));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| ExtError::Io(e.to_string()))?;
    f.write_all(&bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| ExtError::Io(e.to_string()))?;
    drop(f);
    let dst = dir.join(EXT_STATE_FILE);
    fs::rename(&tmp, &dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ExtError::Io(e.to_string())
    })
}

/// JSON key-value store persisted at `<vault_root>/.rnote/ext-state.json`.
pub struct ExtStorage {
    vault_root: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl ExtStorage {
    pub fn new(vault_root: PathBuf) -> Self {
        Self {
            vault_root,
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub async fn get(&self, key: String) -> Result<Option<Value>, ExtError> {
        validate_storage_key(&key)?;
        let guard = self.lock.clone().lock_owned().await;
        let root = self.vault_root.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let mut map = read_storage_sync(&root)?;
            Ok(map.remove(&key))
        })
        .await
        .map_err(|e| ExtError::Io(e.to_string()))?
    }

    pub async fn set(&self, key: String, value: Value) -> Result<(), ExtError> {
        validate_storage_key(&key)?;
        if json_depth_exceeds(&value, MAX_STORAGE_JSON_DEPTH) {
            return Err(ExtError::Host(format!(
                "storage value exceeds max nesting depth of {MAX_STORAGE_JSON_DEPTH}"
            )));
        }
        let guard = self.lock.clone().lock_owned().await;
        let root = self.vault_root.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            #[cfg(unix)]
            {
                let dir_fd = open_rnote_dir_nofollow(&root, true)?
                    .ok_or_else(|| ExtError::Io(format!("cannot open {RNOTE_DIR}")))?;
                let _flock = lock_file_in_dir(&dir_fd, EXT_STATE_LOCK_FILE)?;
                let mut map = read_storage_in_dir(&dir_fd)?;
                if !map.contains_key(&key) && map.len() >= MAX_STORAGE_KEYS {
                    return Err(ExtError::Host(format!(
                        "storage exceeds {MAX_STORAGE_KEYS} keys"
                    )));
                }
                map.insert(key, value);
                let bytes = serialize_storage_map(&map)?;
                ensure_gitignore(&dir_fd)?;
                write_file_atomic_in_dir(&dir_fd, EXT_STATE_FILE, "ext-state", &bytes)
            }
            #[cfg(not(unix))]
            {
                let mut map = read_storage_sync(&root)?;
                if !map.contains_key(&key) && map.len() >= MAX_STORAGE_KEYS {
                    return Err(ExtError::Host(format!(
                        "storage exceeds {MAX_STORAGE_KEYS} keys"
                    )));
                }
                map.insert(key, value);
                write_storage_sync(&root, &map)
            }
        })
        .await
        .map_err(|e| ExtError::Io(e.to_string()))?
    }

    pub async fn delete(&self, key: String) -> Result<(), ExtError> {
        validate_storage_key(&key)?;
        let guard = self.lock.clone().lock_owned().await;
        let root = self.vault_root.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            #[cfg(unix)]
            {
                let Some(dir_fd) = open_rnote_dir_nofollow(&root, false)? else {
                    return Ok(());
                };
                let _flock = lock_file_in_dir(&dir_fd, EXT_STATE_LOCK_FILE)?;
                let mut map = read_storage_in_dir(&dir_fd)?;
                if map.remove(&key).is_some() {
                    let bytes = serialize_storage_map(&map)?;
                    write_file_atomic_in_dir(&dir_fd, EXT_STATE_FILE, "ext-state", &bytes)?;
                }
                Ok(())
            }
            #[cfg(not(unix))]
            {
                let mut map = read_storage_sync(&root)?;
                if map.remove(&key).is_some() {
                    write_storage_sync(&root, &map)?;
                }
                Ok(())
            }
        })
        .await
        .map_err(|e| ExtError::Io(e.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn storage_rejects_deep_nesting_and_preserves_concurrent_writes() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(ExtStorage::new(dir.path().to_path_buf()));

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
            let root = dir.path().to_path_buf();
            cross.push(tokio::spawn(async move {
                let s = ExtStorage::new(root);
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
        let dir = tempfile::tempdir().unwrap();
        let storage = ExtStorage::new(dir.path().to_path_buf());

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

        let big = Value::String("a".repeat(MAX_STORAGE_BYTES + 1));
        assert!(storage.set("big".into(), big).await.is_err());
        assert!(storage.set("".into(), json!(1)).await.is_err());

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let secret = outside.path().join("secret.json");
            std::fs::write(&secret, r#"{"leak":true}"#).unwrap();
            let state_path = dir.path().join(".rnote").join("ext-state.json");
            let _ = std::fs::remove_file(&state_path);
            std::os::unix::fs::symlink(&secret, &state_path).unwrap();

            assert!(matches!(
                storage.get("leak".into()).await,
                Err(ExtError::Security(_))
            ));
            assert!(matches!(
                storage.set("leak".into(), json!(false)).await,
                Err(ExtError::Security(_))
            ));

            let sym_vault = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), sym_vault.path().join(".rnote")).unwrap();
            let sym_storage = ExtStorage::new(sym_vault.path().to_path_buf());
            assert!(matches!(
                sym_storage.get("leak".into()).await,
                Err(ExtError::Security(_))
            ));
            assert!(matches!(
                sym_storage.set("leak".into(), json!(false)).await,
                Err(ExtError::Security(_))
            ));
        }
    }
}
