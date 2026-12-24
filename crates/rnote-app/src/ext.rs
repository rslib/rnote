use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use reqwest::header::{
    AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HOST, HeaderMap, HeaderName, HeaderValue,
    LOCATION, PROXY_AUTHORIZATION,
};
use reqwest::{Method, Url};
use rnote_client::proto::{ErrorKind, Op};
use rnote_core::Hash;
use rnote_core::config::is_extension_module_source;
use rnote_ext::{
    ExtError, ExtHost, ExtRuntime, HostFuture, HttpRequest, HttpResponse, ModuleFiles,
    ModuleSource, WorkspaceAction,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::runtime::{Handle, Runtime};
use tokio::sync::{Mutex, mpsc};

use crate::engine::{Engine, EngineError, NoteText, Written};
use crate::paths::NoteList;

pub const MAX_NOTICE_BYTES: usize = 1024;
pub const MAX_INSERT_BYTES: usize = 256 * 1024;
pub const MAX_PANE_ID_BYTES: usize = 128;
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
const EXTENSIONS_DIR: &str = "extensions";
const EXT_CONFIG_FILE: &str = "config.ts";
const MANIFEST_FILE: &str = "manifest.json";
const RNOTE_DTS_FILE: &str = "rnote.d.ts";
const TSCONFIG_FILE: &str = "tsconfig.json";
const EXT_STATE_FILE: &str = "ext-state.json";
const EXT_STATE_LOCK_FILE: &str = "ext-state.json.lock";
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
pub const MAX_MODULE_BYTES: usize = 1024 * 1024;
const MAX_VAULT_SCRIPTS: usize = 1000;
const MAX_VAULT_SCRIPT_BYTES: usize = 16 * 1024 * 1024;
const LOCK_TRIES: usize = 20;
/// How many versions of a vault's code stay allowed.
const MAX_ALLOWED_CODE: usize = 5000;
/// The folder in `.rnote` with the code that blocks and extensions share.
const LIB_DIR: &str = "lib";
const EXT_SCRIPT_EXTS: &[&str] = &["ts", "mts", "mjs", "js"];
const EXT_WATCH_COALESCE: Duration = Duration::from_millis(60);
const DEFAULT_TSCONFIG_JSON: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "noEmit": true,
    "strict": true,
    "paths": {
      "rnote": ["./rnote.d.ts"]
    }
  },
  "include": ["./**/*.ts", "./**/*.mts"]
}
"#;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtUiCommand {
    OpenNote(String),
    InsertText(String),
    Notice(String),
    Workspace(WorkspaceAction),
}

/// Thread-safe handle to the currently active note path in the UI.
#[derive(Debug, Clone, Default)]
pub struct ActiveNoteSlot(Arc<std::sync::RwLock<Option<String>>>);

impl ActiveNoteSlot {
    #[cfg(test)]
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

/// Thread-safe handle to the current workspace pane and panel snapshot in the UI.
#[derive(Debug, Clone)]
pub struct WorkspaceStateSlot(Arc<std::sync::RwLock<Value>>);

impl Default for WorkspaceStateSlot {
    fn default() -> Self {
        Self(Arc::new(std::sync::RwLock::new(json!({
            "panes": [],
            "sidebarOpen": false,
            "rightPanelOpen": false,
        }))))
    }
}

impl WorkspaceStateSlot {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, state: Value) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = state;
    }

    pub fn get(&self) -> Value {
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
    /// Weak, so the extension runtime's thread never drops the engine and its runtime.
    engine: Weak<Engine>,
    vault_name: Arc<OnceLock<String>>,
}

impl EngineVaultBackend {
    /// `vault_name` may be set later, once the engine has opened the vault.
    pub fn new(engine: &Arc<Engine>, vault_name: Arc<OnceLock<String>>) -> Self {
        Self {
            engine: Arc::downgrade(engine),
            vault_name,
        }
    }

    /// Sends `op`; the reply's future holds no engine.
    fn call<T>(&self, op: Op) -> impl Future<Output = Result<T, ExtError>> + use<T>
    where
        T: serde::de::DeserializeOwned + Send + 'static,
    {
        let sent = self.vault().and_then(|vault| {
            let engine = self
                .engine
                .upgrade()
                .ok_or_else(|| ExtError::Host("the engine is gone".into()))?;
            Ok(engine.call::<T>(Some(&vault), op))
        });
        async move { sent?.await.map_err(map_engine_err) }
    }

    fn vault(&self) -> Result<String, ExtError> {
        self.vault_name
            .get()
            .cloned()
            .ok_or_else(|| ExtError::Host("the vault is not open yet".into()))
    }
}

