#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use reqwest::header::{
    AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HOST, HeaderMap, HeaderName, HeaderValue,
    LOCATION, PROXY_AUTHORIZATION,
};
use reqwest::{Method, Url};
use rnote_client::proto::{ErrorKind, Op};
use rnote_ext::{ExtError, ExtHost, ExtRuntime, HostFuture, HttpRequest, HttpResponse};
use serde_json::{Map, Value, json};
use tokio::runtime::{Handle, Runtime};
use tokio::sync::{Mutex, mpsc};

use crate::engine::{Engine, EngineError, NoteText, Written};
use crate::paths::NoteList;

pub const MAX_NOTICE_BYTES: usize = 1024;
pub const MAX_INSERT_BYTES: usize = 256 * 1024;
pub const MAX_QUERY_LIMIT: usize = 200;
const DEFAULT_QUERY_LIMIT: usize = 50;
pub const MAX_STORAGE_KEY_BYTES: usize = 256;
pub const MAX_STORAGE_KEYS: usize = 1000;
pub const MAX_STORAGE_BYTES: usize = 1024 * 1024;
pub const MAX_STORAGE_JSON_DEPTH: usize = 32;
pub const MAX_HTTP_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_HTTP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_HTTP_REDIRECTS: usize = 3;

const RNOTE_DIR: &str = ".rnote";
const EXT_STATE_FILE: &str = "ext-state.json";
const EXT_STATE_LOCK_FILE: &str = "ext-state.json.lock";
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtUiCommand {
    OpenNote(String),
    InsertText(String),
    Notice(String),
}

/// Thread-safe handle to the currently active note path in the UI.
#[derive(Debug, Clone, Default)]
pub struct ActiveNoteSlot(Arc<std::sync::RwLock<Option<String>>>);

impl ActiveNoteSlot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, path: Option<String>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = path;
    }

    pub fn get(&self) -> Option<String> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub trait VaultBackend: Send + Sync {
    fn read(&self, path: String) -> HostFuture<'_, String>;
    fn write(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn create(&self, path: String, text: String) -> HostFuture<'_, ()>;
    fn list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>>;
    fn query(&self, filter: Option<Value>) -> HostFuture<'_, Value>;
}

pub struct EngineVaultBackend {
    engine: Arc<Engine>,
    vault_name: String,
}

impl EngineVaultBackend {
    pub fn new(engine: Arc<Engine>, vault_name: String) -> Self {
        Self { engine, vault_name }
    }
}

fn validate_vault_path(path: &str) -> Result<(), ExtError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(ExtError::Security(format!("invalid vault path: {path}")));
    }
    Ok(())
}

fn map_engine_err(err: EngineError) -> ExtError {
    match err.kind {
        Some(ErrorKind::NotFound) => ExtError::NotFound(err.message),
        _ => ExtError::Host(err.message),
    }
}

impl VaultBackend for EngineVaultBackend {
    fn read(&self, path: String) -> HostFuture<'_, String> {
        let engine = self.engine.clone();
        let vault = self.vault_name.clone();
        Box::pin(async move {
            validate_vault_path(&path)?;
            let note = engine
                .call::<NoteText>(Some(&vault), Op::Read { path })
                .await
                .map_err(map_engine_err)?;
            Ok(note.text)
        })
    }

    fn write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        let engine = self.engine.clone();
        let vault = self.vault_name.clone();
        Box::pin(async move {
            validate_vault_path(&path)?;
            let note = engine
                .call::<NoteText>(Some(&vault), Op::Read { path: path.clone() })
                .await
                .map_err(map_engine_err)?;
            let _ = engine
                .call::<Written>(
                    Some(&vault),
                    Op::Write {
                        path,
                        base: note.hash,
                        text,
                        reason: Some("extension".into()),
                        lossy: false,
                    },
                )
                .await
                .map_err(map_engine_err)?;
            Ok(())
        })
    }

    fn create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        let engine = self.engine.clone();
        let vault = self.vault_name.clone();
        Box::pin(async move {
            validate_vault_path(&path)?;
            let _ = engine
                .call::<Written>(
                    Some(&vault),
                    Op::Create {
                        path,
                        text,
                        reason: Some("extension".into()),
                    },
                )
                .await
                .map_err(map_engine_err)?;
            Ok(())
        })
    }

    fn list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        let engine = self.engine.clone();
        let vault = self.vault_name.clone();
        Box::pin(async move {
            let folder = folder.unwrap_or_default();
            if !folder.is_empty() {
                validate_vault_path(&folder)?;
            }
            let list = engine
                .call::<NoteList>(Some(&vault), Op::List { folder })
                .await
                .map_err(map_engine_err)?;
            Ok(list.0.iter().map(str::to_string).collect())
        })
    }

    fn query(&self, filter: Option<Value>) -> HostFuture<'_, Value> {
        let engine = self.engine.clone();
        let vault = self.vault_name.clone();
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
                return engine
                    .call::<Value>(
                        Some(&vault),
                        Op::Search {
                            query: query.to_string(),
                            limit,
                        },
                    )
                    .await
                    .map_err(map_engine_err);
            }
            let folder = filter
                .as_ref()
                .and_then(Value::as_object)
                .and_then(|obj| obj.get("folder"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if !folder.is_empty() {
                validate_vault_path(&folder)?;
            }
            let list = engine
                .call::<NoteList>(Some(&vault), Op::List { folder })
                .await
                .map_err(map_engine_err)?;
            Ok(Value::Array(
                list.0.iter().map(|p| json!({ "path": p })).collect(),
            ))
        })
    }
}

