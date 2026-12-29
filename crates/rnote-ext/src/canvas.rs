//! The scripts of canvas blocks. They have a thread and a QuickJS runtime of their own, so a
//! slow plot holds up no hook, command or panel.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use rnote_client::script::{CanvasEvent, DrawAsk, ExtError, PlotSpot};
use rnote_core::plot::flame::{Flame, FlameRows};
use rnote_core::plot::{
    Column, Drawing, MAX_PLOT_MARKS, Mark, MarkKind, OwnShape, Plot, PlotSettings, Region, Tree,
};
use rquickjs::function::Opt;
use rquickjs::runtime::RejectionTracker;
use rquickjs::{
    Array, AsyncContext, AsyncRuntime, CatchResultExt, CaughtError, Ctx, Exception, Function,
    Module, Object, Promise, TypedArray, Value,
};
use tokio::sync::{Notify, mpsc, oneshot, watch};

use crate::host::ExtHost;
use crate::runtime::{
    ActiveCallCancel, CallCancel, EFFECT_BUNDLE, JS_MEMORY_LIMIT, JS_STACK_LIMIT, LIB_ROOT,
    LogBuffer, LogState, MOD_PREFIX, ModLoader, ModResolver, ModuleFiles, ModuleRoot, RNOTE_SDK,
    format_js_error, install_host_bridge, install_polyfills,
};
use crate::ts::strip_typescript_module;

const VIEWS: &str = include_str!("../assets/views.mjs");
const CANVAS: &str = include_str!("../assets/canvas.mjs");
/// `rnote` in a canvas block: the SDK, with a `state` that works.
const RNOTE: &str = r#"export * from "rnote:sdk";
export { state } from "rnote:state"; export { flamegraph, sunburst } from "rnote:views";"#;
/// The names that a block has with no import, in the order of `inScope` in `canvas.mjs`.
const SCOPE: &str = "canvas, state, bar, rect, line, dot, text, rule, partition, \
                     shape, gradient, flamegraph, sunburst, Vault, Effect, Stream, SubscriptionRef";

/// How long a script runs before it gives way. The wait for a note or the network is free.
const TURN: Duration = Duration::from_secs(2);
const QUEUE_WAIT: Duration = Duration::from_secs(10);
static RUNS: AtomicU64 = AtomicU64::new(1);
static DRAWS: AtomicU32 = AtomicU32::new(1);
const MAX_PLOT_BYTES: usize = 4 * 1024 * 1024;
const MAX_FLAME_ROWS: usize = 200_000;
const MAX_FLAME_BYTES: usize = 8 * 1024 * 1024;
/// The most bytes that the rows of a flamegraph take before they are boxes.
const MAX_FLAME_INPUT: usize = 64 * 1024 * 1024;
const MAX_PLOT_NUMBERS: usize = MAX_PLOT_BYTES / 8;
const MAX_SOURCE_BYTES: usize = 256 * 1024;
/// How long a change of a note waits for the next one before its readers run again.
const SETTLE: Duration = Duration::from_millis(500);

enum Command {
    Draw(DrawAsk, oneshot::Sender<Drawing>),
    Run {
        block: u64,
        run: u64,
        source: String,
    },
    Stop(u64),
    Show(u64, bool),
    Click(u64, PlotSpot),
    Tip(u64, PlotSpot),
    Changed(Vec<String>),
}

/// Runs the canvas blocks of one window. A drop stops them all.
#[derive(Debug, Clone)]
pub struct CanvasRuntime {
    send: mpsc::UnboundedSender<Command>,
    live: watch::Sender<HashMap<u64, u64>>,
}

impl CanvasRuntime {
    /// Starts the thread. The scripts load when the first block runs. `files` are the scripts
    /// that the user allowed.
    pub fn start(
        host: Arc<dyn ExtHost>,
        files: Option<Arc<ModuleFiles>>,
        events: mpsc::Sender<CanvasEvent>,
    ) -> Result<Self, ExtError> {
        let (send, commands) = mpsc::unbounded_channel();
        let tokio = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ExtError::Io(e.to_string()))?;
        let (live, mut active) = watch::channel(HashMap::new());
        let worker = Worker {
            live: active.clone(),
            running: Arc::default(),
            host,
            files,
            events,
            blocks: BTreeMap::new(),
            engine: None,
        };
        std::thread::Builder::new()
            .name("rnote-canvas".into())
            .stack_size(4 * 1024 * 1024)
            .spawn(move || {
                tokio.block_on(async move {
                    let mut run = std::pin::pin!(worker.run(commands));
                    tokio::select! {
                        _ = &mut run => (),
                        _ = active.wait_for(|_| false) => {
                            // Let the reader drain pending answers, even after the last handle drops.
                            let _ = tokio::time::timeout(Duration::from_millis(250), run).await;
                        }
                    }
                })
            })
            .map_err(|e| ExtError::Io(e.to_string()))?;
        Ok(Self { send, live })
    }

    fn tell(&self, command: Command) {
        // The thread ends only when the last sender goes away.
        let _ = self.send.send(command);
    }

    /// Runs `source` as the block `block`, in place of what the block ran before.
    pub fn run(&self, block: u64, source: String) {
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        self.live.send_modify(|blocks| {
            blocks.insert(block, run);
            self.tell(Command::Run { block, run, source });
        });
    }

    pub fn stop(&self, block: u64) {
        self.live.send_modify(|blocks| {
            blocks.remove(&block);
            self.tell(Command::Stop(block));
        });
    }

    /// A block out of view draws nothing, and its timers wait.
    pub fn show(&self, block: u64, shown: bool) {
        self.tell(Command::Show(block, shown));
    }

    pub fn click(&self, block: u64, spot: PlotSpot) {
        self.tell(Command::Click(block, spot));
    }

    pub fn tip(&self, block: u64, spot: PlotSpot) {
        self.tell(Command::Tip(block, spot));
    }

    /// The shapes of the script for `ask`. `None` when the draw is too old or the script
    /// failed, which an event tells.
    pub fn draw(&self, ask: DrawAsk) -> impl Future<Output = Option<Drawing>> + Send + use<> {
        let (send, drawing) = oneshot::channel();
        self.tell(Command::Draw(ask, send));
        async move { drawing.await.ok() }
    }

    /// Runs the blocks again that read one of the notes `paths`.
    pub fn changed(&self, paths: Vec<String>) {
        self.tell(Command::Changed(paths));
    }
}

