use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Read;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rnote_core::{
    CustomBlockOutput, FileKind, PropNode, PropScalar, PropValue, QueryNote, parse_front_matter,
    parse_query_spec, set_props,
};
use rquickjs::function::Opt;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{
    ArrayBuffer, AsyncContext, AsyncRuntime, CatchResultExt, Ctx, Filter, Function, Module, Object,
    Promise, TypedArray, Value,
};
use serde::de::DeserializeOwned;
use serde_json::Value as JsonValue;
use tokio::sync::oneshot;

use rnote_client::script::{
    AllowRule, CanvasShape, DailyNoteSpec, EverySpec, ExtError, ExtManifest, HttpRequest, LogEntry,
    LogLevel, PointerEvent, Proposal, ProposedFile, RuleList, Saved, SurfaceKind, ThemeInput,
    UiNode, Verdict, WorkspaceAction,
};

use crate::host::ExtHost;
use crate::ts::strip_typescript_module;

pub const EFFECT_BUNDLE: &str = include_str!("../assets/effect.mjs");
pub const RNOTE_SDK: &str = include_str!("../assets/rnote.mjs");
const MARKS_MODULE: &str = include_str!("../assets/marks.mjs");
const STATE_MODULE: &str = include_str!("../assets/state.mjs");
pub const RNOTE_DTS: &str = include_str!("../assets/rnote.d.ts");

pub(crate) const JS_MEMORY_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const JS_STACK_LIMIT: usize = 512 * 1024;
const MAX_MODULE_BYTES: usize = 1024 * 1024;
const MAX_LOGS: usize = 500;
const MAX_LOG_ENTRY_BYTES: usize = 8 * 1024;
const MAX_LOG_BUFFER_BYTES: usize = 512 * 1024;
const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(2);
const RELOAD_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT_GRACE: Duration = Duration::from_millis(250);
/// JavaScript that runs this long with no pause may be what a passed deadline must stop.
const LONG_TURN_MS: u64 = 50;
/// How long a rule waits for the timers of a new config, whose values it may read.
const FIRST_RUNS: Duration = Duration::from_secs(10);
/// How long a new config waits for the calls of the old one, whose values it may take over.
const LAST_CALLS: Duration = Duration::from_secs(1);

const VIRTUAL_EFFECT: &str = "effect";
const VIRTUAL_RNOTE: &str = "rnote";
/// The modules that only the SDK itself imports start with this.
const INTERNAL_PREFIX: &str = "rnote:";
const MARKS: &str = "rnote:marks";
const STATE: &str = "rnote:state";
pub(crate) const MOD_PREFIX: &str = "rnote-mod:/";
const LIB_PREFIX: &str = "lib/";
/// The root of the modules that an import of `lib/` gives.
pub(crate) const LIB_ROOT: &str = "lib";
const ENTRY_NAME: &str = "__entry__.ts";

const MAX_BLOCK_TEXT_BYTES: usize = 32 * 1024;
const MAX_BLOCK_LIST_ITEMS: usize = 200;
const MAX_BLOCK_LIST_ITEM_BYTES: usize = 512;
const MAX_BLOCK_KV_PAIRS: usize = 100;
const MAX_BLOCK_KV_KEY_BYTES: usize = 128;
const MAX_BLOCK_KV_VALUE_BYTES: usize = 512;
const MAX_BLOCK_TABLE_COLS: usize = 16;
const MAX_BLOCK_TABLE_ROWS: usize = 200;
const MAX_BLOCK_TABLE_CELL_BYTES: usize = 256;
const MAX_BLOCK_TABLE_LINK_BYTES: usize = 512;

const MAX_UI_DEPTH: usize = 12;
const MAX_UI_NODES: usize = 512;
const MAX_CANVAS_SHAPES: usize = 2048;
const MAX_CANVAS_DIM: u32 = 512;
const MAX_INPUT_ID_BYTES: usize = 128;
const MAX_INPUT_VALUE_BYTES: usize = 4096;
const MAX_INPUT_PLACEHOLDER_BYTES: usize = 256;
const MAX_INPUT_ACTION_BYTES: usize = 128;

type TimerMap = Arc<Mutex<HashMap<u64, oneshot::Sender<()>>>>;

#[derive(Default)]
pub(crate) struct LogState {
    entries: VecDeque<LogEntry>,
    total_bytes: usize,
}

pub(crate) type LogBuffer = Arc<Mutex<LogState>>;

/// The scripts of one vault, read once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleFiles {
    /// The folder that `lib/` in an import means.
    pub lib: PathBuf,
    /// The text of each script by its full path.
    pub files: BTreeMap<PathBuf, String>,
}

/// Source unit passed to [`ExtRuntime::reload_modules`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleSource {
    pub name: String,
    pub source: String,
    pub base_dir: Option<PathBuf>,
    /// When set, imports come only from these and never from the disk.
    pub files: Option<Arc<ModuleFiles>>,
}

/// Where the relative imports of one module come from.
#[derive(Debug, Clone)]
pub(crate) struct ModuleRoot {
    dir: PathBuf,
    files: Option<Arc<ModuleFiles>>,
}

impl ModuleRoot {
    /// The scripts that `lib/` in an import means.
    pub(crate) fn lib(files: &Arc<ModuleFiles>) -> Self {
        Self {
            dir: files.lib.clone(),
            files: Some(files.clone()),
        }
    }

    /// The file that the import `rel` names, and its text.
    fn read(&self, rel: &str) -> Result<(PathBuf, String), ExtError> {
        let Some(files) = &self.files else {
            let (target, file) = open_safe_module_file(&self.dir, rel)?;
            let source = read_module_handle(file, &target)?;
            return Ok((target, source));
        };
        module_candidates(rel)?
            .into_iter()
            .find_map(|rel| Some((files.files.get(&self.dir.join(&rel))?.clone(), rel)))
            .map(|(source, rel)| (rel, source))
            .ok_or_else(|| ExtError::NotFound(format!("module not found: {rel}")))
    }
}

fn now_monotonic_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let epoch = EPOCH.get_or_init(Instant::now);
    (epoch.elapsed().as_millis() as u64).saturating_add(1)
}

pub(crate) struct CallCancel {
    tx: tokio::sync::watch::Sender<bool>,
}

impl Default for CallCancel {
    fn default() -> Self {
        let (tx, _rx) = tokio::sync::watch::channel(false);
        Self { tx }
    }
}

impl CallCancel {
    fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    fn subscribe(&self) -> tokio::sync::watch::Receiver<bool> {
        self.tx.subscribe()
    }
}

pub(crate) type ActiveCallCancel = Arc<Mutex<Arc<CallCancel>>>;

struct CancelGuard(Arc<CallCancel>);

impl Drop for CancelGuard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

struct DeadlineState {
    /// The last deadline of the calls that run, because the call that JavaScript works for is
    /// not known.
    deadline_ms: Arc<AtomicU64>,
    interrupted: Arc<AtomicBool>,
    /// When JavaScript last got control, so a call that ends late can still clean up.
    turn_ms: Arc<AtomicU64>,
    active: Mutex<(u64, Vec<(u64, u64)>)>,
}

impl DeadlineState {
    fn new() -> Self {
        Self {
            deadline_ms: Arc::new(AtomicU64::new(0)),
            interrupted: Arc::new(AtomicBool::new(false)),
            turn_ms: Arc::new(AtomicU64::new(0)),
            active: Mutex::new((0, Vec::new())),
        }
    }

    fn arm(&self, timeout: Duration) -> DeadlineGuard<'_> {
        let target_ms = now_monotonic_ms()
            .saturating_add(timeout.as_millis() as u64)
            .max(1);
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let id = active.0.wrapping_add(1);
        active.0 = id;
        let was_empty = active.1.is_empty();
        active.1.push((id, target_ms));
        let last = active.1.iter().map(|(_, ms)| *ms).max().unwrap_or(0);
        if was_empty {
            self.interrupted.store(false, Ordering::Release);
        }
        self.deadline_ms.store(last, Ordering::Release);
        DeadlineGuard {
            state: self,
            id,
            target_ms,
        }
    }
}

struct DeadlineGuard<'a> {
    state: &'a DeadlineState,
    id: u64,
    target_ms: u64,
}

impl DeadlineGuard<'_> {
    fn was_interrupted(&self) -> bool {
        self.state.interrupted.load(Ordering::Acquire) && now_monotonic_ms() >= self.target_ms
    }
}

impl Drop for DeadlineGuard<'_> {
    fn drop(&mut self) {
        let mut active = self.state.active.lock().unwrap_or_else(|e| e.into_inner());
        active.1.retain(|(id, _)| *id != self.id);
        let last = active.1.iter().map(|(_, ms)| *ms).max().unwrap_or(0);
        self.state.deadline_ms.store(last, Ordering::Release);
        if last == 0 {
            self.state.interrupted.store(false, Ordering::Release);
        }
    }
}

struct Generation {
    // Keep runtime alive for the context lifetime.
    _runtime: AsyncRuntime,
    context: AsyncContext,
    manifest: ExtManifest,
    timers: TimerMap,
    cancelled: Arc<AtomicBool>,
    deadlines: Arc<DeadlineState>,
    /// The calls that a window or an agent waits for.
    front: Lane,
    /// The timers of the config, which must not hold up the others while they wait.
    back: Lane,
    /// How many timers ran once.
    ticks: tokio::sync::watch::Sender<usize>,
    /// Newer scripts took the place of these.
    retired: AtomicBool,
    /// Newer scripts read what these saved, so a call that still runs saves no state.
    closed: Arc<AtomicBool>,
}

/// Opens the scripts again when the ones after them do not load.
struct Closed(Arc<Generation>);

impl Closed {
    fn new(generation: Arc<Generation>) -> Self {
        generation.closed.store(true, Ordering::Release);
        Self(generation)
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        let retired = self.0.retired.load(Ordering::Acquire);
        self.0.closed.store(retired, Ordering::Release);
    }
}

impl Generation {
    async fn first_runs(&self) {
        let all = self.manifest.every.len();
        let _ = self.ticks.subscribe().wait_for(|n| *n >= all).await;
    }

    fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        self.ticks.send_modify(|n| *n += self.manifest.every.len());
        self.back.cancel();
    }
}

/// Runs one call at a time.
#[derive(Default)]
struct Lane {
    turn: Arc<tokio::sync::Mutex<()>>,
    active: ActiveCallCancel,
}

impl Lane {
    fn cancel(&self) {
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        active.cancel();
    }
}

impl Drop for Generation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.deadlines.deadline_ms.store(0, Ordering::Release);
        self.front.cancel();
        self.back.cancel();
        let mut timers = self.timers.lock().unwrap_or_else(|e| e.into_inner());
        for (_, tx) in timers.drain() {
            let _ = tx.send(());
        }
    }
}