pub(crate) fn validate_vault_path(path: &str) -> Result<(), ExtError> {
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
        Box::pin(async move {
            validate_vault_path(&path)?;
            let note: NoteText = self.call(Op::Read { path }).await?;
            Ok(note.text)
        })
    }

    fn write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_vault_path(&path)?;
            let note: NoteText = self.call(Op::Read { path: path.clone() }).await?;
            let op = Op::Write {
                path,
                base: note.hash,
                text,
                reason: Some("extension".into()),
                lossy: false,
            };
            let _: Written = self.call(op).await?;
            Ok(())
        })
    }

    fn create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_vault_path(&path)?;
            let op = Op::Create {
                path,
                text,
                reason: Some("extension".into()),
            };
            let _: Written = self.call(op).await?;
            Ok(())
        })
    }

    fn list(&self, folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        Box::pin(async move {
            let folder = folder.unwrap_or_default();
            if !folder.is_empty() {
                validate_vault_path(&folder)?;
            }
            let list: NoteList = self.call(Op::List { folder }).await?;
            Ok(list.0.iter().map(str::to_string).collect())
        })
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
            if !folder.is_empty() {
                validate_vault_path(&folder)?;
            }
            let list: NoteList = self.call(Op::List { folder }).await?;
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

    let root_file = match File::open(vault_root) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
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

    let open = || {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_NONBLOCK;
        openat_nofollow(dir, name, flags, 0o600)
    };
    // macOS can answer ENOENT while another thread creates the same file.
    let mut fd = open();
    for _ in 0..LOCK_TRIES {
        match &fd {
            Err(e) if e.kind() == io::ErrorKind::NotFound => fd = open(),
            _ => break,
        }
    }
    let fd = fd.map_err(|e| {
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
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ExtError> {
    let fd = match openat_nofollow(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
        Ok(fd) => fd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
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
    if meta.len() > max_bytes as u64 {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    let mut buf = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ExtError::Io(e.to_string()))?;
    if buf.len() > max_bytes {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    Ok(Some(buf))
}

#[cfg(unix)]
fn read_nested_file_capped_in_dir(
    dir: &std::os::fd::OwnedFd,
    rel_path: &str,
    display_name: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ExtError> {
    let parts: Vec<&str> = rel_path.split('/').collect();
    let Some((last, parents)) = parts.split_last() else {
        return Err(ExtError::Security(format!("invalid path: {rel_path}")));
    };
    let mut current: Option<std::os::fd::OwnedFd> = None;
    for part in parents {
        let base = current.as_ref().unwrap_or(dir);
        let next = match openat_nofollow(base, part, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
            Ok(fd) => fd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
                return Err(ExtError::Security(format!(
                    "refusing symlink or non-directory in {display_name}"
                )));
            }
            Err(err) => return Err(ExtError::Io(err.to_string())),
        };
        current = Some(next);
    }
    let base = current.as_ref().unwrap_or(dir);
    read_file_capped_in_dir(base, last, display_name, max_bytes)
}

fn read_regular_file_capped(
    path: &Path,
    display_name: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ExtError> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
    let meta = file.metadata().map_err(|e| ExtError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(ExtError::Security(format!(
            "{display_name} is not a regular file"
        )));
    }
    if meta.len() > max_bytes as u64 {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    let mut buf = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ExtError::Io(e.to_string()))?;
    if buf.len() > max_bytes {
        return Err(ExtError::Host(format!(
            "{display_name} exceeds {max_bytes} bytes"
        )));
    }
    Ok(Some(buf))
}

pub fn default_config_dir() -> Option<PathBuf> {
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
    Some(base.join("rnote"))
}

/// Extension modules discovered across global and vault directories in override order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredExtensions {
    pub modules: Vec<ModuleSource>,
    /// The hash of `scripts`.
    pub vault_code: Option<Hash>,
    /// Every script in `.rnote`, when the vault has an extension or a file in `lib`.
    pub scripts: Option<Arc<ModuleFiles>>,
    /// How many of `modules` are the user's own, not the vault's. They come first.
    pub global: usize,
    /// Covers all text of the vault's scripts, but not what the user's own ones import.
    pub fingerprint: u64,
    pub has_vault_ext: bool,
}

impl DiscoveredExtensions {
    /// Leaves out the vault's own scripts.
    pub fn hold_vault_code(&mut self) {
        self.modules.truncate(self.global);
        self.scripts = None;
        self.fingerprint = fingerprint_modules(&self.modules, None);
    }
}

#[derive(Debug, Deserialize)]
struct ExtManifestFile {
    entry: Option<String>,
    enabled: Option<bool>,
}

fn is_ext_script_name(name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".d.ts") || lower.ends_with(".d.mts") {
        return false;
    }
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            EXT_SCRIPT_EXTS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn sorted_dir_names(dir: &Path) -> Result<Vec<String>, ExtError> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
    let mut names = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| ExtError::Io(e.to_string()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        names.push(name);
    }
    names.sort();
    Ok(names)
}

fn parse_manifest(bytes: &[u8], display: &str) -> Result<ExtManifestFile, ExtError> {
    serde_json::from_slice(bytes).map_err(|e| ExtError::Io(format!("invalid {display}: {e}")))
}

fn decode_utf8(bytes: Vec<u8>, display: &str) -> Result<String, ExtError> {
    String::from_utf8(bytes).map_err(|e| ExtError::Io(format!("invalid UTF-8 in {display}: {e}")))
}

fn resolve_manifest_entry(
    manifest: Option<ExtManifestFile>,
) -> Result<(bool, Option<String>), ExtError> {
    let Some(manifest) = manifest else {
        return Ok((true, None));
    };
    if manifest.enabled == Some(false) {
        return Ok((false, None));
    }
    if let Some(entry) = manifest.entry {
        validate_vault_path(&entry)?;
        return Ok((true, Some(entry)));
    }
    Ok((true, None))
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn fingerprint_modules(modules: &[ModuleSource], vault_code: Option<&Hash>) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    if let Some(code) = vault_code {
        fnv1a_update(&mut hash, code.to_string().as_bytes());
    }
    fnv1a_update(&mut hash, &(modules.len() as u64).to_le_bytes());
    for m in modules {
        fnv1a_update(&mut hash, &(m.name.len() as u64).to_le_bytes());
        fnv1a_update(&mut hash, m.name.as_bytes());
        let base = m
            .base_dir
            .as_ref()
            .map(|p| p.as_os_str().as_encoded_bytes())
            .unwrap_or_default();
        fnv1a_update(&mut hash, &(base.len() as u64).to_le_bytes());
        fnv1a_update(&mut hash, base);
        fnv1a_update(&mut hash, &(m.source.len() as u64).to_le_bytes());
        fnv1a_update(&mut hash, m.source.as_bytes());
    }
    hash
}

fn discover_global_dir(global_dir: &Path, out: &mut Vec<ModuleSource>) -> Result<(), ExtError> {
    let ext_dir = global_dir.join(EXTENSIONS_DIR);
    for name in sorted_dir_names(&ext_dir)? {
        if name.starts_with('.') {
            continue;
        }
        let path = ext_dir.join(&name);
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            if !is_ext_script_name(&name) {
                continue;
            }
            let display = format!("global:{EXTENSIONS_DIR}/{name}");
            if let Some(bytes) = read_regular_file_capped(&path, &display, MAX_MODULE_BYTES)? {
                out.push(ModuleSource {
                    name,
                    source: decode_utf8(bytes, &display)?,
                    base_dir: Some(ext_dir.clone()),
                    files: None,
                });
            }
        } else if meta.is_dir() {
            let manifest_path = path.join(MANIFEST_FILE);
            let manifest_display = format!("global:{EXTENSIONS_DIR}/{name}/{MANIFEST_FILE}");
            let manifest =
                read_regular_file_capped(&manifest_path, &manifest_display, MAX_MANIFEST_BYTES)?
                    .map(|b| parse_manifest(&b, &manifest_display))
                    .transpose()?;
            let (enabled, explicit_entry) = resolve_manifest_entry(manifest)?;
            if !enabled {
                continue;
            }
            let candidates: Vec<&str> = match explicit_entry.as_deref() {
                Some(entry) => vec![entry],
                None => vec!["index.ts", "index.js"],
            };
            for entry in candidates {
                let entry_path = path.join(entry);
                let display = format!("global:{EXTENSIONS_DIR}/{name}/{entry}");
                if let Some(bytes) =
                    read_regular_file_capped(&entry_path, &display, MAX_MODULE_BYTES)?
                {
                    out.push(ModuleSource {
                        name: entry.to_string(),
                        source: decode_utf8(bytes, &display)?,
                        base_dir: Some(path),
                        files: None,
                    });
                    break;
                }
            }
        }
    }

    let config_path = global_dir.join(EXT_CONFIG_FILE);
    let config_display = format!("global:{EXT_CONFIG_FILE}");
    if let Some(bytes) = read_regular_file_capped(&config_path, &config_display, MAX_MODULE_BYTES)?
    {
        let source = decode_utf8(bytes, &config_display)?;
        if is_extension_module_source(&source) {
            out.push(ModuleSource {
                name: EXT_CONFIG_FILE.into(),
                source,
                base_dir: Some(global_dir.to_path_buf()),
                files: None,
            });
        }
    }
    Ok(())
}

#[cfg(unix)]
fn discover_vault_dir(vault_root: &Path, out: &mut Vec<ModuleSource>) -> Result<bool, ExtError> {
    let Some(rnote_fd) = open_rnote_dir_nofollow(vault_root, false)? else {
        return Ok(false);
    };
    let rnote_path = vault_root.join(RNOTE_DIR);
    let mut found = false;

    let ext_fd = match openat_nofollow(
        &rnote_fd,
        EXTENSIONS_DIR,
        libc::O_RDONLY | libc::O_DIRECTORY,
        0,
    ) {
        Ok(fd) => Some(fd),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            return Err(ExtError::Security(format!(
                "refusing non-directory or symlink {RNOTE_DIR}/{EXTENSIONS_DIR}"
            )));
        }
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };

    if let Some(ext_fd) = ext_fd {
        let ext_dir = rnote_path.join(EXTENSIONS_DIR);
        for name in sorted_dir_names(&ext_dir)? {
            if name.starts_with('.') {
                continue;
            }
            if is_symlink_in_dir(&ext_fd, &name).map_err(|e| ExtError::Io(e.to_string()))? {
                return Err(ExtError::Security(format!(
                    "refusing symlink {RNOTE_DIR}/{EXTENSIONS_DIR}/{name}"
                )));
            }
            let entry_path = ext_dir.join(&name);
            let meta = match fs::symlink_metadata(&entry_path) {
                Ok(m) => m,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
            if meta.is_file() {
                if !is_ext_script_name(&name) {
                    continue;
                }
                let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}");
                if let Some(bytes) =
                    read_file_capped_in_dir(&ext_fd, &name, &display, MAX_MODULE_BYTES)?
                {
                    out.push(ModuleSource {
                        name,
                        source: decode_utf8(bytes, &display)?,
                        base_dir: Some(ext_dir.clone()),
                        files: None,
                    });
                    found = true;
                }
            } else if meta.is_dir() {
                let plugin_fd = match openat_nofollow(
                    &ext_fd,
                    &name,
                    libc::O_RDONLY | libc::O_DIRECTORY,
                    0,
                ) {
                    Ok(fd) => fd,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
                        return Err(ExtError::Security(format!(
                            "refusing symlink or non-directory {RNOTE_DIR}/{EXTENSIONS_DIR}/{name}"
                        )));
                    }
                    Err(err) => return Err(ExtError::Io(err.to_string())),
                };
                let manifest_display =
                    format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{MANIFEST_FILE}");
                let manifest = read_file_capped_in_dir(
                    &plugin_fd,
                    MANIFEST_FILE,
                    &manifest_display,
                    MAX_MANIFEST_BYTES,
                )?
                .map(|b| parse_manifest(&b, &manifest_display))
                .transpose()?;
                let (enabled, explicit_entry) = resolve_manifest_entry(manifest)?;
                if !enabled {
                    continue;
                }
                let candidates: Vec<&str> = match explicit_entry.as_deref() {
                    Some(entry) => vec![entry],
                    None => vec!["index.ts", "index.js"],
                };
                for entry in candidates {
                    let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{entry}");
                    let bytes = if entry.contains('/') {
                        read_nested_file_capped_in_dir(
                            &plugin_fd,
                            entry,
                            &display,
                            MAX_MODULE_BYTES,
                        )?
                    } else {
                        read_file_capped_in_dir(&plugin_fd, entry, &display, MAX_MODULE_BYTES)?
                    };
                    if let Some(bytes) = bytes {
                        out.push(ModuleSource {
                            name: entry.to_string(),
                            source: decode_utf8(bytes, &display)?,
                            base_dir: Some(entry_path),
                            files: None,
                        });
                        found = true;
                        break;
                    }
                }
            }
        }
    }

    let config_display = format!("{RNOTE_DIR}/{EXT_CONFIG_FILE}");
    if let Some(bytes) = read_file_capped_in_dir(
        &rnote_fd,
        EXT_CONFIG_FILE,
        &config_display,
        MAX_MODULE_BYTES,
    )? {
        let source = decode_utf8(bytes, &config_display)?;
        if is_extension_module_source(&source) {
            out.push(ModuleSource {
                name: EXT_CONFIG_FILE.into(),
                source,
                base_dir: Some(rnote_path),
                files: None,
            });
            found = true;
        }
    }
    Ok(found)
}

