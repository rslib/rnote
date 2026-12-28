//! Runs the drawing functions of skins. They have a thread and a QuickJS runtime of their own,
//! so a slow command never holds up a row, and they get none of the services of a config.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use rnote_client::script::skins::{self, MAX_PICTURE_BYTES};
use rnote_client::script::theme::{NOTE_TEXT, SkinSource, TASK_PICTURES};
use rnote_client::script::{ExtError, SkinAsk};
use rquickjs::loader::Loader;
use rquickjs::{CatchResultExt, Context, Ctx, Function, Runtime};
use serde_json::{Value as JsonValue, json};
use tokio::sync::oneshot;

use crate::runtime::{
    EFFECT_BUNDLE, JS_MEMORY_LIMIT, JS_STACK_LIMIT, LIB_ROOT, LogBuffer, MOD_PREFIX, ModLoader,
    ModResolver, ModuleRoot, SKIN_SDK, SKINS_ROOT, SKINS_SDK, VIRTUAL_SKINS, format_js_error,
    install_polyfills,
};
use crate::watch::is_picture;

/// The module that `BOOT` is.
const DRAW: &str = "rnote:draw";
const BOOT: &str = include_str!("../assets/skin_draw.mjs");
const NO_TIMERS: &str = r#"
delete globalThis.__rnote_polyfills;
globalThis.setTimeout = globalThis.setImmediate = () => {
  throw new Error("a skin has no timers");
};
"#;
/// How long the functions may take for one part, and for all that one call asks for.
const PART_TIME: Duration = Duration::from_millis(50);
const CALL_TIME: Duration = Duration::from_millis(250);
/// How long the files of a skin may take to load, with the first setup.
const LOAD_TIME: Duration = Duration::from_secs(2);

/// The pictures that one runtime remembers, to see which ones change.
const MAX_SEEN: usize = 1000;

type Answer = Result<JsonValue, ExtError>;
/// The pictures that the skins asked for, by their module and path, with what was found.
type Seen = Arc<Mutex<HashMap<(String, String), Option<Found>>>>;

/// The full path of a picture, and a text that changes with the file.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    path: String,
    stamp: String,
}

/// The skins of one load of the scripts. A drop ends the thread.
#[derive(Clone)]
pub(crate) struct SkinRuntime {
    send: mpsc::Sender<(SkinAsk, oneshot::Sender<Answer>)>,
    roots: Arc<HashMap<String, ModuleRoot>>,
    seen: Seen,
}

impl SkinRuntime {
    pub(crate) fn start(roots: Arc<HashMap<String, ModuleRoot>>) -> Result<Self, ExtError> {
        let (send, asks) = mpsc::channel::<(SkinAsk, oneshot::Sender<Answer>)>();
        let seen = Seen::default();
        let (own_roots, own_seen) = (roots.clone(), seen.clone());
        std::thread::Builder::new()
            .name("rnote-skin".into())
            .stack_size(4 * 1024 * 1024)
            .spawn(move || {
                let mut engine = None;
                for (ask, answer) in asks {
                    let drawn = draw(&mut engine, &own_roots, &ask).map(|mut trees| {
                        place_pictures(&mut trees, &ask, &own_roots, &own_seen);
                        trees
                    });
                    let _ = answer.send(drawn);
                }
            })
            .map_err(|e| ExtError::Io(e.to_string()))?;
        Ok(Self { send, roots, seen })
    }

    /// True when a picture is not what the last look or drawing found.
    pub(crate) fn has_new_picture(&self) -> bool {
        let all = || self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let mut new = all().clone();
        new.retain(|(module, path), found| {
            let now = find_picture(&self.roots, module, path).ok();
            let is_new = now != *found;
            *found = now;
            is_new
        });
        let has_new = !new.is_empty();
        all().extend(new);
        has_new
    }

    /// Puts the files of the pictures in the styles of `calls`. One that is not there becomes
    /// its error.
    pub(crate) fn place_styles(&self, calls: &mut JsonValue) {
        for call in calls.as_array_mut().into_iter().flatten() {
            let module = call["module"].as_str().unwrap_or_default().to_string();
            let mut finder = Finder::new(&self.roots, &self.seen, [module.as_str()].into_iter());
            for picture in style_pictures(call) {
                if let Err(why) = finder.place(picture) {
                    *picture = json!({ "error": why });
                }
            }
        }
    }