fn validate_storage_key(key: &str) -> Result<(), ExtError> {
    if key.is_empty() || key.len() > MAX_STORAGE_KEY_BYTES || key.contains('\0') {
        return Err(ExtError::Host(format!(
            "storage key must be 1..={MAX_STORAGE_KEY_BYTES} bytes without NUL"
        )));
    }
    Ok(())
}

fn tmp_name(prefix: &str) -> String {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(".{prefix}.{}.{seq}.tmp", std::process::id())
}

#[cfg(unix)]
fn openat_nofollow(
    dir: &std::os::fd::OwnedFd,
    name: &str,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let c_name = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name contains NUL"))?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c_name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(unix)]
fn is_symlink_in_dir(dir: &std::os::fd::OwnedFd, name: &str) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    let c_name = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name contains NUL"))?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c_name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::NotFound {
            return Ok(false);
        }
        return Err(err);
    }
    let st = unsafe { stat.assume_init() };
    Ok((st.st_mode & libc::S_IFMT) == libc::S_IFLNK)
}

#[cfg(unix)]
fn write_file_atomic_in_dir(
    dir: &std::os::fd::OwnedFd,
    target: &str,
    tmp_prefix: &str,
    bytes: &[u8],
) -> Result<(), ExtError> {
    use std::os::fd::AsRawFd;

    if is_symlink_in_dir(dir, target).map_err(|e| ExtError::Io(e.to_string()))? {
        return Err(ExtError::Security(format!("refusing symlink at {target}")));
    }
    let tmp = tmp_name(tmp_prefix);
    let fd = openat_nofollow(
        dir,
        &tmp,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )
    .map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            ExtError::Security(format!("refusing symlink temp file {tmp}"))
        } else {
            ExtError::Io(e.to_string())
        }
    })?;
    let mut file = File::from(fd);
    let c_tmp = CString::new(tmp.as_str()).map_err(|e| ExtError::Io(e.to_string()))?;
    let c_target = CString::new(target).map_err(|e| ExtError::Io(e.to_string()))?;

    let res = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| ExtError::Io(e.to_string()));
    drop(file);
    if let Err(err) = res {
        unsafe { libc::unlinkat(dir.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(err);
    }
    let rc = unsafe {
        libc::renameat(
            dir.as_raw_fd(),
            c_tmp.as_ptr(),
            dir.as_raw_fd(),
            c_target.as_ptr(),
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::unlinkat(dir.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(ExtError::Io(err.to_string()));
    }
    let _ = unsafe { libc::fsync(dir.as_raw_fd()) };
    Ok(())
}

#[cfg(unix)]
fn open_rnote_dir_nofollow(
    vault_root: &Path,
    create: bool,
) -> Result<Option<std::os::fd::OwnedFd>, ExtError> {
    use std::os::fd::OwnedFd;

    let root_file = File::open(vault_root).map_err(|e| ExtError::Io(e.to_string()))?;
    let root_fd = OwnedFd::from(root_file);
    if create {
        let rnote_path = vault_root.join(RNOTE_DIR);
        if let Err(err) = fs::create_dir(&rnote_path)
            && err.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(ExtError::Io(err.to_string()));
        }
    }
    match openat_nofollow(&root_fd, RNOTE_DIR, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
        Ok(fd) => Ok(Some(fd)),
        Err(err) if err.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => Err(
            ExtError::Security(format!("refusing non-directory or symlink {RNOTE_DIR}")),
        ),
        Err(err) => Err(ExtError::Io(err.to_string())),
    }
}

#[cfg(unix)]
fn lock_file_in_dir(dir: &std::os::fd::OwnedFd, name: &str) -> Result<File, ExtError> {
    use std::os::fd::AsRawFd;

    let fd = openat_nofollow(
        dir,
        name,
        libc::O_WRONLY | libc::O_CREAT | libc::O_NONBLOCK,
        0o600,
    )
    .map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            ExtError::Security(format!("refusing symlink lock file {name}"))
        } else if e.raw_os_error() == Some(libc::ENXIO) {
            ExtError::Security(format!("refusing non-regular lock file {name}"))
        } else {
            ExtError::Io(e.to_string())
        }
    })?;
    let file = File::from(fd);
    if !file
        .metadata()
        .map_err(|e| ExtError::Io(e.to_string()))?
        .is_file()
    {
        return Err(ExtError::Security(format!(
            "refusing non-regular lock file {name}"
        )));
    }
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(file);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(ExtError::Io(err.to_string()));
        }
    }
}

#[cfg(unix)]
fn read_file_capped_in_dir(
    dir: &std::os::fd::OwnedFd,
    name: &str,
    display_name: &str,
) -> Result<Option<Vec<u8>>, ExtError> {
    let fd = match openat_nofollow(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
        Ok(fd) => fd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
            return Err(ExtError::Security(format!(
                "refusing symlink {display_name}"
            )));
        }
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
    let file = File::from(fd);
    let meta = file.metadata().map_err(|e| ExtError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(ExtError::Security(format!(
            "{display_name} is not a regular file"
        )));
    }
    if meta.len() > MAX_STORAGE_BYTES as u64 {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {MAX_STORAGE_BYTES} bytes"
        )));
    }
    let mut buf = Vec::new();
    file.take((MAX_STORAGE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ExtError::Io(e.to_string()))?;
    if buf.len() > MAX_STORAGE_BYTES {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {MAX_STORAGE_BYTES} bytes"
        )));
    }
    Ok(Some(buf))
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

