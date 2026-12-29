mod commands;
mod convert;
mod modules;
mod polyfills;
mod rules;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rnote_core::config::PasswordSource;
use rnote_core::{CustomBlockOutput, parse_query_spec, set_props};
use rquickjs::function::Opt;
use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, Ctx, Function, Module, Object, Promise, Value,
};
use serde_json::Value as JsonValue;
use tokio::sync::oneshot;

use rnote_client::script::skins;
use rnote_client::script::{
    AllowRule, DailyNoteSpec, EverySpec, ExtError, ExtManifest, HttpRequest, LogEntry,
    MAX_MODULE_BYTES, PointerEvent, Proposal, ProposedFile, Saved, SkinAsk, SurfaceKind,
    ThemeInput, UiNode, Verdict, WorkspaceAction, theme::ThemeCall,
};

use crate::command::Commands;
use crate::host::ExtHost;
use crate::skin::{SkinRuntime, has_picture};
use crate::ts::strip_typescript_module;
use commands::Caller;
pub(crate) use commands::LoadTime;
use convert::{parse_block_output, parse_optional_typed, parse_ui_node};
pub(crate) use modules::matches_disk_case;
pub(crate) use modules::{ModLoader, ModResolver, OwnFiles};
use modules::{
    is_js_module_name, module_candidates, open_file, open_safe_module_file, read_module_handle,
};
pub(crate) use polyfills::install_polyfills;
use rules::{RuleNote, check_rules, matching, prop_node};

pub const EFFECT_BUNDLE: &str = include_str!("../assets/effect.mjs");
pub const RNOTE_SDK: &str = include_str!("../assets/rnote.mjs");
pub const RNOTE_DTS: &str = include_str!("../assets/rnote.d.ts");

pub(crate) const JS_MEMORY_LIMIT: usize = 32 * 1024 * 1024;
pub(crate) const JS_STACK_LIMIT: usize = 512 * 1024;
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
const VIRTUAL_SKIN: &str = "rnote/skin";
pub(crate) const VIRTUAL_SKINS: &str = "rnote/skins";
pub(crate) const SKIN_SDK: &str =
    r#"export { box, clock, col, fade, image, label, row, skin } from "rnote:skin";"#;
/// The root of the skins that come with rnote.
pub(crate) const SKINS_ROOT: &str = "skins";
pub(crate) const SKINS_SDK: &str = r#"export { scroll } from "rnote-mod:/skins/scroll/scroll.ts";
export { xp } from "rnote-mod:/skins/xp/xp.ts";
export { game } from "rnote-mod:/skins/game/game.ts";
export { piggy } from "rnote-mod:/skins/piggy/piggy.ts";
export { plain } from "rnote-mod:/skins/plain.ts";"#;
pub(crate) const MOD_PREFIX: &str = "rnote-mod:/";
/// The root of the modules that an import of `lib/` gives.
pub(crate) const LIB_ROOT: &str = "lib";
const ENTRY_NAME: &str = "__entry__.ts";

static GENERATIONS: AtomicU64 = AtomicU64::new(1);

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
    /// True for a script of the user, false for one of the vault.
    pub global: bool,
}

/// Where the relative imports of one module come from.
#[derive(Clone)]
pub(crate) struct ModuleRoot {
    dir: PathBuf,
    files: Option<Arc<ModuleFiles>>,
    /// Set for a script of the user, and not for one of the vault.
    own: Option<OwnRoot>,
}

/// What an import of the user's own scripts must keep to.
#[derive(Clone)]
struct OwnRoot {
    /// Notes each file that is read.
    files: Arc<OwnFiles>,
    commands: Option<Arc<Commands>>,
}

impl ModuleRoot {
    /// The scripts that `lib/` in an import means.
    pub(crate) fn lib(files: &Arc<ModuleFiles>) -> Self {
        Self {
            dir: files.lib.clone(),
            files: Some(files.clone()),
            own: None,
        }
    }

