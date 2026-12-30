//! The canvas blocks of one window: which run, what each draws and how it paints. The scripts
//! run in the script program, and the workspace answers the [`CanvasAsk`]s.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Background, BorderStyle, Bounds, Corners, CursorStyle, Edges, Entity, Font,
    FontStyle, FontWeight, Hitbox, HitboxBehavior, Hsla, MouseButton, MouseMoveEvent, PathBuilder,
    Pixels, Point, ShapedLine, SharedString, TextAlign, TextRun, WeakEntity, Window, canvas, div,
    font, linear_color_stop, linear_gradient, pattern_slash, point, px, quad, rgb, size,
    transparent_black,
};
use rnote_client::script::theme::SkinPart;
use rnote_client::script::{CanvasAct, CanvasEvent, DrawAsk, PlotSpot, Script, ToScript};
use rnote_core::plot::{Anchor, Drawing, Form, Paint, Plot, PlotLook, Scene, Shape, layout_plot};
use rnote_core::{Hash, QueryRow};
use tokio::sync::mpsc::UnboundedSender;

use super::custom_blocks::{
    BlockStyle, CELL_PAD, ERROR_H, EditSource, LOADING, Press, ROW_H, empty_row, wrap,
};
use super::flame::{self, FlamePlot};
use crate::dress::Dress;
use crate::theme::{Skin, fill, line_of, tint, window_font};
use crate::workspace::{Approval, escaped};

/// The most blocks that stay when none of the rest is in view.
const MAX_BLOCKS: usize = 32;
/// The most sizes of one plot that stay laid out, such as for two panes.
const MAX_SCENES: usize = 4;
const ERROR_LINES: usize = 4;
const LINE_H: f32 = 18.0;
const PAD: f32 = 8.0;
const ASK_SPACE: f32 = ROW_H + 3.0 * PAD + 2.0;
const TIP_GAP: f32 = 12.0;
const TIP_PAD: f32 = 6.0;
const TIP_LINES: usize = 12;
const OUTLINE: f32 = 1.5;
const HATCH_LINE: f32 = 1.0;
const HATCH_GAP: f32 = 5.0;
const TEXT_LEADING: f32 = 1.3;
/// Under this text size a plot on a board shows no text.
const MIN_TEXT: f32 = 4.0;

/// Where the blocks run. Each start of the blocks has its own `run`.
#[derive(Debug)]
pub struct CanvasRuntime {
    pub script: Script,
    pub run: u64,
}

impl CanvasRuntime {
    fn act(&self, act: CanvasAct) {
        self.script.tell(ToScript::Canvas { run: self.run, act });
    }
}

impl Drop for CanvasRuntime {
    fn drop(&mut self) {
        self.act(CanvasAct::End);
    }
}

/// What a canvas block needs from the workspace.
#[derive(Debug)]
pub enum CanvasAsk {
    /// Runs the block if the user allows its source.
    Open(u64),
    /// The user pressed Run.
    Allow(u64, Hash),
    Layout(LayoutJob),
    /// The user wants a flamegraph over the whole window.
    Full(WeakEntity<FlamePlot>),
}

/// A plot to lay out off the UI thread.
#[derive(Debug)]
pub struct LayoutJob {
    block: u64,
    seq: u32,
    plot: Arc<Plot>,
    key: SceneKey,
}

impl LayoutJob {
    pub fn run(self) -> LaidOut {
        let SceneKey {
            width,
            height,
            look,
            ..
        } = &self.key;
        let scene = layout_plot(&self.plot, *width, *height, look);
        let (seq, plot) = (self.seq, self.plot.clone());
        LaidOut {
            block: self.block,
            picture: scene.map(|scene| Picture {
                scene: Arc::new(scene),
                plot,
                seq,
            }),
            key: self.key,
        }
    }
}

pub struct LaidOut {
    block: u64,
    key: SceneKey,
    picture: Result<Picture, String>,
}

impl LaidOut {
    fn is_waiting(&self) -> bool {
        let picture = self.picture.as_ref();
        picture.is_ok_and(|p| !p.scene.slots.is_empty())
    }

    /// What the script must draw before the picture is ready.
    pub fn ask(&self) -> Option<DrawAsk> {
        let picture = self.picture.as_ref().ok()?;
        let scene = &picture.scene;
        self.is_waiting().then(|| DrawAsk {
            block: self.block,
            seq: picture.seq,
            slots: scene.slots.clone(),
            frame: scene.frame,
        })
    }

    pub fn fill(mut self, drawing: Drawing) -> Self {
        if let Ok(picture) = &mut self.picture {
            let scene = Arc::make_mut(&mut picture.scene);
            if let Err(e) = scene.fill(drawing, &self.key.look) {
                self.picture = Err(e);
            }
        }
        self
    }
}

/// What a scene is made from. `draw` counts the plots of the block.
#[derive(Debug, Clone, PartialEq)]
struct SceneKey {
    draw: u64,
    width: f32,
    height: Option<f32>,
    look: PlotLook,
}