impl Generation {
    async fn new(
        host: Arc<dyn ExtHost>,
        logs: LogBuffer,
        roots: HashMap<String, ModuleRoot>,
        start: Instant,
    ) -> Result<Self, ExtError> {
        let runtime = AsyncRuntime::new().map_err(|e| ExtError::Js(e.to_string()))?;
        runtime.set_memory_limit(JS_MEMORY_LIMIT).await;
        runtime.set_max_stack_size(JS_STACK_LIMIT).await;

        let deadlines = Arc::new(DeadlineState::new());
        {
            let deadline_ms = deadlines.deadline_ms.clone();
            let interrupted = deadlines.interrupted.clone();
            let turn_ms = deadlines.turn_ms.clone();
            runtime
                .set_interrupt_handler(Some(Box::new(move || {
                    let deadline = deadline_ms.load(Ordering::Relaxed);
                    if deadline == 0 {
                        return false;
                    }
                    let now = now_monotonic_ms();
                    let turn = now.saturating_sub(turn_ms.load(Ordering::Relaxed));
                    if now >= deadline && turn >= LONG_TURN_MS {
                        interrupted.store(true, Ordering::Release);
                        return true;
                    }
                    false
                })))
                .await;
        }

        let loader = ModLoader {
            roots,
            sdk: vec![(VIRTUAL_EFFECT, EFFECT_BUNDLE), (VIRTUAL_RNOTE, RNOTE_SDK)],
        };
        runtime.set_loader(ModResolver, loader).await;

        let context = AsyncContext::full(&runtime)
            .await
            .map_err(|e| ExtError::Js(e.to_string()))?;
        let timers: TimerMap = Arc::new(Mutex::new(HashMap::new()));
        let cancelled = Arc::new(AtomicBool::new(false));
        let (front, back) = (Lane::default(), Lane::default());
        let closed = Arc::new(AtomicBool::new(false));

        let timers_for_js = timers.clone();
        let cancelled_for_js = cancelled.clone();
        let (front_calls, back_calls) = (front.active.clone(), back.active.clone());
        let closed_for_js = closed.clone();
        let boot_guard = deadlines.arm(RELOAD_TIMEOUT);
        let boot_res = tokio::time::timeout(
            RELOAD_TIMEOUT + TIMEOUT_GRACE,
            context.async_with(async move |ctx| -> Result<(), ExtError> {
                install_polyfills(&ctx, timers_for_js, cancelled_for_js, logs, start)?;
                install_host_bridge(
                    &ctx,
                    "__rnote_native",
                    host.clone(),
                    front_calls,
                    closed_for_js.clone(),
                )?;
                install_host_bridge(&ctx, "__rnote_back", host, back_calls, closed_for_js)?;
                let (_module, promise) =
                    Module::declare(ctx.clone(), "rnote-boot.mjs", r#"import "rnote";"#)
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?
                        .eval()
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                let _: Value = promise
                    .into_future()
                    .await
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                Ok(())
            }),
        )
        .await;
        let boot_interrupted = boot_guard.was_interrupted();
        drop(boot_guard);

        match boot_res {
            Ok(Ok(())) => {}
            Ok(Err(_)) if boot_interrupted => {
                return Err(ExtError::Timeout("runtime boot timed out".into()));
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(ExtError::Timeout("runtime boot timed out".into())),
        }

        Ok(Self {
            _runtime: runtime,
            context,
            manifest: ExtManifest::default(),
            timers,
            cancelled,
            deadlines,
            front,
            back,
            ticks: tokio::sync::watch::Sender::new(0),
            retired: AtomicBool::new(false),
            closed,
        })
    }
}

pub(crate) struct ModResolver;

impl Resolver for ModResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if name == VIRTUAL_EFFECT || name == VIRTUAL_RNOTE {
            return Ok(name.to_string());
        }
        if name.starts_with(INTERNAL_PREFIX)
            && (base == VIRTUAL_RNOTE || base.starts_with(INTERNAL_PREFIX))
        {
            return Ok(name.to_string());
        }
        let in_lib = name.strip_prefix(LIB_PREFIX);
        if in_lib.is_some() || name.starts_with("./") || name.starts_with("../") {
            let rest = base
                .strip_prefix(MOD_PREFIX)
                .ok_or_else(|| rquickjs::Error::new_resolving(base, name))?;
            let (root_id, rel_base) = rest
                .split_once('/')
                .ok_or_else(|| rquickjs::Error::new_resolving(base, name))?;
            let (root_id, base_dir) = match (in_lib, rel_base.rsplit_once('/')) {
                (Some(_), _) => (LIB_ROOT, ""),
                (None, Some((dir, _))) => (root_id, dir),
                (None, None) => (root_id, ""),
            };
            let mut segments: Vec<&str> = if base_dir.is_empty() {
                Vec::new()
            } else {
                base_dir.split('/').collect()
            };
            for part in in_lib.unwrap_or(name).split('/') {
                match part {
                    "" | "." => {}
                    ".." => {
                        return Err(rquickjs::Error::new_resolving_message(
                            base,
                            name,
                            "parent directory imports ('..') are not allowed",
                        ));
                    }
                    seg => segments.push(seg),
                }
            }
            if segments.is_empty() {
                return Err(rquickjs::Error::new_resolving_message(
                    base,
                    name,
                    "empty relative import path",
                ));
            }
            Ok(format!("{MOD_PREFIX}{root_id}/{}", segments.join("/")))
        } else {
            Err(rquickjs::Error::new_resolving_message(
                base,
                name,
                "only 'effect', 'rnote', 'lib/' and relative './' imports are allowed",
            ))
        }
    }
}

pub(crate) struct ModLoader {
    pub(crate) roots: HashMap<String, ModuleRoot>,
    /// The name and the code of each module of the app itself.
    pub(crate) sdk: Vec<(&'static str, &'static str)>,
}

impl Loader for ModLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, rquickjs::module::Declared>> {
        if name == MARKS {
            return Module::declare(ctx.clone(), name, MARKS_MODULE);
        }
        if name == STATE {
            return Module::declare(ctx.clone(), name, STATE_MODULE);
        }
        if let Some((_, code)) = self.sdk.iter().find(|(sdk, _)| *sdk == name) {
            return Module::declare(ctx.clone(), name, *code);
        }
        let rest = name
            .strip_prefix(MOD_PREFIX)
            .ok_or_else(|| rquickjs::Error::new_loading(name))?;
        let (root_id, rel) = rest
            .split_once('/')
            .ok_or_else(|| rquickjs::Error::new_loading(name))?;
        let root = self.roots.get(root_id).ok_or_else(|| {
            let why = if root_id == LIB_ROOT {
                "the scripts of this vault are not allowed yet, or it has no .rnote/lib"
            } else {
                "relative imports require a vault config directory"
            };
            rquickjs::Error::new_loading_message(name, why)
        })?;
        let (target, source) = root
            .read(rel)
            .map_err(|e| rquickjs::Error::new_loading_message(name, e.to_string()))?;
        let is_ts = matches!(
            target.extension().and_then(|s| s.to_str()),
            Some("ts" | "mts" | "tsx")
        );
        let code = if is_ts {
            strip_typescript_module(&source)
        } else {
            source
        };
        Module::declare(ctx.clone(), name, code)
    }
}

fn read_module_handle(file: std::fs::File, label: &Path) -> Result<String, ExtError> {
    let mut bytes = Vec::new();
    file.take((MAX_MODULE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| ExtError::Io(format!("failed to read {}: {e}", label.display())))?;
    if bytes.len() > MAX_MODULE_BYTES {
        return Err(ExtError::Io(format!(
            "module exceeds maximum size limit ({MAX_MODULE_BYTES} bytes): {}",
            label.display()
        )));
    }
    String::from_utf8(bytes).map_err(|e| ExtError::Io(format!("module is not valid UTF-8: {e}")))
}

fn read_module_file(path: &Path) -> Result<String, ExtError> {
    let file = std::fs::File::open(path)
        .map_err(|e| ExtError::Io(format!("failed to open {}: {e}", path.display())))?;
    read_module_handle(file, path)
}

fn is_js_module_name(name: &str) -> bool {
    matches!(
        Path::new(name).extension().and_then(|s| s.to_str()),
        Some("js" | "mjs")
    )
}

#[cfg(unix)]
fn openat_nofollow(dir: &OwnedFd, name: &[u8], flags: libc::c_int) -> std::io::Result<OwnedFd> {
    let mut buf = [0u8; 256];
    if name.len() >= buf.len() || name.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bad file name",
        ));
    }
    buf[..name.len()].copy_from_slice(name);
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            buf.as_ptr().cast(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The paths that the import `rel` can mean, best first.
fn module_candidates(rel: &str) -> Result<Vec<PathBuf>, ExtError> {
    if rel.contains('\0') {
        return Err(ExtError::Security(
            "module path contains a null byte".into(),
        ));
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(ExtError::Security(format!(
            "disallowed module import path: {rel}"
        )));
    }

    let has_module_ext = matches!(
        rel_path.extension().and_then(|s| s.to_str()),
        Some("ts" | "mts" | "tsx" | "mjs" | "js")
    );
    let mut candidates = vec![rel_path.to_path_buf()];
    if !has_module_ext {
        for ext in ["ts", "mts", "mjs", "js"] {
            let mut name = rel_path.as_os_str().to_os_string();
            name.push(".");
            name.push(ext);
            candidates.push(PathBuf::from(name));
        }
    }
    Ok(candidates)
}

fn open_safe_module_file(base_dir: &Path, rel: &str) -> Result<(PathBuf, std::fs::File), ExtError> {
    let candidates = module_candidates(rel)?;

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let root_file = std::fs::File::open(base_dir)
            .map_err(|e| ExtError::Io(format!("invalid base directory: {e}")))?;
        let root_fd = OwnedFd::from(root_file);

        for candidate in candidates {
            let parts: Vec<&std::ffi::OsStr> = candidate
                .components()
                .filter_map(|c| match c {
                    Component::Normal(p) => Some(p),
                    _ => None,
                })
                .collect();
            if parts.is_empty() {
                continue;
            }
            let mut cur_dir: Option<OwnedFd> = None;
            let mut missing = false;
            for (idx, part) in parts.iter().enumerate() {
                let dir_ref = cur_dir.as_ref().unwrap_or(&root_fd);
                let is_last = idx + 1 == parts.len();
                let flags = if is_last {
                    libc::O_RDONLY | libc::O_NONBLOCK
                } else {
                    libc::O_RDONLY | libc::O_DIRECTORY
                };
                match openat_nofollow(dir_ref, part.as_bytes(), flags) {
                    Ok(fd) => {
                        if is_last {
                            let file = std::fs::File::from(fd);
                            let meta = file
                                .metadata()
                                .map_err(|e| ExtError::Io(format!("failed to stat {rel}: {e}")))?;
                            if meta.is_file() {
                                return Ok((candidate, file));
                            }
                            missing = true;
                            break;
                        }
                        cur_dir = Some(fd);
                    }
                    Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                        return Err(ExtError::Security(format!(
                            "symlinked module imports are not allowed: {rel}"
                        )));
                    }
                    Err(err)
                        if err.kind() == std::io::ErrorKind::NotFound
                            || err.raw_os_error() == Some(libc::ENOTDIR) =>
                    {
                        missing = true;
                        break;
                    }
                    Err(err) => {
                        return Err(ExtError::Io(format!("failed to open {rel}: {err}")));
                    }
                }
            }
            if missing {
                continue;
            }
        }
        Err(ExtError::NotFound(format!("module not found: {rel}")))
    }

    #[cfg(not(unix))]
    {
        let canonical_base = base_dir
            .canonicalize()
            .map_err(|e| ExtError::Io(format!("invalid base directory: {e}")))?;
        for candidate in candidates {
            let mut cursor = canonical_base.clone();
            let mut exists = true;
            for comp in candidate.components() {
                cursor.push(comp);
                match std::fs::symlink_metadata(&cursor) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(ExtError::Security(format!(
                                "symlinked module imports are not allowed: {rel}"
                            )));
                        }
                    }
                    Err(_) => {
                        exists = false;
                        break;
                    }
                }
            }
            if !exists || !cursor.is_file() {
                continue;
            }
            let canonical = cursor
                .canonicalize()
                .map_err(|e| ExtError::Io(format!("failed to resolve {rel}: {e}")))?;
            if !canonical.starts_with(&canonical_base) {
                return Err(ExtError::Security(format!(
                    "module import escapes base directory: {rel}"
                )));
            }
            let file = std::fs::File::open(&canonical).map_err(|e| {
                ExtError::Io(format!("failed to open {}: {e}", canonical.display()))
            })?;
            return Ok((canonical, file));
        }
        Err(ExtError::NotFound(format!("module not found: {rel}")))
    }
}