    /// The skins that come with rnote. Their files are in the program.
    fn skins() -> Self {
        static FILES: LazyLock<Arc<ModuleFiles>> = LazyLock::new(|| {
            let dir = Path::new(skins::INSIDE);
            let files = skins::SCRIPTS.iter();
            Arc::new(ModuleFiles {
                lib: PathBuf::new(),
                files: files
                    .map(|(path, text)| (dir.join(path), text.to_string()))
                    .collect(),
            })
        });
        Self {
            dir: skins::INSIDE.into(),
            files: Some(FILES.clone()),
            own: None,
        }
    }

    /// The path of the file that the import `rel` names, from this root.
    fn find(&self, rel: &str) -> Option<String> {
        let found = match &self.files {
            None => {
                let found = open_safe_module_file(&self.dir, rel).ok();
                let found = found.map(|(target, _)| target);
                if let Some(own) = &self.own {
                    own.files.look(&self.dir, rel, found.as_deref());
                }
                found?
            }
            Some(files) => (module_candidates(rel).ok()?.into_iter())
                .find(|rel| files.files.contains_key(&self.dir.join(rel)))?,
        };
        let parts: Option<Vec<_>> = found.iter().map(|part| part.to_str()).collect();
        Some(parts?.join("/"))
    }

    /// The full path of the file `rel` under this root, and what the disk says about it.
    pub(crate) fn find_file(&self, rel: &str) -> Result<(PathBuf, std::fs::Metadata), ExtError> {
        let (found, file) = open_file(&self.dir, rel)?;
        let meta = file.metadata().map_err(|e| ExtError::Io(e.to_string()))?;
        Ok((self.dir.join(found), meta))
    }

    /// The file that the import `rel` names, and its text.
    fn read(&self, rel: &str) -> Result<(PathBuf, String), ExtError> {
        let Some(files) = &self.files else {
            let (target, file) = open_safe_module_file(&self.dir, rel)?;
            let source = read_module_handle(file, &target)?;
            if let Some(own) = &self.own {
                own.files.read(&self.dir, &target, &source);
                // A folder in the vault made all its scripts count as those of the vault.
                let enters = |c: &Arc<Commands>| {
                    c.is_in_vault(&self.dir.join(&target)) && !c.is_in_vault(&self.dir)
                };
                if own.commands.as_ref().is_some_and(enters) {
                    return Err(ExtError::Security(format!(
                        "your own script cannot import {rel}, because it is in the vault"
                    )));
                }
            }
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
    /// The user started the call with a command of a script.
    by_user: bool,
}

impl Default for CallCancel {
    fn default() -> Self {
        let (tx, _rx) = tokio::sync::watch::channel(false);
        Self { tx, by_user: false }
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
        DeadlineGuard { state: self, id }
    }

    /// Gives the deadline `id` this much time from now.
    fn move_to(&self, id: u64, left: Duration) {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, ms)) = active.1.iter_mut().find(|(of, _)| *of == id) {
            *ms = now_monotonic_ms().saturating_add(left.as_millis() as u64);
        }
        let last = active.1.iter().map(|(_, ms)| *ms).max().unwrap_or(0);
        self.deadline_ms.store(last, Ordering::Release);
    }
}

struct DeadlineGuard<'a> {
    state: &'a DeadlineState,
    id: u64,
}