struct Block {
    source: String,
    shown: bool,
    /// The block took too long or too much memory, so it waits for an edit.
    failed: bool,
    /// The memory ran out once in this block. Blocks before it may have used it.
    full_once: bool,
}

struct Worker {
    running: Arc<Mutex<HashMap<u64, u64>>>,
    live: watch::Receiver<HashMap<u64, u64>>,
    host: Arc<dyn ExtHost>,
    files: Option<Arc<ModuleFiles>>,
    events: mpsc::Sender<CanvasEvent>,
    blocks: BTreeMap<u64, Block>,
    engine: Option<Engine>,
}

impl Worker {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        // The blocks that read a note which changed.
        let mut behind: BTreeSet<u64> = BTreeSet::new();
        let mut due = tokio::time::Instant::now();
        loop {
            let faults = self.engine.as_ref().map(|e| e.watch.clone());
            tokio::select! {
                biased;
                () = async { faults.as_ref().unwrap().wake.notified().await }, if faults.is_some() => {
                    self.recover().await;
                }
                command = commands.recv() => match command {
                    Some(Command::Changed(paths)) => {
                        let readers = self.readers(paths).await;
                        if behind.is_empty() {
                            due = tokio::time::Instant::now() + SETTLE;
                        }
                        for block in readers {
                            behind.insert(block);
                            self.again(block, false).await;
                        }
                    }
                    Some(command) => self.on_command(command).await,
                    None => return,
                },
                () = tokio::time::sleep_until(due), if !behind.is_empty() => {
                    for block in std::mem::take(&mut behind) {
                        self.again(block, true).await;
                        self.start(block).await;
                    }
                }
                () = async { self.engine.as_mut().unwrap().drive.as_mut().await }, if self.engine.is_some() => {}
            }
        }
    }

    async fn send(&self, block: u64, event: CanvasEvent) {
        if block == 0 {
            let _ = self.events.send(event).await;
            return;
        }
        let Some(run) = self.running.lock().unwrap().get(&block).copied() else {
            return;
        };
        let mut live = self.live.clone();
        let mut reserve = std::pin::pin!(self.events.reserve());
        let permit = tokio::select! {
            biased;
            stopped = live.wait_for(|blocks| blocks.get(&block) != Some(&run)) => {
                if stopped.is_ok() { return; }
                drop(stopped);
                reserve.await
            }
            permit = &mut reserve => permit,
        };
        let active = self.live.borrow();
        if let Ok(permit) = permit
            && active.get(&block) == Some(&run)
        {
            permit.send(event);
        }
    }

    async fn on_command(&mut self, command: Command) {
        match command {
            Command::Run { block, run, source } => {
                if self.live.borrow().get(&block) != Some(&run) {
                    return;
                }
                self.running.lock().unwrap().insert(block, run);
                let shown = self.blocks.get(&block).is_none_or(|b| b.shown);
                let entry = Block {
                    source,
                    shown,
                    failed: false,
                    full_once: false,
                };
                self.blocks.insert(block, entry);
                self.start(block).await;
            }
            Command::Stop(block) => {
                self.running.lock().unwrap().remove(&block);
                self.blocks.remove(&block);
                let stop = |f: Function| f.call::<_, ()>((block as f64,));
                self.call(0, "stop", stop).await;
            }
            Command::Show(block, shown) => {
                if let Some(b) = self.blocks.get_mut(&block) {
                    b.shown = shown;
                }
                let args = (block as f64, shown);
                self.call(block, "show", |f| f.call::<_, ()>(args)).await;
            }
            Command::Click(block, spot) => {
                let args = (block as f64, spot.seq, spot.mark, spot.row);
                self.call(block, "click", |f| f.call::<_, ()>(args)).await;
            }
            Command::Tip(block, spot) => {
                let args = (block as f64, spot.seq, spot.mark, spot.row);
                let tip = |f: Function| f.call::<_, Option<String>>(args);
                let text = self.call(block, "tip", tip).await.flatten();
                self.send(block, CanvasEvent::Tip { block, spot, text })
                    .await;
            }
            Command::Draw(ask, answer) => {
                let block = ask.block;
                let draw = move |f: Function| draw_slots(f, &ask);
                if let Some(drawing) = self.call(block, "shapes", draw).await.flatten() {
                    let _ = answer.send(drawing);
                }
            }
            Command::Changed(_) => {}
        }
    }

    async fn again(&self, block: u64, starts: bool) {
        self.send(block, CanvasEvent::Again { block, starts }).await;
    }

    /// The blocks that read one of the notes `paths` and may run again.
    async fn readers(&mut self, paths: Vec<String>) -> Vec<u64> {
        let readers = move |f: Function| f.call::<_, Vec<f64>>((paths,));
        let readers = self.call(0, "readers", readers).await.unwrap_or_default();
        let runs = |id: &u64| self.blocks.get(id).is_some_and(|b| !b.failed);
        readers.into_iter().map(|b| b as u64).filter(runs).collect()
    }

    /// Calls `name` of the script side and sends an error as the one of `block`.
    async fn call<T: Send + 'static>(
        &mut self,
        block: u64,
        name: &'static str,
        f: impl for<'js> FnOnce(Function<'js>) -> rquickjs::Result<T> + Send,
    ) -> Option<T> {
        let engine = self.engine.as_ref()?;
        engine.watch.enter(block);
        let result = engine
            .with(move |ctx| {
                let run = || f(api(ctx)?.get(name)?);
                run().catch(ctx).map_err(|e| describe(e, block))
            })
            .await;
        self.end_turn(block, result).await
    }

    /// Runs what the turn of `block` left and sends its error.
    async fn end_turn<T>(&self, block: u64, result: Result<T, String>) -> Option<T> {
        let engine = self.engine.as_ref()?;
        let watch = &engine.watch;
        // A job of another block takes the blame from here on.
        if let Err(message) = &result {
            watch.look(message);
            watch.entered.store(false, Ordering::Relaxed);
        }
        engine.jobs().await;
        watch.entered.store(false, Ordering::Relaxed);
        match result {
            Ok(v) => Some(v),
            Err(message) => {
                if watch.fault() == Fault::None && self.live.has_changed().is_ok() {
                    self.send(block, CanvasEvent::Error { block, message })
                        .await;
                }
                None
            }
        }
    }

    async fn start(&mut self, block: u64) {
        let Some(b) = self.blocks.get(&block).filter(|b| !b.failed) else {
            return;
        };
        let (source, shown) = (b.source.clone(), b.shown);
        if source.len() > MAX_SOURCE_BYTES {
            let message = format!("the block is over {MAX_SOURCE_BYTES} bytes");
            return self
                .send(block, CanvasEvent::Error { block, message })
                .await;
        }
        if self.engine.is_none() {
            match Engine::new(self).await {
                Ok(engine) => self.engine = Some(engine),
                Err(e) => {
                    let message = e.to_string();
                    return self
                        .send(block, CanvasEvent::Error { block, message })
                        .await;
                }
            }
        }
        let engine = self.engine.as_ref().expect("made above");
        engine.watch.enter(block);
        let code = wrap(&source);
        let result = engine
            .with(move |ctx| start_block(ctx, block, shown, code))
            .await;
        self.end_turn(block, result).await;
    }

    /// Starts the runtime again after a script used all the time or memory. That block waits
    /// for an edit and the others run again.
    async fn recover(&mut self) {
        let Some(engine) = self.engine.take() else {
            return;
        };
        let (fault, guilty) = (engine.watch.fault(), engine.watch.block());
        drop(engine);
        if let Some(b) = self.blocks.get_mut(&guilty) {
            b.failed = fault == Fault::Slow || std::mem::replace(&mut b.full_once, true);
            if b.failed {
                let message = match fault {
                    Fault::Slow => {
                        let secs = TURN.as_secs();
                        format!("the script ran for {secs} s with no stop. Edit it to run it again")
                    }
                    _ => {
                        let mb = JS_MEMORY_LIMIT / (1024 * 1024);
                        format!("the script needs more than {mb} MB. Edit it to run it again")
                    }
                };
                self.send(
                    guilty,
                    CanvasEvent::Error {
                        block: guilty,
                        message,
                    },
                )
                .await;
            }
        }
        let blocks = self.blocks.iter().filter(|(_, b)| !b.failed);
        let blocks: Vec<u64> = blocks.map(|(id, _)| *id).collect();
        for &block in &blocks {
            self.again(block, true).await;
        }
        for block in blocks {
            self.start(block).await;
            let engine = self.engine.as_ref();
            if engine.is_some_and(|e| e.watch.fault() != Fault::None) {
                return;
            }
        }
    }
}