#[cfg(not(unix))]
fn discover_vault_dir(vault_root: &Path, out: &mut Vec<ModuleSource>) -> Result<bool, ExtError> {
    let rnote_path = vault_root.join(RNOTE_DIR);
    let ext_dir = rnote_path.join(EXTENSIONS_DIR);
    let mut found = false;
    for name in sorted_dir_names(&ext_dir)? {
        if name.starts_with('.') {
            continue;
        }
        let path = ext_dir.join(&name);
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            if !is_ext_script_name(&name) {
                continue;
            }
            let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}");
            if let Some(bytes) = read_regular_file_capped(&path, &display, MAX_MODULE_BYTES)? {
                out.push(ModuleSource {
                    name,
                    source: decode_utf8(bytes, &display)?,
                    base_dir: Some(ext_dir.clone()),
                    files: None,
                });
                found = true;
            }
        } else if meta.is_dir() {
            let manifest_display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{MANIFEST_FILE}");
            let manifest = read_regular_file_capped(
                &path.join(MANIFEST_FILE),
                &manifest_display,
                MAX_MANIFEST_BYTES,
            )?
            .map(|b| parse_manifest(&b, &manifest_display))
            .transpose()?;
            let (enabled, explicit_entry) = resolve_manifest_entry(manifest)?;
            if !enabled {
                continue;
            }
            let candidates: Vec<&str> = match explicit_entry.as_deref() {
                Some(entry) => vec![entry],
                None => vec!["index.ts", "index.js"],
            };
            for entry in candidates {
                let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{entry}");
                if let Some(bytes) =
                    read_regular_file_capped(&path.join(entry), &display, MAX_MODULE_BYTES)?
                {
                    out.push(ModuleSource {
                        name: entry.to_string(),
                        source: decode_utf8(bytes, &display)?,
                        base_dir: Some(path),
                        files: None,
                    });
                    found = true;
                    break;
                }
            }
        }
    }
    let config_display = format!("{RNOTE_DIR}/{EXT_CONFIG_FILE}");
    if let Some(bytes) = read_regular_file_capped(
        &rnote_path.join(EXT_CONFIG_FILE),
        &config_display,
        MAX_MODULE_BYTES,
    )? {
        let source = decode_utf8(bytes, &config_display)?;
        if is_extension_module_source(&source) {
            out.push(ModuleSource {
                name: EXT_CONFIG_FILE.into(),
                source,
                base_dir: Some(rnote_path),
                files: None,
            });
            found = true;
        }
    }
    Ok(found)
}

/// Reads every script under `.rnote` into memory, without symlinks, dot folders and
/// `node_modules`. A plain settings `config.ts` is not a script.
fn read_vault_scripts(vault_root: &Path) -> Result<ModuleFiles, ExtError> {
    let rnote_path = vault_root.join(RNOTE_DIR);
    #[cfg(unix)]
    let Some(rnote_fd) = open_rnote_dir_nofollow(vault_root, false)? else {
        return Ok(ModuleFiles::default());
    };
    let mut out = BTreeMap::new();
    let mut total = 0;
    let mut dirs = vec![String::new()];
    while let Some(dir) = dirs.pop() {
        for name in sorted_dir_names(&rnote_path.join(&dir))? {
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let rel = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            let path = rnote_path.join(&rel);
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                dirs.push(rel);
                continue;
            }
            if !meta.is_file() || !is_importable(&path) || meta.len() > MAX_MODULE_BYTES as u64 {
                continue;
            }
            let display = format!("{RNOTE_DIR}/{rel}");
            #[cfg(unix)]
            let bytes =
                read_nested_file_capped_in_dir(&rnote_fd, &rel, &display, MAX_MODULE_BYTES)?;
            #[cfg(not(unix))]
            let bytes = read_regular_file_capped(&path, &display, MAX_MODULE_BYTES)?;
            let Some(Ok(source)) = bytes.map(String::from_utf8) else {
                continue;
            };
            if rel == EXT_CONFIG_FILE && !is_extension_module_source(&source) {
                continue;
            }
            total += source.len();
            if out.len() == MAX_VAULT_SCRIPTS || total > MAX_VAULT_SCRIPT_BYTES {
                return Err(ExtError::Host(format!(
                    "{RNOTE_DIR} has more than {MAX_VAULT_SCRIPTS} scripts or {MAX_VAULT_SCRIPT_BYTES} bytes of them"
                )));
            }
            out.insert(path, source);
        }
    }
    Ok(ModuleFiles {
        lib: rnote_path.join(LIB_DIR),
        files: out,
    })
}

fn is_importable(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        EXT_SCRIPT_EXTS
            .iter()
            .chain(&["tsx"])
            .any(|allowed| e.eq_ignore_ascii_case(allowed))
    }) && !path.ends_with(RNOTE_DTS_FILE)
}

/// One hash over the paths inside the vault and the text of `scripts`.
fn hash_scripts(vault_root: &Path, scripts: &ModuleFiles) -> Hash {
    let mut bytes = Vec::new();
    for (path, source) in &scripts.files {
        let rel = path.strip_prefix(vault_root).unwrap_or(path);
        for part in [rel.as_os_str().as_encoded_bytes(), source.as_bytes()] {
            bytes.extend_from_slice(&(part.len() as u64).to_le_bytes());
            bytes.extend_from_slice(part);
        }
    }
    rnote_core::hash(&bytes)
}