    /// A tree for each item of `ask`.
    pub(crate) async fn draw(&self, ask: SkinAsk) -> Answer {
        let (answer, drawn) = oneshot::channel();
        let gone = || ExtError::Host("the skin stopped".into());
        self.send.send((ask, answer)).map_err(|_| gone())?;
        drawn.await.map_err(|_| gone())?
    }
}

/// Makes the engine when there is none. One that ran out of time or memory is made again.
fn draw(
    engine: &mut Option<Engine>,
    roots: &Arc<HashMap<String, ModuleRoot>>,
    ask: &SkinAsk,
) -> Answer {
    if engine.is_none() {
        *engine = Some(Engine::new(roots.clone())?);
    }
    let made = engine.as_mut().expect("made above");
    let drawn = made.draw(ask);
    if matches!(drawn, Err(ExtError::Timeout(_))) {
        *engine = None;
    }
    drawn
}

struct Engine {
    context: Context,
    _runtime: Runtime,
    clock: Arc<Clock>,
    /// Gives the file of a skin with no import, so no script can name one of another folder.
    modules: ModLoader,
    /// The modules that ran.
    loaded: Vec<String>,
}

/// Stops JavaScript that runs for too long.
struct Clock {
    start: Instant,
    /// The ms at which it must stop. 0 when none runs.
    end: AtomicU64,
    is_over: AtomicBool,
}

impl Clock {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64 + 1
    }

    fn set(&self, time: Duration) {
        self.is_over.store(false, Ordering::Relaxed);
        let end = self.now() + time.as_millis() as u64;
        self.end.store(end, Ordering::Relaxed);
    }

    fn check(&self) -> bool {
        let end = self.end.load(Ordering::Relaxed);
        let is_over = end != 0 && self.now() >= end;
        if is_over {
            self.is_over.store(true, Ordering::Relaxed);
        }
        is_over
    }
}

fn js<'js>(ctx: &Ctx<'js>, e: rquickjs::CaughtError<'js>) -> ExtError {
    match format_js_error(ctx, e) {
        ExtError::Js(text) => ExtError::Js(name_place(&text)),
        e => e,
    }
}

/// The first line of an error, after its place in the files of the user.
fn name_place(text: &str) -> String {
    let first = text.lines().next().unwrap_or_default();
    let first = first.strip_prefix("Error: ").unwrap_or(first);
    let place = text.split(MOD_PREFIX).nth(1).and_then(|at| {
        let at = at.split([')', '\n', ' ']).next()?;
        let (_, at) = at.split_once('/')?;
        let mut parts = at.splitn(3, ':');
        Some(format!("{}:{}", parts.next()?, parts.next()?))
    });
    match place {
        Some(place) => format!("{place}: {first}"),
        None => first.into(),
    }
}