enum ErrorKind {
    Timeout,
    Host,
    Js,
}

fn classify_js_exception(val: &Value<'_>) -> ErrorKind {
    let tag = val
        .as_object()
        .and_then(|o| o.get::<_, String>("_tag").ok());
    match tag.as_deref() {
        Some("HostError") => ErrorKind::Host,
        Some("TimeoutError") => ErrorKind::Timeout,
        _ => ErrorKind::Js,
    }
}

pub(crate) fn format_js_error<'js>(_: &Ctx<'js>, err: rquickjs::CaughtError<'js>) -> ExtError {
    let text = err.to_string();
    if let rquickjs::CaughtError::Exception(val) = err {
        return match classify_js_exception(&val) {
            ErrorKind::Timeout => ExtError::Timeout(text),
            ErrorKind::Host => ExtError::Host(text),
            ErrorKind::Js => ExtError::Js(text),
        };
    }
    ExtError::Js(text)
}

fn json_to_js<'js>(ctx: &Ctx<'js>, val: &JsonValue) -> Result<Value<'js>, ExtError> {
    let raw = serde_json::to_string(val).map_err(|e| ExtError::Output(e.to_string()))?;
    ctx.json_parse(raw)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))
}

fn js_to_json<'js>(ctx: &Ctx<'js>, val: Value<'js>) -> Result<JsonValue, ExtError> {
    if val.is_undefined() || val.is_null() {
        return Ok(JsonValue::Null);
    }
    match ctx.json_stringify(val).catch(ctx) {
        Ok(Some(s)) => {
            let text = s.to_string().map_err(|e| ExtError::Output(e.to_string()))?;
            serde_json::from_str(&text).map_err(|e| ExtError::Output(e.to_string()))
        }
        Ok(None) => Ok(JsonValue::Null),
        Err(e) => Err(format_js_error(ctx, e)),
    }
}

fn js_err_from_ext(ctx: &Ctx<'_>, err: ExtError) -> rquickjs::Error {
    let msg = err.to_string();
    match rquickjs::Exception::from_message(ctx.clone(), &msg) {
        Ok(exc) => ctx.throw(exc.into()),
        Err(e) => e,
    }
}

fn wrap_host_result<'js, T, F>(
    ctx: &Ctx<'js>,
    active_call: &ActiveCallCancel,
    fut: F,
) -> rquickjs::Result<Promise<'js>>
where
    F: std::future::Future<Output = Result<T, ExtError>> + Send + 'js,
    T: serde::Serialize + Send + 'static,
{
    let ctx_clone = ctx.clone();
    let cancel = active_call
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut rx = cancel.subscribe();
    Promise::wrap_future(ctx, async move {
        if *rx.borrow_and_update() {
            return Err(js_err_from_ext(
                &ctx_clone,
                ExtError::Timeout("call cancelled".into()),
            ));
        }
        let outcome = tokio::select! {
            biased;
            _ = rx.wait_for(|&c| c) => Err(ExtError::Timeout("call cancelled".into())),
            res = fut => {
                if cancel.is_cancelled() {
                    Err(ExtError::Timeout("call cancelled".into()))
                } else {
                    res
                }
            }
        };
        match outcome {
            Ok(v) => {
                let json = serde_json::to_value(v)
                    .map_err(|e| js_err_from_ext(&ctx_clone, ExtError::Output(e.to_string())))?;
                json_to_js(&ctx_clone, &json).map_err(|e| js_err_from_ext(&ctx_clone, e))
            }
            Err(e) => Err(js_err_from_ext(&ctx_clone, e)),
        }
    })
}

pub(crate) fn install_polyfills<'js>(
    ctx: &Ctx<'js>,
    timers: TimerMap,
    cancelled: Arc<AtomicBool>,
    logs: LogBuffer,
    start: Instant,
) -> Result<(), ExtError> {
    let globals = ctx.globals();
    let native = Object::new(ctx.clone()).map_err(|e| ExtError::Js(e.to_string()))?;

    {
        let timers = timers.clone();
        let cancelled = cancelled.clone();
        native
            .set(
                "setTimeout",
                Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64, delay_ms: f64| {
                    let id_u64 = id.max(0.0) as u64;
                    let delay = Duration::from_millis(delay_ms.max(0.0) as u64);
                    let timers_done = timers.clone();
                    let cancelled_done = cancelled.clone();
                    let (tx, rx) = oneshot::channel();
                    let already_cancelled = cancelled.load(Ordering::SeqCst);
                    if !already_cancelled {
                        timers
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(id_u64, tx);
                    }
                    Promise::wrap_future(&ctx, async move {
                        if already_cancelled {
                            return false;
                        }
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {
                                timers_done
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&id_u64);
                                !cancelled_done.load(Ordering::SeqCst)
                            }
                            _ = rx => false,
                        }
                    })
                })
                .map_err(|e| ExtError::Js(e.to_string()))?,
            )
            .map_err(|e| ExtError::Js(e.to_string()))?;
    }

    {
        let timers = timers.clone();
        native
            .set(
                "clearTimeout",
                Function::new(ctx.clone(), move |id: f64| {
                    let id_u64 = id.max(0.0) as u64;
                    if let Some(tx) = timers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id_u64)
                    {
                        let _ = tx.send(());
                    }
                })
                .map_err(|e| ExtError::Js(e.to_string()))?,
            )
            .map_err(|e| ExtError::Js(e.to_string()))?;
    }

    native
        .set(
            "turn",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
                let cancelled = cancelled.clone();
                Promise::wrap_future(&ctx, async move {
                    tokio::task::yield_now().await;
                    !cancelled.load(Ordering::SeqCst)
                })
            })
            .map_err(|e| ExtError::Js(e.to_string()))?,
        )
        .map_err(|e| ExtError::Js(e.to_string()))?;

    native
        .set(
            "nowMs",
            Function::new(ctx.clone(), move || start.elapsed().as_secs_f64() * 1000.0)
                .map_err(|e| ExtError::Js(e.to_string()))?,
        )
        .map_err(|e| ExtError::Js(e.to_string()))?;

    {
        let logs = logs.clone();
        native
            .set(
                "log",
                Function::new(ctx.clone(), move |level: String, message: String| {
                    let level = match level.as_str() {
                        "warn" => LogLevel::Warn,
                        "error" => LogLevel::Error,
                        _ => LogLevel::Log,
                    };
                    let message = truncate_utf8(message, MAX_LOG_ENTRY_BYTES);
                    let entry_bytes = message.len();
                    let mut state = logs.lock().unwrap_or_else(|e| e.into_inner());
                    while !state.entries.is_empty()
                        && (state.entries.len() >= MAX_LOGS
                            || state.total_bytes.saturating_add(entry_bytes) > MAX_LOG_BUFFER_BYTES)
                    {
                        if let Some(old) = state.entries.pop_front() {
                            state.total_bytes = state.total_bytes.saturating_sub(old.message.len());
                        }
                    }
                    state.total_bytes = state.total_bytes.saturating_add(entry_bytes);
                    state.entries.push_back(LogEntry { level, message });
                })
                .map_err(|e| ExtError::Js(e.to_string()))?,
            )
            .map_err(|e| ExtError::Js(e.to_string()))?;
    }

    globals
        .set("__rnote_polyfills", native)
        .map_err(|e| ExtError::Js(e.to_string()))?;

    ctx.eval::<(), _>(
        r#"
(() => {
  const p = globalThis.__rnote_polyfills;
  const timers = new Map();
  const soon = new Map();
  let nextId = 1;
  globalThis.setTimeout = (cb, ms, ...args) => {
    if (typeof cb !== "function") {
      throw new TypeError("setTimeout callback must be a function");
    }
    const id = nextId++;
    const delay = Number.isFinite(Number(ms)) ? Math.max(0, Number(ms)) : 0;
    timers.set(id, () => cb(...args));
    p.setTimeout(id, delay).then((fired) => {
      const fn = timers.get(id);
      if (!fn) return;
      timers.delete(id);
      if (fired) fn();
    });
    return id;
  };
  globalThis.clearTimeout = (id) => {
    if (id == null) return;
    const num = Number(id);
    if (timers.delete(num)) {
      p.clearTimeout(num);
    }
  };
  // Effect yields through this. A timer of 0 ms takes more than 1 ms.
  globalThis.setImmediate = (cb, ...args) => {
    if (typeof cb !== "function") {
      throw new TypeError("setImmediate callback must be a function");
    }
    const id = nextId++;
    soon.set(id, () => cb(...args));
    p.turn().then((fired) => {
      // Turns can end in any order, so each one runs the oldest call.
      const [first] = soon;
      if (!first) return;
      soon.delete(first[0]);
      if (fired) first[1]();
    });
    return id;
  };
  globalThis.clearImmediate = (id) => {
    soon.delete(Number(id));
  };
  globalThis.queueMicrotask = (cb) => {
    if (typeof cb !== "function") {
      throw new TypeError("queueMicrotask callback must be a function");
    }
    Promise.resolve().then(cb);
  };
  if (typeof globalThis.performance !== "object" || globalThis.performance === null) {
    globalThis.performance = { now: () => p.nowMs() };
  } else if (typeof globalThis.performance.now !== "function") {
    globalThis.performance.now = () => p.nowMs();
  }
  if (typeof globalThis.URL !== "function") {
    globalThis.URL = class URL {
      constructor(input, base) {
        this.href = base !== undefined ? `${base}${input}` : String(input);
      }
      toString() {
        return this.href;
      }
    };
  }
  const fmt = (args) =>
    args
      .map((a) => {
        if (typeof a === "string") return a;
        if (a instanceof Error) return a.stack || a.message;
        try {
          return JSON.stringify(a);
        } catch (_) {
          return String(a);
        }
      })
      .join(" ");
  globalThis.console = {
    log: (...args) => p.log("log", fmt(args)),
    warn: (...args) => p.log("warn", fmt(args)),
    error: (...args) => p.log("error", fmt(args)),
  };
})();
"#,
    )
    .catch(ctx)
    .map_err(|e| format_js_error(ctx, e))?;

    Ok(())
}