/// Discovers global and vault extension modules in override order.
///
/// Later entries override earlier ones: global extensions, global `config.ts`,
/// vault `.rnote/extensions`, then vault `.rnote/config.ts`. Vault symlinks are refused.
pub fn discover_extensions(
    vault_root: &Path,
    global_dir: Option<&Path>,
) -> Result<DiscoveredExtensions, ExtError> {
    let mut modules = Vec::new();
    if let Some(global_dir) = global_dir {
        discover_global_dir(global_dir, &mut modules)?;
    }
    let global = modules.len();
    let has_vault_ext = discover_vault_dir(vault_root, &mut modules)?;
    let mut vault_code = None;
    let mut kept = None;
    let has_lib = fs::symlink_metadata(vault_root.join(RNOTE_DIR).join(LIB_DIR))
        .is_ok_and(|meta| meta.is_dir());
    if has_vault_ext || has_lib {
        let scripts = Arc::new(read_vault_scripts(vault_root)?);
        vault_code = Some(hash_scripts(vault_root, &scripts));
        // The hash covers these bytes, so the modules take their text from them too.
        for m in &mut modules[global..] {
            let path = m.base_dir.clone().unwrap_or_default().join(&m.name);
            m.source = scripts.files.get(&path).cloned().ok_or_else(|| {
                ExtError::Io(format!(
                    "{} changed while it was read, or is in `node_modules` or a dot folder",
                    path.display()
                ))
            })?;
            m.files = Some(scripts.clone());
        }
        kept = Some(scripts);
    }
    let fingerprint = fingerprint_modules(&modules, vault_code.as_ref());
    Ok(DiscoveredExtensions {
        modules,
        vault_code,
        scripts: kept,
        global,
        fingerprint,
        has_vault_ext,
    })
}

/// Ensures `.rnote/rnote.d.ts` matches the bundled types and creates `.rnote/tsconfig.json` if missing.
pub fn ensure_vault_ext_types(vault_root: &Path) -> Result<(), ExtError> {
    let dts_bytes = rnote_ext::RNOTE_DTS.as_bytes();
    #[cfg(unix)]
    {
        let dir_fd = open_rnote_dir_nofollow(vault_root, true)?
            .ok_or_else(|| ExtError::Io(format!("cannot open {RNOTE_DIR}")))?;
        let existing_dts = read_file_capped_in_dir(
            &dir_fd,
            RNOTE_DTS_FILE,
            &format!("{RNOTE_DIR}/{RNOTE_DTS_FILE}"),
            MAX_MODULE_BYTES,
        )?;
        if existing_dts.as_deref() != Some(dts_bytes) {
            write_file_atomic_in_dir(&dir_fd, RNOTE_DTS_FILE, "rnote-dts", dts_bytes)?;
        }
        if is_symlink_in_dir(&dir_fd, TSCONFIG_FILE).map_err(|e| ExtError::Io(e.to_string()))? {
            return Err(ExtError::Security(format!(
                "refusing symlink {RNOTE_DIR}/{TSCONFIG_FILE}"
            )));
        }
        let tsconfig_exists =
            match openat_nofollow(&dir_fd, TSCONFIG_FILE, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
                Ok(_) => true,
                Err(err) if err.kind() == io::ErrorKind::NotFound => false,
                Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                    return Err(ExtError::Security(format!(
                        "refusing symlink {RNOTE_DIR}/{TSCONFIG_FILE}"
                    )));
                }
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
        if !tsconfig_exists {
            write_file_atomic_in_dir(
                &dir_fd,
                TSCONFIG_FILE,
                "tsconfig",
                DEFAULT_TSCONFIG_JSON.as_bytes(),
            )?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let dir = vault_root.join(RNOTE_DIR);
        fs::create_dir_all(&dir).map_err(|e| ExtError::Io(e.to_string()))?;
        let dts_path = dir.join(RNOTE_DTS_FILE);
        if fs::read(&dts_path).ok().as_deref() != Some(dts_bytes) {
            fs::write(&dts_path, dts_bytes).map_err(|e| ExtError::Io(e.to_string()))?;
        }
        let tsconfig_path = dir.join(TSCONFIG_FILE);
        if !tsconfig_path.exists() {
            fs::write(&tsconfig_path, DEFAULT_TSCONFIG_JSON.as_bytes())
                .map_err(|e| ExtError::Io(e.to_string()))?;
        }
        Ok(())
    }
}

fn is_ignored_watch_name(name: &str) -> bool {
    matches!(
        name,
        RNOTE_DTS_FILE
            | TSCONFIG_FILE
            | EXT_STATE_FILE
            | "trusted-vaults.json"
            | "trusted-code.json"
    ) || name.ends_with(".lock")
        || name.ends_with(".tmp")
}

fn is_relevant_ext_path(
    path: &Path,
    rnote_root: &Path,
    global_root: Option<&Path>,
    watching_rnote: bool,
    watching_global: bool,
) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if is_ignored_watch_name(name) {
        return false;
    }
    if path == rnote_root {
        return !watching_rnote;
    }
    if let Some(g) = global_root
        && path == g
    {
        return !watching_global;
    }
    let in_rnote = path.starts_with(rnote_root);
    let in_global = global_root.is_some_and(|g| path.starts_with(g));
    if !in_rnote && !in_global {
        return false;
    }
    if name == MANIFEST_FILE || name == EXTENSIONS_DIR {
        return true;
    }
    if is_ext_script_name(name) || is_importable(path) {
        return true;
    }
    if let Some(parent) = path.parent() {
        let rnote_ext = rnote_root.join(EXTENSIONS_DIR);
        let global_ext = global_root.map(|g| g.join(EXTENSIONS_DIR));
        if parent == rnote_ext || global_ext.as_deref() == Some(parent) {
            return !name.starts_with('.');
        }
    }
    false
}

/// Kernel push watcher for vault and global extension files with burst coalescing.
pub struct ExtWatcher {
    _watcher: notify::RecommendedWatcher,
    watching_rnote: bool,
    watching_global: bool,
}

impl ExtWatcher {
    pub fn start(
        vault_root: &Path,
        global_dir: Option<&Path>,
    ) -> Result<(Self, mpsc::Receiver<()>), ExtError> {
        use notify::{RecursiveMode, Watcher};

        let rnote_dir = vault_root.join(RNOTE_DIR);
        let watching_rnote = fs::symlink_metadata(&rnote_dir)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        let watching_global =
            global_dir.is_some_and(|g| fs::metadata(g).map(|m| m.is_dir()).unwrap_or(false));
        let rnote_root = fs::canonicalize(vault_root)
            .unwrap_or_else(|_| vault_root.to_path_buf())
            .join(RNOTE_DIR);
        let global_root = global_dir.map(|g| {
            fs::canonicalize(g).unwrap_or_else(|_| {
                if let (Some(parent), Some(name)) = (g.parent(), g.file_name())
                    && let Ok(canon_parent) = fs::canonicalize(parent)
                {
                    return canon_parent.join(name);
                }
                g.to_path_buf()
            })
        });

        let (raw_tx, raw_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (tx, rx) = mpsc::channel::<()>(1);
        let filter_rnote = rnote_root.clone();
        let filter_global = global_root.clone();
        let mut watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            let Ok(ev) = ev else {
                return;
            };
            if ev.kind.is_access() {
                return;
            }
            if ev.paths.iter().any(|p| {
                is_relevant_ext_path(
                    p,
                    &filter_rnote,
                    filter_global.as_deref(),
                    watching_rnote,
                    watching_global,
                )
            }) {
                let _ = raw_tx.try_send(());
            }
        })
        .map_err(|e| ExtError::Io(e.to_string()))?;