impl Engine {
    fn new(roots: Arc<HashMap<String, ModuleRoot>>) -> Result<Self, ExtError> {
        let err = |e: rquickjs::Error| ExtError::Js(e.to_string());
        let runtime = Runtime::new().map_err(err)?;
        runtime.set_memory_limit(JS_MEMORY_LIMIT);
        runtime.set_max_stack_size(JS_STACK_LIMIT);
        let clock = Arc::new(Clock {
            start: Instant::now(),
            end: AtomicU64::new(0),
            is_over: AtomicBool::new(false),
        });
        let watch = clock.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || watch.check())));
        let loader = || ModLoader {
            roots: roots.clone(),
            sdk: vec![
                ("effect", EFFECT_BUNDLE),
                ("rnote/skin", SKIN_SDK),
                (VIRTUAL_SKINS, SKINS_SDK),
                (DRAW, BOOT),
            ],
            // The runtime of the config ran these modules before, after the user allowed them.
            mixed: Arc::new(AtomicBool::new(true)),
        };
        let mut modules = loader();
        runtime.set_loader(
            ModResolver {
                roots: roots.clone(),
            },
            loader(),
        );
        let context = Context::full(&runtime).map_err(err)?;
        clock.set(LOAD_TIME);
        context.with(|ctx| -> Result<(), ExtError> {
            let logs = LogBuffer::default();
            install_polyfills(
                &ctx,
                Arc::new(Mutex::new(HashMap::new())),
                Arc::new(AtomicBool::new(false)),
                logs,
                Instant::now(),
            )?;
            // A drawing is there at once, so a timer has no use and only takes memory.
            ctx.eval::<(), _>(NO_TIMERS).map_err(err)?;
            run(&ctx, &mut modules, DRAW)
        })?;
        Ok(Self {
            context,
            _runtime: runtime,
            clock,
            modules,
            loaded: Vec::new(),
        })
    }

    fn draw(&mut self, ask: &SkinAsk) -> Answer {
        self.clock.set(LOAD_TIME);
        let drawn = self.context.with(|ctx| {
            for SkinSource { module, .. } in &ask.sources {
                if !self.loaded.contains(module) {
                    run(&ctx, &mut self.modules, &format!("{MOD_PREFIX}{module}"))?;
                    self.loaded.push(module.clone());
                }
            }
            let time = PART_TIME * ask.items.len().min(100) as u32;
            let call = || -> rquickjs::Result<String> {
                let globals = ctx.globals();
                let load: Function = globals.get("__rnote_skin_load")?;
                let draw: Function = globals.get("__rnote_skin_draw")?;
                let text = |value: serde_json::Result<String>| value.unwrap_or_default();
                load.call::<_, ()>((text(serde_json::to_string(&ask.sources)),))?;
                self.clock.set(time.min(CALL_TIME));
                draw.call((ask.part.as_str(), text(serde_json::to_string(&ask.items))))
            };
            let text = call().catch(&ctx).map_err(|e| js(&ctx, e))?;
            serde_json::from_str(&text).map_err(|e| ExtError::Output(e.to_string()))
        });
        self.clock.end.store(0, Ordering::Relaxed);
        match drawn {
            Err(_) if self.clock.is_over.load(Ordering::Relaxed) => {
                let what = format!("ui.{} of the skin took too long", ask.part);
                Err(ExtError::Timeout(what))
            }
            Err(ExtError::Js(text))
                if text.contains("out of memory") || text.contains("Allocation failed") =>
            {
                Err(ExtError::Timeout("the skin needs too much memory".into()))
            }
            drawn => drawn,
        }
    }
}

fn run(ctx: &Ctx<'_>, modules: &mut ModLoader, module: &str) -> Result<(), ExtError> {
    let mut run = || -> rquickjs::Result<()> {
        let (_, promise) = modules.load(ctx, module, None)?.eval()?;
        promise.finish::<rquickjs::Value>().map(|_| ())
    };
    run().catch(ctx).map_err(|e| js(ctx, e))
}

/// Finds the pictures that skins ask for. The skins give only names, so none can show a file
/// from outside its folder.
struct Finder<'a> {
    roots: &'a HashMap<String, ModuleRoot>,
    seen: &'a Seen,
    /// The folders of the skins that ask.
    asked: Vec<&'a str>,
    found: HashMap<(String, String), Result<Found, String>>,
}

impl<'a> Finder<'a> {
    fn new(
        roots: &'a HashMap<String, ModuleRoot>,
        seen: &'a Seen,
        modules: impl Iterator<Item = &'a str>,
    ) -> Self {
        Self {
            roots,
            seen,
            asked: modules.filter_map(root_of).collect(),
            found: HashMap::new(),
        }
    }

    fn find(&mut self, module: &str, path: &str) -> Result<Found, String> {
        // A skin can take another one from the `lib` of the vault or from rnote.
        let is_open = |root| [LIB_ROOT, SKINS_ROOT].contains(&root) || self.asked.contains(&root);
        if !root_of(module).is_some_and(is_open) {
            return Err(NO_FOLDER.into());
        }
        let key = (module.to_string(), path.to_string());
        let found = self.found.entry(key.clone()).or_insert_with(|| {
            let found = find_picture(self.roots, module, path);
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            if seen.len() < MAX_SEEN || seen.contains_key(&key) {
                seen.insert(key, found.as_ref().ok().cloned());
            }
            found
        });
        found.clone()
    }