/// Persistent allow-list of canonical vault roots granted network access.
#[derive(Debug, Clone)]
pub struct TrustStore {
    path: PathBuf,
}

impl TrustStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn default_path() -> Option<PathBuf> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let base = match xdg {
            Some(p) => p,
            None => {
                let home = std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())?;
                home.join(".config")
            }
        };
        Some(base.join("rnote").join("trusted-vaults.json"))
    }

    #[cfg(unix)]
    fn load_set_in_dir(
        &self,
        dir_fd: &std::os::fd::OwnedFd,
        name: &str,
    ) -> Result<BTreeSet<String>, ExtError> {
        let display = self.path.display().to_string();
        let Some(bytes) = read_file_capped_in_dir(dir_fd, name, &display)? else {
            return Ok(BTreeSet::new());
        };
        let list: Vec<String> = serde_json::from_slice(&bytes)
            .map_err(|e| ExtError::Io(format!("invalid trust store JSON: {e}")))?;
        Ok(list.into_iter().collect())
    }

    fn load_set(&self) -> Result<BTreeSet<String>, ExtError> {
        let Some((dir, name)) = self.parent_and_name() else {
            return Err(ExtError::Io(format!(
                "invalid trust store path: {}",
                self.path.display()
            )));
        };
        #[cfg(unix)]
        {
            use std::os::fd::OwnedFd;

            let dir_file = match File::open(dir) {
                Ok(f) => f,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
            self.load_set_in_dir(&OwnedFd::from(dir_file), name)
        }
        #[cfg(not(unix))]
        {
            let _ = (dir, name);
            let file = match File::open(&self.path) {
                Ok(f) => f,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
            let meta = file.metadata().map_err(|e| ExtError::Io(e.to_string()))?;
            if !meta.is_file() {
                return Err(ExtError::Security(format!(
                    "{} is not a regular file",
                    self.path.display()
                )));
            }
            if meta.len() > MAX_STORAGE_BYTES as u64 {
                return Err(ExtError::Host(format!(
                    "{} exceeds {MAX_STORAGE_BYTES} bytes",
                    self.path.display()
                )));
            }
            let mut bytes = Vec::new();
            file.take((MAX_STORAGE_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|e| ExtError::Io(e.to_string()))?;
            if bytes.len() > MAX_STORAGE_BYTES {
                return Err(ExtError::Host(format!(
                    "{} exceeds {MAX_STORAGE_BYTES} bytes",
                    self.path.display()
                )));
            }
            let list: Vec<String> = serde_json::from_slice(&bytes)
                .map_err(|e| ExtError::Io(format!("invalid trust store JSON: {e}")))?;
            Ok(list.into_iter().collect())
        }
    }

    #[cfg(not(unix))]
    fn save_set(&self, set: &BTreeSet<String>) -> Result<(), ExtError> {
        let Some((dir, _name)) = self.parent_and_name() else {
            return Err(ExtError::Io(format!(
                "invalid trust store path: {}",
                self.path.display()
            )));
        };
        fs::create_dir_all(dir).map_err(|e| ExtError::Io(e.to_string()))?;
        let bytes = serde_json::to_vec(set).map_err(|e| ExtError::Io(e.to_string()))?;
        let tmp = dir.join(tmp_name("trusted-vaults"));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| ExtError::Io(e.to_string()))?;
        f.write_all(&bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| ExtError::Io(e.to_string()))?;
        drop(f);
        fs::rename(&tmp, &self.path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            ExtError::Io(e.to_string())
        })
    }

    fn parent_and_name(&self) -> Option<(&Path, &str)> {
        let dir = self.path.parent().filter(|p| !p.as_os_str().is_empty())?;
        let name = self.path.file_name()?.to_str()?;
        Some((dir, name))
    }

    pub fn is_trusted(&self, vault_root: &Path) -> bool {
        let Ok(canon) = fs::canonicalize(vault_root) else {
            return false;
        };
        let Ok(key) = canon.into_os_string().into_string() else {
            return false;
        };
        self.load_set().is_ok_and(|set| set.contains(&key))
    }

    pub fn trust(&self, vault_root: &Path) -> Result<(), ExtError> {
        let canon = fs::canonicalize(vault_root).map_err(|e| ExtError::Io(e.to_string()))?;
        let key = canon
            .into_os_string()
            .into_string()
            .map_err(|_| ExtError::Io("vault path is not valid UTF-8".into()))?;
        #[cfg(unix)]
        {
            use std::os::fd::OwnedFd;

            let Some((dir, name)) = self.parent_and_name() else {
                return Err(ExtError::Io(format!(
                    "invalid trust store path: {}",
                    self.path.display()
                )));
            };
            fs::create_dir_all(dir).map_err(|e| ExtError::Io(e.to_string()))?;
            let dir_fd = OwnedFd::from(File::open(dir).map_err(|e| ExtError::Io(e.to_string()))?);
            let _flock = lock_file_in_dir(&dir_fd, &format!("{name}.lock"))?;
            let mut set = self.load_set_in_dir(&dir_fd, name)?;
            set.insert(key);
            let bytes = serde_json::to_vec(&set).map_err(|e| ExtError::Io(e.to_string()))?;
            write_file_atomic_in_dir(&dir_fd, name, "trusted-vaults", &bytes)
        }
        #[cfg(not(unix))]
        {
            let mut set = self.load_set()?;
            set.insert(key);
            self.save_set(&set)
        }
    }

    pub fn untrust(&self, vault_root: &Path) -> Result<(), ExtError> {
        let canon = fs::canonicalize(vault_root).map_err(|e| ExtError::Io(e.to_string()))?;
        let key = canon
            .into_os_string()
            .into_string()
            .map_err(|_| ExtError::Io("vault path is not valid UTF-8".into()))?;
        #[cfg(unix)]
        {
            use std::os::fd::OwnedFd;

            let Some((dir, name)) = self.parent_and_name() else {
                return Err(ExtError::Io(format!(
                    "invalid trust store path: {}",
                    self.path.display()
                )));
            };
            let dir_file = match File::open(dir) {
                Ok(f) => f,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
            let dir_fd = OwnedFd::from(dir_file);
            let _flock = lock_file_in_dir(&dir_fd, &format!("{name}.lock"))?;
            let mut set = self.load_set_in_dir(&dir_fd, name)?;
            if set.remove(&key) {
                let bytes = serde_json::to_vec(&set).map_err(|e| ExtError::Io(e.to_string()))?;
                write_file_atomic_in_dir(&dir_fd, name, "trusted-vaults", &bytes)?;
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let mut set = self.load_set()?;
            if set.remove(&key) {
                self.save_set(&set)?;
            }
            Ok(())
        }
    }
}

fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
    let is_this_net = o[0] == 0;
    let is_ietf_protocol = o[0] == 192 && o[1] == 0 && o[2] == 0;
    let is_doc = (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113);
    let is_reserved = o[0] >= 240;
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || is_cgnat
        || is_this_net
        || is_ietf_protocol
        || is_doc
        || is_reserved
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_ipv4(mapped);
            }
            let seg = v6.segments();
            let is_unique_local = (seg[0] & 0xfe00) == 0xfc00;
            let is_link_local = (seg[0] & 0xffc0) == 0xfe80;
            let is_site_local = (seg[0] & 0xffc0) == 0xfec0;
            let is_doc = seg[0] == 0x2001 && seg[1] == 0x0db8;
            let is_teredo = seg[0] == 0x2001 && seg[1] == 0x0000;
            let is_6to4 = seg[0] == 0x2002;
            let is_nat64_well_known = seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0; 4];
            let is_nat64_local = seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0x0001;
            let is_ipv4_compat = seg[..6] == [0; 6];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_unique_local
                || is_link_local
                || is_site_local
                || is_doc
                || is_teredo
                || is_6to4
                || is_nat64_well_known
                || is_nat64_local
                || is_ipv4_compat
        }
    }
}