        if watching_rnote {
            watcher
                .watch(&rnote_dir, RecursiveMode::Recursive)
                .map_err(|e| ExtError::Io(e.to_string()))?;
        } else {
            watcher
                .watch(vault_root, RecursiveMode::NonRecursive)
                .map_err(|e| ExtError::Io(e.to_string()))?;
        }
        if let Some(g) = global_dir {
            if watching_global {
                let _ = watcher.watch(g, RecursiveMode::Recursive);
            } else if let Some(ancestor) = g
                .ancestors()
                .skip(1)
                .find(|p| !p.as_os_str().is_empty() && p.is_dir())
            {
                let _ = watcher.watch(ancestor, RecursiveMode::NonRecursive);
            }
        }

        // Wait in the OS without polling when idle; coalesce bursts after an event arrives.
        std::thread::Builder::new()
            .name("rnote-ext-watch".into())
            .spawn(move || {
                while raw_rx.recv().is_ok() {
                    let deadline = Instant::now() + EXT_WATCH_COALESCE;
                    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                        match raw_rx.recv_timeout(remaining) {
                            Ok(()) => {}
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    while raw_rx.try_recv().is_ok() {}
                    if tx.try_send(()).is_err() && tx.is_closed() {
                        return;
                    }
                }
            })
            .map_err(|e| ExtError::Io(e.to_string()))?;

        Ok((
            Self {
                _watcher: watcher,
                watching_rnote,
                watching_global,
            },
            rx,
        ))
    }

    pub fn watching_rnote(&self) -> bool {
        self.watching_rnote
    }

    pub fn watching_global(&self) -> bool {
        self.watching_global
    }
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

/// A small JSON file in the config folder that several windows and apps share.
#[derive(Debug, Clone)]
struct JsonStore {
    path: PathBuf,
}

impl JsonStore {
    fn parent_and_name(&self) -> Result<(&Path, &str), ExtError> {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .zip(self.path.file_name().and_then(|n| n.to_str()))
            .ok_or_else(|| {
                ExtError::Io(format!("invalid trust store path: {}", self.path.display()))
            })
    }

    fn parse<T: DeserializeOwned + Default>(bytes: Option<Vec<u8>>) -> Result<T, ExtError> {
        bytes.map_or(Ok(T::default()), |b| {
            serde_json::from_slice(&b)
                .map_err(|e| ExtError::Io(format!("invalid trust store JSON: {e}")))
        })
    }

    fn load<T: DeserializeOwned + Default>(&self) -> Result<T, ExtError> {
        let (dir, name) = self.parent_and_name()?;
        let display = self.path.display().to_string();
        #[cfg(unix)]
        {
            let dir_file = match File::open(dir) {
                Ok(f) => f,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
            let dir_fd = std::os::fd::OwnedFd::from(dir_file);
            Self::parse(read_file_capped_in_dir(
                &dir_fd,
                name,
                &display,
                MAX_STORAGE_BYTES,
            )?)
        }
        #[cfg(not(unix))]
        {
            let _ = (dir, name);
            Self::parse(read_regular_file_capped(
                &self.path,
                &display,
                MAX_STORAGE_BYTES,
            )?)
        }
    }

    /// Reads the value again under the file's lock and saves it when `change` returns true.
    fn update<T: DeserializeOwned + Serialize + Default>(
        &self,
        change: impl FnOnce(&mut T) -> bool,
    ) -> Result<(), ExtError> {
        let (dir, name) = self.parent_and_name()?;
        fs::create_dir_all(dir).map_err(|e| ExtError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            let dir_file = File::open(dir).map_err(|e| ExtError::Io(e.to_string()))?;
            let dir_fd = std::os::fd::OwnedFd::from(dir_file);
            let _flock = lock_file_in_dir(&dir_fd, &format!("{name}.lock"))?;
            let display = self.path.display().to_string();
            let mut value = Self::parse(read_file_capped_in_dir(
                &dir_fd,
                name,
                &display,
                MAX_STORAGE_BYTES,
            )?)?;
            if !change(&mut value) {
                return Ok(());
            }
            let bytes = serde_json::to_vec(&value).map_err(|e| ExtError::Io(e.to_string()))?;
            write_file_atomic_in_dir(&dir_fd, name, "trust", &bytes)
        }
        #[cfg(not(unix))]
        {
            let _ = name;
            let mut value = self.load()?;
            if !change(&mut value) {
                return Ok(());
            }
            let bytes = serde_json::to_vec(&value).map_err(|e| ExtError::Io(e.to_string()))?;
            let tmp = dir.join(tmp_name("trust"));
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
    }
}

/// The key of a vault in the trust files: its real path.
fn vault_key(vault_root: &Path) -> Result<String, ExtError> {
    fs::canonicalize(vault_root)
        .map_err(|e| ExtError::Io(e.to_string()))?
        .into_os_string()
        .into_string()
        .map_err(|_| ExtError::Io("vault path is not valid UTF-8".into()))
}

/// Persistent allow-list of canonical vault roots granted network access.
#[derive(Debug, Clone)]
pub struct TrustStore(JsonStore);

impl TrustStore {
    pub fn new(path: PathBuf) -> Self {
        Self(JsonStore { path })
    }

    pub fn default_path() -> Option<PathBuf> {
        default_config_dir().map(|dir| dir.join("trusted-vaults.json"))
    }

    pub fn is_trusted(&self, vault_root: &Path) -> bool {
        let Ok(key) = vault_key(vault_root) else {
            return false;
        };
        self.0
            .load::<BTreeSet<String>>()
            .is_ok_and(|set| set.contains(&key))
    }

    pub fn trust(&self, vault_root: &Path) -> Result<(), ExtError> {
        let key = vault_key(vault_root)?;
        self.0.update(|set: &mut BTreeSet<String>| set.insert(key))
    }

    pub fn untrust(&self, vault_root: &Path) -> Result<(), ExtError> {
        let key = vault_key(vault_root)?;
        self.0.update(|set: &mut BTreeSet<String>| set.remove(&key))
    }
}

/// What the user allowed the scripts of one vault.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct CodeGrant {
    /// Every script of the vault may run, also after a change.
    always: bool,
    /// The versions that may run, oldest first.
    hashes: Vec<String>,
}

type CodeGrants = BTreeMap<String, CodeGrant>;

/// Which code of which vault may run. Code that is not here does not run.
#[derive(Debug, Clone, Default)]
pub struct CodeTrust {
    /// `None` keeps the answers for this session only.
    store: Option<JsonStore>,
    session: Arc<std::sync::Mutex<CodeGrants>>,
    /// Goes up when the answers that were read before count no more.
    epoch: Arc<AtomicU64>,
}

impl CodeTrust {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            store: path.map(|path| JsonStore { path }),
            session: Arc::default(),
            epoch: Arc::default(),
        }
    }

    pub fn default_path() -> Option<PathBuf> {
        default_config_dir().map(|dir| dir.join("trusted-code.json"))
    }

    pub fn allows(&self, vault_root: &Path, code: &Hash) -> bool {
        self.allows_any(vault_root, &[*code])
    }

    /// True when one of `codes` may run.
    pub fn allows_any(&self, vault_root: &Path, codes: &[Hash]) -> bool {
        let Ok(key) = vault_key(vault_root) else {
            return false;
        };
        let grant = match &self.store {
            Some(store) => store.load::<CodeGrants>().unwrap_or_default().remove(&key),
            None => self.session.lock().unwrap().get(&key).cloned(),
        };
        grant.is_some_and(|g| {
            let mut codes = codes.iter().map(Hash::to_string);
            g.always || codes.any(|code| g.hashes.contains(&code))
        })
    }

    /// Allows the version `code`.
    pub fn allow(&self, vault_root: &Path, code: &Hash) -> Result<(), ExtError> {
        self.allow_when(vault_root, code, |_| true)
    }