impl DeadlineGuard<'_> {
    fn was_interrupted(&self) -> bool {
        let active = self.state.active.lock().unwrap_or_else(|e| e.into_inner());
        let mine = active.1.iter().find(|(id, _)| *id == self.id);
        self.state.interrupted.load(Ordering::Acquire)
            && mine.is_some_and(|(_, ms)| now_monotonic_ms() >= *ms)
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
    /// The folders of the scripts, for the runtime of the skins.
    roots: Arc<HashMap<String, ModuleRoot>>,
    /// Goes up with each load, so a drawing asks the skin that it was made for.
    id: u64,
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
    caller: Arc<Caller>,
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
        self.caller.end();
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
        self.caller.end();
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
        commands: Option<Arc<Commands>>,
        mixed: bool,
    ) -> Result<Self, ExtError> {
        let runtime = AsyncRuntime::new().map_err(|e| ExtError::Js(e.to_string()))?;
        runtime.set_memory_limit(JS_MEMORY_LIMIT).await;
        runtime.set_max_stack_size(JS_STACK_LIMIT).await;

        let deadlines = Arc::new(DeadlineState::new());
        let password_only = commands.as_ref().is_some_and(|c| c.password_only);
        let caller = Arc::new(Caller::new(commands, deadlines.clone()));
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

        let roots = Arc::new(roots);
        let resolver = ModResolver {
            roots: roots.clone(),
        };
        let loader = ModLoader {
            roots: roots.clone(),
            mixed: caller.mixed.clone(),
            sdk: vec![
                (VIRTUAL_EFFECT, EFFECT_BUNDLE),
                (VIRTUAL_RNOTE, RNOTE_SDK),
                (VIRTUAL_SKIN, SKIN_SDK),
                (VIRTUAL_SKINS, SKINS_SDK),
            ],
        };
        runtime.set_loader(resolver, loader).await;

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
        let caller_for_js = caller.clone();
        let vault = mixed.then(|| caller.mixed.clone());
        let boot_guard = deadlines.arm(RELOAD_TIMEOUT);
        let boot_res = tokio::time::timeout(
            RELOAD_TIMEOUT + TIMEOUT_GRACE,
            context.async_with(async move |ctx| -> Result<(), ExtError> {
                install_polyfills(&ctx, timers_for_js, cancelled_for_js, logs, start)?;
                if password_only {
                    ctx.eval::<(), _>(
                        "globalThis.__rnote_native = { passwordOnly: true };
                         globalThis.__rnote_back = {};
                         __rnote_polyfills.log = () => {};",
                    )
                    .map_err(|e| ExtError::Js(e.to_string()))?;
                } else {
                    install_host_bridge(
                        &ctx,
                        "__rnote_native",
                        host.clone(),
                        front_calls.clone(),
                        closed_for_js.clone(),
                        vault.clone(),
                    )?;
                    install_host_bridge(
                        &ctx,
                        "__rnote_back",
                        host,
                        back_calls.clone(),
                        closed_for_js,
                        vault,
                    )?;
                }
                for (bridge, calls) in [
                    ("__rnote_native", front_calls),
                    ("__rnote_back", back_calls),
                ] {
                    caller_for_js
                        .bind(&ctx, bridge, calls)
                        .map_err(|e| ExtError::Js(e.to_string()))?;
                }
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
            roots,
            id: GENERATIONS.fetch_add(1, Ordering::Relaxed),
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
            caller,
        })
    }
}

enum ErrorKind {
    Timeout,
    Host,
    NotAllowed,
    Js,
}

fn classify_js_exception(val: &Value<'_>) -> ErrorKind {
    let tag = val
        .as_object()
        .and_then(|o| o.get::<_, String>("_tag").ok());
    match tag.as_deref() {
        Some("HostError") => ErrorKind::Host,
        Some("TimeoutError") => ErrorKind::Timeout,
        Some("CommandError") => {
            let reason = val
                .as_object()
                .and_then(|o| o.get::<_, String>("reason").ok());
            match reason.as_deref() {
                Some("NotAllowed") => ErrorKind::NotAllowed,
                _ => ErrorKind::Host,
            }
        }
        _ => ErrorKind::Js,
    }
}

pub(crate) fn format_js_error<'js>(_: &Ctx<'js>, err: rquickjs::CaughtError<'js>) -> ExtError {
    let text = err.to_string();
    if let rquickjs::CaughtError::Exception(val) = err {
        return match classify_js_exception(&val) {
            ErrorKind::Timeout => ExtError::Timeout(text),
            ErrorKind::Host => ExtError::Host(text),
            ErrorKind::NotAllowed => ExtError::NotAllowed(text),
            ErrorKind::Js => ExtError::Js(text),
        };
    }
    ExtError::Js(text)
}