fn draw_slots(f: Function, ask: &DrawAsk) -> rquickjs::Result<Option<Drawing>> {
    let mut numbers = Vec::new();
    for slot in &ask.slots {
        let edge = slot.edge.map_or(-1.0, f64::from);
        numbers.extend([
            slot.mark.into(),
            slot.rgb.into(),
            edge,
            slot.rows.len() as f64,
        ]);
        numbers.extend(slot.rows.iter().map(|r| f64::from(*r)));
        let (kind, at) = match &slot.region {
            Region::Box { x, y, w, h } => (0.0, vec![*x, *y, *w, *h]),
            Region::Circle {
                x,
                y,
                r,
                inner,
                from,
                to,
            } => (1.0, vec![*x, *y, *r, *inner, *from, *to]),
            Region::Points(points) => (2.0, points.as_flattened().to_vec()),
        };
        numbers.extend([kind, at.len() as f64]);
        numbers.extend(at.into_iter().map(f64::from));
    }
    let ctx = f.ctx().clone();
    let numbers = TypedArray::new(ctx.clone(), numbers)?;
    let [x, y, w, h] = ask.frame;
    let args = (ask.block as f64, ask.seq, numbers, x, y, w, h);
    let Some(out) = f.call::<_, Option<Object>>(args)? else {
        return Ok(None);
    };
    let bad = || Exception::throw_type(&ctx, "draw gave wrong shapes");
    let numbers: TypedArray<f64> = out.get("numbers")?;
    // Safe: no script runs while the slice is borrowed.
    let numbers = unsafe { numbers.as_bytes() }.ok_or_else(bad)?;
    let (numbers, _) = numbers.as_chunks::<8>();
    if numbers.len() > 2 * MAX_PLOT_NUMBERS {
        return Err(bad());
    }
    let mut numbers = numbers.iter().map(|b| f64::from_ne_bytes(*b));
    let mut shapes = Vec::new();
    while let Some(slot) = numbers.next() {
        if shapes.len() == MAX_PLOT_MARKS {
            return Err(bad());
        }
        shapes.push(read_shape(slot as u32, &mut numbers).ok_or_else(bad)?);
    }
    let colors = read_texts(&out.get("colors")?)?;
    Ok(Some(Drawing { colors, shapes }))
}