impl SceneKey {
    /// True for an other draw of the plot in the same place.
    fn is_same_place(&self, other: &Self) -> bool {
        (self.width, self.height, &self.look) == (other.width, other.height, &other.look)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Face {
    Loading,
    /// The source waits for the user's word.
    Asks,
    /// The script drew nothing.
    Quiet,
    Error(String),
    Plot,
}

#[derive(Debug)]
struct Drawn {
    draw: u64,
    /// The number of this draw in the runtime.
    seq: u32,
    plot: Arc<Plot>,
    height: f32,
}

/// Where the pointer is over a block.
#[derive(Debug, Clone, PartialEq)]
struct Hover {
    at: Point<Pixels>,
    spot: Option<PlotSpot>,
    tip: Vec<SharedString>,
}

#[derive(Debug)]
struct Block {
    id: u64,
    note_path: String,
    /// The text of the fence.
    source: Rc<str>,
    /// What runs in place of `source`, for a `view:` of a query.
    view: Option<String>,
    face: Face,
    drawn: Option<Drawn>,
    /// Shows in place of the scenes, which are for the pages of a note.
    flame: Option<Entity<FlamePlot>>,
    scenes: Vec<(SceneKey, Picture)>,
    /// Pictures of this draw and of those before it must not show again.
    forgot: u64,
    /// The script starts again after this draw, so newer ones are of the new run.
    rerun: u64,
    /// A layout is on its way.
    laying: bool,
    /// The script gave no shapes for these ones, so they are not asked again.
    missed: Vec<SceneKey>,
    hover: Option<Hover>,
    /// The last frame that drew the block.
    seen: u64,
    /// What the runtime knows about the view.
    shown: bool,
}

#[derive(Debug, Default)]
struct Inner {
    /// How many plots came in, for all blocks.
    draws: u64,
    blocks: Vec<Block>,
    runtime: Option<CanvasRuntime>,
    next: u64,
    frame: u64,
    line_height: f32,
    /// The source before the user's first edit of a block, by the hash of each version since.
    /// Such a version runs when that source may run.
    edited: HashMap<Hash, Hash>,
}

#[derive(Debug, Clone)]
pub struct Canvases {
    inner: Rc<RefCell<Inner>>,
    send: UnboundedSender<CanvasAsk>,
}

/// One canvas block, ready to draw.
#[derive(Debug, Clone)]
pub struct CanvasBlock {
    all: Canvases,
    id: u64,
}

/// What a block gives for a page.
#[derive(Debug, Clone)]
pub enum Paper {
    Loading,
    Quiet,
    /// The user did not allow the script yet.
    Asks,
    Failed,
    Plot(Arc<Scene>),
}

/// The name of a source in the list of the code that may run.
pub fn source_hash(source: &str) -> Hash {
    let source = source.trim_end_matches(['\n', '\r']);
    rnote_core::hash(format!("canvas\0{source}").as_bytes())
}

pub fn is_canvas(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("canvas")
}

/// The script that gives `rows` to the default export of `lib/<view>`.
pub fn view_script(view: &str, columns: &[String], rows: &[QueryRow]) -> Result<String, String> {
    let is_plain = |c: char| c.is_alphanumeric() || "-_/.".contains(c);
    if !view.chars().all(is_plain) || view.split('/').any(|p| p.is_empty() || p == "..") {
        return Err(format!(
            "view: \"{view}\" is not the name of a file in .rnote/lib"
        ));
    }
    let list: Vec<String> = rows
        .iter()
        .map(|row| {
            let path = format!("[\"path\"]: {}", quoted(&row.path));
            let cells = columns.iter().zip(&row.cells);
            let cells = cells.map(|(name, cell)| format!("[{}]: {}", quoted(name), value(cell)));
            let fields: Vec<String> = std::iter::once(path).chain(cells).collect();
            format!("{{ {} }}", fields.join(", "))
        })
        .collect();
    Ok(format!(
        r#"import view from "lib/{view}";
if (typeof view !== "function") throw new TypeError("lib/{view} must have a function as its default export");
const made = view([{}]);
canvas.plot(typeof made?.next === "function" || Effect.isEffect(made) ? yield* made : made);"#,
        list.join(",\n")
    ))
}

fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The cell of a table as a value of a script.
fn value(cell: &str) -> String {
    let number = cell.parse::<f64>().ok().filter(|n| n.is_finite());
    match cell {
        "" => "null".into(),
        "true" | "false" => cell.into(),
        _ if number.is_some() => number.map_or(String::new(), |n| n.to_string()),
        _ if rnote_core::parse_ymd(cell).is_some() => format!("new Date({})", quoted(cell)),
        _ => quoted(cell),
    }
}

impl Canvases {
    pub fn new(send: UnboundedSender<CanvasAsk>) -> Self {
        Self {
            inner: Rc::default(),
            send,
        }
    }

    fn ask(&self, ask: CanvasAsk) {
        // The other end goes away only with the window.
        let _ = self.send.send(ask);
    }

    fn act(&self, act: CanvasAct) {
        if let Some(rt) = &self.inner.borrow().runtime {
            rt.act(act);
        }
    }

    fn with<T>(&self, id: u64, f: impl FnOnce(&mut Block) -> T) -> Option<T> {
        let mut inner = self.inner.borrow_mut();
        inner.blocks.iter_mut().find(|b| b.id == id).map(f)
    }

    /// Takes away the cards that follow the mouse.
    pub(crate) fn forget_hover(&self, cx: &mut App) {
        let inner = self.inner.borrow();
        let flames: Vec<_> = inner
            .blocks
            .iter()
            .filter_map(|b| b.flame.clone())
            .collect();
        drop(inner);
        for flame in flames {
            flame.update(cx, |v, cx| v.forget_hover(cx));
        }
    }

    pub fn get(&self, note_path: &str, source: &str) -> CanvasBlock {
        self.open(note_path, source, None)
    }

    /// The block of a query whose rows `script` draws. New rows run it again.
    pub fn get_view(&self, note_path: &str, source: &str, script: String) -> CanvasBlock {
        self.open(note_path, source, Some(script))
    }

    fn open(&self, note_path: &str, source: &str, view: Option<String>) -> CanvasBlock {
        let mut inner = self.inner.borrow_mut();
        let inner = &mut *inner;
        let found = inner.blocks.iter_mut().find(|b| {
            *b.source == *source && b.note_path == note_path && b.view.is_some() == view.is_some()
        });
        let (id, is_new) = match found {
            Some(b) => {
                let is_new = b.view != view;
                b.view = view;
                if is_new {
                    b.rerun = inner.draws;
                }
                (b.id, is_new)
            }
            None => {
                inner.next += 1;
                let (id, seen) = (inner.next, inner.frame);
                let face = Face::first(source);
                let is_empty = face == Face::Quiet;
                inner.blocks.push(Block {
                    id,
                    note_path: note_path.into(),
                    source: source.into(),
                    view,
                    face,
                    drawn: None,
                    flame: None,
                    scenes: Vec::new(),
                    forgot: 0,
                    rerun: 0,
                    laying: false,
                    missed: Vec::new(),
                    hover: None,
                    seen,
                    shown: true,
                });
                (id, !is_empty)
            }
        };
        if is_new {
            self.ask(CanvasAsk::Open(id));
        }
        CanvasBlock {
            all: self.clone(),
            id,
        }
    }

    /// Starts a frame of the window. Blocks that the frame before did not draw are out of view.
    pub fn next_frame(&self, p: Skin) {
        let mut inner = self.inner.borrow_mut();
        inner.line_height = p.sizes.ui(18.);
        let inner = &mut *inner;
        let last = inner.frame;
        inner.frame += 1;
        for b in &mut inner.blocks {
            if b.shown && b.seen < last {
                b.shown = false;
                b.hover = None;
                if let Some(rt) = &inner.runtime {
                    rt.act(CanvasAct::Show(b.id, false));
                }
            }
        }
        while inner.blocks.len() > MAX_BLOCKS {
            let hidden = inner.blocks.iter().enumerate().filter(|(_, b)| !b.shown);
            let Some((i, _)) = hidden.min_by_key(|(_, b)| b.seen) else {
                break;
            };
            inner.drop_block(i);
        }
    }

    /// The note and the source of a block. The source is `None` for the view of a query,
    /// whose script is rnote's own and a file of `lib` that has its own question.
    pub fn block(&self, id: u64, shown: Option<Hash>) -> Option<(String, Option<Rc<str>>)> {
        self.with(id, |b| {
            if let Some(hash) = shown
                && (!b.shown
                    || b.face != Face::Asks
                    || b.view.is_some()
                    || source_hash(&b.source) != hash)
            {
                return None;
            }
            let own = b.view.is_none().then(|| b.source.clone());
            Some((b.note_path.clone(), own))
        })?
    }

    pub fn uses_lib(&self, id: u64) -> bool {
        let uses = |code: &str| ["\"lib/", "'lib/"].iter().any(|s| code.contains(s));
        self.with(id, |b| uses(b.view.as_deref().unwrap_or(&b.source)))
            .unwrap_or(false)
    }

    /// Stops the blocks of `note_path` that are out of view and no longer in its `text`, such
    /// as the versions before an edit.
    pub fn drop_old(&self, note_path: &str, text: &str) {
        let mut inner = self.inner.borrow_mut();
        for i in (0..inner.blocks.len()).rev() {
            let b = &inner.blocks[i];
            if b.seen < inner.frame && b.note_path == note_path && !text.contains(&*b.source) {
                inner.drop_block(i);
            }
        }
    }

    /// The hashes of which one must be allowed before `source` runs. The one of an empty
    /// source is always allowed.
    pub fn needed(&self, source: &str) -> Vec<Hash> {
        let own = source_hash(source);
        let first = self.inner.borrow().edited.get(&own).copied();
        std::iter::once(own).chain(first).collect()
    }

    /// The user changed the source `old` to `new` in rnote's own editor.
    pub fn user_edited(&self, old: &str, new: &str) {
        let mut inner = self.inner.borrow_mut();
        let old = if old.trim().is_empty() {
            source_hash("")
        } else {
            source_hash(old)
        };
        let first = inner.edited.get(&old).copied().unwrap_or(old);
        inner.edited.insert(source_hash(new), first);
    }

    pub fn has_runtime(&self) -> bool {
        self.inner.borrow().runtime.is_some()
    }

    /// The blocks keep their picture until the new runtime draws them.
    pub fn set_runtime(&self, runtime: Option<CanvasRuntime>) {
        self.inner.borrow_mut().runtime = runtime;
    }

    /// Asks for each block again, or only for those that wait for the user.
    pub fn reopen(&self, only_waiting: bool) {
        for b in &mut self.inner.borrow_mut().blocks {
            if b.face != Face::Asks && (only_waiting || b.source.trim().is_empty()) {
                continue;
            }
            self.ask(CanvasAsk::Open(b.id));
        }
    }

    /// Stops all blocks and forgets their pictures and which edits were the user's.
    pub fn halt(&self) {
        let mut inner = self.inner.borrow_mut();
        let inner = &mut *inner;
        inner.runtime = None;
        inner.edited.clear();
        for b in &mut inner.blocks {
            b.face = Face::first(&b.source);
            b.forget(inner.draws);
        }
    }

    /// Runs the block in the runtime.
    pub fn run(&self, id: u64) {
        let mut inner = self.inner.borrow_mut();
        let inner = &mut *inner;
        let Some(rt) = &inner.runtime else {
            return;
        };
        if let Some(b) = inner.blocks.iter_mut().find(|b| b.id == id) {
            if b.face == Face::Asks {
                b.face = Face::Loading;
            }
            b.rerun = inner.draws;
            let source = b.view.clone().unwrap_or_else(|| b.source.to_string());
            rt.act(CanvasAct::Run { block: id, source });
            if !b.shown {
                rt.act(CanvasAct::Show(id, false));
            }
        }
    }

    pub fn wait_for_user(&self, id: u64) {
        let draws = self.inner.borrow().draws;
        self.with(id, |b| {
            b.face = Face::Asks;
            b.forget(draws);
        });
    }

    pub fn fail(&self, id: u64, message: String) {
        self.with(id, |b| b.show(Face::Error(message)));
    }

    /// The notes `paths` changed.
    pub fn changed(&self, paths: Vec<String>) {
        self.act(CanvasAct::Changed(paths));
    }

    pub fn on_event(&self, event: CanvasEvent, cx: &mut App) {
        match event {
            CanvasEvent::Plot { block, seq, plot } => {
                let draw = {
                    let mut inner = self.inner.borrow_mut();
                    inner.draws += 1;
                    inner.draws
                };
                let plot = Arc::new(plot);
                self.with(block, |b| {
                    b.face = match b.take_flame(&plot, &self.send, cx) {
                        Ok(()) => Face::Plot,
                        Err(e) => Face::Error(e),
                    };
                    let height = plot.height();
                    b.drawn = Some(Drawn {
                        draw,
                        seq,
                        plot,
                        height,
                    });
                });
            }
            CanvasEvent::Again { block, starts } => {
                let draws = self.inner.borrow().draws;
                self.with(block, |b| b.rerun = if starts { draws } else { u64::MAX });
            }
            CanvasEvent::Quiet { block } => {
                self.with(block, |b| b.show(Face::Quiet));
            }
            CanvasEvent::Error { block, message } => {
                self.with(block, |b| {
                    // The lines of a view's script are not in the note.
                    let own = b.view.as_ref().and_then(|_| message.strip_prefix("line "));
                    let text = own.and_then(|m| m.split_once(": ")).map(|(_, m)| m.into());
                    b.show(Face::Error(text.unwrap_or(message)));
                });
            }
            CanvasEvent::Tip { block, spot, text } => {
                self.with(block, |b| {
                    if let Some(h) = b.hover.as_mut().filter(|h| h.spot == Some(spot)) {
                        let text = text.unwrap_or_default();
                        h.tip = text.lines().map(|l| l.to_string().into()).collect();
                    }
                });
            }
        }
    }

    /// The shapes of the script for `ask`, or `None` when no runtime is there.
    pub fn draw(
        &self,
        ask: DrawAsk,
    ) -> Option<impl Future<Output = Option<Drawing>> + Send + use<>> {
        let inner = self.inner.borrow();
        let rt = inner.runtime.as_ref()?;
        Some(rt.script.draw(rt.run, ask))
    }

    pub fn on_laid_out(&self, laid: LaidOut) {
        self.with(laid.block, |b| {
            b.laying = false;
            if laid.key.draw <= b.forgot {
                return;
            }
            if laid.is_waiting() {
                b.missed.retain(|k| k.draw == laid.key.draw);
                if b.missed.len() == MAX_SCENES {
                    b.missed.remove(0);
                }
                b.missed.push(laid.key);
                return;
            }
            let newest = b.drawn.as_ref().is_some_and(|d| d.draw == laid.key.draw);
            match laid.picture {
                Ok(picture) => {
                    b.scenes.retain(|(k, _)| !k.is_same_place(&laid.key));
                    if b.scenes.len() == MAX_SCENES {
                        b.scenes.remove(0);
                    }
                    b.scenes.push((laid.key, picture));
                }
                Err(e) if newest => b.face = Face::Error(e),
                Err(_) => {}
            }
        });
    }

    /// The newest plot of each block, and whether the block is in view.
    #[cfg(test)]
    pub fn plots(&self) -> Vec<(Arc<Plot>, bool)> {
        let inner = self.inner.borrow();
        let plot = |b: &Block| Some((b.drawn.as_ref()?.plot.clone(), b.shown));
        inner.blocks.iter().filter_map(plot).collect()
    }

    /// How many plots came in.
    #[cfg(test)]
    pub fn draws(&self) -> u64 {
        self.inner.borrow().draws
    }

    /// The shapes in the newest picture of each block.
    #[cfg(test)]
    pub fn shape_counts(&self) -> Vec<usize> {
        let inner = self.inner.borrow();
        let last = |b: &Block| Some(b.scenes.last()?.1.scene.shapes.len());
        inner.blocks.iter().filter_map(last).collect()
    }

    /// A block in view has no picture yet, and it can still get one.
    pub fn is_busy(&self) -> bool {
        let inner = self.inner.borrow();
        inner.blocks.iter().any(|b| match &b.face {
            Face::Loading => true,
            Face::Plot => b.shown && b.scenes.is_empty() && b.flame.is_none(),
            Face::Asks | Face::Quiet | Face::Error(_) => false,
        })
    }

    /// The keyboard is in the search of a flamegraph.
    pub fn types(&self, window: &Window, cx: &App) -> bool {
        let inner = self.inner.borrow();
        let mut flames = inner.blocks.iter().filter_map(|b| b.flame.as_ref());
        flames.any(|f| f.read(cx).types(window, cx))
    }

    #[cfg(test)]
    pub fn ids(&self) -> Vec<u64> {
        self.inner.borrow().blocks.iter().map(|b| b.id).collect()
    }

    #[cfg(test)]
    pub fn flames(&self) -> Vec<Entity<FlamePlot>> {
        let inner = self.inner.borrow();
        inner
            .blocks
            .iter()
            .filter_map(|b| b.flame.clone())
            .collect()
    }

    #[cfg(test)]
    pub fn tips(&self) -> Vec<String> {
        let inner = self.inner.borrow();
        let hovers = inner.blocks.iter().filter_map(|b| b.hover.as_ref());
        hovers.flat_map(|h| &h.tip).map(|l| l.to_string()).collect()
    }

    #[cfg(test)]
    pub fn faces(&self) -> Vec<String> {
        let inner = self.inner.borrow();
        let face = |b: &Block| match &b.face {
            Face::Loading => "loading".into(),
            Face::Asks => "asks".into(),
            Face::Quiet => "quiet".into(),
            Face::Error(e) => format!("error: {e}"),
            Face::Plot if b.scenes.is_empty() && b.flame.is_none() => "plot".into(),
            Face::Plot => "drawn".into(),
        };
        inner.blocks.iter().map(face).collect()
    }
}

impl Face {
    /// What a block shows before it runs. One with no text never runs.
    fn first(source: &str) -> Self {
        if source.trim().is_empty() {
            Self::Quiet
        } else {
            Self::Loading
        }
    }
}

impl Block {
    /// Keeps the zoom of a flamegraph that the script draws again.
    fn take_flame(
        &mut self,
        plot: &Arc<Plot>,
        send: &UnboundedSender<CanvasAsk>,
        cx: &mut App,
    ) -> Result<(), String> {
        let old = self.flame.take().filter(|_| plot.flame.is_some());
        self.flame = match old {
            _ if plot.flame.is_none() => None,
            Some(old) => {
                old.update(cx, |f, cx| f.take(plot.clone(), cx))?;
                Some(old)
            }
            None => Some(FlamePlot::new(send.clone(), plot.clone(), cx)?),
        };
        Ok(())
    }

    /// Shows `face` in place of a plot.
    fn show(&mut self, face: Face) {
        self.face = face;
        self.flame = None;
    }

    fn forget(&mut self, draws: u64) {
        self.drawn = None;
        self.flame = None;
        self.scenes.clear();
        self.hover = None;
        self.forgot = draws;
    }
}

impl Inner {
    fn drop_block(&mut self, i: usize) {
        let b = self.blocks.remove(i);
        if let Some(rt) = &self.runtime {
            rt.act(CanvasAct::Stop(b.id));
        }
    }

    /// Notes that this frame draws the block.
    fn see(&mut self, id: u64) {
        let frame = self.frame;
        if let Some(b) = self.blocks.iter_mut().find(|b| b.id == id) {
            b.seen = frame;
            if !std::mem::replace(&mut b.shown, true)
                && let Some(rt) = &self.runtime
            {
                rt.act(CanvasAct::Show(id, true));
            }
        }
    }
}

/// A plot that is laid out, with what a click on it means.
#[derive(Debug, Clone)]
struct Picture {
    scene: Arc<Scene>,
    plot: Arc<Plot>,
    seq: u32,
}

impl Picture {
    fn hit(&self, at: Point<Pixels>, bounds: Bounds<Pixels>, zoom: f32) -> Option<PlotSpot> {
        let p = at - bounds.origin;
        let (mark, row) = self.scene.hit(p.x.as_f32() / zoom, p.y.as_f32() / zoom)?;
        Some(PlotSpot {
            seq: self.seq,
            mark: mark as u32,
            row: row as u32,
        })
    }

    fn clicks(&self, spot: PlotSpot) -> bool {
        self.plot
            .marks
            .get(spot.mark as usize)
            .is_some_and(|m| m.clicks)
    }
}

impl CanvasBlock {
    /// True when the block was dropped to make room.
    pub fn is_gone(&self) -> bool {
        self.all.with(self.id, |_| ()).is_none()
    }

    /// The px it takes, with `cols` chars in a line of an error.
    pub fn height(&self, cols: usize) -> f32 {
        let line = self.all.inner.borrow().line_height;
        let height = self.all.with(self.id, |b| match (&b.face, &b.drawn) {
            (Face::Plot, Some(d)) => d.height,
            (Face::Asks, _) => Approval::text_height(line, Some(&b.source)) + ASK_SPACE,
            (Face::Quiet, _) => ROW_H,
            (Face::Error(e), _) => {
                let (lines, _) = wrap(e, cols, ERROR_LINES);
                (lines.len() as f32 * LINE_H + 2.0 * PAD).max(ERROR_H)
            }
            _ => ERROR_H,
        });
        height.unwrap_or(ERROR_H)
    }

    pub(super) fn element(
        &self,
        frame: gpui_kit::Stateful<gpui_kit::Div>,
        st: &BlockStyle,
        edit: EditSource,
        window: &Window,
        cx: &mut App,
    ) -> AnyElement {
        self.all.inner.borrow_mut().see(self.id);
        let face = self
            .all
            .with(self.id, |b| (b.face.clone(), b.source.clone()));
        let (face, source) = face.unwrap_or((Face::Loading, "".into()));
        match face {
            Face::Plot => {
                let Some(flame) = self.all.with(self.id, |b| b.flame.clone()).flatten() else {
                    return self.plot_el(frame, st, edit);
                };
                let height = self.plot_height(st);
                flame::element(&flame, frame, height, st, edit, window, cx)
            }
            Face::Asks => self.ask_el(frame, &source, st),
            Face::Quiet => frame
                .child(empty_row(st, "This canvas draws nothing"))
                .into_any_element(),
            Face::Loading => boxed(frame, st)
                .items_center()
                .child(LOADING)
                .into_any_element(),
            Face::Error(e) => {
                let (lines, _) = wrap(&e, st.cols(), ERROR_LINES);
                let lines = lines.into_iter().map(|l| {
                    let l = l.to_string();
                    div()
                        .h(px(LINE_H))
                        .line_height(px(LINE_H))
                        .truncate()
                        .child(l)
                });
                boxed(frame, st)
                    .debug_selector(|| "canvas-error".into())
                    .flex_col()
                    .justify_center()
                    .children(lines)
                    .into_any_element()
            }
        }
    }

    /// The source with a button that runs it.
    fn ask_el(
        &self,
        frame: gpui_kit::Stateful<gpui_kit::Div>,
        source: &str,
        st: &BlockStyle,
    ) -> AnyElement {
        let card = Approval::new(source_hash(source));
        let text = escaped(source, true);
        let clicked = card.clone();
        let (all, id) = (self.all.clone(), self.id);
        let p = st.p;
        let run = div()
            .id(("canvas-run", st.id))
            .debug_selector(|| "canvas-run".into())
            .flex_none()
            .px(px(CELL_PAD))
            .border_1()
            .border_color(fill(p.line))
            .text_color(fill(p.text))
            .cursor_pointer()
            .hover(move |d| d.bg(tint(p.text, 0.06)))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                if clicked.settled(cx) {
                    all.ask(CanvasAsk::Allow(id, clicked.key));
                }
                cx.stop_propagation();
            })
            .child("Run");
        let line = p.sizes.ui(18.);
        let mut height = Approval::text_height(line, Some(source));
        if let Some(h) = st.height {
            height = height.min(h - ASK_SPACE);
        }
        // Nobody may run a script that they cannot read.
        if height < Approval::text_height(line, Some("")) {
            return boxed(frame, st)
                .debug_selector(|| "canvas-small".into())
                .items_center()
                .child("Make this card taller or zoom in to read the script before it runs")
                .into_any_element();
        }
        boxed(frame, st)
            .h(px(height + ASK_SPACE))
            .debug_selector(|| "canvas-question".into())
            .flex_col()
            .py(px(PAD))
            .gap(px(PAD))
            .child(card.text(text, p, height))
            .child(
                card.buttons()
                    .flex_none()
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .gap(px(CELL_PAD))
                    .child(run)
                    .child("This script can read and change your notes"),
            )
            .into_any_element()
    }