fn validate_http_url(raw: &str) -> Result<Url, ExtError> {
    let url = Url::parse(raw).map_err(|e| ExtError::Host(format!("invalid URL: {e}")))?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(ExtError::Security(format!(
                "disallowed URL scheme: {scheme}"
            )));
        }
    }
    if url.host().is_none() {
        return Err(ExtError::Host("URL has no host".into()));
    }
    Ok(url)
}

fn parse_http_method(raw: &str) -> Result<Method, ExtError> {
    match raw.to_ascii_uppercase().as_str() {
        "GET" => Ok(Method::GET),
        "POST" => Ok(Method::POST),
        "PUT" => Ok(Method::PUT),
        "PATCH" => Ok(Method::PATCH),
        "DELETE" => Ok(Method::DELETE),
        "HEAD" => Ok(Method::HEAD),
        other => Err(ExtError::Host(format!("disallowed HTTP method: {other}"))),
    }
}

fn build_headers(raw: &BTreeMap<String, String>) -> Result<HeaderMap, ExtError> {
    let mut headers = HeaderMap::new();
    for (k, v) in raw {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| ExtError::Host(format!("invalid header name {k}: {e}")))?;
        if name == HOST {
            return Err(ExtError::Security(
                "custom Host header is not allowed".into(),
            ));
        }
        let value = HeaderValue::from_str(v)
            .map_err(|e| ExtError::Host(format!("invalid header value for {k}: {e}")))?;
        headers.insert(name, value);
    }
    Ok(headers)
}