/// `err` with the files of `modules` by the names that the user knows, `global:` before
/// those of the config folder.
fn name_files(err: ExtError, modules: &[ModuleSource]) -> ExtError {
    let name = |mut text: String| {
        for (idx, module) in modules.iter().enumerate() {
            let mark = if module.global { "global:" } else { "" };
            text = text.replace(&format!("{MOD_PREFIX}{idx}/"), mark);
        }
        text.replace(&format!("{MOD_PREFIX}{LIB_ROOT}/"), "lib/")
    };
    match err {
        ExtError::Js(text) => ExtError::Js(name(text)),
        ExtError::Host(text) => ExtError::Host(name(text)),
        ExtError::NotAllowed(text) => ExtError::NotAllowed(name(text)),
        err => err,
    }
}

/// The files and lines in the stack of an error, such as `global:config.ts:3`.
pub(crate) fn places(text: &str) -> Vec<&str> {
    fn place(line: &str) -> Option<&str> {
        let at = line.trim_start().strip_prefix("at ")?;
        // The name of an own file can have a bracket too.
        let own = at.find("global:").map(|own| &at[own..]);
        let at = own.unwrap_or_else(|| at.rsplit_once('(').map_or(at, |(_, at)| at));
        let (end, _) = at
            .match_indices(':')
            .find(|(i, _)| crate::discover::is_importable(Path::new(&at[..*i])))?;
        let name = end + 1;
        let line = at[name..].bytes().take_while(u8::is_ascii_digit).count();
        Some(&at[..name + line])
    }
    text.lines().filter_map(place).collect()
}

const VAULT_PASSWORD_ERROR: &str = "encryption.password in a vault needs a plain cmd(...)";

/// True for an error that rnote itself makes and that quotes only names of parts and files.
/// One of `cmd` is not here, because it quotes what the user gave as the program.
fn is_of_rnote(text: &str) -> bool {
    let first_frame = text
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("at "));
    if first_frame.is_some_and(|at| at.contains("global:") || at.starts_with("slot (rnote:")) {
        return false;
    }
    let starts = [
        "Error: encryption.",
        "Error: not added: ",
        "Error: two ",
        "Error: Error loading module",
        "Error: Error resolving module",
    ];
    let first = text.lines().next().unwrap_or_default();
    text == VAULT_PASSWORD_ERROR
        || starts.iter().any(|start| text.starts_with(start))
        || first.contains(" must export one function*, such as: ")
}