/// Puts the host calls in the global `name`. They end with the call in `active_call`.
pub(crate) fn install_host_bridge<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    host: Arc<dyn ExtHost>,
    active_call: ActiveCallCancel,
    closed: Arc<AtomicBool>,
) -> Result<(), ExtError> {
    let bridge = Object::new(ctx.clone()).map_err(|e| ExtError::Js(e.to_string()))?;
    let tree = Function::new(ctx.clone(), crate::canvas::make_tree);
    tree.and_then(|tree| bridge.set("tree", tree))
        .map_err(|e| ExtError::Js(e.to_string()))?;

    macro_rules! bind_host {
        ($name:literal, $f:expr) => {
            bridge
                .set(
                    $name,
                    Function::new(ctx.clone(), $f).map_err(|e| ExtError::Js(e.to_string()))?,
                )
                .map_err(|e| ExtError::Js(e.to_string()))?;
        };
    }

    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!("vaultRead", move |ctx: Ctx<'js>, path: String| {
            let h = h.clone();
            wrap_host_result(&ctx, &ac, async move { h.vault_read(path).await })
        });
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "vaultWrite",
            move |ctx: Ctx<'js>, path: String, text: String| {
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move { h.vault_write(path, text).await })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "vaultCreate",
            move |ctx: Ctx<'js>, path: String, text: String| {
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move { h.vault_create(path, text).await })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "vaultQuery",
            move |ctx: Ctx<'js>, filter: Opt<Value<'js>>| {
                let parsed = match filter.0 {
                    Some(v) if !v.is_null() && !v.is_undefined() => {
                        Some(js_to_json(&ctx, v).map_err(|e| js_err_from_ext(&ctx, e))?)
                    }
                    _ => None,
                };
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move { h.vault_query(parsed).await })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "vaultList",
            move |ctx: Ctx<'js>, folder: Opt<Option<String>>| {
                let folder = folder.0.flatten();
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move { h.vault_list(folder).await })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "editorOpen",
            move |ctx: Ctx<'js>, window: f64, path: String| {
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move {
                    h.editor_open(window as u64, path).await
                })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "editorInsert",
            move |ctx: Ctx<'js>, window: f64, text: String| {
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move {
                    h.editor_insert(window as u64, text).await
                })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!("editorActiveNote", move |ctx: Ctx<'js>, window: f64| {
            let h = h.clone();
            wrap_host_result(&ctx, &ac, async move {
                h.editor_active_note(window as u64).await
            })
        });
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "httpRequest",
            move |ctx: Ctx<'js>, url: String, opts: Opt<Value<'js>>| {
                let mut req = HttpRequest {
                    url,
                    method: "GET".into(),
                    headers: std::collections::BTreeMap::new(),
                    body: None,
                    timeout_ms: None,
                };
                if let Some(val) = opts.0
                    && !val.is_null()
                    && !val.is_undefined()
                {
                    let json = js_to_json(&ctx, val).map_err(|e| js_err_from_ext(&ctx, e))?;
                    if let Some(obj) = json.as_object() {
                        if let Some(m) = obj.get("method").and_then(JsonValue::as_str) {
                            req.method = m.to_string();
                        }
                        if let Some(b) = obj.get("body").and_then(JsonValue::as_str) {
                            req.body = Some(b.to_string());
                        }
                        if let Some(t) = obj.get("timeoutMs").and_then(JsonValue::as_u64) {
                            req.timeout_ms = Some(t);
                        }
                        if let Some(headers) = obj.get("headers").and_then(JsonValue::as_object) {
                            for (k, v) in headers {
                                if let Some(s) = v.as_str() {
                                    req.headers.insert(k.clone(), s.to_string());
                                }
                            }
                        }
                    }
                }
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move { h.http_request(req).await })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "uiNotice",
            move |ctx: Ctx<'js>, window: f64, message: String| {
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move {
                    h.ui_notice(window as u64, message).await
                })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!("storageGet", move |ctx: Ctx<'js>, key: String| {
            let h = h.clone();
            wrap_host_result(&ctx, &ac, async move { h.storage_get(key).await })
        });
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "storageSet",
            move |ctx: Ctx<'js>, key: String, value: Value<'js>| {
                let json = js_to_json(&ctx, value).map_err(|e| js_err_from_ext(&ctx, e))?;
                let (h, closed) = (h.clone(), closed.clone());
                wrap_host_result(&ctx, &ac, async move {
                    if key.starts_with("state:") && closed.load(Ordering::Acquire) {
                        return Err(ExtError::Host("newer scripts are loaded".into()));
                    }
                    h.storage_set(key, json).await
                })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!("storageDelete", move |ctx: Ctx<'js>, key: String| {
            let h = h.clone();
            wrap_host_result(&ctx, &ac, async move { h.storage_delete(key).await })
        });
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!("workspaceState", move |ctx: Ctx<'js>, window: f64| {
            let h = h.clone();
            wrap_host_result(
                &ctx,
                &ac,
                async move { h.workspace_state(window as u64).await },
            )
        });
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!(
            "workspaceDispatch",
            move |ctx: Ctx<'js>, window: f64, action: Value<'js>| {
                let json = js_to_json(&ctx, action).map_err(|e| js_err_from_ext(&ctx, e))?;
                let parsed: WorkspaceAction = serde_json::from_value(json).map_err(|e| {
                    js_err_from_ext(
                        &ctx,
                        ExtError::Host(format!("invalid workspace action: {e}")),
                    )
                })?;
                let h = h.clone();
                wrap_host_result(&ctx, &ac, async move {
                    h.workspace_dispatch(window as u64, parsed).await
                })
            }
        );
    }

    bind_host!("refresh", move || host.refresh());

    ctx.globals()
        .set(name, bridge)
        .map_err(|e| ExtError::Js(e.to_string()))?;

    Ok(())
}

fn truncate_utf8(mut s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s
}

// Avoid rquickjs Array::len(), which panics when length > i32::MAX.
fn js_array_len<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    cap: usize,
    what: &str,
) -> Result<usize, ExtError> {
    let len_val: Value = obj
        .get("length")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if let Some(n) = len_val.as_int() {
        if n < 0 {
            return Err(ExtError::Output(format!("{what} has negative length")));
        }
        return Ok((n as usize).min(cap));
    }
    if let Some(f) = len_val.as_float()
        && f.is_finite()
        && f >= 0.0
    {
        return Ok(f.min(cap as f64) as usize);
    }
    Err(ExtError::Output(format!("{what} has invalid array length")))
}

fn js_scalar_string<'js>(val: Value<'js>, what: &str) -> Result<String, ExtError> {
    if val.is_null() || val.is_undefined() {
        return Ok(String::new());
    }
    if let Some(s) = val.as_string() {
        return s.to_string().map_err(|e| ExtError::Output(e.to_string()));
    }
    if let Some(b) = val.as_bool() {
        return Ok(b.to_string());
    }
    if let Some(n) = val.as_int() {
        return Ok(n.to_string());
    }
    if let Some(f) = val.as_float() {
        return Ok(f.to_string());
    }
    Err(ExtError::Output(format!("{what} must be a scalar value")))
}

fn expect_plain_object<'js>(val: Value<'js>, what: &str) -> Result<Object<'js>, ExtError> {
    if val.is_array() {
        return Err(ExtError::Output(format!("{what} must be a plain object")));
    }
    val.into_object()
        .ok_or_else(|| ExtError::Output(format!("{what} must be a string or object")))
}

fn parse_string_list<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    what: &str,
) -> Result<Vec<String>, ExtError> {
    let items_val: Value = obj
        .get("items")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let arr = items_val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} list output requires items array")))?;
    let count = js_array_len(
        ctx,
        arr.as_object(),
        MAX_BLOCK_LIST_ITEMS,
        &format!("{what}.items"),
    )?;
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        let item_val: Value = arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
        let s = js_scalar_string(item_val, &format!("{what}.items[{i}]"))?;
        items.push(truncate_utf8(s, MAX_BLOCK_LIST_ITEM_BYTES));
    }
    Ok(items)
}

fn parse_kv_pair_array<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    what: &str,
) -> Result<Vec<(String, String)>, ExtError> {
    let arr = val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} must be an array")))?;
    let count = js_array_len(ctx, arr.as_object(), MAX_BLOCK_KV_PAIRS, what)?;
    let mut pairs = Vec::with_capacity(count);
    for i in 0..count {
        let pair_val: Value = arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
        let pair = pair_val
            .into_array()
            .ok_or_else(|| ExtError::Output(format!("{what}[{i}] must be a [key, value] array")))?;
        let pair_obj = pair.as_object();
        if js_array_len(ctx, pair_obj, 3, &format!("{what}[{i}]"))? != 2 {
            return Err(ExtError::Output(format!(
                "{what}[{i}] must have 2 elements"
            )));
        }
        let k_val: Value = pair_obj
            .get(0)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let v_val: Value = pair_obj
            .get(1)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let k = js_scalar_string(k_val, &format!("{what}[{i}][0]"))?;
        let v = js_scalar_string(v_val, &format!("{what}[{i}][1]"))?;
        pairs.push((
            truncate_utf8(k, MAX_BLOCK_KV_KEY_BYTES),
            truncate_utf8(v, MAX_BLOCK_KV_VALUE_BYTES),
        ));
    }
    Ok(pairs)
}

fn parse_kv_record<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    what: &str,
) -> Result<Vec<(String, String)>, ExtError> {
    let entries = expect_plain_object(val, what)?;
    let keys: Vec<String> = entries
        .own_keys::<String>(Filter::new().string())
        .take(MAX_BLOCK_KV_PAIRS)
        .collect::<Result<Vec<_>, _>>()
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let mut pairs = Vec::with_capacity(keys.len());
    for key in keys {
        let v_val: Value = entries
            .get(key.as_str())
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let v = js_scalar_string(v_val, &format!("{what}[\"{key}\"]"))?;
        pairs.push((
            truncate_utf8(key, MAX_BLOCK_KV_KEY_BYTES),
            truncate_utf8(v, MAX_BLOCK_KV_VALUE_BYTES),
        ));
    }
    Ok(pairs)
}

struct ParsedTable {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    links: Vec<Option<String>>,
}

fn parse_table<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    what: &str,
) -> Result<ParsedTable, ExtError> {
    let cols_val: Value = obj
        .get("columns")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let cols_arr = cols_val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} table output requires columns array")))?;
    let col_count = js_array_len(
        ctx,
        cols_arr.as_object(),
        MAX_BLOCK_TABLE_COLS,
        &format!("{what}.columns"),
    )?;
    let mut columns = Vec::with_capacity(col_count);
    for i in 0..col_count {
        let c_val: Value = cols_arr
            .get(i)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let s = js_scalar_string(c_val, &format!("{what}.columns[{i}]"))?;
        columns.push(truncate_utf8(s, MAX_BLOCK_TABLE_CELL_BYTES));
    }

    let rows_val: Value = obj
        .get("rows")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let rows_arr = rows_val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} table output requires rows array")))?;
    let row_count = js_array_len(
        ctx,
        rows_arr.as_object(),
        MAX_BLOCK_TABLE_ROWS,
        &format!("{what}.rows"),
    )?;
    let mut rows = Vec::with_capacity(row_count);
    for r in 0..row_count {
        let row_val: Value = rows_arr
            .get(r)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let row_arr = row_val
            .into_array()
            .ok_or_else(|| ExtError::Output(format!("{what}.rows[{r}] must be an array")))?;
        let present = js_array_len(
            ctx,
            row_arr.as_object(),
            col_count,
            &format!("{what}.rows[{r}]"),
        )?;
        let mut cells = Vec::with_capacity(col_count);
        for c in 0..present {
            let cell_val: Value = row_arr
                .get(c)
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let s = js_scalar_string(cell_val, &format!("{what}.rows[{r}][{c}]"))?;
            cells.push(truncate_utf8(s, MAX_BLOCK_TABLE_CELL_BYTES));
        }
        cells.resize(col_count, String::new());
        rows.push(cells);
    }

    let links_val: Value = obj
        .get("links")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let mut links = Vec::with_capacity(row_count);
    if !links_val.is_undefined() && !links_val.is_null() {
        let links_arr = links_val
            .into_array()
            .ok_or_else(|| ExtError::Output(format!("{what}.links must be an array")))?;
        let present = js_array_len(
            ctx,
            links_arr.as_object(),
            row_count,
            &format!("{what}.links"),
        )?;
        for r in 0..present {
            let l_val: Value = links_arr
                .get(r)
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if l_val.is_null() || l_val.is_undefined() {
                links.push(None);
            } else if let Some(s) = l_val.as_string() {
                let s = s.to_string().map_err(|e| ExtError::Output(e.to_string()))?;
                links.push(Some(truncate_utf8(s, MAX_BLOCK_TABLE_LINK_BYTES)));
            } else {
                return Err(ExtError::Output(format!(
                    "{what}.links[{r}] must be a string or null"
                )));
            }
        }
    }
    links.resize(row_count, None);
    Ok(ParsedTable {
        columns,
        rows,
        links,
    })
}