/// `None` when a number is missing or is not one.
fn read_shape(slot: u32, numbers: &mut impl Iterator<Item = f64>) -> Option<OwnShape> {
    let mut numbers = numbers.map_while(|v| (!v.is_nan()).then(|| v.clamp(-1e30, 1e30)));
    let kind = numbers.next()?;
    let size = numbers.next()? as usize;
    let at: Vec<f32> = numbers.by_ref().take(size).map(|v| v as f32).collect();
    let region = match (kind as u8, &at[..]) {
        (0, &[x, y, w, h]) => Region::Box { x, y, w, h },
        (1, &[x, y, r, inner, from, to]) => Region::Circle {
            x,
            y,
            r,
            inner,
            from,
            to,
        },
        (2, at) => Region::Points(at.as_chunks::<2>().0.to_vec()),
        _ => return None,
    };
    let mut next = || numbers.next();
    let color = |v: f64| (v >= 0.0).then_some(v as u32);
    let (fill, fade, angle) = (color(next()?), color(next()?), next()? as f32);
    Some(OwnShape {
        slot,
        region,
        fill,
        fade: fade.map(|to| (to, angle)),
        stroke: color(next()?),
        width: next()? as f32,
        opacity: next()? as f32,
        round: next()? as f32,
    })
}

fn api<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
    ctx.globals().get("__rnote_canvas_api")
}

fn start_block(ctx: &Ctx<'_>, block: u64, shown: bool, code: String) -> Result<(), String> {
    let api = api(ctx).map_err(|e| e.to_string())?;
    let run = || -> rquickjs::Result<()> {
        let prepare: Function = api.get("prepare")?;
        prepare.call::<_, ()>((block as f64, shown))?;
        let name = format!("{MOD_PREFIX}c{block}/block.ts");
        let (module, _) = Module::declare(ctx.clone(), name, code)?.eval()?;
        let make: Function = module.get("default")?;
        let start: Function = api.get("start")?;
        start.call((block as f64, make))
    };
    run().catch(ctx).map_err(|e| describe(e, block))
}

/// The block as a module: its imports, then a generator with the rest. The lines keep their
/// numbers. The names are outside the generator, so a block can use them for its own values.
fn wrap(source: &str) -> String {
    strip_typescript_module(&module_of(source, SCOPE))
}

fn module_of(source: &str, scope: &str) -> String {
    let (imports, body) = source.split_at(imports_end(source));
    format!("{imports};export default ({scope}) => function* () {{{body}\n}}")
}

/// The block as `wrap` runs it, with the types of the names that it has.
pub(crate) fn typed(source: &str) -> String {
    let types = SCOPE.split(',').map(|name| match name.trim() {
        "canvas" => "canvas: import(\"rnote\").Canvas".into(),
        name @ ("Effect" | "Stream" | "SubscriptionRef") => {
            format!("{name}: typeof import(\"effect\").{name}")
        }
        name => format!("{name}: typeof import(\"rnote\").{name}"),
    });
    let module = module_of(source, &types.collect::<Vec<_>>().join(", "));
    // `Effect.Effect<number>` needs the name as a type too. The import of a block comes first.
    let imports = &source[..imports_end(source)];
    let names = ["Effect", "Stream", "SubscriptionRef"];
    let names: Vec<_> = (names.into_iter().filter(|n| !imports.contains(n))).collect();
    format!(
        "import type {{ {} }} from \"effect\"; {module}",
        names.join(", ")
    )
}

/// Where the imports at the top of `source` end.
fn imports_end(source: &str) -> usize {
    let mut end = 0;
    loop {
        let mut at = end;
        loop {
            let rest = &source[at..];
            let blank = rest.len() - rest.trim_start().len();
            let rest = &rest[blank..];
            at += blank;
            at += if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if rest.starts_with("/*") {
                rest.find("*/").map_or(rest.len(), |i| i + 2)
            } else {
                break;
            };
        }
        let Some(rest) = source[at..].strip_prefix("import") else {
            return end;
        };
        if !rest.starts_with([' ', '\t', '\n', '\r', '{', '*', '"', '\'']) {
            return end;
        }
        let from = source.len() - rest.len();
        let Some(open) = rest.find(['"', '\'']) else {
            return end;
        };
        let quote = &rest[open..=open];
        let Some(close) = rest[open + 1..].find(quote) else {
            return end;
        };
        end = from + open + close + 2;
        if source[end..].starts_with(';') {
            end += 1;
        }
    }
}

/// The message of `e` with the line of the block that it comes from.
fn describe(e: CaughtError, block: u64) -> String {
    match e {
        CaughtError::Exception(e) => {
            let message = e.message().unwrap_or_else(|| "the block failed".into());
            locate(&message, &e.stack().unwrap_or_default(), block)
        }
        // QuickJS throws null when there is no memory left for the error.
        CaughtError::Value(v) if v.is_null() => "out of memory".into(),
        CaughtError::Value(v) => match v.as_string().map(|s| s.to_string()) {
            Some(Ok(text)) => text,
            _ => "the block failed".into(),
        },
        CaughtError::Error(e) => e.to_string(),
    }
}