/// `err` with only its places when it comes from the user's own scripts and they can hold a
/// password, because the text of a wrong script can quote it. Agents and the log get it too.
fn hide_text(err: ExtError, own: &OwnFiles, in_vault: bool) -> ExtError {
    let (ExtError::Js(text) | ExtError::Host(text) | ExtError::Output(text)) = &err else {
        return err;
    };
    let places = places(text);
    let of_vault =
        (in_vault || !places.is_empty()) && !places.iter().any(|at| at.starts_with("global:"));
    if of_vault || is_of_rnote(text) || !own.is_private() {
        return err;
    }
    let at = match places.is_empty() {
        true => String::new(),
        false => format!(" at {}", places.join(", ")),
    };
    ExtError::Js(format!(
        "There is an error{at}. rnote does not show its text, because your own scripts can hold a password."
    ))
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

/// Puts the host calls in the global `name`. They end with the call in `active_call`. `vault` is
/// there for what the vault can hold, and a read of a value that the vault can save sets it.
pub(crate) fn install_host_bridge<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    host: Arc<dyn ExtHost>,
    active_call: ActiveCallCancel,
    closed: Arc<AtomicBool>,
    vault: Option<Arc<AtomicBool>>,
) -> Result<(), ExtError> {
    let mixed = vault.is_some();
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
            if let Some(mixed) = &vault {
                mixed.store(true, Ordering::Release);
            }
            wrap_host_result(&ctx, &ac, async move { h.storage_get(mixed, key).await })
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
                    h.storage_set(mixed, key, json).await
                })
            }
        );
    }
    {
        let h = host.clone();
        let ac = active_call.clone();
        bind_host!("storageDelete", move |ctx: Ctx<'js>, key: String| {
            let h = h.clone();
            wrap_host_result(&ctx, &ac, async move { h.storage_delete(mixed, key).await })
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
    let call = CallCancel::default();
    run_in(&generation.front, call, generation, method, timeout, fut).await
}

async fn run_in<T, F>(
    lane: &Lane,
    call: CallCancel,
    generation: &Generation,
    method: &str,
    timeout: Duration,
    fut: F,
) -> Result<T, ExtError>
where
    F: std::future::Future<Output = Result<T, ExtError>>,
{
    let _turn = lane.turn.lock().await;
    let call_cancel = Arc::new(call);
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
    let fut = call_host(generation, method, args);
    run_with_deadline(generation, method, timeout, fut).await
}

/// Calls `method` of the SDK. The caller gives the deadline.
fn call_host<A>(
    generation: &Generation,
    method: &str,
    args: A,
) -> impl Future<Output = Result<JsonValue, ExtError>>
where
    A: for<'js> rquickjs::function::IntoArgs<'js> + Send + 'static,
{
    let method_name = method.to_string();
    generation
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
        })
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
        let call = CallCancel::default();
        let done = run_in(lane, call, &self.generation, "it", timeout, fut).await;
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
    commands: Option<Arc<Commands>>,
    own_files: Mutex<Arc<OwnFiles>>,
    /// The runtimes that draw skins, the newest last, by the load that they are of.
    skins: Mutex<Vec<(u64, SkinRuntime)>>,
}

impl ExtRuntime {
    /// Its scripts can run no command.
    pub async fn new(host: Arc<dyn ExtHost>) -> Result<Self, ExtError> {
        Self::with_commands(host, None).await
    }

    pub(crate) async fn with_commands(
        host: Arc<dyn ExtHost>,
        commands: Option<Arc<Commands>>,
    ) -> Result<Self, ExtError> {
        let logs: LogBuffer = Arc::new(Mutex::new(LogState {
            entries: VecDeque::new(),
            total_bytes: 0,
        }));
        let start = Instant::now();
        let roots = HashMap::new();
        let initial =
            Generation::new(host.clone(), logs.clone(), roots, start, None, false).await?;
        Ok(Self {
            host,
            logs,
            current: Arc::new(tokio::sync::RwLock::new(Arc::new(initial))),
            reload_lock: tokio::sync::Mutex::new(()),
            manifest: Mutex::new(ExtManifest::default()),
            start,
            commands,
            own_files: Mutex::default(),
            skins: Mutex::default(),
        })
    }

    /// The files that the user's own scripts imported in the last load, also in one that failed.
    pub(crate) fn own_files(&self) -> Arc<OwnFiles> {
        let files = self.own_files.lock().unwrap_or_else(|e| e.into_inner());
        files.clone()
    }

    /// Evaluates modules in a fresh isolated generation and swaps it in only on success.
    pub async fn reload_modules(&self, modules: &[ModuleSource]) -> Result<ExtManifest, ExtError> {
        self.reload_in(modules, &mut LoadTime::new()).await
    }

    pub(crate) async fn reload_in(
        &self,
        modules: &[ModuleSource],
        load: &mut LoadTime,
    ) -> Result<ExtManifest, ExtError> {
        let mut roots = HashMap::new();
        let mut prepared = Vec::with_capacity(modules.len());
        let own = OwnRoot {
            files: Arc::default(),
            commands: self.commands.clone(),
        };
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
                    own: module.global.then(|| own.clone()),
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
            let mod_name = format!("{MOD_PREFIX}{root_id}/{name}");
            let of_vault = self.is_of_vault(module);
            if module.global {
                own.files.runs(&module.source);
            }
            // Only the user's own scripts can give the password.
            if of_vault && self.commands.as_ref().is_some_and(|c| c.password_only) {
                continue;
            }
            prepared.push((mod_name, code, !of_vault, of_vault));
        }