    /// The number that `follow` takes.
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// Makes each `follow` with an older `epoch` do nothing.
    pub fn end_epoch(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Allows `code` when one of `from` is still allowed. With no `from`, the user allowed it.
    /// Does nothing when the answers were taken back after `epoch`.
    pub fn follow(
        &self,
        vault_root: &Path,
        code: &Hash,
        from: Option<&[Hash]>,
        epoch: u64,
    ) -> Result<(), ExtError> {
        self.allow_when(vault_root, code, |g| {
            let is_there = |h: &Hash| g.hashes.contains(&h.to_string());
            self.epoch() == epoch && from.is_none_or(|from| from.iter().any(is_there))
        })
    }

    /// `when` runs under the lock of the file, so no other app can change the answers after it.
    fn allow_when(
        &self,
        vault_root: &Path,
        code: &Hash,
        when: impl FnOnce(&CodeGrant) -> bool,
    ) -> Result<(), ExtError> {
        let code = code.to_string();
        self.change(vault_root, |g| {
            if g.always || g.hashes.contains(&code) || !when(g) {
                return;
            }
            if g.hashes.len() >= MAX_ALLOWED_CODE {
                g.hashes.remove(0);
            }
            g.hashes.push(code);
        })
    }

    /// Allows all code of the vault, also after a change.
    pub fn allow_always(&self, vault_root: &Path) -> Result<(), ExtError> {
        self.change(vault_root, |g| g.always = true)
    }

    /// Takes back every answer for the vault.
    pub fn revoke(&self, vault_root: &Path) -> Result<(), ExtError> {
        self.end_epoch();
        self.change(vault_root, |g| *g = CodeGrant::default())
    }

    fn change(
        &self,
        vault_root: &Path,
        change: impl FnOnce(&mut CodeGrant),
    ) -> Result<(), ExtError> {
        let key = vault_key(vault_root)?;
        let edit = |grants: &mut CodeGrants| {
            let before = grants.get(&key).cloned().unwrap_or_default();
            let mut grant = before.clone();
            change(&mut grant);
            if grant == before {
                return false;
            }
            if grant == CodeGrant::default() {
                grants.remove(&key);
            } else {
                grants.insert(key, grant);
            }
            true
        };
        match &self.store {
            Some(store) => store.update(edit),
            None => {
                edit(&mut self.session.lock().unwrap());
                Ok(())
            }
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

fn validate_split_direction(dir: &str) -> Result<(), ExtError> {
    if matches!(dir, "right" | "down") {
        Ok(())
    } else {
        Err(ExtError::Host(format!(
            "invalid split direction \"{dir}\": expected \"right\" or \"down\""
        )))
    }
}

fn validate_focus_direction(dir: &str) -> Result<(), ExtError> {
    if matches!(dir, "left" | "right" | "up" | "down") {
        Ok(())
    } else {
        Err(ExtError::Host(format!(
            "invalid focus direction \"{dir}\": expected \"left\", \"right\", \"up\", or \"down\""
        )))
    }
}

fn validate_pane_id(id: &str) -> Result<(), ExtError> {
    if id.is_empty()
        || id.len() > MAX_PANE_ID_BYTES
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(ExtError::Host(format!(
            "invalid pane id \"{id}\": expected 1..={MAX_PANE_ID_BYTES} ASCII alphanumeric, '-', or '_' bytes"
        )));
    }
    Ok(())
}

pub(crate) fn validate_workspace_action(action: &WorkspaceAction) -> Result<(), ExtError> {
    match action {
        WorkspaceAction::OpenTab { path, split } => {
            validate_vault_path(path)?;
            if let Some(dir) = split.as_deref() {
                validate_split_direction(dir)?;
            }
            Ok(())
        }
        WorkspaceAction::CloseTab { path } => {
            if let Some(path) = path.as_deref() {
                validate_vault_path(path)?;
            }
            Ok(())
        }
        WorkspaceAction::Split { direction } => validate_split_direction(direction),
        WorkspaceAction::FocusPane { direction } => validate_focus_direction(direction),
        WorkspaceAction::ToggleSidebar { .. }
        | WorkspaceAction::ToggleRightPanel { .. }
        | WorkspaceAction::ToggleBottomPanel { .. } => Ok(()),
        WorkspaceAction::OpenPane { id, split } => {
            validate_pane_id(id)?;
            if let Some(dir) = split.as_deref() {
                validate_split_direction(dir)?;
            }
            Ok(())
        }
    }
}

/// Host implementation connecting QuickJS extensions to the engine, storage, HTTP, and UI.
pub struct AppExtHost {
    vault: Arc<dyn VaultBackend>,
    storage: Arc<ExtStorage>,
    network_enabled: Arc<AtomicBool>,
    allow_private_ips: bool,
    active_note: ActiveNoteSlot,
    workspace_state: WorkspaceStateSlot,
    ui_tx: mpsc::UnboundedSender<ExtUiCommand>,
}

impl AppExtHost {
    pub fn new(
        vault: Arc<dyn VaultBackend>,
        storage: Arc<ExtStorage>,
        network_enabled: Arc<AtomicBool>,
        active_note: ActiveNoteSlot,
        workspace_state: WorkspaceStateSlot,
        ui_tx: mpsc::UnboundedSender<ExtUiCommand>,
    ) -> Self {
        Self {
            vault,
            storage,
            network_enabled,
            allow_private_ips: false,
            active_note,
            workspace_state,
            ui_tx,
        }
    }

    #[cfg(test)]
    pub fn with_allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        self
    }

    #[cfg(test)]
    pub fn network_enabled(&self) -> Arc<AtomicBool> {
        self.network_enabled.clone()
    }

    pub fn set_http_enabled(&self, enabled: bool) {
        self.network_enabled.store(enabled, Ordering::Release);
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

    fn workspace_state(&self) -> HostFuture<'_, Value> {
        let state = self.workspace_state.get();
        Box::pin(async move { Ok(state) })
    }

    fn workspace_dispatch(&self, action: WorkspaceAction) -> HostFuture<'_, ()> {
        Box::pin(async move {
            validate_workspace_action(&action)?;
            self.send_ui(ExtUiCommand::Workspace(action))
        })
    }
}

/// Owns a single-worker Tokio runtime and [`ExtRuntime`] for non-blocking UI integration.
pub struct ExtRuntimeHandle {
    runtime: Option<Arc<ExtRuntime>>,
    rt: Option<Runtime>,
    host: Arc<AppExtHost>,
}

impl ExtRuntimeHandle {
    pub fn new(host: Arc<AppExtHost>) -> Result<Self, ExtError> {
        let rt_host: Arc<dyn ExtHost> = host.clone();
        let build = move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .map_err(|e| ExtError::Io(e.to_string()))?;
            let runtime = rt.block_on(ExtRuntime::new(rt_host))?;
            Ok(Self {
                runtime: Some(Arc::new(runtime)),
                rt: Some(rt),
                host,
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

    pub fn set_http_enabled(&self, enabled: bool) {
        self.host.set_http_enabled(enabled);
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
            WorkspaceStateSlot::new(),
            ui_tx,
        ));
        let handle = ExtRuntimeHandle::new(host.clone()).unwrap();
        host.set_http_enabled(true);
        assert!(host.network_enabled().load(Ordering::Acquire));
        handle.set_http_enabled(false);
        assert!(!host.network_enabled().load(Ordering::Acquire));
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
                WorkspaceStateSlot::new(),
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
            WorkspaceStateSlot::new(),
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

    #[test]
    fn code_trust_allows_one_version_or_always_until_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let (a, b) = (rnote_core::hash(b"a"), rnote_core::hash(b"b"));
        let path = dir.path().join("trusted-code.json");
        for trust in [CodeTrust::default(), CodeTrust::new(Some(path.clone()))] {
            assert!(!trust.allows(vault.path(), &a));
            trust.allow(vault.path(), &a).unwrap();
            assert!(trust.allows(vault.path(), &a));
            assert!(!trust.allows(vault.path(), &b));
            assert!(!trust.allows(other.path(), &a));
            trust.allow_always(vault.path()).unwrap();
            assert!(trust.allows(vault.path(), &b));
            assert!(!trust.allows(other.path(), &b));
            trust.revoke(vault.path()).unwrap();
            assert!(!trust.allows(vault.path(), &a));
        }
        fs::write(&path, "not json").unwrap();
        let trust = CodeTrust::new(Some(path));
        assert!(!trust.allows(vault.path(), &a));
        assert!(trust.allow(vault.path(), &a).is_err());
    }

    #[test]
    fn answers_given_at_the_same_time_are_all_kept() {
        let (vault, config) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for round in 0..20 {
            let trust = CodeTrust::new(Some(config.path().join(format!("{round}/code.json"))));
            let codes: Vec<Hash> = (0..8u8).map(|i| rnote_core::hash(&[i])).collect();
            std::thread::scope(|s| {
                for code in &codes {
                    s.spawn(|| trust.allow(vault.path(), code).unwrap());
                }
            });
            assert!(codes.iter().all(|c| trust.allows(vault.path(), c)));
        }
    }

    #[test]
    fn an_edit_of_allowed_code_is_not_saved_after_the_answer_was_taken_back() {
        let (vault, config) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let open = || CodeTrust::new(Some(config.path().join("code.json")));
        let [first, edit, typed] = [1u8, 2, 3].map(|i| rnote_core::hash(&[i]));
        let (ours, other_app) = (open(), open());
        let root = vault.path();
        ours.allow(root, &first).unwrap();
        ours.follow(root, &edit, Some(&[first]), ours.epoch())
            .unwrap();
        assert!(ours.allows(root, &edit));

        other_app.revoke(root).unwrap();
        ours.follow(root, &edit, Some(&[first]), ours.epoch())
            .unwrap();
        assert!(!ours.allows(root, &edit), "another app took it back");

        let before = ours.epoch();
        ours.revoke(root).unwrap();
        ours.follow(root, &typed, None, before).unwrap();
        assert!(!ours.allows(root, &typed), "this app took it back");
        ours.follow(root, &typed, None, ours.epoch()).unwrap();
        assert!(ours.allows(root, &typed));
    }

    #[test]
    fn vault_code_covers_every_script_and_loads_from_memory() {
        let vault = tempfile::tempdir().unwrap();
        let rnote = vault.path().join(".rnote");
        fs::create_dir_all(rnote.join("extensions/parts")).unwrap();
        let write = |rel: &str, text: &str| fs::write(rnote.join(rel), text).unwrap();
        write("extensions/a.ts", "import './parts/b';\n");
        write("extensions/parts/b.ts", "export const b = 1;\n");
        write("config.ts", "export default { dailyDir: \"Daily\" };");
        let code = || {
            discover_extensions(vault.path(), None)
                .unwrap()
                .vault_code
                .unwrap()
        };
        let first = code();
        write("config.ts", "export default { dailyDir: \"Log\" };");
        write("notes.md", "not a script");
        write("rnote.d.ts", "types");
        assert_eq!(code(), first);
        write("extensions/parts/b.ts", "export const b = 2;\n");
        assert_ne!(code(), first);

        let mut found = discover_extensions(vault.path(), None).unwrap();
        let files = found.modules[0].files.clone().unwrap();
        assert_eq!(
            files.files[&rnote.join("extensions/parts/b.ts")],
            "export const b = 2;\n"
        );
        found.hold_vault_code();
        assert!(found.modules.is_empty());
    }

    #[test]
    fn discovers_global_and_vault_single_file_and_folder_plugins_in_order() {
        let global = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();

        fs::create_dir_all(global.path().join("extensions/g-plug")).unwrap();
        fs::write(
            global.path().join("extensions/a-global.ts"),
            "export const from = 'g-single';\n",
        )
        .unwrap();
        fs::write(
            global.path().join("extensions/g-plug/manifest.json"),
            r#"{"id":"g-plug","name":"Global Plug","version":"1.0.0","entry":"main.js"}"#,
        )
        .unwrap();
        fs::write(
            global.path().join("extensions/g-plug/main.js"),
            "export const from = 'g-plug';\n",
        )
        .unwrap();
        fs::write(
            global.path().join("config.ts"),
            r#"import { defineConfig } from "rnote"; export default defineConfig(() => {});"#,
        )
        .unwrap();

        let vext = vault.path().join(".rnote/extensions");
        fs::create_dir_all(vext.join("b-plug/sub")).unwrap();
        fs::create_dir_all(vext.join("c-off")).unwrap();
        fs::create_dir_all(vext.join("d-default")).unwrap();
        fs::write(
            vext.join("a-vault.mjs"),
            "export const from = 'v-single';\n",
        )
        .unwrap();
        fs::write(vext.join("README.md"), "ignored").unwrap();
        fs::write(
            vext.join("b-plug/manifest.json"),
            r#"{"id":"b-plug","entry":"sub/entry.ts","enabled":true}"#,
        )
        .unwrap();
        fs::write(
            vext.join("b-plug/sub/entry.ts"),
            "export const from = 'v-plug';\n",
        )
        .unwrap();
        fs::write(
            vext.join("c-off/manifest.json"),
            r#"{"id":"c-off","entry":"index.ts","enabled":false}"#,
        )
        .unwrap();
        fs::write(vext.join("c-off/index.ts"), "should not load").unwrap();
        fs::write(
            vext.join("d-default/index.js"),
            "export const from = 'v-default';\n",
        )
        .unwrap();
        fs::write(
            vault.path().join(".rnote/config.ts"),
            r#"import { defineExtension } from "rnote"; export default defineExtension(() => {});"#,
        )
        .unwrap();

        let first = discover_extensions(vault.path(), Some(global.path())).unwrap();
        let second = discover_extensions(vault.path(), Some(global.path())).unwrap();
        assert!(first.has_vault_ext);
        assert_eq!(first.fingerprint, second.fingerprint);
        let names: Vec<&str> = first.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "a-global.ts",
                "main.js",
                "config.ts",
                "a-vault.mjs",
                "sub/entry.ts",
                "index.js",
                "config.ts",
            ]
        );
        assert_eq!(first.modules[3].base_dir.as_deref(), Some(vext.as_path()));
        assert_eq!(
            first.modules[4].base_dir.as_deref(),
            Some(vext.join("b-plug").as_path())
        );