    /// The newest picture at this size, or an older one until it is ready.
    fn picture(&self, width: f32, height: Option<f32>, look: PlotLook) -> Option<Picture> {
        let mut job = None;
        let picture = self.all.with(self.id, |b| {
            let d = b.drawn.as_ref()?;
            let key = SceneKey {
                draw: d.draw,
                width,
                height,
                look,
            };
            let ready = b.scenes.iter().find(|(k, _)| *k == key);
            if ready.is_none() && !b.laying && !b.missed.contains(&key) {
                b.laying = true;
                job = Some(LayoutJob {
                    block: b.id,
                    seq: d.seq,
                    plot: d.plot.clone(),
                    key: key.clone(),
                });
            }
            let old = || b.scenes.iter().find(|(k, _)| k.is_same_place(&key));
            let (_, picture) = ready.or_else(old).or_else(|| b.scenes.last())?;
            Some(picture.clone())
        });
        if let Some(job) = job {
            self.all.ask(CanvasAsk::Layout(job));
        }
        picture.flatten()
    }

    /// False once it was dropped.
    pub fn is_there(&self) -> bool {
        self.all.with(self.id, |_| ()).is_some()
    }

    /// True while it shows a plot of the run before this one.
    pub fn is_behind(&self, width: f32, look: PlotLook) -> bool {
        let key = SceneKey {
            draw: 0,
            width,
            height: None,
            look,
        };
        let is_behind = self.all.with(self.id, |b| {
            let laid = b.scenes.iter().map(|(k, _)| k);
            let mut keys = laid.chain(&b.missed);
            b.face == Face::Plot && !keys.any(|k| k.draw > b.rerun && k.is_same_place(&key))
        });
        is_behind == Some(true)
    }