fn parse_block_output<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    val: Value<'js>,
) -> Result<CustomBlockOutput, ExtError> {
    if let Some(s) = val.as_string() {
        let text = s.to_string().map_err(|e| ExtError::Output(e.to_string()))?;
        return Ok(CustomBlockOutput::Text(truncate_utf8(
            text,
            MAX_BLOCK_TEXT_BYTES,
        )));
    }
    let what = format!("blocks[{name}]");
    let obj = expect_plain_object(val, &what)?;
    let kind_val: Value = obj
        .get("kind")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let kind = kind_val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what} return object missing kind")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    match kind.as_str() {
        "text" => {
            let text_val: Value = obj
                .get("text")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let text = text_val
                .as_string()
                .ok_or_else(|| {
                    ExtError::Output(format!("{what} text output requires text string"))
                })?
                .to_string()
                .map_err(|e| ExtError::Output(e.to_string()))?;
            Ok(CustomBlockOutput::Text(truncate_utf8(
                text,
                MAX_BLOCK_TEXT_BYTES,
            )))
        }
        "list" => Ok(CustomBlockOutput::List(parse_string_list(
            ctx, &obj, &what,
        )?)),
        "kv" => {
            let items_val: Value = obj
                .get("items")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if !items_val.is_undefined() && !items_val.is_null() {
                return Ok(CustomBlockOutput::Kv(parse_kv_pair_array(
                    ctx,
                    items_val,
                    &format!("{what}.items"),
                )?));
            }
            let entries_val: Value = obj
                .get("entries")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if !entries_val.is_undefined() && !entries_val.is_null() {
                return Ok(CustomBlockOutput::Kv(parse_kv_record(
                    ctx,
                    entries_val,
                    &format!("{what}.entries"),
                )?));
            }
            Err(ExtError::Output(format!(
                "{what} kv output requires items or entries"
            )))
        }
        "table" => {
            let table = parse_table(ctx, &obj, &what)?;
            Ok(CustomBlockOutput::Table {
                columns: table.columns,
                rows: table.rows,
                links: table.links,
            })
        }
        other => Err(ExtError::Output(format!(
            "{what} returned unsupported kind \"{other}\""
        ))),
    }
}

fn js_req_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    max_bytes: usize,
    what: &str,
) -> Result<String, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let s = val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a string")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    Ok(truncate_utf8(s, max_bytes))
}

fn js_opt_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    max_bytes: usize,
    what: &str,
) -> Result<Option<String>, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let s = val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a string")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    Ok(Some(truncate_utf8(s, max_bytes)))
}

fn js_bounded_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    max_bytes: usize,
    what: &str,
) -> Result<Option<String>, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let s = val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a string")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    if s.len() > max_bytes {
        return Err(ExtError::Output(format!(
            "{what}.{field} exceeds maximum {max_bytes} bytes"
        )));
    }
    Ok(Some(s))
}

fn js_opt_bool<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    what: &str,
) -> Result<bool, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(false);
    }
    val.as_bool()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a boolean")))
}

fn js_finite_f32<'js>(val: Value<'js>, what: &str) -> Result<f32, ExtError> {
    if let Some(n) = val.as_int() {
        return Ok(n as f32);
    }
    if let Some(f) = val.as_float() {
        if f.is_finite() {
            let out = f as f32;
            if out.is_finite() {
                return Ok(out);
            }
        }
        return Err(ExtError::Output(format!("{what} must be a finite number")));
    }
    Err(ExtError::Output(format!("{what} must be a number")))
}

fn js_req_f32<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    non_negative: bool,
    what: &str,
) -> Result<f32, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let v = js_finite_f32(val, &format!("{what}.{field}"))?;
    if non_negative && v < 0.0 {
        return Err(ExtError::Output(format!(
            "{what}.{field} must be non-negative"
        )));
    }
    Ok(v)
}

fn js_opt_f32<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    non_negative: bool,
    what: &str,
) -> Result<Option<f32>, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let v = js_finite_f32(val, &format!("{what}.{field}"))?;
    if non_negative && v < 0.0 {
        return Err(ExtError::Output(format!(
            "{what}.{field} must be non-negative"
        )));
    }
    Ok(Some(v))
}

fn js_canvas_dim<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    what: &str,
) -> Result<u32, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let dim = if let Some(n) = val.as_int() {
        if n < 0 {
            return Err(ExtError::Output(format!(
                "{what}.{field} must be non-negative"
            )));
        }
        n as u32
    } else if let Some(f) = val.as_float() {
        if !f.is_finite() || f < 0.0 || f.fract() != 0.0 || f > u32::MAX as f64 {
            return Err(ExtError::Output(format!(
                "{what}.{field} must be a non-negative integer"
            )));
        }
        f as u32
    } else {
        return Err(ExtError::Output(format!("{what}.{field} must be a number")));
    };
    if dim > MAX_CANVAS_DIM {
        return Err(ExtError::Output(format!(
            "{what}.{field} exceeds maximum {MAX_CANVAS_DIM}: {dim}"
        )));
    }
    Ok(dim)
}

fn parse_canvas_shape<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    what: &str,
) -> Result<CanvasShape, ExtError> {
    let obj = expect_plain_object(val, what)?;
    let kind = js_req_string(ctx, &obj, "kind", 32, what)?;
    match kind.as_str() {
        "rect" => Ok(CanvasShape::Rect {
            x: js_req_f32(ctx, &obj, "x", false, what)?,
            y: js_req_f32(ctx, &obj, "y", false, what)?,
            w: js_req_f32(ctx, &obj, "w", true, what)?,
            h: js_req_f32(ctx, &obj, "h", true, what)?,
            fill: js_opt_string(ctx, &obj, "fill", 64, what)?,
            stroke: js_opt_string(ctx, &obj, "stroke", 64, what)?,
            stroke_width: js_opt_f32(ctx, &obj, "strokeWidth", true, what)?,
        }),
        "line" => Ok(CanvasShape::Line {
            x1: js_req_f32(ctx, &obj, "x1", false, what)?,
            y1: js_req_f32(ctx, &obj, "y1", false, what)?,
            x2: js_req_f32(ctx, &obj, "x2", false, what)?,
            y2: js_req_f32(ctx, &obj, "y2", false, what)?,
            stroke: js_opt_string(ctx, &obj, "stroke", 64, what)?,
            stroke_width: js_opt_f32(ctx, &obj, "strokeWidth", true, what)?,
        }),
        "circle" => Ok(CanvasShape::Circle {
            cx: js_req_f32(ctx, &obj, "cx", false, what)?,
            cy: js_req_f32(ctx, &obj, "cy", false, what)?,
            r: js_req_f32(ctx, &obj, "r", true, what)?,
            fill: js_opt_string(ctx, &obj, "fill", 64, what)?,
            stroke: js_opt_string(ctx, &obj, "stroke", 64, what)?,
            stroke_width: js_opt_f32(ctx, &obj, "strokeWidth", true, what)?,
        }),
        "text" => Ok(CanvasShape::Text {
            x: js_req_f32(ctx, &obj, "x", false, what)?,
            y: js_req_f32(ctx, &obj, "y", false, what)?,
            text: js_req_string(ctx, &obj, "text", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
            color: js_opt_string(ctx, &obj, "color", 64, what)?,
            size: js_opt_f32(ctx, &obj, "size", true, what)?,
        }),
        other => Err(ExtError::Output(format!(
            "{what} has unsupported shape kind \"{other}\""
        ))),
    }
}

fn parse_canvas_rgba<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    width: u32,
    height: u32,
    what: &str,
) -> Result<Option<Vec<u8>>, ExtError> {
    let val: Value = obj
        .get("rgba")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ExtError::Output(format!("{what}.rgba buffer size overflow")))?;
    let bytes = if let Ok(ta) = TypedArray::<u8>::from_value(val.clone()) {
        // Safe: no JS runs while the slice is borrowed.
        let slice = unsafe { ta.as_bytes() }
            .ok_or_else(|| ExtError::Output(format!("{what}.rgba Uint8Array is detached")))?;
        if slice.len() != expected {
            return Err(ExtError::Output(format!(
                "{what}.rgba length mismatch: expected {expected}, got {}",
                slice.len()
            )));
        }
        slice.to_vec()
    } else if let Some(ab) = ArrayBuffer::from_value(val) {
        // Safe: no JS runs while the slice is borrowed.
        let slice = unsafe { ab.as_bytes() }
            .ok_or_else(|| ExtError::Output(format!("{what}.rgba ArrayBuffer is detached")))?;
        if slice.len() != expected {
            return Err(ExtError::Output(format!(
                "{what}.rgba length mismatch: expected {expected}, got {}",
                slice.len()
            )));
        }
        slice.to_vec()
    } else {
        return Err(ExtError::Output(format!(
            "{what}.rgba must be a Uint8Array or ArrayBuffer"
        )));
    };
    Ok(Some(bytes))
}