        // An own file that is a link into the vault runs after the ones that are not.
        prepared.sort_by_key(|(.., of_vault)| *of_vault);
        if let Some(files) = modules.iter().find_map(|m| m.files.as_ref()) {
            roots.insert(LIB_ROOT.into(), ModuleRoot::lib(files));
        }

        roots.insert(SKINS_ROOT.into(), ModuleRoot::skins());

        let _reload_guard = self.reload_lock.lock().await;
        *self.own_files.lock().unwrap_or_else(|e| e.into_inner()) = own.files;
        let mut next_gen = Generation::new(
            self.host.clone(),
            self.logs.clone(),
            roots,
            self.start,
            self.commands.clone(),
            prepared.iter().any(|(.., of_vault)| *of_vault),
        )
        .await?;

        let current = self.current.clone();
        let caller = next_gen.caller.clone();
        let limit = if self.commands.as_ref().is_some_and(|c| c.password_only) {
            crate::command::PASSWORD_TIME
        } else {
            RELOAD_TIMEOUT
        };
        let guard = next_gen.deadlines.arm(limit);
        caller.begin_load(load, limit, guard.id);
        let mixed = caller.mixed.clone();
        // True while a script of the vault loads.
        let in_vault = Arc::new(AtomicBool::new(false));
        let turn = in_vault.clone();
        let stage = next_gen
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
                let mut own_password: Option<PasswordSource> = None;
                for (mod_name, js_source, global, of_vault) in prepared {
                    turn.store(of_vault, Ordering::Release);
                    if of_vault {
                        mixed.store(true, Ordering::Release);
                    }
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
                    let file = format!("{}{file}", if global { "global:" } else { "" });
                    let staged: Promise = stage
                        .call((default_export, file, global))
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                    let password: Value = staged
                        .into_future()
                        .await
                        .catch(&ctx)
                        .map_err(|e| format_js_error(&ctx, e))?;
                    if !mixed.load(Ordering::Acquire) {
                        own_password = serde_json::from_value(js_to_json(&ctx, password)?)
                            .map_err(|e| ExtError::Output(format!("invalid manifest: {e}")))?;
                    }
                }