/// `message` after the place in the block or in `lib/` that `stack` names first.
fn locate(message: &str, stack: &str, block: u64) -> String {
    let own = format!("c{block}/block.ts");
    for part in stack.split(MOD_PREFIX).skip(1) {
        let part = part.split([')', '\n', ' ']).next().unwrap_or_default();
        let mut numbers = part.splitn(3, ':');
        let (file, line) = (numbers.next().unwrap_or_default(), numbers.next());
        let Some(line) = line.and_then(|l| l.parse::<u32>().ok()) else {
            continue;
        };
        if file == own {
            return format!("line {line}: {message}");
        }
        if file.starts_with(LIB_ROOT) {
            return format!("{file} line {line}: {message}");
        }
    }
    message.into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Fault {
    None,
    Slow,
    Memory,
}

/// Watches the turns of the runtime and knows which block runs.
struct Watch {
    running: Arc<Mutex<HashMap<u64, u64>>>,
    live: watch::Receiver<HashMap<u64, u64>>,
    waiting: AtomicU64,
    start: Instant,
    /// The ms at which the turn began, plus one. 0 when no script runs.
    began: AtomicU64,
    /// The block that ran last, which gets the blame.
    block: AtomicU64,
    /// Whether that block ran in this turn, so its stop ends the turn.
    entered: AtomicBool,
    fault: AtomicU8,
    wake: Notify,
}

impl Watch {
    fn new(worker: &Worker) -> Self {
        Self {
            running: worker.running.clone(),
            live: worker.live.clone(),
            waiting: AtomicU64::new(0),
            start: Instant::now(),
            began: AtomicU64::new(0),
            block: AtomicU64::new(0),
            entered: AtomicBool::new(false),
            fault: AtomicU8::new(Fault::None as u8),
            wake: Notify::new(),
        }
    }

    fn now(&self) -> u64 {
        let waited = Duration::from_nanos(self.waiting.load(Ordering::Relaxed));
        self.start.elapsed().saturating_sub(waited).as_millis() as u64 + 1
    }

    fn block(&self) -> u64 {
        self.block.load(Ordering::Relaxed)
    }

    fn enter(&self, block: u64) {
        self.block.store(block, Ordering::Relaxed);
        self.entered.store(true, Ordering::Relaxed);
    }

    fn fault(&self) -> Fault {
        match self.fault.load(Ordering::Relaxed) {
            0 => Fault::None,
            1 => Fault::Slow,
            _ => Fault::Memory,
        }
    }

    fn set_fault(&self, fault: Fault) {
        if self.fault() == Fault::None {
            self.fault.store(fault as u8, Ordering::Relaxed);
            self.wake.notify_one();
        }
    }

    /// Notes that the memory ran out when `message` says so.
    fn look(&self, message: &str) {
        if message.contains("out of memory") || message.contains("Allocation failed") {
            self.set_fault(Fault::Memory);
        }
    }

    /// True when the script that runs now must end.
    fn is_over(&self) -> bool {
        let began = self.began.load(Ordering::Relaxed);
        if self.live.has_changed().is_err() || self.fault() == Fault::Slow {
            return true;
        }
        // A stopped block has no run left, so its cleanup may go on.
        let block = self.block();
        let run = self.running.lock().unwrap().get(&block).copied();
        if self.entered.load(Ordering::Relaxed)
            && run.is_some()
            && self.live.borrow().get(&block).copied() != run
        {
            return true;
        }
        let over = began != 0 && self.now() - began >= TURN.as_millis() as u64;
        if over {
            self.set_fault(Fault::Slow);
        }
        over
    }
}

/// Knows whether a future asked for its next poll while it was in a poll.
struct Again {
    waker: Waker,
    asked: AtomicBool,
}

impl Wake for Again {
    fn wake(self: Arc<Self>) {
        self.asked.store(true, Ordering::Relaxed);
        self.waker.wake_by_ref();
    }
}

/// Counts the polls of `inner` up to one with nothing left to run as one turn.
struct Turn<F> {
    inner: Pin<Box<F>>,
    watch: Arc<Watch>,
    /// Start time and queue wait when the last poll left jobs that can run at once.
    carried: Option<(u64, u64)>,
}

impl<F> Turn<F> {
    fn new(inner: F, watch: &Arc<Watch>) -> Self {
        Self {
            inner: Box::pin(inner),
            watch: watch.clone(),
            carried: None,
        }
    }
}

impl<F: Future> Future for Turn<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let (began, waited) = self.carried.unwrap_or_else(|| (self.watch.now(), 0));
        self.watch.waiting.store(waited, Ordering::Relaxed);
        self.watch.began.store(began, Ordering::Relaxed);
        let again = Arc::new(Again {
            waker: cx.waker().clone(),
            asked: AtomicBool::new(false),
        });
        let waker = Waker::from(again.clone());
        let out = self.inner.as_mut().poll(&mut Context::from_waker(&waker));
        self.watch.began.store(0, Ordering::Relaxed);
        let more = out.is_pending() && again.asked.load(Ordering::Relaxed);
        let waited = self.watch.waiting.swap(0, Ordering::Relaxed);
        self.carried = more.then_some((began, waited));
        if out.is_pending() && !more {
            self.watch.entered.store(false, Ordering::Relaxed);
        }
        out
    }
}