fn parse_ui_node<'js>(
    ctx: &Ctx<'js>,
    what: &str,
    val: Value<'js>,
    depth: usize,
    node_count: &mut usize,
) -> Result<UiNode, ExtError> {
    if depth > MAX_UI_DEPTH {
        return Err(ExtError::Output(format!(
            "{what} exceeds maximum depth {MAX_UI_DEPTH}"
        )));
    }
    *node_count += 1;
    if *node_count > MAX_UI_NODES {
        return Err(ExtError::Output(format!(
            "{what} exceeds maximum node count {MAX_UI_NODES}"
        )));
    }
    if let Some(s) = val.as_string() {
        let text = s.to_string().map_err(|e| ExtError::Output(e.to_string()))?;
        return Ok(UiNode::Text {
            text: truncate_utf8(text, MAX_BLOCK_TEXT_BYTES),
            muted: false,
            bold: false,
            mono: false,
        });
    }
    let obj = expect_plain_object(val, what)?;
    let kind = js_req_string(ctx, &obj, "kind", 32, what)?;
    match kind.as_str() {
        "text" => Ok(UiNode::Text {
            text: js_req_string(ctx, &obj, "text", MAX_BLOCK_TEXT_BYTES, what)?,
            muted: js_opt_bool(ctx, &obj, "muted", what)?,
            bold: js_opt_bool(ctx, &obj, "bold", what)?,
            mono: js_opt_bool(ctx, &obj, "mono", what)?,
        }),
        "badge" => Ok(UiNode::Badge {
            text: js_req_string(ctx, &obj, "text", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
            tone: js_opt_string(ctx, &obj, "tone", 32, what)?,
        }),
        "divider" => Ok(UiNode::Divider),
        "button" => {
            let payload_val: Value = obj
                .get("payload")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let payload = if payload_val.is_undefined() || payload_val.is_null() {
                None
            } else {
                Some(js_to_json(ctx, payload_val)?)
            };
            Ok(UiNode::Button {
                label: js_req_string(ctx, &obj, "label", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
                action: js_req_string(ctx, &obj, "action", MAX_BLOCK_KV_KEY_BYTES, what)?,
                payload,
            })
        }
        "input" => {
            let id = js_bounded_string(ctx, &obj, "id", MAX_INPUT_ID_BYTES, what)?
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| ExtError::Output(format!("{what}.id must be a non-empty string")))?;
            let value = js_bounded_string(ctx, &obj, "value", MAX_INPUT_VALUE_BYTES, what)?
                .unwrap_or_default();
            let placeholder =
                js_bounded_string(ctx, &obj, "placeholder", MAX_INPUT_PLACEHOLDER_BYTES, what)?;
            let submit_action =
                js_bounded_string(ctx, &obj, "submitAction", MAX_INPUT_ACTION_BYTES, what)?
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        ExtError::Output(format!("{what}.submitAction must be a non-empty string"))
                    })?;
            Ok(UiNode::Input {
                id,
                value,
                placeholder,
                submit_action,
            })
        }
        "link" => Ok(UiNode::Link {
            label: js_req_string(ctx, &obj, "label", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
            path: js_req_string(ctx, &obj, "path", MAX_BLOCK_TABLE_LINK_BYTES, what)?,
        }),
        "kv" => {
            let entries_val: Value = obj
                .get("entries")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if entries_val.is_array() {
                return Ok(UiNode::Kv {
                    entries: parse_kv_pair_array(ctx, entries_val, &format!("{what}.entries"))?,
                });
            }
            if !entries_val.is_undefined() && !entries_val.is_null() {
                return Ok(UiNode::Kv {
                    entries: parse_kv_record(ctx, entries_val, &format!("{what}.entries"))?,
                });
            }
            Err(ExtError::Output(format!("{what} kv node requires entries")))
        }
        "list" => Ok(UiNode::List {
            items: parse_string_list(ctx, &obj, what)?,
        }),
        "table" => {
            let table = parse_table(ctx, &obj, what)?;
            Ok(UiNode::Table {
                columns: table.columns,
                rows: table.rows,
                links: table.links,
            })
        }
        "row" | "col" => {
            let gap = js_opt_f32(ctx, &obj, "gap", true, what)?.unwrap_or(0.0);
            let children_val: Value = obj
                .get("children")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let mut children = Vec::new();
            if !children_val.is_undefined() && !children_val.is_null() {
                let arr = children_val
                    .into_array()
                    .ok_or_else(|| ExtError::Output(format!("{what}.children must be an array")))?;
                let count = js_array_len(
                    ctx,
                    arr.as_object(),
                    MAX_UI_NODES + 1,
                    &format!("{what}.children"),
                )?;
                if count > MAX_UI_NODES {
                    return Err(ExtError::Output(format!(
                        "{what} exceeds maximum node count {MAX_UI_NODES}"
                    )));
                }
                children.reserve(count);
                for i in 0..count {
                    let child_val: Value =
                        arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
                    let child_what = format!("{what}.children[{i}]");
                    children.push(parse_ui_node(
                        ctx,
                        &child_what,
                        child_val,
                        depth + 1,
                        node_count,
                    )?);
                }
            }
            if kind == "row" {
                Ok(UiNode::Row { gap, children })
            } else {
                Ok(UiNode::Col { gap, children })
            }
        }
        "canvas" => {
            let width = js_canvas_dim(ctx, &obj, "width", what)?;
            let height = js_canvas_dim(ctx, &obj, "height", what)?;
            let shapes_val: Value = obj
                .get("shapes")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let mut shapes = Vec::new();
            if !shapes_val.is_undefined() && !shapes_val.is_null() {
                let arr = shapes_val
                    .into_array()
                    .ok_or_else(|| ExtError::Output(format!("{what}.shapes must be an array")))?;
                let count = js_array_len(
                    ctx,
                    arr.as_object(),
                    MAX_CANVAS_SHAPES + 1,
                    &format!("{what}.shapes"),
                )?;
                if count > MAX_CANVAS_SHAPES {
                    return Err(ExtError::Output(format!(
                        "{what}.shapes exceeds maximum {MAX_CANVAS_SHAPES}"
                    )));
                }
                shapes.reserve(count);
                for i in 0..count {
                    let shape_val: Value =
                        arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
                    shapes.push(parse_canvas_shape(
                        ctx,
                        shape_val,
                        &format!("{what}.shapes[{i}]"),
                    )?);
                }
            }
            let rgba = parse_canvas_rgba(ctx, &obj, width, height, what)?;
            Ok(UiNode::Canvas {
                width,
                height,
                shapes,
                rgba,
            })
        }
        other => Err(ExtError::Output(format!(
            "{what} returned unsupported kind \"{other}\""
        ))),
    }
}

fn parse_optional_typed<T: DeserializeOwned>(
    val: JsonValue,
    what: &str,
) -> Result<Option<T>, ExtError> {
    if val.is_null() {
        return Ok(None);
    }
    serde_json::from_value(val)
        .map(Some)
        .map_err(|e| ExtError::Output(format!("{what} returned invalid value: {e}")))
}

tokio::task_local! {
    /// The window whose call this task runs.
    pub(crate) static WINDOW: u64;
}

fn host_api<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>, ExtError> {
    let api: Object = ctx
        .globals()
        .get("__rnote_host_api")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let window = WINDOW.try_with(|w| *w).unwrap_or(0);
    // The call that follows reads it at once, before other JavaScript runs.
    api.set("window", window as f64)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    Ok(api)
}

async fn run_with_deadline<T, F>(
    generation: &Arc<Generation>,
    method: &str,
    timeout: Duration,
    fut: F,
) -> Result<T, ExtError>
where
    F: std::future::Future<Output = Result<T, ExtError>>,
{
    run_in(&generation.front, generation, method, timeout, fut).await
}

async fn run_in<T, F>(
    lane: &Lane,
    generation: &Generation,
    method: &str,
    timeout: Duration,
    fut: F,
) -> Result<T, ExtError>
where
    F: std::future::Future<Output = Result<T, ExtError>>,
{
    let _turn = lane.turn.lock().await;
    let call_cancel = Arc::new(CallCancel::default());
    {
        let mut slot = lane.active.lock().unwrap_or_else(|e| e.into_inner());
        *slot = call_cancel.clone();
    }
    let _cancel_guard = CancelGuard(call_cancel);
    let guard = generation.deadlines.arm(timeout);
    let mut fut = std::pin::pin!(fut);
    let turns = std::future::poll_fn(|cx| {
        let turn = &generation.deadlines.turn_ms;
        turn.store(now_monotonic_ms(), Ordering::Relaxed);
        fut.as_mut().poll(cx)
    });
    let res = tokio::time::timeout(timeout + TIMEOUT_GRACE, turns).await;
    let interrupted = guard.was_interrupted();
    drop(guard);
    match res {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(err)) => {
            if interrupted {
                Err(ExtError::Timeout(format!(
                    "{method} timed out after {} ms",
                    timeout.as_millis()
                )))
            } else {
                Err(err)
            }
        }
        Err(_) => Err(ExtError::Timeout(format!(
            "{method} timed out after {} ms",
            timeout.as_millis()
        ))),
    }
}

async fn call_host_async<A>(
    generation: &Arc<Generation>,
    method: &str,
    args: A,
    timeout: Duration,
) -> Result<JsonValue, ExtError>
where
    A: for<'js> rquickjs::function::IntoArgs<'js> + Send + 'static,
{
    let method_name = method.to_string();
    let fut = generation
        .context
        .async_with(async move |ctx| -> Result<JsonValue, ExtError> {
            let api = host_api(&ctx)?;
            let func: Function = api
                .get(method_name.as_str())
                .catch(&ctx)
                .map_err(|e| format_js_error(&ctx, e))?;
            let promise: Promise = func
                .call(args)
                .catch(&ctx)
                .map_err(|e| format_js_error(&ctx, e))?;
            let val: Value = promise
                .into_future()
                .await
                .catch(&ctx)
                .map_err(|e| format_js_error(&ctx, e))?;
            js_to_json(&ctx, val)
        });
    run_with_deadline(generation, method, timeout, fut).await
}

async fn call_host_json_arg(
    generation: &Arc<Generation>,
    method: &str,
    payload: JsonValue,
    timeout: Duration,
) -> Result<JsonValue, ExtError> {
    let method_name = method.to_string();
    let timeout_ms = timeout.as_millis() as f64;
    let fut = generation
        .context
        .async_with(async move |ctx| -> Result<JsonValue, ExtError> {
            let api = host_api(&ctx)?;
            let func: Function = api
                .get(method_name.as_str())
                .catch(&ctx)
                .map_err(|e| format_js_error(&ctx, e))?;
            let input_js = json_to_js(&ctx, &payload)?;
            let promise: Promise = func
                .call((input_js, timeout_ms))
                .catch(&ctx)
                .map_err(|e| format_js_error(&ctx, e))?;
            let val: Value = promise
                .into_future()
                .await
                .catch(&ctx)
                .map_err(|e| format_js_error(&ctx, e))?;
            js_to_json(&ctx, val)
        });
    run_with_deadline(generation, method, timeout, fut).await
}

/// A file as a rule sees it.
struct RuleNote {
    row: QueryNote,
    shown: JsonValue,
}

impl RuleNote {
    fn new(file: &ProposedFile) -> Self {
        let kind = FileKind::of(&file.path);
        let text = file.text.as_deref();
        let is_note = kind == FileKind::Note;
        let row = match text.filter(|_| is_note) {
            Some(text) => QueryNote::read(&file.path, text),
            None => QueryNote::named(&file.path),
        };
        let props = text.filter(|_| is_note).map(parse_front_matter);
        let props: serde_json::Map<String, JsonValue> = props
            .into_iter()
            .flatten()
            .map(|p| (p.key, prop_json(p.value)))
            .collect();
        let shown = serde_json::json!({
            "path": row.path,
            "title": row.title,
            "type": kind.as_str(),
            "props": props,
            "tags": row.tags,
            "text": text.unwrap_or_default(),
        });
        Self { row, shown }
    }
}

fn prop_json(value: PropValue) -> JsonValue {
    match value {
        PropValue::Text(text) => text.into(),
        PropValue::Number(text) => match serde_json::from_str::<serde_json::Number>(&text) {
            Ok(number) => number.into(),
            Err(_) => text.into(),
        },
        PropValue::Bool(on) => on.into(),
        PropValue::List(items) => items.into(),
        PropValue::Null => JsonValue::Null,
    }
}

fn prop_node(value: JsonValue) -> PropNode {
    PropNode::Scalar(match value {
        JsonValue::Null => PropScalar::Null,
        JsonValue::Bool(on) => PropScalar::Bool(on),
        JsonValue::Number(n) => PropScalar::Number(n.to_string()),
        JsonValue::String(text) => PropScalar::Text(text),
        JsonValue::Array(items) => {
            return PropNode::List(items.into_iter().map(prop_node).collect());
        }
        JsonValue::Object(map) => {
            let entries = map.into_iter().map(|(k, v)| (k, prop_node(v)));
            return PropNode::Map(entries.collect());
        }
    })
}

/// The numbers of the `queries` for which `test` holds.
fn matching(queries: &[String], test: impl Fn(&String) -> bool) -> Vec<usize> {
    let all = queries.iter().enumerate();
    all.filter(|(_, query)| test(query))
        .map(|(n, _)| n)
        .collect()
}

/// A rule whose query has no filter would match everything, so it must be an error.
fn check_rules(rules: &RuleList) -> Result<(), ExtError> {
    let allows = rules.allows.iter().map(|rule| &rule.query);
    let all = allows.chain(&rules.checks).chain(&rules.guards);
    for query in all.chain(&rules.stamps) {
        if parse_query_spec(query).filters.is_empty() {
            return Err(ExtError::Output(format!(
                "\"{query}\" is not a query, such as \"path:Inbox/\", \"tag:paper\" or \"type:any\""
            )));
        }
    }
    for query in &rules.checks {
        if parse_query_spec(query).names_kind() {
            return Err(ExtError::Output(format!(
                "\"{query}\" has a type, and check takes notes only: leave the type out, or use guard for files"
            )));
        }
    }
    for query in &rules.stamps {
        if parse_query_spec(query).never_takes(FileKind::Note) {
            return Err(ExtError::Output(format!(
                "\"{query}\" matches no note, and stamp takes notes only"
            )));
        }
    }
    Ok(())
}

/// An `every` of the config.
pub struct Every {
    generation: Arc<Generation>,
    n: usize,
    ran: AtomicBool,
    pub time: Duration,
}

impl Drop for Every {
    fn drop(&mut self) {
        self.tick();
    }
}