    /// Puts the files in what `image()` gave.
    fn place(&mut self, picture: &mut JsonValue) -> Result<(), String> {
        let text = |name: &str| picture[name].as_str().unwrap_or_default();
        let mut find = |name: &str| {
            let found = self.find(text("module"), text(name));
            let found = found.map_err(|why| match text("at") {
                "" => why,
                at => format!("{at}: {why}"),
            })?;
            Ok::<_, String>(json!({ "image": found.path, "stamp": found.stamp }))
        };
        let mut placed = find("image")?;
        if picture.get("dark").is_some() {
            placed["dark"] = find("dark")?;
        }
        placed["fit"] = picture["fit"].take();
        *picture = placed;
        Ok(())
    }

    fn place_in(&mut self, node: &mut JsonValue) -> Result<(), String> {
        if let Some(fill) = node.pointer_mut("/style/fill")
            && fill.get("image").is_some()
        {
            self.place(fill)?;
        }
        let children = node.get_mut("children").and_then(JsonValue::as_array_mut);
        (children.into_iter().flatten()).try_for_each(|child| self.place_in(child))
    }
}

/// The number of the folder that `module` is in.
fn root_of(module: &str) -> Option<&str> {
    module.split_once('/').map(|(root, _)| root)
}

/// Puts the file of each picture in `trees`. A tree with a picture that is not there becomes
/// its error.
fn place_pictures(
    trees: &mut JsonValue,
    ask: &SkinAsk,
    roots: &HashMap<String, ModuleRoot>,
    seen: &Seen,
) {
    let mut finder = Finder::new(roots, seen, ask.sources.iter().map(|s| s.module.as_str()));
    for tree in trees.as_array_mut().into_iter().flatten() {
        if let Err(why) = finder.place_in(tree) {
            *tree = json!({ "error": why });
        }
    }
}

/// The pictures in the styles that the scripts gave.
fn style_pictures(call: &mut JsonValue) -> impl Iterator<Item = &mut JsonValue> {
    let is_note = call["part"] == NOTE_TEXT;
    let task = call.pointer_mut("/values/task").filter(|_| is_note);
    let task = task.and_then(JsonValue::as_object_mut);
    let all = task.into_iter().flatten();
    all.filter(|(name, value)| {
        TASK_PICTURES.contains(&name.as_str()) && value.get("image").is_some()
    })
    .map(|(_, value)| value)
}

/// True when the style in `call` has a picture.
pub(crate) fn has_picture(call: &mut JsonValue) -> bool {
    style_pictures(call).next().is_some()
}

const NO_FOLDER: &str = "a picture needs a skin in a file";

/// The full path of the picture `path`, from the folder of `module`, and its stamp.
fn find_picture(
    roots: &HashMap<String, ModuleRoot>,
    module: &str,
    path: &str,
) -> Result<Found, String> {
    if !is_picture(Path::new(path)) {
        return Err(format!("{path:?} is not a png, jpg, webp or gif"));
    }
    let root = module.split_once('/').and_then(|(id, rest)| {
        let folder = rest.rsplit_once('/').map_or("", |(folder, _)| folder);
        Some((roots.get(id)?, folder))
    });
    let (root, folder) = root.ok_or(NO_FOLDER)?;
    let rel = path.strip_prefix("./").unwrap_or(path);
    let rel = match folder {
        "" => rel.to_string(),
        folder => format!("{folder}/{rel}"),
    };
    if module.starts_with(SKINS_ROOT) && skins::has_picture(&rel) {
        return Ok(Found {
            path: format!("{}/{rel}", skins::INSIDE),
            stamp: String::new(),
        });
    }
    let (found, meta) = root
        .find_file(&rel)
        .map_err(|_| format!("there is no picture {rel:?} in the folder of the skin"))?;
    if meta.len() > MAX_PICTURE_BYTES {
        let mb = MAX_PICTURE_BYTES / (1024 * 1024);
        return Err(format!("the picture {rel:?} is over {mb} MB"));
    }
    let changed = meta.modified().ok();
    let changed = changed.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    let stamp = format!("{}-{}", changed.unwrap_or_default().as_nanos(), meta.len());
    let path = found.to_str().ok_or("the path of a picture must be text")?;
    let path = path.into();
    Ok(Found { path, stamp })
}