struct Engine {
    context: AsyncContext,
    runtime: AsyncRuntime,
    drive: Pin<Box<dyn Future<Output = ()> + Send>>,
    watch: Arc<Watch>,
    stopped: Arc<AtomicBool>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

impl Engine {
    async fn new(worker: &Worker) -> Result<Self, ExtError> {
        let js = |e: rquickjs::Error| ExtError::Js(e.to_string());
        let runtime = AsyncRuntime::new().map_err(js)?;
        runtime.set_memory_limit(JS_MEMORY_LIMIT).await;
        runtime.set_max_stack_size(JS_STACK_LIMIT).await;
        let watch = Arc::new(Watch::new(worker));
        let over = watch.clone();
        let handler = Box::new(move || over.is_over());
        runtime.set_interrupt_handler(Some(handler)).await;
        let seen = watch.clone();
        let tracker: RejectionTracker = Box::new(move |_, _, reason, handled| {
            if let Some(Some(message)) = reason.as_exception().map(Exception::message)
                && !handled
            {
                seen.look(&message);
            }
        });
        runtime
            .set_host_promise_rejection_tracker(Some(tracker))
            .await;
        let mut roots = HashMap::new();
        if let Some(files) = &worker.files {
            roots.insert(LIB_ROOT.into(), ModuleRoot::lib(files));
        }
        let roots = Arc::new(roots);
        let resolver = ModResolver {
            roots: roots.clone(),
        };
        let loader = ModLoader {
            roots,
            // No command can run in a canvas block.
            mixed: Arc::new(AtomicBool::new(true)),
            sdk: vec![
                ("effect", EFFECT_BUNDLE),
                ("rnote", RNOTE),
                ("rnote:sdk", RNOTE_SDK),
                ("rnote:views", VIEWS),
                ("rnote:canvas", CANVAS),
            ],
        };
        runtime.set_loader(resolver, loader).await;
        let context = AsyncContext::full(&runtime).await.map_err(js)?;
        let stopped = Arc::new(AtomicBool::new(false));

        let (host, events) = (worker.host.clone(), worker.events.clone());
        let (seen, off) = (watch.clone(), stopped.clone());
        context
            .async_with(async move |ctx| -> Result<(), ExtError> {
                // Host calls end with the runtime, so none is ever taken back.
                let calls: ActiveCallCancel = Arc::new(Mutex::new(Arc::new(CallCancel::default())));
                let logs: LogBuffer = Arc::new(Mutex::new(LogState::default()));
                install_polyfills(&ctx, Arc::default(), off, logs, Instant::now())?;
                // A block of a note is no script of the user, so it saves with those of the vault.
                let vault = Some(Arc::default());
                install_host_bridge(&ctx, "__rnote_native", host, calls, Arc::default(), vault)?;
                install_canvas(&ctx, seen, events)
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                let boot = Module::declare(ctx.clone(), "rnote:boot", r#"import "rnote:canvas";"#);
                let (_, ready): (_, Promise) = boot
                    .and_then(Module::eval)
                    .catch(&ctx)
                    .map_err(|e| format_js_error(&ctx, e))?;
                let ready = ready.into_future::<Value>().await;
                ready.catch(&ctx).map_err(|e| format_js_error(&ctx, e))?;
                Ok(())
            })
            .await?;
        let drive = Turn::new(runtime.drive(), &watch);
        Ok(Self {
            context,
            runtime,
            drive: Box::pin(drive),
            watch,
            stopped,
        })
    }

    async fn with<R: Send>(&self, f: impl for<'js> FnOnce(&Ctx<'js>) -> R + Send) -> R {
        Turn::new(self.context.with(|ctx| f(&ctx)), &self.watch).await
    }

    /// Runs what the last call left for later, because `drive` wakes only for host calls.
    async fn jobs(&self) {
        let runtime = &self.runtime;
        let watch = &self.watch;
        let jobs = async {
            while watch.fault() == Fault::None {
                // A job that throws is a rejection, which its fiber reports.
                if let Ok(false) = runtime.execute_pending_job().await {
                    return;
                }
            }
        };
        Turn::new(jobs, watch).await;
    }
}

// Only the canvas thread waits here. Its receiver runs on the server's runtime.
fn send_event(watch: &Watch, events: &mpsc::Sender<CanvasEvent>, block: u64, event: CanvasEvent) {
    let Some(run) = watch.running.lock().unwrap().get(&block).copied() else {
        return;
    };
    let deliver = |permit: mpsc::Permit<'_, CanvasEvent>| {
        let live = watch.live.borrow();
        if live.get(&block) == Some(&run) && watch.live.has_changed().is_ok() {
            permit.send(event);
        }
    };
    if watch.fault() != Fault::None {
        return;
    }
    match events.try_reserve() {
        Ok(permit) => return deliver(permit),
        Err(mpsc::error::TrySendError::Closed(_)) => return,
        Err(mpsc::error::TrySendError::Full(_)) => (),
    }
    struct Resume(std::thread::Thread);
    impl Wake for Resume {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Resume(std::thread::current())));
    let left =
        QUEUE_WAIT.saturating_sub(Duration::from_nanos(watch.waiting.load(Ordering::Relaxed)));
    let start = Instant::now();
    let mut live = watch.live.clone();
    // A synchronous JS callback must not wait for the same scheduler to renew its budget.
    let mut send = std::pin::pin!(tokio::task::unconstrained(async {
        tokio::select! {
            biased;
            _ = live.wait_for(|blocks| blocks.get(&block) != Some(&run)) => (),
            permit = events.reserve() => {
                if let Ok(permit) = permit {
                    deliver(permit);
                }
            },
        }
    }));
    while send
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending()
    {
        let remaining = left.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            watch.set_fault(Fault::Slow);
            break;
        }
        std::thread::park_timeout(remaining);
    }
    watch
        .waiting
        .fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
}

fn install_canvas<'js>(
    ctx: &Ctx<'js>,
    watch: Arc<Watch>,
    events: mpsc::Sender<CanvasEvent>,
) -> rquickjs::Result<()> {
    let native = Object::new(ctx.clone())?;
    native.set("maxMarks", MAX_PLOT_MARKS)?;
    native.set("maxFlameRows", MAX_FLAME_ROWS)?;
    native.set("maxNumbers", MAX_PLOT_NUMBERS)?;
    // One count for all runtimes, so a click on an old picture never finds newer rows.
    let next = || DRAWS.fetch_add(1, Ordering::Relaxed);
    native.set("nextDraw", Function::new(ctx.clone(), next)?)?;
    let enter = watch.clone();
    let on_enter = move |block: f64| enter.enter(block as u64);
    native.set("enter", Function::new(ctx.clone(), on_enter)?)?;
    let send = events.clone();
    let quiet = watch.clone();
    let on_quiet = move |block: f64| {
        let block = block as u64;
        send_event(&quiet, &send, block, CanvasEvent::Quiet { block });
    };
    native.set("quiet", Function::new(ctx.clone(), on_quiet)?)?;
    let send = events.clone();
    let error = watch.clone();
    let on_error = move |block: f64, message: String, stack: String| {
        error.look(&message);
        if error.fault() == Fault::None {
            let block = block as u64;
            let message = locate(&message, &stack, block);
            send_event(&error, &send, block, CanvasEvent::Error { block, message });
        }
    };
    native.set("error", Function::new(ctx.clone(), on_error)?)?;
    let on_plot = move |ctx: Ctx<'js>,
                        block: f64,
                        seq: u32,
                        marks: Array<'js>,
                        set: String,
                        flame: Opt<Option<Object<'js>>>| {
        let plot = read_plot(&marks, &set, flame.0.flatten().as_ref()).map_err(|e| match e {
            ReadError::Js(e) => e,
            ReadError::Plot(text) => Exception::throw_type(&ctx, &text),
        })?;
        send_event(
            &watch,
            &events,
            block as u64,
            CanvasEvent::Plot {
                block: block as u64,
                seq,
                plot,
            },
        );
        Ok::<_, rquickjs::Error>(())
    };
    native.set("plot", Function::new(ctx.clone(), on_plot)?)?;
    ctx.globals().set("__rnote_canvas", native)
}