impl Every {
    fn tick(&self) {
        if !self.ran.swap(true, Ordering::Relaxed) {
            self.generation.ticks.send_modify(|n| *n += 1);
        }
    }

    pub async fn run(&self, timeout: Duration) -> Result<(), ExtError> {
        let done = self.run_once(timeout).await;
        self.tick();
        done
    }

    async fn run_once(&self, timeout: Duration) -> Result<(), ExtError> {
        let retired = || self.generation.retired.load(Ordering::Acquire);
        let (n, timeout_ms) = (self.n as f64, timeout.as_millis() as f64);
        let fut = self.generation.context.async_with(
            async move |ctx| -> Result<Option<String>, ExtError> {
                let api = host_api(&ctx)?;
                let run = async {
                    let run: Function = api.get("runEvery")?;
                    let done: Promise = run.call((n, timeout_ms))?;
                    done.into_future::<Option<String>>().await
                };
                let done = run.await;
                done.catch(&ctx).map_err(|e| format_js_error(&ctx, e))
            },
        );
        let lane = &self.generation.back;
        let fut = async move { if retired() { Ok(None) } else { fut.await } };
        let done = run_in(lane, &self.generation, "it", timeout, fut).await;
        let why = match done {
            _ if retired() => return Ok(()),
            Ok(None) => return Ok(()),
            Ok(Some(why)) => why,
            Err(e) => e.to_string(),
        };
        let at = &self.generation.manifest.every[self.n].at;
        Err(ExtError::Host(format!("every ({at}): {why}")))
    }
}

/// Async QuickJS runtime with embedded Effect-TS and the `rnote` SDK.
pub struct ExtRuntime {
    host: Arc<dyn ExtHost>,
    logs: LogBuffer,
    current: Arc<tokio::sync::RwLock<Arc<Generation>>>,
    reload_lock: tokio::sync::Mutex<()>,
    manifest: Mutex<ExtManifest>,
    start: Instant,
}

impl ExtRuntime {
    pub async fn new(host: Arc<dyn ExtHost>) -> Result<Self, ExtError> {
        let logs: LogBuffer = Arc::new(Mutex::new(LogState {
            entries: VecDeque::new(),
            total_bytes: 0,
        }));
        let start = Instant::now();
        let initial = Generation::new(host.clone(), logs.clone(), HashMap::new(), start).await?;
        Ok(Self {
            host,
            logs,
            current: Arc::new(tokio::sync::RwLock::new(Arc::new(initial))),
            reload_lock: tokio::sync::Mutex::new(()),
            manifest: Mutex::new(ExtManifest::default()),
            start,
        })
    }

    /// Evaluates modules in a fresh isolated generation and swaps it in only on success.
    pub async fn reload_modules(&self, modules: &[ModuleSource]) -> Result<ExtManifest, ExtError> {
        let mut roots = HashMap::new();
        let mut prepared = Vec::with_capacity(modules.len());
        for (idx, module) in modules.iter().enumerate() {
            if module.source.len() > MAX_MODULE_BYTES {
                return Err(ExtError::Io(format!(
                    "module exceeds maximum size limit ({MAX_MODULE_BYTES} bytes): {}",
                    module.name
                )));
            }
            let root_id = idx.to_string();
            if let Some(dir) = &module.base_dir {
                let root = ModuleRoot {
                    dir: dir.clone(),
                    files: module.files.clone(),
                };
                roots.insert(root_id.clone(), root);
            }
            let name = if module.name.trim().is_empty() {
                ENTRY_NAME.to_string()
            } else {
                module.name.trim_start_matches('/').to_string()
            };
            let code = if is_js_module_name(&name) {
                module.source.clone()
            } else {
                strip_typescript_module(&module.source)
            };
            prepared.push((format!("{MOD_PREFIX}{root_id}/{name}"), code));
        }

        if let Some(files) = modules.iter().find_map(|m| m.files.as_ref()) {
            roots.insert(LIB_ROOT.into(), ModuleRoot::lib(files));
        }

        let _reload_guard = self.reload_lock.lock().await;
        let mut next_gen =
            Generation::new(self.host.clone(), self.logs.clone(), roots, self.start).await?;

        let current = self.current.clone();
        let guard = next_gen.deadlines.arm(RELOAD_TIMEOUT);
        let stage_res = tokio::time::timeout(
            RELOAD_TIMEOUT + TIMEOUT_GRACE,
            next_gen
                .context
                .async_with(async move |ctx| -> Result<_, ExtError> {
                    let api = host_api(&ctx)?;
                    let begin: Function = api
                        .get("beginStaging")
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                    let _: () = begin
                        .call(())
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;

                    let stage: Function = api
                        .get("stageModule")
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                    for (mod_name, js_source) in prepared {
                        let declared = Module::declare(ctx.clone(), mod_name.as_bytes(), js_source)
                            .catch(&ctx)
                            .map_err(|e| format_js_error(&ctx, e))?;
                        let (module, promise) = declared
                            .eval()
                            .catch(&ctx)
                            .map_err(|e| format_js_error(&ctx, e))?;
                        let _: Value = promise
                            .into_future()
                            .await
                            .catch(&ctx)
                            .map_err(|e| format_js_error(&ctx, e))?;
                        let default_export: Value = module
                            .get("default")
                            .catch(&ctx)
                            .map_err(|e| format_js_error(&ctx, e))?;
                        let file = mod_name.rsplit('/').next().unwrap_or_default();
                        let staged: Promise = stage
                            .call((default_export, file))
                            .catch(&ctx)
                            .map_err(|e| format_js_error(&ctx, e))?;
                        staged
                            .into_future::<()>()
                            .await
                            .catch(&ctx)
                            .map_err(|e| format_js_error(&ctx, e))?;
                    }

                    // From here on calls wait for the new scripts, which take over what the
                    // old ones saved last.
                    let current = current.write_owned().await;
                    let (front, back) = (current.front.turn.clone(), current.back.turn.clone());
                    let last = async { (front.lock_owned().await, back.lock_owned().await) };
                    let turns = tokio::time::timeout(LAST_CALLS, last).await.ok();
                    let closed = Closed::new(current.clone());

                    let commit: Function = api
                        .get("commitStaging")
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                    let committed: Promise = commit
                        .call(())
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                    let manifest_val: Value = committed
                        .into_future()
                        .await
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                    let manifest_json = js_to_json(&ctx, manifest_val)?;
                    let mut manifest: ExtManifest = serde_json::from_value(manifest_json)
                        .map_err(|e| ExtError::Output(format!("invalid manifest: {e}")))?;
                    manifest.settings.normalize().map_err(ExtError::Output)?;
                    check_rules(&manifest.rules)?;
                    Ok((manifest, current, turns, closed))
                }),
        )
        .await;
        let interrupted = guard.was_interrupted();
        drop(guard);

        let (manifest, mut current, turns, closed) = match stage_res {
            Ok(Ok(staged)) => staged,
            Ok(Err(_)) if interrupted => {
                return Err(ExtError::Timeout(format!(
                    "reload timed out after {} ms",
                    RELOAD_TIMEOUT.as_millis()
                )));
            }
            Ok(Err(err)) => return Err(err),
            Err(_) => {
                return Err(ExtError::Timeout(format!(
                    "reload timed out after {} ms",
                    RELOAD_TIMEOUT.as_millis()
                )));
            }
        };

        next_gen.manifest = manifest.clone();
        current.retire();
        drop(closed);
        *current = Arc::new(next_gen);
        drop(turns);
        *self.manifest.lock().unwrap_or_else(|e| e.into_inner()) = manifest.clone();
        Ok(manifest)
    }

    pub async fn reload_from_source(
        &self,
        source: &str,
        base_dir: Option<&Path>,
    ) -> Result<ExtManifest, ExtError> {
        let module = ModuleSource {
            name: ENTRY_NAME.to_string(),
            source: source.to_string(),
            base_dir: base_dir.map(Path::to_path_buf),
            files: None,
        };
        self.reload_modules(&[module]).await
    }

    pub async fn reload_file(&self, path: &Path) -> Result<ExtManifest, ExtError> {
        let source = read_module_file(path)?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(ENTRY_NAME)
            .to_string();
        let module = ModuleSource {
            name,
            source,
            base_dir: path.parent().map(Path::to_path_buf),
            files: None,
        };
        self.reload_modules(&[module]).await
    }

    pub async fn reload_config(
        &self,
        source: &str,
        base_dir: Option<&Path>,
    ) -> Result<ExtManifest, ExtError> {
        self.reload_from_source(source, base_dir).await
    }