async fn resolve_and_validate(
    url: &Url,
    allow_private_ips: bool,
) -> Result<(Option<String>, Vec<SocketAddr>), ExtError> {
    let port = url
        .port_or_known_default()
        .ok_or_else(|| ExtError::Host("URL has no valid port".into()))?;
    let host_str = url
        .host_str()
        .ok_or_else(|| ExtError::Host("URL has no host".into()))?;
    let unbracketed = host_str
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host_str);
    let (pin_domain, addrs) = if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        (None, vec![SocketAddr::new(ip, port)])
    } else {
        let resolved: Vec<SocketAddr> = tokio::net::lookup_host((unbracketed, port))
            .await
            .map_err(|e| ExtError::Host(format!("DNS lookup failed for {unbracketed}: {e}")))?
            .collect();
        (Some(unbracketed.to_string()), resolved)
    };
    if addrs.is_empty() {
        return Err(ExtError::Host("DNS lookup returned no addresses".into()));
    }
    if !allow_private_ips {
        for addr in &addrs {
            if is_forbidden_ip(addr.ip()) {
                return Err(ExtError::Security(format!(
                    "blocked disallowed IP address: {}",
                    addr.ip()
                )));
            }
        }
    }
    Ok((pin_domain, addrs))
}

fn origin_key(url: &Url) -> (&str, Option<&str>, Option<u16>) {
    (url.scheme(), url.host_str(), url.port_or_known_default())
}

/// Network policy applied to extension HTTP requests.
#[derive(Debug, Clone, Default)]
pub struct HttpPolicy {
    pub enabled: bool,
    pub allow_private_ips: bool,
}

fn remaining_timeout(deadline: Instant) -> Result<Duration, ExtError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(ExtError::Timeout("HTTP request timed out".into()));
    }
    Ok(remaining)
}

impl HttpPolicy {
    pub async fn execute(&self, req: HttpRequest) -> Result<HttpResponse, ExtError> {
        if !self.enabled {
            return Err(ExtError::Host(
                "denied: network access disabled for this vault".into(),
            ));
        }
        let mut method = parse_http_method(&req.method)?;
        if req
            .body
            .as_ref()
            .is_some_and(|b| b.len() > MAX_HTTP_REQUEST_BYTES)
        {
            return Err(ExtError::Host(format!(
                "request body exceeds {MAX_HTTP_REQUEST_BYTES} bytes"
            )));
        }
        let mut headers = build_headers(&req.headers)?;
        let mut body = req.body;
        let timeout = req
            .timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_HTTP_TIMEOUT)
            .clamp(Duration::from_millis(1), MAX_HTTP_TIMEOUT);
        let deadline = Instant::now() + timeout;
        let mut current_url = validate_http_url(&req.url)?;

        for hop in 0..=MAX_HTTP_REDIRECTS {
            let remaining = remaining_timeout(deadline)?;
            let (pin_domain, addrs) = tokio::time::timeout(
                remaining,
                resolve_and_validate(&current_url, self.allow_private_ips),
            )
            .await
            .map_err(|_| ExtError::Timeout("HTTP request timed out".into()))??;
            let remaining = remaining_timeout(deadline)?;
            let mut builder = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(remaining);
            if let Some(domain) = pin_domain {
                builder = builder.resolve_to_addrs(&domain, &addrs);
            }
            let client = builder
                .build()
                .map_err(|e| ExtError::Host(format!("failed to build HTTP client: {e}")))?;
            let mut req_builder = client
                .request(method.clone(), current_url.clone())
                .headers(headers.clone());
            if let Some(ref b) = body {
                req_builder = req_builder.body(b.clone());
            }
            let remaining = remaining_timeout(deadline)?;
            let mut resp = tokio::time::timeout(remaining, req_builder.send())
                .await
                .map_err(|_| ExtError::Timeout("HTTP request timed out".into()))?
                .map_err(|e| {
                    if e.is_timeout() {
                        ExtError::Timeout(e.to_string())
                    } else {
                        ExtError::Host(e.to_string())
                    }
                })?;
            let status = resp.status();
            if status.is_redirection()
                && let Some(loc_val) = resp.headers().get(LOCATION)
            {
                if hop == MAX_HTTP_REDIRECTS {
                    return Err(ExtError::Host("too many redirects".into()));
                }
                let loc = loc_val
                    .to_str()
                    .map_err(|e| ExtError::Host(format!("invalid Location header: {e}")))?;
                let next_url = current_url
                    .join(loc)
                    .map_err(|e| ExtError::Host(format!("invalid redirect URL: {e}")))?;
                let next_url = validate_http_url(next_url.as_str())?;
                if origin_key(&current_url) != origin_key(&next_url) {
                    headers.remove(AUTHORIZATION);
                    headers.remove(PROXY_AUTHORIZATION);
                    headers.remove(COOKIE);
                }
                let switch_to_get = (status == reqwest::StatusCode::SEE_OTHER
                    && method != Method::GET
                    && method != Method::HEAD)
                    || ((status == reqwest::StatusCode::MOVED_PERMANENTLY
                        || status == reqwest::StatusCode::FOUND)
                        && method == Method::POST);
                if switch_to_get {
                    method = Method::GET;
                    body = None;
                    headers.remove(CONTENT_TYPE);
                    headers.remove(CONTENT_LENGTH);
                }
                current_url = next_url;
                continue;
            }

            let resp_headers = resp
                .headers()
                .iter()
                .filter_map(|(k, v)| {
                    v.to_str()
                        .ok()
                        .map(|s| (k.as_str().to_string(), s.to_string()))
                })
                .collect::<BTreeMap<_, _>>();
            let mut buf = Vec::new();
            loop {
                let remaining = remaining_timeout(deadline)?;
                let chunk = tokio::time::timeout(remaining, resp.chunk())
                    .await
                    .map_err(|_| ExtError::Timeout("HTTP request timed out".into()))?
                    .map_err(|e| {
                        if e.is_timeout() {
                            ExtError::Timeout(e.to_string())
                        } else {
                            ExtError::Host(e.to_string())
                        }
                    })?;
                let Some(chunk) = chunk else {
                    break;
                };
                if buf.len().saturating_add(chunk.len()) > MAX_HTTP_RESPONSE_BYTES {
                    return Err(ExtError::Host(format!(
                        "response body exceeds {MAX_HTTP_RESPONSE_BYTES} bytes"
                    )));
                }
                buf.extend_from_slice(&chunk);
            }
            return Ok(HttpResponse {
                status: status.as_u16(),
                headers: resp_headers,
                body: String::from_utf8_lossy(&buf).into_owned(),
            });
        }