        let plain_vault = tempfile::tempdir().unwrap();
        fs::create_dir_all(plain_vault.path().join(".rnote")).unwrap();
        fs::write(
            plain_vault.path().join(".rnote/config.ts"),
            r#"export default { dailyDir: "Daily" };"#,
        )
        .unwrap();
        let plain = discover_extensions(plain_vault.path(), None).unwrap();
        assert!(!plain.has_vault_ext);
        assert!(plain.modules.is_empty());

        fs::write(vext.join("a-vault.mjs"), "export const from = 'changed';\n").unwrap();
        let changed = discover_extensions(vault.path(), Some(global.path())).unwrap();
        assert_ne!(changed.fingerprint, first.fingerprint);

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let secret = outside.path().join("evil.ts");
            fs::write(&secret, "export const x = 1;").unwrap();

            let sym_entry_vault = tempfile::tempdir().unwrap();
            fs::create_dir_all(sym_entry_vault.path().join(".rnote/extensions")).unwrap();
            std::os::unix::fs::symlink(
                &secret,
                sym_entry_vault.path().join(".rnote/extensions/evil.ts"),
            )
            .unwrap();
            assert!(matches!(
                discover_extensions(sym_entry_vault.path(), None),
                Err(ExtError::Security(_))
            ));

            let sym_dir_vault = tempfile::tempdir().unwrap();
            fs::create_dir_all(sym_dir_vault.path().join(".rnote/extensions")).unwrap();
            std::os::unix::fs::symlink(
                outside.path(),
                sym_dir_vault.path().join(".rnote/extensions/plug"),
            )
            .unwrap();
            assert!(matches!(
                discover_extensions(sym_dir_vault.path(), None),
                Err(ExtError::Security(_))
            ));