/// The function `tree(paths, values)`, which gives a function from a view to its boxes.
pub(crate) fn make_tree<'js>(
    ctx: Ctx<'js>,
    paths: Array<'js>,
    values: Array<'js>,
) -> rquickjs::Result<Function<'js>> {
    let paths = read_texts(&paths)?;
    if values.len() > MAX_PLOT_NUMBERS {
        return Err(Exception::throw_range(&ctx, "the tree has too many values"));
    }
    let values = values
        .iter::<f64>()
        .take(paths.len())
        .collect::<rquickjs::Result<Vec<_>>>()?;
    let tree = Tree::try_new(paths.iter().map(String::as_str).zip(values), MAX_PLOT_BYTES)
        .ok_or_else(|| Exception::throw_range(&ctx, "the tree has too much text"))?;
    Function::new(ctx, move |ctx: Ctx<'js>, from: f64, to: f64| {
        let boxes = Array::new(ctx.clone())?;
        for (i, b) in tree.boxes([from, to]).enumerate() {
            let out = Object::new(ctx.clone())?;
            out.set("id", b.id.as_str())?;
            out.set("name", b.name.as_str())?;
            out.set("depth", b.depth)?;
            out.set("value", b.value)?;
            out.set("x1", b.x1)?;
            out.set("x2", b.x2)?;
            out.set("y1", b.depth)?;
            out.set("y2", b.depth + 1)?;
            boxes.set(i, out)?;
        }
        Ok::<_, rquickjs::Error>(boxes)
    })
}

enum ReadError {
    Js(rquickjs::Error),
    Plot(String),
}

impl From<rquickjs::Error> for ReadError {
    fn from(e: rquickjs::Error) -> Self {
        Self::Js(e)
    }
}

fn fits(bytes: usize) -> Result<(), ReadError> {
    if bytes <= MAX_FLAME_INPUT {
        return Ok(());
    }
    let mb = MAX_FLAME_INPUT / (1024 * 1024);
    Err(ReadError::Plot(format!("the rows are over {mb} MB")))
}

fn read_flame_rows(from: &Object, bytes: &mut usize) -> Result<FlameRows, ReadError> {
    let rows: usize = from.get("rows")?;
    let mut read = |of: &Object, name: &str| {
        let column = read_column(of, name, rows, bytes)?;
        fits(*bytes).map(|()| column)
    };
    let missing = |name: &str| ReadError::Plot(format!("flamegraph has no {name}"));
    let paths = read(from, "path")?.ok_or_else(|| missing("path"))?;
    let values = read(from, "value")?.ok_or_else(|| missing("value"))?;
    let kinds = read(from, "fill")?;
    let mut tips = Vec::new();
    for tip in from.get::<_, Array>("tips")?.iter::<Object>() {
        let tip = tip?;
        let name: String = tip.get("name")?;
        *bytes += name.len() + 64;
        fits(*bytes)?;
        let values = read_column(&tip, "values", rows, bytes)?;
        fits(*bytes)?;
        tips.push((name, values.ok_or_else(|| missing("values"))?));
    }
    Ok(FlameRows {
        paths,
        values,
        kinds,
        tips,
        unit: from.get("unit")?,
    })
}

fn read_flame(from: &Object) -> Result<Arc<Flame>, ReadError> {
    let before: Option<Object> = from.get("before")?;
    let mut count: usize = from.get("rows")?;
    if let Some(before) = &before {
        count = count.saturating_add(before.get("rows")?);
    }
    if count > MAX_FLAME_ROWS {
        return Err(ReadError::Plot(format!("the plot has {count} stacks")));
    }
    let mut bytes = 0;
    let rows = read_flame_rows(from, &mut bytes)?;
    let before = before
        .map(|b| read_flame_rows(&b, &mut bytes))
        .transpose()?;
    let flame = Flame::new(&rows, before.as_ref()).map_err(ReadError::Plot)?;
    if flame.bytes() > MAX_FLAME_BYTES {
        let mb = MAX_FLAME_BYTES / (1024 * 1024);
        return Err(ReadError::Plot(format!("the flamegraph is over {mb} MB")));
    }
    Ok(Arc::new(flame))
}

fn read_plot(marks: &Array, settings: &str, flame: Option<&Object>) -> Result<Plot, ReadError> {
    let settings: PlotSettings = serde_json::from_str(settings).map_err(|e| {
        let text = e.to_string();
        let text = text.split(" at line ").next().unwrap_or_default();
        ReadError::Plot(format!("canvas.plot settings: {text}"))
    })?;
    let (mut bytes, mut rows) = (0, 0usize);
    let mut out = Vec::new();
    for m in marks.iter::<Object>() {
        let m = read_mark(&m?, &mut bytes)?;
        rows = rows.saturating_add(m.rows.max(1));
        // A script can reach this call with no check before it.
        if rows > MAX_PLOT_MARKS {
            return Err(ReadError::Plot(format!("the plot has {rows} marks")));
        }
        out.push(m);
        if bytes > MAX_PLOT_BYTES {
            let mb = MAX_PLOT_BYTES / (1024 * 1024);
            return Err(ReadError::Plot(format!("the plot is over {mb} MB")));
        }
    }
    Ok(Plot {
        marks: out,
        flame: flame.map(read_flame).transpose()?,
        settings,
    })
}