        Err(ExtError::Host("too many redirects".into()))
    }
}

/// Host implementation connecting QuickJS extensions to the engine, storage, HTTP, and UI.
pub struct AppExtHost {
    vault: Arc<dyn VaultBackend>,
    storage: Arc<ExtStorage>,
    network_enabled: Arc<AtomicBool>,
    allow_private_ips: bool,
    active_note: ActiveNoteSlot,
    ui_tx: mpsc::UnboundedSender<ExtUiCommand>,
}

impl AppExtHost {
    pub fn new(
        vault: Arc<dyn VaultBackend>,
        storage: Arc<ExtStorage>,
        network_enabled: Arc<AtomicBool>,
        active_note: ActiveNoteSlot,
        ui_tx: mpsc::UnboundedSender<ExtUiCommand>,
    ) -> Self {
        Self {
            vault,
            storage,
            network_enabled,
            allow_private_ips: false,
            active_note,
            ui_tx,
        }
    }

    #[cfg(test)]
    pub fn with_allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        self
    }

    fn send_ui(&self, cmd: ExtUiCommand) -> Result<(), ExtError> {
        self.ui_tx
            .send(cmd)
            .map_err(|_| ExtError::Host("ui bridge closed".into()))
    }
}

impl ExtHost for AppExtHost {
    fn vault_read(&self, path: String) -> HostFuture<'_, String> {
        self.vault.read(path)
    }

    fn vault_write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.vault.write(path, text)
    }

    fn vault_create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.vault.create(path, text)
    }

    fn vault_query(&self, filter: Option<Value>) -> HostFuture<'_, Value> {
        self.vault.query(filter)
    }

    fn vault_list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        self.vault.list(folder)
    }

    fn editor_open(&self, path: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_vault_path(&path)?;
            self.send_ui(ExtUiCommand::OpenNote(path))
        })
    }

    fn editor_insert(&self, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            if text.is_empty() || text.len() > MAX_INSERT_BYTES {
                return Err(ExtError::Host(format!(
                    "insert text must be 1..={MAX_INSERT_BYTES} bytes"
                )));
            }
            self.send_ui(ExtUiCommand::InsertText(text))
        })
    }

    fn editor_active_note(&self) -> HostFuture<'_, Option<String>> {
        let active = self.active_note.get();
        Box::pin(async move { Ok(active) })
    }

    fn http_request(&self, req: HttpRequest) -> HostFuture<'_, HttpResponse> {
        let policy = HttpPolicy {
            enabled: self.network_enabled.load(Ordering::Acquire),
            allow_private_ips: self.allow_private_ips,
        };
        Box::pin(async move { policy.execute(req).await })
    }

    fn ui_notice(&self, message: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            if message.is_empty() || message.len() > MAX_NOTICE_BYTES {
                return Err(ExtError::Host(format!(
                    "notice must be 1..={MAX_NOTICE_BYTES} bytes"
                )));
            }
            self.send_ui(ExtUiCommand::Notice(message))
        })
    }

    fn storage_get(&self, key: String) -> HostFuture<'_, Option<Value>> {
        let storage = self.storage.clone();
        Box::pin(async move { storage.get(key).await })
    }

    fn storage_set(&self, key: String, value: Value) -> HostFuture<'_, ()> {
        let storage = self.storage.clone();
        Box::pin(async move { storage.set(key, value).await })
    }

    fn storage_delete(&self, key: String) -> HostFuture<'_, ()> {
        let storage = self.storage.clone();
        Box::pin(async move { storage.delete(key).await })
    }
}

/// Owns a single-worker Tokio runtime and [`ExtRuntime`] for non-blocking UI integration.
pub struct ExtRuntimeHandle {
    runtime: Option<Arc<ExtRuntime>>,
    rt: Option<Runtime>,
}

impl ExtRuntimeHandle {
    pub fn new(host: Arc<dyn ExtHost>) -> Result<Self, ExtError> {
        let build = move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .map_err(|e| ExtError::Io(e.to_string()))?;
            let runtime = rt.block_on(ExtRuntime::new(host))?;
            Ok(Self {
                runtime: Some(Arc::new(runtime)),
                rt: Some(rt),
            })
        };
        if Handle::try_current().is_ok() {
            std::thread::spawn(build)
                .join()
                .map_err(|_| ExtError::Host("extension runtime init thread panicked".into()))?
        } else {
            build()
        }
    }

    pub fn runtime(&self) -> &Arc<ExtRuntime> {
        self.runtime.as_ref().expect("runtime lives until Drop")
    }

    pub fn tokio_handle(&self) -> &Handle {
        self.rt
            .as_ref()
            .expect("tokio runtime lives until Drop")
            .handle()
    }
}