    /// Keeps the block running, as one in view does.
    pub fn see(&self) {
        self.all.inner.borrow_mut().see(self.id);
    }

    /// What it shows `width` px wide. The plot comes later when it is not laid out in `look`.
    pub fn paper(&self, width: f32, look: PlotLook) -> Paper {
        let face = self.all.with(self.id, |b| b.face.clone());
        match face {
            Some(Face::Plot) => {
                let picture = self.picture(width, None, look.clone());
                let is_fit = |p: &Picture| {
                    self.all.with(self.id, |b| {
                        let mut scenes = b.scenes.iter();
                        scenes.any(|(k, s)| Arc::ptr_eq(&s.scene, &p.scene) && k.look == look)
                    })
                };
                match picture.filter(|p| is_fit(p) == Some(true)) {
                    Some(picture) => Paper::Plot(picture.scene),
                    None => Paper::Loading,
                }
            }
            Some(Face::Quiet) => Paper::Quiet,
            Some(Face::Asks) => Paper::Asks,
            Some(Face::Error(_)) => Paper::Failed,
            Some(Face::Loading) | None => Paper::Loading,
        }
    }

    fn plot_height(&self, st: &BlockStyle) -> f32 {
        let own = || self.height(st.cols()) * st.zoom;
        st.height.unwrap_or_else(own)
    }