    pub fn manifest(&self) -> ExtManifest {
        self.manifest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn logs(&self) -> Vec<LogEntry> {
        self.logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .iter()
            .cloned()
            .collect()
    }

    async fn active_generation(&self) -> Arc<Generation> {
        self.current.read().await.clone()
    }

    /// The scripts of now, after each of their timers ran once or took too long.
    async fn ready_generation(&self) -> Arc<Generation> {
        let ready = async {
            loop {
                let generation = self.active_generation().await;
                generation.first_runs().await;
                if !generation.retired.load(Ordering::Acquire) {
                    return generation;
                }
            }
        };
        match tokio::time::timeout(FIRST_RUNS, ready).await {
            Ok(generation) => generation,
            Err(_) => self.active_generation().await,
        }
    }

    /// The timers of the scripts that run now. They keep to these scripts after a reload.
    pub async fn every(&self) -> Vec<Every> {
        let generation = self.active_generation().await;
        let times = generation.manifest.every.iter().enumerate();
        let of = |(n, spec): (usize, &EverySpec)| Every {
            generation: generation.clone(),
            n,
            ran: AtomicBool::new(false),
            time: Duration::from_millis(spec.ms),
        };
        times.map(of).collect()
    }

    pub async fn eval_block(
        &self,
        name: &str,
        source: &str,
        note_path: &str,
        timeout: Duration,
    ) -> Result<CustomBlockOutput, ExtError> {
        let generation = self.active_generation().await;
        let name_owned = name.to_string();
        let source_owned = source.to_string();
        let note_owned = note_path.to_string();
        let timeout_ms = timeout.as_millis() as f64;
        let fut = generation.context.async_with(
            async move |ctx| -> Result<CustomBlockOutput, ExtError> {
                let api = host_api(&ctx)?;
                let func: Function = api
                    .get("runBlock")
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                let promise: Promise = func
                    .call((name_owned.clone(), source_owned, note_owned, timeout_ms))
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                let val: Value = promise
                    .into_future()
                    .await
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                parse_block_output(&ctx, &name_owned, val)
            },
        );
        run_with_deadline(&generation, "runBlock", timeout, fut).await
    }

    pub async fn run_command(
        &self,
        name: &str,
        note_path: &str,
        timeout: Duration,
    ) -> Result<(), ExtError> {
        let generation = self.active_generation().await;
        let timeout_ms = timeout.as_millis() as f64;
        let _ = call_host_async(
            &generation,
            "runCommand",
            (name.to_string(), note_path.to_string(), timeout_ms),
            timeout,
        )
        .await?;
        Ok(())
    }

    pub async fn run_slash(&self, name: &str, note_path: &str) -> Result<Option<String>, ExtError> {
        let generation = self.active_generation().await;
        let timeout_ms = DEFAULT_HOOK_TIMEOUT.as_millis() as f64;
        let json = call_host_async(
            &generation,
            "runSlash",
            (name.to_string(), note_path.to_string(), timeout_ms),
            DEFAULT_HOOK_TIMEOUT,
        )
        .await?;
        parse_optional_typed(json, "slash")
    }

    pub async fn run_var(&self, name: &str, ctx: JsonValue) -> Result<Option<String>, ExtError> {
        let generation = self.active_generation().await;
        let name_owned = name.to_string();
        let timeout_ms = DEFAULT_HOOK_TIMEOUT.as_millis() as f64;
        let fut =
            generation
                .context
                .async_with(async move |js_ctx| -> Result<JsonValue, ExtError> {
                    let api = host_api(&js_ctx)?;
                    let func: Function = api
                        .get("runVar")
                        .catch(&js_ctx)
                        .map_err(|e| format_js_error(&js_ctx, e))?;
                    let ctx_js = json_to_js(&js_ctx, &ctx)?;
                    let promise: Promise = func
                        .call((name_owned, ctx_js, timeout_ms))
                        .catch(&js_ctx)
                        .map_err(|e| format_js_error(&js_ctx, e))?;
                    let val: Value = promise
                        .into_future()
                        .await
                        .catch(&js_ctx)
                        .map_err(|e| format_js_error(&js_ctx, e))?;
                    js_to_json(&js_ctx, val)
                });
        let json = run_with_deadline(&generation, "runVar", DEFAULT_HOOK_TIMEOUT, fut).await?;
        parse_optional_typed(json, "var")
    }

    pub async fn emit_hook(
        &self,
        event: &str,
        payload: JsonValue,
        timeout: Duration,
    ) -> Result<Option<JsonValue>, ExtError> {
        let generation = self.active_generation().await;
        let event_owned = event.to_string();
        let timeout_ms = timeout.as_millis() as f64;
        let fut = generation
            .context
            .async_with(async move |ctx| -> Result<JsonValue, ExtError> {
                let api = host_api(&ctx)?;
                let func: Function = api
                    .get("runHook")
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                let payload_js = json_to_js(&ctx, &payload)?;
                let promise: Promise = func
                    .call((event_owned, payload_js, timeout_ms))
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                let val: Value = promise
                    .into_future()
                    .await
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                js_to_json(&ctx, val)
            });
        let json = run_with_deadline(&generation, "runHook", timeout, fut).await?;
        if json.is_null() {
            Ok(None)
        } else {
            Ok(Some(json))
        }
    }

    pub async fn eval_theme(
        &self,
        mode: &str,
        palette_json: JsonValue,
    ) -> Result<Option<JsonValue>, ExtError> {
        let generation = self.active_generation().await;
        let input = serde_json::to_value(ThemeInput {
            mode: mode.to_string(),
            palette: palette_json,
        })
        .map_err(|e| ExtError::Output(e.to_string()))?;
        let json = call_host_json_arg(&generation, "runTheme", input, DEFAULT_HOOK_TIMEOUT).await?;
        if json.is_null() {
            Ok(None)
        } else {
            Ok(Some(json))
        }
    }

    /// What the rules of the config say about `change`.
    pub async fn judge(&self, change: &Proposal, timeout: Duration) -> Result<Verdict, ExtError> {
        let generation = self.ready_generation().await;
        let rules = &generation.manifest.rules;
        let before = change.before.as_ref().map(RuleNote::new);
        let after = change.after.as_ref().map(RuleNote::new);
        let either = |query: &String| {
            let spec = parse_query_spec(query);
            let mut sides = [&before, &after].into_iter().flatten();
            sides.any(|note| spec.matches(&note.row, true))
        };
        let both = |query: &String| {
            let spec = parse_query_spec(query);
            let mut sides = [&before, &after].into_iter().flatten();
            sides.all(|note| spec.matches(&note.row, true))
        };
        let allows = |rule: &AllowRule| rule.actions.contains(&change.action) && both(&rule.query);
        let checks_of = |note: &Option<RuleNote>| match note {
            Some(note) => matching(&rules.checks, |query| {
                parse_query_spec(query).matches(&note.row, false)
            }),
            None => Vec::new(),
        };
        let allowed = rules.allows.iter().any(allows);
        let guards = matching(&rules.guards, either);
        let checks = checks_of(&after);
        if guards.is_empty() && checks.is_empty() {
            return Ok(Verdict {
                allowed,
                ..Default::default()
            });
        }
        let input = serde_json::json!({
            "found": { "guards": guards, "checks": checks, "before": checks_of(&before) },
            "change": {
                "action": change.action,
                "agent": change.agent,
                "reason": change.reason,
                "before": before.map(|note| note.shown),
                "after": after.map(|note| note.shown),
            },
        });
        let said = call_host_json_arg(&generation, "judge", input, timeout).await?;
        let verdict: Verdict =
            serde_json::from_value(said).map_err(|e| ExtError::Output(e.to_string()))?;
        Ok(Verdict { allowed, ..verdict })
    }

    /// The text of `saved` with the properties that the stamps give, or `None` when that is the
    /// text it has. Each stamp sees what the ones before it set.
    pub async fn stamp(
        &self,
        saved: &Saved,
        timeout: Duration,
    ) -> Result<Option<String>, ExtError> {
        let generation = self.ready_generation().await;
        let note = |text: &str| {
            RuleNote::new(&ProposedFile {
                path: saved.path.clone(),
                text: Some(text.into()),
            })
        };
        let before = saved.before.as_deref().map(|text| note(text).shown);
        let mut text = saved.text.clone();
        for (n, query) in generation.manifest.rules.stamps.iter().enumerate() {
            let after = note(&text);
            if !parse_query_spec(query).matches(&after.row, false) {
                continue;
            }
            let input = serde_json::json!({
                "n": n,
                "saved": { "before": before, "after": after.shown, "agent": saved.agent },
            });
            let props = call_host_json_arg(&generation, "stamp", input, timeout).await?;
            let props = props.as_object().cloned().unwrap_or_default();
            let props = props
                .into_iter()
                .map(|(key, value)| (key, (!value.is_null()).then(|| prop_node(value))));
            text = set_props(&text, props.collect())
                .map_err(|why| ExtError::Output(format!("{}: {why}", saved.path)))?;
        }
        Ok((text != saved.text).then_some(text))
    }

    /// What the checks of the config say about `file` as it is.
    pub async fn problems(
        &self,
        file: &ProposedFile,
        timeout: Duration,
    ) -> Result<Vec<String>, ExtError> {
        let generation = self.ready_generation().await;
        let note = RuleNote::new(file);
        let found = matching(&generation.manifest.rules.checks, |query| {
            parse_query_spec(query).matches(&note.row, false)
        });
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let input = serde_json::json!({ "note": note.shown, "found": found });
        let said = call_host_json_arg(&generation, "problems", input, timeout).await?;
        serde_json::from_value(said).map_err(|e| ExtError::Output(e.to_string()))
    }

    pub async fn eval_daily_note(
        &self,
        date_json: JsonValue,
    ) -> Result<Option<DailyNoteSpec>, ExtError> {
        let generation = self.active_generation().await;
        let json = call_host_json_arg(&generation, "runDailyNote", date_json, DEFAULT_HOOK_TIMEOUT)
            .await?;
        parse_optional_typed(json, "dailyNote")
    }

    pub async fn eval_attachments_dir(&self, note_path: &str) -> Result<Option<String>, ExtError> {
        let generation = self.active_generation().await;
        let timeout_ms = DEFAULT_HOOK_TIMEOUT.as_millis() as f64;
        let json = call_host_async(
            &generation,
            "runAttachmentsDir",
            (note_path.to_string(), timeout_ms),
            DEFAULT_HOOK_TIMEOUT,
        )
        .await?;
        parse_optional_typed(json, "attachmentsDir")
    }

    pub async fn render_surface(
        &self,
        kind: SurfaceKind,
        id: &str,
        ctx: JsonValue,
        timeout: Duration,
    ) -> Result<UiNode, ExtError> {
        let generation = self.active_generation().await;
        let kind_str = kind.as_str().to_string();
        let id_owned = id.to_string();
        let timeout_ms = timeout.as_millis() as f64;
        let fut = generation
            .context
            .async_with(async move |js_ctx| -> Result<UiNode, ExtError> {
                let api = host_api(&js_ctx)?;
                let func: Function = api
                    .get("renderSurface")
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                let ctx_js = json_to_js(&js_ctx, &ctx)?;
                let promise: Promise = func
                    .call((kind_str.clone(), id_owned.clone(), ctx_js, timeout_ms))
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                let val: Value = promise
                    .into_future()
                    .await
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                let mut node_count = 0usize;
                let what = format!("surfaces[{kind_str}:{id_owned}]");
                parse_ui_node(&js_ctx, &what, val, 1, &mut node_count)
            });
        run_with_deadline(&generation, "renderSurface", timeout, fut).await
    }

    pub async fn dispatch_surface_action(
        &self,
        kind: SurfaceKind,
        id: &str,
        action: &str,
        payload: JsonValue,
        timeout: Duration,
    ) -> Result<(), ExtError> {
        let generation = self.active_generation().await;
        let kind_str = kind.as_str().to_string();
        let id_owned = id.to_string();
        let action_owned = action.to_string();
        let timeout_ms = timeout.as_millis() as f64;
        let fut = generation
            .context
            .async_with(async move |js_ctx| -> Result<(), ExtError> {
                let api = host_api(&js_ctx)?;
                let func: Function = api
                    .get("dispatchSurfaceAction")
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                let payload_js = json_to_js(&js_ctx, &payload)?;
                let promise: Promise = func
                    .call((kind_str, id_owned, action_owned, payload_js, timeout_ms))
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                let _: Value = promise
                    .into_future()
                    .await
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                Ok(())
            });
        run_with_deadline(&generation, "dispatchSurfaceAction", timeout, fut).await
    }

    pub async fn dispatch_surface_key(
        &self,
        id: &str,
        key: &str,
        timeout: Duration,
    ) -> Result<(), ExtError> {
        let generation = self.active_generation().await;
        let timeout_ms = timeout.as_millis() as f64;
        let _ = call_host_async(
            &generation,
            "dispatchSurfaceKey",
            (id.to_string(), key.to_string(), timeout_ms),
            timeout,
        )
        .await?;
        Ok(())
    }

    pub async fn dispatch_surface_pointer(
        &self,
        id: &str,
        event: PointerEvent,
        timeout: Duration,
    ) -> Result<(), ExtError> {
        if !matches!(event.kind.as_str(), "down" | "up" | "move") {
            return Err(ExtError::Output(format!(
                "invalid pointer event kind \"{}\"",
                event.kind
            )));
        }
        if !event.x.is_finite() || !event.y.is_finite() {
            return Err(ExtError::Output(
                "pointer event coordinates must be finite".into(),
            ));
        }
        let payload = serde_json::to_value(event).map_err(|e| ExtError::Output(e.to_string()))?;
        let generation = self.active_generation().await;
        let id_owned = id.to_string();
        let timeout_ms = timeout.as_millis() as f64;
        let fut = generation
            .context
            .async_with(async move |js_ctx| -> Result<(), ExtError> {
                let api = host_api(&js_ctx)?;
                let func: Function = api
                    .get("dispatchSurfacePointer")
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                let event_js = json_to_js(&js_ctx, &payload)?;
                let promise: Promise = func
                    .call((id_owned, event_js, timeout_ms))
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                let _: Value = promise
                    .into_future()
                    .await
                    .catch(&js_ctx)
                    .map_err(|e| format_js_error(&js_ctx, e))?;
                Ok(())
            });
        run_with_deadline(&generation, "dispatchSurfacePointer", timeout, fut).await
    }

    pub async fn tick_surface(
        &self,
        id: &str,
        dt_ms: f64,
        timeout: Duration,
    ) -> Result<(), ExtError> {
        let generation = self.active_generation().await;
        let timeout_ms = timeout.as_millis() as f64;
        let _ = call_host_async(
            &generation,
            "tickSurface",
            (id.to_string(), dt_ms, timeout_ms),
            timeout,
        )
        .await?;
        Ok(())
    }
}