            let sym_rnote_vault = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), sym_rnote_vault.path().join(".rnote"))
                .unwrap();
            assert!(matches!(
                discover_extensions(sym_rnote_vault.path(), None),
                Err(ExtError::Security(_))
            ));
        }
    }

    #[test]
    fn ensure_vault_ext_types_writes_dts_and_preserves_user_tsconfig() {
        let vault = tempfile::tempdir().unwrap();
        ensure_vault_ext_types(vault.path()).unwrap();

        let dts_path = vault.path().join(".rnote/rnote.d.ts");
        let tsconfig_path = vault.path().join(".rnote/tsconfig.json");
        assert_eq!(fs::read_to_string(&dts_path).unwrap(), rnote_ext::RNOTE_DTS);
        let tsconfig: Value =
            serde_json::from_str(&fs::read_to_string(&tsconfig_path).unwrap()).unwrap();
        assert_eq!(
            tsconfig["compilerOptions"]["paths"]["rnote"],
            json!(["./rnote.d.ts"])
        );
        assert_eq!(tsconfig["compilerOptions"]["target"], json!("ES2022"));
        assert_eq!(tsconfig["compilerOptions"]["module"], json!("ESNext"));
        assert_eq!(
            tsconfig["compilerOptions"]["moduleResolution"],
            json!("Bundler")
        );
        assert_eq!(tsconfig["compilerOptions"]["noEmit"], json!(true));
        assert_eq!(tsconfig["compilerOptions"]["strict"], json!(true));

        let custom_tsconfig = r#"{"compilerOptions":{"strict":false}}"#;
        fs::write(&dts_path, "stale").unwrap();
        fs::write(&tsconfig_path, custom_tsconfig).unwrap();
        ensure_vault_ext_types(vault.path()).unwrap();
        assert_eq!(fs::read_to_string(&dts_path).unwrap(), rnote_ext::RNOTE_DTS);
        assert_eq!(fs::read_to_string(&tsconfig_path).unwrap(), custom_tsconfig);
    }

    #[tokio::test]
    async fn ext_watcher_pushes_event_on_config_change_and_ignores_state_files() {
        let vault = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(vault.path()).unwrap();
        let rnote = root.join(".rnote");
        fs::create_dir_all(&rnote).unwrap();
        let (_watcher, mut rx) = ExtWatcher::start(&root, None).unwrap();

        fs::write(rnote.join("ext-state.json"), "{}").unwrap();
        fs::write(rnote.join("rnote.d.ts"), "// dts").unwrap();
        fs::write(rnote.join("tsconfig.json"), "{}").unwrap();
        fs::write(rnote.join("ext-state.json.lock"), "").unwrap();
        let ignored = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await;
        assert!(ignored.is_err(), "state files must not trigger watcher");

        fs::write(rnote.join("config.ts"), "export const v = 1;").unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
        assert!(fired.is_ok_and(|ev| ev.is_some()), "config.ts must trigger");
    }

    #[tokio::test]
    async fn folder_plugin_can_import_relative_helper_and_skips_dts_files() {
        let vault = tempfile::tempdir().unwrap();
        let ext_dir = vault.path().join(".rnote/extensions");
        let plug_dir = ext_dir.join("plug");
        fs::create_dir_all(&plug_dir).unwrap();
        fs::write(
            ext_dir.join("types.d.ts"),
            "export declare const bad: string;\n",
        )
        .unwrap();
        fs::write(
            ext_dir.join("types.d.mts"),
            "export declare const alsoBad: string;\n",
        )
        .unwrap();
        fs::write(
            plug_dir.join("helper.ts"),
            "export const msg = (s: string) => `from-helper:${s}`;\n",
        )
        .unwrap();
        fs::write(
            plug_dir.join("index.ts"),
            r#"import { defineExtension, Ui } from "rnote";
import { msg } from "./helper";
export default defineExtension({
  id: "plug",
  setup: (app) => {
    app.command("greet", function* () {
      const ui = yield* Ui;
      yield* ui.notice(msg("ok"));
    });
  },
});
"#,
        )
        .unwrap();

        let discovered = discover_extensions(vault.path(), None).unwrap();
        let names: Vec<&str> = discovered.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["index.ts"]);

        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let host = Arc::new(AppExtHost::new(
            Arc::new(StubVault),
            Arc::new(ExtStorage::new(vault.path().to_path_buf())),
            Arc::new(AtomicBool::new(false)),
            ActiveNoteSlot::new(),
            WorkspaceStateSlot::new(),
            ui_tx,
        ));
        let rt = ExtRuntime::new(host).await.unwrap();
        rt.reload_modules(&discovered.modules).await.unwrap();
        rt.run_command("greet", "a.md", Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(
            ui_rx.try_recv().ok(),
            Some(ExtUiCommand::Notice("from-helper:ok".into()))
        );
    }

    #[tokio::test]
    async fn ext_watcher_watches_absent_global_parent_and_fires_on_create() {
        let vault = tempfile::tempdir().unwrap();
        let vault_root = fs::canonicalize(vault.path()).unwrap();
        let config_home = tempfile::tempdir().unwrap();
        let config_root = fs::canonicalize(config_home.path()).unwrap();
        let global_dir = config_root.join("rnote");

        let (watcher, mut rx) = ExtWatcher::start(&vault_root, Some(&global_dir)).unwrap();
        assert!(!watcher.watching_global());

        fs::create_dir(&global_dir).unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
        assert!(
            fired.is_ok_and(|ev| ev.is_some()),
            "creating global_dir must trigger watcher"
        );
    }

    #[tokio::test]
    async fn workspace_dispatch_validates_inputs_and_reads_slot() {
        let dir = tempfile::tempdir().unwrap();
        let slot = WorkspaceStateSlot::new();
        let snapshot = json!({
            "panes": [{ "id": 0, "tabs": ["a.md"], "active": 0, "focused": true }],
            "sidebarOpen": true,
            "rightPanelOpen": false,
        });
        slot.set(snapshot.clone());
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let host = AppExtHost::new(
            Arc::new(StubVault),
            Arc::new(ExtStorage::new(dir.path().to_path_buf())),
            Arc::new(AtomicBool::new(false)),
            ActiveNoteSlot::new(),
            slot,
            ui_tx,
        );

        assert_eq!(host.workspace_state().await.unwrap(), snapshot);

        let bad_actions = vec![
            WorkspaceAction::OpenTab {
                path: "../escape.md".into(),
                split: None,
            },
            WorkspaceAction::OpenTab {
                path: "a.md".into(),
                split: Some("left".into()),
            },
            WorkspaceAction::CloseTab {
                path: Some("/abs.md".into()),
            },
            WorkspaceAction::Split {
                direction: "left".into(),
            },
            WorkspaceAction::FocusPane {
                direction: "diag".into(),
            },
            WorkspaceAction::OpenPane {
                id: "".into(),
                split: None,
            },
            WorkspaceAction::OpenPane {
                id: "a".repeat(MAX_PANE_ID_BYTES + 1),
                split: None,
            },
            WorkspaceAction::OpenPane {
                id: "bad/id".into(),
                split: None,
            },
            WorkspaceAction::OpenPane {
                id: "ok_id-1".into(),
                split: Some("up".into()),
            },
        ];
        for bad in bad_actions {
            assert!(
                host.workspace_dispatch(bad.clone()).await.is_err(),
                "expected rejection for {bad:?}"
            );
        }
        assert!(ui_rx.try_recv().is_err());

        let valid = WorkspaceAction::OpenPane {
            id: "outline_1-a".into(),
            split: Some("right".into()),
        };
        host.workspace_dispatch(valid.clone()).await.unwrap();
        assert_eq!(ui_rx.try_recv().ok(), Some(ExtUiCommand::Workspace(valid)));
    }
}