                turn.store(false, Ordering::Release);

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
                // A script of the vault can change what the check in JS reads, so only what was
                // there before the first of them counts as the user's own.
                let source = &manifest.settings.password;
                if !matches!(source, None | Some(PasswordSource::Vault { .. }))
                    && *source != own_password
                {
                    return Err(ExtError::Output(VAULT_PASSWORD_ERROR.into()));
                }
                check_rules(&manifest.rules)?;
                Ok((manifest, current, turns, closed))
            });
        let stage_res = tokio::select! {
            staged = stage => Some(staged),
            () = caller.load_is_over() => None,
        };
        let interrupted = guard.was_interrupted();
        drop(guard);

        caller.end_load(load);
        let (manifest, mut current, turns, closed) = match stage_res {
            Some(Ok(staged)) => staged,
            Some(Err(_)) if interrupted => {
                return Err(ExtError::Timeout(format!(
                    "reload timed out after {} ms",
                    RELOAD_TIMEOUT.as_millis()
                )));
            }
            Some(Err(err)) => {
                return Err(hide_text(
                    name_files(err, modules),
                    &self.own_files(),
                    in_vault.load(Ordering::Acquire),
                ));
            }
            None => {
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

    /// A script of the user counts as one of the vault when its file or its folder is there.
    fn is_of_vault(&self, module: &ModuleSource) -> bool {
        let is_inside = |path: &Path| {
            let commands = self.commands.as_ref();
            commands.is_some_and(|commands| commands.is_in_vault(path))
        };
        let dir = module.base_dir.as_deref();
        !module.global || dir.is_some_and(|d| is_inside(d) || is_inside(&d.join(&module.name)))
    }

    pub(crate) async fn password(&self) -> Result<JsonValue, ExtError> {
        let generation = self.active_generation().await;
        call_host_async(&generation, "password", (), crate::command::PASSWORD_TIME).await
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
            global: false,
        };
        self.reload_modules(&[module]).await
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

    /// The number of the scripts of now. No two loads have the same.
    pub(crate) async fn scripts(&self) -> u64 {
        self.active_generation().await.id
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

    /// Runs a command of a script that the user started.
    pub async fn run_command(
        &self,
        name: &str,
        note_path: &str,
        timeout: Duration,
    ) -> Result<(), ExtError> {
        let generation = self.active_generation().await;
        let call = CallCancel {
            by_user: true,
            ..CallCancel::default()
        };
        let timeout_ms = timeout.as_millis() as f64;
        let args = (name.to_string(), note_path.to_string(), timeout_ms);
        let fut = call_host(&generation, "runCommand", args);
        run_in(
            &generation.front,
            call,
            &generation,
            "runCommand",
            timeout,
            fut,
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
    ) -> Result<Vec<ThemeCall>, ExtError> {
        let generation = self.active_generation().await;
        let input = serde_json::to_value(ThemeInput {
            mode: mode.to_string(),
            palette: palette_json,
        })
        .map_err(|e| ExtError::Output(e.to_string()))?;
        let mut json =
            call_host_json_arg(&generation, "runTheme", input, DEFAULT_HOOK_TIMEOUT).await?;
        let mut given = json.as_array_mut().into_iter().flatten();
        let has_pictures = given.any(has_picture);
        if has_pictures {
            self.keep_skins(&generation)?.place_styles(&mut json);
        }
        let mut calls: Vec<ThemeCall> =
            serde_json::from_value(json).map_err(|e| ExtError::Output(e.to_string()))?;
        let mut draws = calls.iter_mut().filter_map(|call| call.draw.as_mut());
        if let Some(first) = draws.next() {
            first.load = generation.id;
            draws.for_each(|draw| draw.load = generation.id);
            self.keep_skins(&generation)?;
        } else if !has_pictures && calls.iter().all(|call| call.problem.is_none()) {
            // A skin that fails still shows what it drew before.
            self.skins.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        Ok(calls)
    }

    /// Makes the skins of `generation` ready to draw. The ones before them stay, because a
    /// window shows those until the new ones drew.
    fn keep_skins(&self, generation: &Generation) -> Result<SkinRuntime, ExtError> {
        let mut skins = self.skins.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, skin)) = skins.iter().find(|(load, _)| *load == generation.id) {
            return Ok(skin.clone());
        }
        let skin = SkinRuntime::start(generation.roots.clone())?;
        skins.push((generation.id, skin.clone()));
        let old = skins.len().saturating_sub(2);
        skins.drain(..old);
        Ok(skin)
    }

    /// True when a picture that a skin shows changed on the disk. It reads the disk.
    pub fn has_new_picture(&self) -> bool {
        let skins = self.skins.lock().unwrap_or_else(|e| e.into_inner()).clone();
        skins.last().is_some_and(|(_, skin)| skin.has_new_picture())
    }

    /// The trees that the functions of the skins give for `ask`.
    pub async fn draw_skin(&self, ask: SkinAsk) -> Result<JsonValue, ExtError> {
        let load = ask.sources.first().map(|source| source.load);
        let skin = {
            let skins = self.skins.lock().unwrap_or_else(|e| e.into_inner());
            let found = skins.iter().find(|(id, _)| Some(*id) == load);
            found.map(|(_, skin)| skin.clone())
        };
        let gone = || ExtError::Host("newer scripts are loaded".into());
        skin.ok_or_else(gone)?.draw(ask).await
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