fn read_mark(m: &Object, bytes: &mut usize) -> Result<Mark, ReadError> {
    let kind = match m.get::<_, String>("kind")?.as_str() {
        "bar" => MarkKind::Bar,
        "rect" => MarkKind::Rect,
        "line" => MarkKind::Line,
        "dot" => MarkKind::Dot,
        "text" => MarkKind::Text,
        "rule" => MarkKind::Rule,
        other => return Err(ReadError::Plot(format!("there is no mark \"{other}\""))),
    };
    let rows: usize = m.get("rows")?;
    let fade: Option<Object> = m.get("fade")?;
    let fade = match fade {
        Some(f) => Some((f.get::<_, String>("to")?, read_number(&f, "angle")?)),
        None => None,
    };
    let mut column = |name: &str| read_column(m, name, rows, bytes);
    Ok(Mark {
        kind,
        rows,
        x: column("x")?,
        y: column("y")?,
        x1: column("x1")?,
        x2: column("x2")?,
        y1: column("y1")?,
        y2: column("y2")?,
        r: column("r")?,
        fill: column("fill")?,
        stroke: column("stroke")?,
        text: column("text")?,
        opacity: read_number(m, "opacity")?,
        group: m.get("group")?,
        clicks: m.get("clicks")?,
        fade,
        draws: m.get("draws")?,
    })
}

/// A number that JSON can carry to the app.
fn read_number(from: &Object, name: &str) -> Result<f32, ReadError> {
    let v = from.get::<_, f64>(name)? as f32;
    v.is_finite()
        .then_some(v)
        .ok_or_else(|| ReadError::Plot(format!("{name} must be a number")))
}

/// Stops early, because one text can be in the list many times.
fn read_texts(list: &Array) -> rquickjs::Result<Vec<String>> {
    let (mut out, mut bytes) = (Vec::new(), 0);
    for text in list.iter::<String>() {
        let text = text?;
        bytes += text.len() + size_of::<String>();
        if bytes > MAX_PLOT_BYTES {
            return Err(Exception::throw_range(
                list.ctx(),
                "the plot has too much text",
            ));
        }
        out.push(text);
    }
    Ok(out)
}

fn read_column(
    m: &Object,
    name: &str,
    rows: usize,
    bytes: &mut usize,
) -> Result<Option<Column>, ReadError> {
    let Some(c) = m.get::<_, Option<Object>>(name)? else {
        return Ok(None);
    };
    let num: Value = c.get("num")?;
    let column = if num.is_undefined() {
        let names = read_texts(&c.get("names")?)?;
        let index: TypedArray<u32> = c.get("index")?;
        // Safe: no script runs while the slice is borrowed.
        let index = unsafe { index.as_bytes() }.ok_or_else(gone)?;
        let (index, _) = index.as_chunks::<4>();
        let index: Vec<u32> = index.iter().map(|b| u32::from_ne_bytes(*b)).collect();
        *bytes += names.iter().map(|n| n.len() + 24).sum::<usize>() + index.len() * 4;
        Column::Text { names, index }
    } else {
        let values = TypedArray::<f64>::from_value(num)?;
        // Safe: no script runs while the slice is borrowed.
        let values = unsafe { values.as_bytes() }.ok_or_else(gone)?;
        let (values, _) = values.as_chunks::<8>();
        let values: Vec<f64> = values.iter().map(|b| f64::from_ne_bytes(*b)).collect();
        *bytes += values.len() * 8;
        let time = c.get("time")?;
        Column::Num { values, time }
    };
    if column.len() != rows {
        return Err(ReadError::Plot(format!("{name} has not one value per row")));
    }
    Ok(Some(column))
}

fn gone() -> ReadError {
    ReadError::Plot("a column is gone".into())
}

#[tokio::test]
async fn a_stop_ends_only_a_turn_of_its_own_block() {
    let (events, _rx) = mpsc::channel(1);
    let (stops, live) = watch::channel(HashMap::from([(1, 1), (2, 2)]));
    let running = Arc::new(Mutex::new(live.borrow().clone()));
    let worker = Worker {
        running: running.clone(),
        host: Arc::new(crate::NoopHost),
        live,
        events,
        files: None,
        blocks: BTreeMap::new(),
        engine: None,
    };
    let watch = Arc::new(Watch::new(&worker));
    watch.enter(1);
    let mut idle = std::pin::pin!(Turn::new(std::future::pending::<()>(), &watch));
    assert!(
        idle.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    stops.send_modify(|live| {
        live.insert(1, 3);
    });
    assert!(!watch.is_over());
    watch.enter(1);
    assert!(watch.is_over());
    running.lock().unwrap().remove(&1);
    assert!(!watch.is_over());
}

#[tokio::test]
async fn reader_errors_wait_for_room_without_a_live_block() {
    let (events, mut rx) = mpsc::channel(1);
    events.try_send(CanvasEvent::Quiet { block: 9 }).unwrap();
    let (_live, live) = watch::channel(Default::default());
    let worker = Worker {
        running: Arc::default(),
        host: Arc::new(crate::NoopHost),
        live,
        events,
        files: None,
        blocks: BTreeMap::new(),
        engine: None,
    };
    let error = CanvasEvent::Error {
        block: 0,
        message: "reader failed".into(),
    };
    let mut send = std::pin::pin!(worker.send(0, error.clone()));
    tokio::select! {
        biased;
        _ = &mut send => panic!("reader error dropped"),
        _ = rx.recv() => (),
    }
    send.await;
    assert_eq!(rx.recv().await, Some(error));
}