    fn plot_el(
        &self,
        frame: gpui_kit::Stateful<gpui_kit::Div>,
        st: &BlockStyle,
        edit: EditSource,
    ) -> AnyElement {
        let p = st.p;
        let zoom = st.zoom;
        let width = st.width.as_f32() / zoom;
        let picture = self.picture(width, st.height.map(|h| h / zoom), plot_look(p));
        let height = self.plot_height(st);

        let seen: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let find = {
            let (seen, picture) = (seen.clone(), picture.clone());
            move |at: Point<Pixels>| picture.as_ref()?.hit(at, seen.get(), zoom)
        };
        let clicks = {
            let picture = picture.clone();
            move |spot: PlotSpot| picture.as_ref().is_some_and(|d| d.clicks(spot))
        };
        let (find_down, clicks_down) = (find.clone(), clicks.clone());
        let (pressed, moved, left) = (self.clone(), self.clone(), self.clone());
        let painted = self.clone();
        let paint = canvas(
            move |bounds, window, _| {
                seen.set(bounds);
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox: Hitbox, window, cx| {
                let Some(picture) = &picture else {
                    return;
                };
                paint_scene(&picture.scene, bounds.origin, zoom, window, cx);
                let Some(hover) = painted.hover(&find) else {
                    window.set_cursor_style(CursorStyle::Arrow, &hitbox);
                    return;
                };
                let clicks = hover.spot.is_some_and(&clicks);
                let cursor = if clicks {
                    CursorStyle::PointingHand
                } else {
                    CursorStyle::Arrow
                };
                window.set_cursor_style(cursor, &hitbox);
                if bounds.contains(&hover.at) && hover.spot.is_some() {
                    let at = hover.at - bounds.origin;
                    let (x, y) = (at.x.as_f32() / zoom, at.y.as_f32() / zoom);
                    if let Some(form) = picture.scene.form_at(x, y) {
                        window.paint_layer(bounds, |window| {
                            outline(form, bounds.origin, zoom, fill(p.text), window);
                        });
                    }
                    paint_tip(&hover, bounds, window, cx);
                }
            },
        );
        frame
            .debug_selector(|| "canvas-plot".into())
            .h(px(height))
            .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                match find_down(e.position).filter(|s| clicks_down(*s)) {
                    Some(spot) => pressed.all.act(CanvasAct::Click(pressed.id, spot)),
                    None => edit(Press::Source, window, cx),
                }
                cx.stop_propagation();
            })
            .on_mouse_move(move |e: &MouseMoveEvent, window, _| {
                moved.all.with(moved.id, |b| {
                    let at = e.position;
                    match &mut b.hover {
                        Some(h) => h.at = at,
                        None => {
                            b.hover = Some(Hover {
                                at,
                                spot: None,
                                tip: Vec::new(),
                            });
                        }
                    }
                });
                window.refresh();
            })
            .on_hover(move |over, window, _| {
                if !over {
                    left.all.with(left.id, |b| b.hover = None);
                    window.refresh();
                }
            })
            .child(paint.size_full())
            .into_any_element()
    }

    /// The pointer over the block, with the row that `find` gives for it. A new row asks for
    /// its tip.
    fn hover(&self, find: impl FnOnce(Point<Pixels>) -> Option<PlotSpot>) -> Option<Hover> {
        let mut ask = None;
        let hover = self.all.with(self.id, |b| {
            let h = b.hover.as_mut()?;
            let spot = find(h.at);
            if h.spot != spot {
                let row = |s: PlotSpot| (s.mark, s.row);
                // The tip stays while a new draw shows the same row.
                if h.spot.map(row) != spot.map(row) {
                    h.tip.clear();
                }
                h.spot = spot;
                ask = spot;
            }
            Some(h.clone())
        });
        if let Some(spot) = ask {
            self.all.act(CanvasAct::Tip(self.id, spot));
        }
        hover.flatten()
    }
}