impl Drop for ExtRuntimeHandle {
    fn drop(&mut self) {
        // Drop QuickJS before Tokio and avoid blocking teardown inside an async context.
        drop(self.runtime.take());
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct StubVault;

    impl VaultBackend for StubVault {
        fn read(&self, path: String) -> HostFuture<'_, String> {
            Box::pin(async move { Err(ExtError::NotFound(format!("missing: {path}"))) })
        }

        fn write(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn create(&self, _path: String, _text: String) -> HostFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn list(&self, _folder: Option<String>) -> HostFuture<'_, Vec<String>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn query(&self, _filter: Option<Value>) -> HostFuture<'_, Value> {
            Box::pin(async { Ok(Value::Array(Vec::new())) })
        }
    }

    async fn spawn_http_server(
        status: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_string();
        let content_type = content_type.to_string();
        let task = tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut req_buf = [0u8; 4096];
            let _ = stream.read(&mut req_buf).await;
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        });
        (format!("http://{addr}"), task)
    }

    fn make_req(url: &str) -> HttpRequest {
        HttpRequest {
            url: url.into(),
            method: "GET".into(),
            headers: Default::default(),
            body: None,
            timeout_ms: Some(5000),
        }
    }

    #[test]
    fn trust_store_defaults_to_denied_and_persists_trust_and_untrust() {
        let dir = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let store = TrustStore::new(dir.path().join("trusted-vaults.json"));

        assert!(!store.is_trusted(vault.path()));

        store.trust(vault.path()).unwrap();
        assert!(store.is_trusted(vault.path()));

        let reloaded = TrustStore::new(dir.path().join("trusted-vaults.json"));
        assert!(reloaded.is_trusted(vault.path()));

        reloaded.untrust(vault.path()).unwrap();
        assert!(!reloaded.is_trusted(vault.path()));
    }

    #[tokio::test]
    async fn http_denied_when_untrusted_and_blocks_private_and_ipv4_mapped_ips() {
        let denied_policy = HttpPolicy {
            enabled: false,
            allow_private_ips: true,
        };
        let err = denied_policy
            .execute(make_req("http://127.0.0.1:8080/"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("denied"), "got: {err}");

        let policy = HttpPolicy {
            enabled: true,
            allow_private_ips: false,
        };
        for url in [
            "http://127.0.0.1:8080/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/",
            "http://[::ffff:127.0.0.1]:8080/",
            "http://[64:ff9b::a9fe:a9fe]/",
            "http://[64:ff9b:1::1]/",
            "http://[2002:7f00:1::]/",
            "http://[fec0::1]/",
            "http://[2001::1]/",
            "http://[::127.0.0.1]/",
            "http://240.0.0.1/",
            "http://192.0.0.1/",
            "file:///etc/passwd",
        ] {
            let err = policy.execute(make_req(url)).await.unwrap_err();
            assert!(
                matches!(err, ExtError::Security(_)),
                "expected ExtError::Security for {url}, got: {err:?}"
            );
        }
    }

    #[test]
    fn is_forbidden_ip_blocks_special_ranges_and_allows_public() {
        for addr in [
            "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::1",
            "2002:7f00:1::",
            "fec0::1",
            "2001::1",
            "::127.0.0.1",
            "::ffff:127.0.0.1",
            "240.0.0.1",
            "192.0.0.1",
        ] {
            let ip: IpAddr = addr.parse().unwrap();
            assert!(is_forbidden_ip(ip), "expected {ip} to be forbidden");
        }
        for addr in ["1.1.1.1", "2606:4700::1111"] {
            let ip: IpAddr = addr.parse().unwrap();
            assert!(!is_forbidden_ip(ip), "expected {ip} to be allowed");
        }
    }

    #[test]
    fn validate_vault_path_rejects_invalid_and_allows_valid() {
        for bad in [
            "", "a\\b", "a//b", ".", "..", "/a", "a/", "a/./b", "a/../b", "a\0b",
        ] {
            assert!(
                matches!(validate_vault_path(bad), Err(ExtError::Security(_))),
                "expected Security error for {bad:?}"
            );
        }
        assert!(validate_vault_path("a.md").is_ok());
        assert!(validate_vault_path("folder/note.md").is_ok());
    }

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
    async fn runtime_handle_new_and_drop_inside_tokio_do_not_panic() {
        let dir = tempfile::tempdir().unwrap();
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let host = Arc::new(AppExtHost::new(
            Arc::new(StubVault),
            Arc::new(ExtStorage::new(dir.path().to_path_buf())),
            Arc::new(AtomicBool::new(false)),
            ActiveNoteSlot::new(),
            ui_tx,
        ));
        let handle = ExtRuntimeHandle::new(host).unwrap();
        drop(handle);
    }

    #[tokio::test]
    async fn http_303_preserves_head_and_blocks_file_redirect() {
        let policy = HttpPolicy {
            enabled: true,
            allow_private_ips: true,
        };

        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        let (method_tx, method_rx) = tokio::sync::oneshot::channel();
        let target_task = tokio::spawn(async move {
            let (mut stream, _) = target_listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            let req_line = String::from_utf8_lossy(&buf[..n])
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            let _ = method_tx.send(req_line);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        });

        let redir_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redir_addr = redir_listener.local_addr().unwrap();
        let redir_task = tokio::spawn(async move {
            let (mut stream, _) = redir_listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 303 See Other\r\nLocation: http://{target_addr}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let mut head_req = make_req(&format!("http://{redir_addr}/start"));
        head_req.method = "HEAD".into();
        let resp = policy.execute(head_req).await.unwrap();
        assert_eq!(resp.status, 200);
        redir_task.await.unwrap();
        target_task.await.unwrap();
        let req_line = method_rx.await.unwrap();
        assert!(
            req_line.starts_with("HEAD /final"),
            "expected HEAD preserved on 303, got: {req_line}"
        );

        let file_redir_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let file_redir_addr = file_redir_listener.local_addr().unwrap();
        let file_redir_task = tokio::spawn(async move {
            let (mut stream, _) = file_redir_listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let resp = "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let err = policy
            .execute(make_req(&format!("http://{file_redir_addr}/start")))
            .await
            .unwrap_err();
        file_redir_task.await.unwrap();
        assert!(
            matches!(err, ExtError::Security(_)),
            "expected Security error for file:// redirect, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn http_streams_localhost_response_and_enforces_body_cap() {
        let dir = tempfile::tempdir().unwrap();
        let (ok_url, ok_task) = spawn_http_server(
            "200 OK",
            "application/json",
            br#"{"ok":true,"value":42}"#.to_vec(),
        )
        .await;
        let (big_url, big_task) = spawn_http_server(
            "200 OK",
            "text/plain",
            vec![b'x'; MAX_HTTP_RESPONSE_BYTES + 1024],
        )
        .await;

        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let host = Arc::new(
            AppExtHost::new(
                Arc::new(StubVault),
                Arc::new(ExtStorage::new(dir.path().to_path_buf())),
                Arc::new(AtomicBool::new(true)),
                ActiveNoteSlot::new(),
                ui_tx,
            )
            .with_allow_private_ips(true),
        );
        let rt = ExtRuntime::new(host).await.unwrap();
        let src = format!(
            r#"
import {{ defineConfig, Http, Storage }} from "rnote";
export default defineConfig((app) => {{
  app.command("fetch", function* () {{
    const http = yield* Http;
    const storage = yield* Storage;
    const data = yield* http.json("{ok_url}/data");
    yield* storage.set("fetched", data);
  }});
  app.command("fetchBig", function* () {{
    const http = yield* Http;
    yield* http.request("{big_url}/big");
  }});
}});
"#
        );
        rt.reload_from_source(&src, None).await.unwrap();
        rt.run_command("fetch", "a.md", Duration::from_secs(5))
            .await
            .unwrap();
        ok_task.await.unwrap();

        let storage = ExtStorage::new(dir.path().to_path_buf());
        assert_eq!(
            storage.get("fetched".into()).await.unwrap(),
            Some(json!({ "ok": true, "value": 42 }))
        );

        let err = rt
            .run_command("fetchBig", "a.md", Duration::from_secs(5))
            .await
            .unwrap_err();
        big_task.await.unwrap();
        assert!(
            err.to_string().contains("exceeds") || err.to_string().contains("limit"),
            "got: {err}"
        );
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

    #[tokio::test]
    async fn ui_commands_and_active_note_flow_through_ext_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let active = ActiveNoteSlot::new();
        active.set(Some("Daily/2026-12-21.md".into()));
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let host = Arc::new(AppExtHost::new(
            Arc::new(StubVault),
            Arc::new(ExtStorage::new(dir.path().to_path_buf())),
            Arc::new(AtomicBool::new(false)),
            active.clone(),
            ui_tx,
        ));
        let rt = ExtRuntime::new(host).await.unwrap();
        let src = r#"
import { defineConfig, Editor, Ui, Storage } from "rnote";
export default defineConfig((app) => {
  app.command("roundtrip", function* () {
    const editor = yield* Editor;
    const ui = yield* Ui;
    const storage = yield* Storage;
    const current = yield* editor.activeNote();
    yield* editor.insert(`from:${current}`);
    yield* editor.open("Inbox/next.md");
    yield* ui.notice("done");
    yield* storage.set("last", current);
    const saved = yield* storage.get("last");
    if (saved !== current) {
      throw new Error(`mismatch: ${saved}`);
    }
  });
});
"#;
        rt.reload_from_source(src, None).await.unwrap();
        rt.run_command("roundtrip", "Daily/2026-12-21.md", Duration::from_secs(5))
            .await
            .unwrap();

        let mut cmds = Vec::new();
        while let Ok(cmd) = ui_rx.try_recv() {
            cmds.push(cmd);
        }
        assert_eq!(
            cmds,
            vec![
                ExtUiCommand::InsertText("from:Daily/2026-12-21.md".into()),
                ExtUiCommand::OpenNote("Inbox/next.md".into()),
                ExtUiCommand::Notice("done".into()),
            ]
        );

        let disk = std::fs::read_to_string(dir.path().join(".rnote/ext-state.json")).unwrap();
        let parsed: Value = serde_json::from_str(&disk).unwrap();
        assert_eq!(parsed, json!({ "last": "Daily/2026-12-21.md" }));
    }
}