fn boxed(
    frame: gpui_kit::Stateful<gpui_kit::Div>,
    st: &BlockStyle,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    frame
        .border_1()
        .border_color(fill(st.p.line))
        .px(px(CELL_PAD))
        .flex()
        .overflow_hidden()
        .font_family(st.ui.clone())
        .text_size(px(st.p.sizes.small()))
        .text_color(fill(st.p.muted))
}

pub(super) fn plot_look(p: Skin) -> PlotLook {
    let c = p.page.0;
    let dark = (c >> 16 & 0xff) + (c >> 8 & 0xff) + (c & 0xff) < 3 * 128;
    let mut look = PlotLook::new(dark, p.page.0, p.text.0, p.muted.0, p.line.0);
    if let Some(colors) = p.plots.colors.all() {
        look.series = colors.iter().map(|color| color.0).collect();
    }
    if let Some(ramp) = p.plots.ramp {
        look.ramp = ramp.map(|color| color.0).into();
    }
    look
}

/// As `plot_look`, with the colors for the boxes of a flamegraph.
pub(super) fn flame_look(p: Skin) -> PlotLook {
    let mut look = plot_look(p);
    if let Some(colors) = p.plots.flames.all() {
        look.series = colors.iter().map(|color| color.0).collect();
    }
    look
}

fn hsla(p: Paint) -> Hsla {
    let mut color: Hsla = rgb(p.rgb).into();
    color.a = p.alpha;
    color
}

/// The order in which one layer paints its forms: boxes, then paths, then texts.
fn rank(form: &Form) -> u8 {
    match form {
        Form::Rect { .. } | Form::Dot { .. } => 0,
        Form::Line { points, .. } if straight(points).is_some() => 0,
        Form::Line { .. } | Form::Area(_) => 1,
        Form::Text { .. } => 2,
    }
}

/// The ends of a line that a thin box can draw.
fn straight(points: &[[f32; 2]]) -> Option<([f32; 2], [f32; 2])> {
    match points {
        [a, b] if a[0] == b[0] || a[1] == b[1] => Some((*a, *b)),
        _ => None,
    }
}

pub(super) fn paint_scene(
    scene: &Scene,
    origin: Point<Pixels>,
    zoom: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let bounds = Bounds::new(
        origin,
        size(px(scene.width * zoom), px(scene.height * zoom)),
    );
    let mut rest = scene.shapes.as_slice();
    while !rest.is_empty() {
        let cut = rest
            .windows(2)
            .position(|w| rank(&w[1].form) < rank(&w[0].form));
        let (layer, after) = rest.split_at(cut.map_or(rest.len(), |i| i + 1));
        window.paint_layer(bounds, |window| {
            for shape in layer {
                paint_shape(shape, origin, zoom, window, cx);
            }
        });
        rest = after;
    }
}

fn paint_shape(shape: &Shape, origin: Point<Pixels>, zoom: f32, window: &mut Window, cx: &mut App) {
    let at = |x: f32, y: f32| origin + point(px(x * zoom), px(y * zoom));
    let color = shape.fill.map_or(transparent_black(), hsla);
    let ground = match shape.fade {
        Some(fade) => {
            let alpha = color.a;
            let end = hsla(Paint {
                rgb: fade.rgb,
                alpha,
            });
            let (from, to) = (linear_color_stop(color, 0.0), linear_color_stop(end, 1.0));
            linear_gradient(fade.angle, from, to)
        }
        None => color.into(),
    };
    let edge = shape.stroke.map(|p| (hsla(p), shape.width * zoom));
    match &shape.form {
        Form::Rect { x, y, w, h } => {
            let bounds = Bounds::new(at(*x, *y), size(px(w * zoom), px(h * zoom)));
            window.paint_quad(boxy(bounds, shape.round * zoom, ground, edge));
            if let Some(rgb) = shape.hatch {
                let lines = pattern_slash(hsla(Paint { rgb, alpha: 1.0 }), HATCH_LINE, HATCH_GAP);
                window.paint_quad(boxy(bounds, 0.0, lines, None));
            }
        }
        Form::Dot { x, y, r } => {
            let bounds = Bounds::new(
                at(x - r, y - r),
                size(px(2.0 * r * zoom), px(2.0 * r * zoom)),
            );
            window.paint_quad(boxy(bounds, r * zoom, ground, edge));
        }
        Form::Line { points, width } => {
            let Some((color, _)) = edge else {
                return;
            };
            if let Some((a, b)) = straight(points) {
                let half = width / 2.0;
                let (left, top) = (a[0].min(b[0]), a[1].min(b[1]));
                let (dx, dy) = ((a[0] - b[0]).abs(), (a[1] - b[1]).abs());
                let (x, w) = if dx > 0.0 {
                    (left, dx)
                } else {
                    (left - half, *width)
                };
                let (y, h) = if dy > 0.0 {
                    (top, dy)
                } else {
                    (top - half, *width)
                };
                let bounds = Bounds::new(at(x, y), size(px(w * zoom), px(h * zoom)));
                window.paint_quad(boxy(bounds, 0.0, color.into(), None));
            } else {
                path(
                    PathBuilder::stroke(px(width * zoom)),
                    points,
                    false,
                    &at,
                    color,
                    window,
                );
            }
        }
        Form::Area(points) => {
            if shape.fill.is_some() {
                path(PathBuilder::fill(), points, true, &at, ground, window);
            }
            if let Some((color, width)) = edge {
                path(
                    PathBuilder::stroke(px(width)),
                    points,
                    true,
                    &at,
                    color,
                    window,
                );
            }
        }
        Form::Text {
            x,
            y,
            text,
            anchor,
            size,
        } => {
            let size = size * zoom;
            if size < MIN_TEXT {
                return;
            }
            let font = font(window_font(cx));
            let line = shape_text(text.clone().into(), font, size, color, window);
            let left = match anchor {
                Anchor::Start => px(0.0),
                Anchor::Middle => line.width / 2.0,
                Anchor::End => line.width,
            };
            let mut from = at(*x, *y);
            from.x -= left;
            from.y -= px(size * TEXT_LEADING / 2.0);
            // A text that fails to paint leaves the rest of the plot in place.
            let _ = line.paint(
                from,
                px(size * TEXT_LEADING),
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

fn boxy(
    bounds: Bounds<Pixels>,
    radius: f32,
    ground: Background,
    edge: Option<(Hsla, f32)>,
) -> gpui_kit::PaintQuad {
    let (color, width) = edge.unwrap_or((transparent_black(), 0.0));
    quad(
        bounds,
        px(radius),
        ground,
        px(width),
        color,
        BorderStyle::Solid,
    )
}

fn path(
    mut b: PathBuilder,
    points: &[[f32; 2]],
    close: bool,
    at: &impl Fn(f32, f32) -> Point<Pixels>,
    color: impl Into<Background>,
    window: &mut Window,
) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    b.move_to(at(first[0], first[1]));
    for q in rest {
        b.line_to(at(q[0], q[1]));
    }
    if close {
        b.close();
    }
    // A path fails only for a form with no size, which has nothing to show.
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

pub(super) fn outline(
    form: &Form,
    origin: Point<Pixels>,
    zoom: f32,
    color: Hsla,
    window: &mut Window,
) {
    let at = |x: f32, y: f32| origin + point(px(x * zoom), px(y * zoom));
    let line = || PathBuilder::stroke(px(OUTLINE));
    match form {
        Form::Rect { x, y, w, h } => {
            let ring = [[*x, *y], [x + w, *y], [x + w, y + h], [*x, y + h]];
            path(line(), &ring, true, &at, color, window);
        }
        Form::Dot { x, y, r } => {
            let r = r * zoom;
            let bounds = Bounds::new(
                at(*x, *y) - point(px(r), px(r)),
                size(px(2.0 * r), px(2.0 * r)),
            );
            let ground = transparent_black().into();
            window.paint_quad(boxy(bounds, r, ground, Some((color, 1.0))));
        }
        Form::Area(points) => path(line(), points, true, &at, color, window),
        Form::Line { points, .. } => path(line(), points, false, &at, color, window),
        Form::Text { .. } => {}
    }
}

fn shape_text(
    text: SharedString,
    font: Font,
    size: f32,
    color: Hsla,
    window: &mut Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, px(size), &[run], None)
}

/// The tip beside the pointer, kept inside the block.
fn paint_tip(hover: &Hover, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    if hover.tip.is_empty() {
        return;
    }
    let dress = Dress::new(SkinPart::Tip, cx);
    let p = dress.inside(false);
    let look = &dress.style().plain;
    let ground = dress.ground().unwrap_or(fill(p.page).into());
    let [top, right, bottom, left] = look.sides.unwrap_or([1.; 4]).map(px);
    let round = look.round.unwrap_or_default().map(px);
    let [top_left, top_right, bottom_right, bottom_left] = round;
    let clear = look.opacity.unwrap_or(1.);
    let own_font = look.font.as_deref().map(crate::theme::family);
    let mut font = font(own_font.unwrap_or_else(|| window_font(cx)));
    if look.bold == Some(true) {
        font.weight = FontWeight::BOLD;
    }
    if look.italic == Some(true) {
        font.style = FontStyle::Italic;
    }
    let words = fill(p.text).opacity(clear);
    let size = look.size.unwrap_or(p.sizes.small());
    let line_h = look.size.map_or(LINE_H, |size| line_of(size).max(LINE_H));
    let lines: Vec<ShapedLine> = hover
        .tip
        .iter()
        .take(TIP_LINES)
        .map(|l| shape_text(l.clone(), font.clone(), size, words, window))
        .collect();
    let widest = lines.iter().fold(px(0.0), |w, l| w.max(l.width));
    let area = gpui_kit::size(
        widest + px(2.0 * TIP_PAD),
        px(lines.len() as f32 * line_h + 2.0 * TIP_PAD),
    );
    let gap = px(TIP_GAP);
    let place = |at: Pixels, len: Pixels, from: Pixels, to: Pixels| {
        let after = at + gap;
        let start = if after + len > to {
            at - gap - len
        } else {
            after
        };
        start.max(from)
    };
    let origin = point(
        place(hover.at.x, area.width, bounds.left(), bounds.right()),
        place(hover.at.y, area.height, bounds.top(), bounds.bottom()),
    );
    let tip = Bounds::new(origin, area);
    window.paint_layer(tip, |window| {
        window.paint_quad(quad(
            tip,
            Corners {
                top_left,
                top_right,
                bottom_right,
                bottom_left,
            },
            ground.opacity(clear),
            Edges {
                top,
                right,
                bottom,
                left,
            },
            fill(p.line).opacity(clear),
            BorderStyle::Solid,
        ));
        for (i, line) in lines.iter().enumerate() {
            let at = origin + point(px(TIP_PAD), px(TIP_PAD + i as f32 * line_h));
            let _ = line.paint(at, px(line_h), TextAlign::Left, None, window, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_gets_the_cells_as_values() {
        let row = QueryRow {
            path: "a \"b\".md".into(),
            cells: ["5", "2026-12-01", "", "true", "x\ny", "nan"]
                .map(String::from)
                .into(),
            file: None,
        };
        let columns = ["n", "day", "none", "done", "__proto__", "word"].map(String::from);
        let script = view_script("charts/radar", &columns, &[row]).unwrap();
        assert!(script.starts_with("import view from \"lib/charts/radar\";\n"));
        let list = r#"[{ ["path"]: "a \"b\".md", ["n"]: 5, ["day"]: new Date("2026-12-01"), "#
            .to_string()
            + r#"["none"]: null, ["done"]: true, ["__proto__"]: "x\ny", ["word"]: "nan" }]"#;
        assert!(script.contains(&list), "{script}");
        for bad in ["../x", "a//b", "x\";y", "/x"] {
            assert!(view_script(bad, &columns, &[]).is_err(), "{bad}");
        }
    }
}
