//! The canvas blocks of one window: which run, what each draws and how it paints. The scripts
//! run in [`CanvasRuntime`], and the workspace answers the [`CanvasAsk`]s.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, CursorStyle, Hitbox, HitboxBehavior, Hsla, MouseButton,
    MouseMoveEvent, PathBuilder, Pixels, Point, ShapedLine, SharedString, TextAlign, TextRun,
    Window, canvas, div, font, point, px, quad, rgb, size, transparent_black,
};
use rnote_core::Hash;
use rnote_core::plot::{Anchor, Form, Paint, Plot, PlotLook, Scene, Shape, layout_plot};
use rnote_ext::{CanvasEvent, CanvasRuntime, PlotSpot};
use tokio::sync::mpsc::UnboundedSender;

use super::custom_blocks::{
    BlockStyle, CELL_PAD, ERROR_H, EditSource, LOADING, ROW_H, empty_row, wrap,
};
use crate::style::SMALL_PX;
use crate::theme::{Palette, fill, tint};

/// The most blocks that stay when none of the rest is in view.
const MAX_BLOCKS: usize = 32;
/// The most sizes of one plot that stay laid out, such as for two panes.
const MAX_SCENES: usize = 4;
/// The lines of the source that a block shows while it waits for the user.
const ASK_LINES: usize = 10;
const ERROR_LINES: usize = 4;
const LINE_H: f32 = 18.0;
const PAD: f32 = 8.0;
const TIP_GAP: f32 = 12.0;
const TIP_PAD: f32 = 6.0;
const TIP_LINES: usize = 12;
const OUTLINE: f32 = 1.5;
const TEXT_LEADING: f32 = 1.3;
/// The chars of an error line, which fit the default column.
const ERROR_COLS: usize = 88;
/// Under this text size a plot on a board shows no text.
const MIN_TEXT: f32 = 4.0;

/// What a canvas block needs from the workspace.
#[derive(Debug)]
pub enum CanvasAsk {
    /// Runs the block if the user allows its source.
    Open(u64),
    /// The user pressed Run.
    Allow(u64),
    Layout(LayoutJob),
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

/// What a scene is made from. `draw` counts the plots of the block.
#[derive(Debug, Clone, PartialEq)]
struct SceneKey {
    draw: u64,
    width: f32,
    height: Option<f32>,
    look: PlotLook,
}

impl SceneKey {
    fn is_same_size(&self, other: &Self) -> bool {
        (self.width, self.height) == (other.width, other.height)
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
    source: Rc<str>,
    face: Face,
    drawn: Option<Drawn>,
    scenes: Vec<(SceneKey, Picture)>,
    /// A layout is on its way.
    laying: bool,
    hover: Option<Hover>,
    /// The last frame that drew the block.
    seen: u64,
    /// What the runtime knows about the view.
    shown: bool,
}

#[derive(Debug, Default)]
struct Inner {
    blocks: Vec<Block>,
    runtime: Option<CanvasRuntime>,
    next: u64,
    frame: u64,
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

/// The name of a source in the list of the code that may run.
pub fn source_hash(source: &str) -> Hash {
    let source = source.trim_end_matches(['\n', '\r']);
    rnote_core::hash(format!("canvas\0{source}").as_bytes())
}

pub fn is_canvas(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("canvas")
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

    fn tell(&self, f: impl FnOnce(&CanvasRuntime)) {
        if let Some(rt) = &self.inner.borrow().runtime {
            f(rt);
        }
    }

    fn with<T>(&self, id: u64, f: impl FnOnce(&mut Block) -> T) -> Option<T> {
        let mut inner = self.inner.borrow_mut();
        inner.blocks.iter_mut().find(|b| b.id == id).map(f)
    }

    pub fn get(&self, note_path: &str, source: &str) -> CanvasBlock {
        let mut inner = self.inner.borrow_mut();
        let found = inner
            .blocks
            .iter()
            .find(|b| *b.source == *source && b.note_path == note_path)
            .map(|b| b.id);
        let id = found.unwrap_or_else(|| {
            inner.next += 1;
            let (id, seen) = (inner.next, inner.frame);
            let empty = source.trim().is_empty();
            inner.blocks.push(Block {
                id,
                note_path: note_path.into(),
                source: source.into(),
                face: if empty { Face::Quiet } else { Face::Loading },
                drawn: None,
                scenes: Vec::new(),
                laying: false,
                hover: None,
                seen,
                shown: true,
            });
            if !empty {
                self.ask(CanvasAsk::Open(id));
            }
            id
        });
        CanvasBlock {
            all: self.clone(),
            id,
        }
    }

    /// Starts a frame of the window. Blocks that the frame before did not draw are out of view.
    pub fn next_frame(&self) {
        let mut inner = self.inner.borrow_mut();
        let inner = &mut *inner;
        let last = inner.frame;
        inner.frame += 1;
        for b in &mut inner.blocks {
            if b.shown && b.seen < last {
                b.shown = false;
                b.hover = None;
                if let Some(rt) = &inner.runtime {
                    rt.show(b.id, false);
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

    /// The note and the source of a block.
    pub fn block(&self, id: u64) -> Option<(String, Rc<str>)> {
        self.with(id, |b| (b.note_path.clone(), b.source.clone()))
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

    /// The hashes of which one must be allowed before `source` runs.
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

    /// Stops all blocks and forgets their pictures.
    pub fn halt(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.runtime = None;
        for b in &mut inner.blocks {
            b.face = Face::Loading;
            b.drawn = None;
            b.scenes.clear();
            b.hover = None;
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
            rt.run(id, b.source.to_string());
            if !b.shown {
                rt.show(id, false);
            }
        }
    }

    pub fn wait_for_user(&self, id: u64) {
        self.with(id, |b| {
            b.face = Face::Asks;
            b.drawn = None;
            b.scenes.clear();
        });
    }

    pub fn fail(&self, id: u64, message: String) {
        self.with(id, |b| b.face = Face::Error(message));
    }

    /// The notes `paths` changed.
    pub fn changed(&self, paths: Vec<String>) {
        self.tell(|rt| rt.changed(paths));
    }

    pub fn on_event(&self, event: CanvasEvent) {
        match event {
            CanvasEvent::Plot { block, seq, plot } => {
                self.with(block, |b| {
                    let draw = b.drawn.as_ref().map_or(1, |d| d.draw + 1);
                    b.drawn = Some(Drawn { draw, seq, plot });
                    b.face = Face::Plot;
                });
            }
            CanvasEvent::Quiet { block } => {
                self.with(block, |b| b.face = Face::Quiet);
            }
            CanvasEvent::Error { block, message } => self.fail(block, message),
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

    pub fn on_laid_out(&self, laid: LaidOut) {
        self.with(laid.block, |b| {
            b.laying = false;
            let newest = b.drawn.as_ref().is_some_and(|d| d.draw == laid.key.draw);
            match laid.picture {
                Ok(picture) => {
                    b.scenes.retain(|(k, _)| !k.is_same_size(&laid.key));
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
            Face::Plot if b.scenes.is_empty() => "plot".into(),
            Face::Plot => "drawn".into(),
        };
        inner.blocks.iter().map(face).collect()
    }
}

impl Inner {
    fn drop_block(&mut self, i: usize) {
        let b = self.blocks.remove(i);
        if let Some(rt) = &self.runtime {
            rt.stop(b.id);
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
                rt.show(id, true);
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
    pub fn height(&self) -> f32 {
        let height = self.all.with(self.id, |b| match (&b.face, &b.drawn) {
            (Face::Plot, Some(d)) => d.plot.height(),
            (Face::Asks, _) => {
                let lines = b.source.trim().lines().count().min(ASK_LINES);
                lines as f32 * LINE_H + ROW_H + 3.0 * PAD
            }
            (Face::Quiet, _) => ROW_H,
            (Face::Error(e), _) => {
                let (lines, _) = wrap(e, ERROR_COLS, ERROR_LINES);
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
    ) -> AnyElement {
        self.all.inner.borrow_mut().see(self.id);
        let face = self
            .all
            .with(self.id, |b| (b.face.clone(), b.source.clone()));
        let (face, source) = face.unwrap_or((Face::Loading, "".into()));
        match face {
            Face::Plot => self.plot_el(frame, st, edit),
            Face::Asks => self.ask_el(frame, &source, st),
            Face::Quiet => frame
                .child(empty_row(st, "This canvas draws nothing"))
                .into_any_element(),
            Face::Loading => boxed(frame, st)
                .items_center()
                .child(LOADING)
                .into_any_element(),
            Face::Error(e) => {
                let (lines, _) = wrap(&e, ERROR_COLS, ERROR_LINES);
                let lines = lines.into_iter().map(|l| {
                    let l = l.to_string();
                    div().h(px(LINE_H)).truncate().child(l)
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
        let lines = source.trim().lines().take(ASK_LINES).map(|l| {
            let l = l.to_string();
            div().h(px(LINE_H)).truncate().child(l)
        });
        let (all, id) = (self.all.clone(), self.id);
        let p = st.p;
        let run = div()
            .id(("canvas-run", st.id))
            .debug_selector(|| "canvas-run".into())
            .flex_none()
            .px(px(CELL_PAD))
            .border_1()
            .border_color(fill(p.hairline))
            .text_color(fill(p.ink))
            .cursor_pointer()
            .hover(move |d| d.bg(tint(p.ink, 0.06)))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                all.ask(CanvasAsk::Allow(id));
                cx.stop_propagation();
            })
            .child("Run");
        boxed(frame, st)
            .flex_col()
            .py(px(PAD))
            .gap(px(PAD))
            .child(
                div()
                    .font_family(st.mono.clone())
                    .overflow_hidden()
                    .children(lines),
            )
            .child(
                div()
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
            if ready.is_none() && !b.laying {
                b.laying = true;
                job = Some(LayoutJob {
                    block: b.id,
                    seq: d.seq,
                    plot: d.plot.clone(),
                    key: key.clone(),
                });
            }
            let old = || b.scenes.iter().find(|(k, _)| k.is_same_size(&key));
            let (_, picture) = ready.or_else(old).or_else(|| b.scenes.last())?;
            Some(picture.clone())
        });
        if let Some(job) = job {
            self.all.ask(CanvasAsk::Layout(job));
        }
        picture.flatten()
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
        let dark = {
            let c = p.paper.0;
            (c >> 16 & 0xff) + (c >> 8 & 0xff) + (c & 0xff) < 3 * 128
        };
        let look = PlotLook::new(dark, p.paper.0, p.ink.0, p.muted.0, p.hairline.0);
        let picture = self.picture(width, st.height.map(|h| h / zoom), look);
        let height = st.height.unwrap_or_else(|| self.height() * zoom);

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
                            outline(form, bounds.origin, zoom, fill(p.ink), window);
                        });
                    }
                    paint_tip(&hover, bounds, p, window, cx);
                }
            },
        );
        frame
            .debug_selector(|| "canvas-plot".into())
            .h(px(height))
            .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                match find_down(e.position).filter(|s| clicks_down(*s)) {
                    Some(spot) => pressed.all.tell(|rt| rt.click(pressed.id, spot)),
                    None => edit(window, cx),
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
            self.all.tell(|rt| rt.tip(self.id, spot));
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
        .border_color(fill(st.p.hairline))
        .px(px(CELL_PAD))
        .flex()
        .overflow_hidden()
        .font_family(st.ui.clone())
        .text_size(px(SMALL_PX))
        .text_color(fill(st.p.muted))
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

fn paint_scene(scene: &Scene, origin: Point<Pixels>, zoom: f32, window: &mut Window, cx: &mut App) {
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
    let ground = shape.fill.map_or(transparent_black(), hsla);
    let edge = shape.stroke.map(hsla);
    match &shape.form {
        Form::Rect { x, y, w, h } => {
            let bounds = Bounds::new(at(*x, *y), size(px(w * zoom), px(h * zoom)));
            window.paint_quad(boxy(bounds, 0.0, ground, edge));
        }
        Form::Dot { x, y, r } => {
            let bounds = Bounds::new(
                at(x - r, y - r),
                size(px(2.0 * r * zoom), px(2.0 * r * zoom)),
            );
            window.paint_quad(boxy(bounds, r * zoom, ground, edge));
        }
        Form::Line { points, width } => {
            let Some(color) = edge else {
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
                window.paint_quad(boxy(bounds, 0.0, color, None));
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
            if let Some(color) = edge {
                path(
                    PathBuilder::stroke(px(zoom)),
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
            let line = shape_text(text.clone().into(), size, ground, window);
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
    ground: Hsla,
    edge: Option<Hsla>,
) -> gpui_kit::PaintQuad {
    quad(
        bounds,
        px(radius),
        ground,
        px(if edge.is_some() { 1.0 } else { 0.0 }),
        edge.unwrap_or_else(transparent_black),
        BorderStyle::Solid,
    )
}

fn path(
    mut b: PathBuilder,
    points: &[[f32; 2]],
    close: bool,
    at: &impl Fn(f32, f32) -> Point<Pixels>,
    color: Hsla,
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

fn outline(form: &Form, origin: Point<Pixels>, zoom: f32, color: Hsla, window: &mut Window) {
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
            window.paint_quad(boxy(bounds, r, transparent_black(), Some(color)));
        }
        Form::Area(points) => path(line(), points, true, &at, color, window),
        Form::Line { points, .. } => path(line(), points, false, &at, color, window),
        Form::Text { .. } => {}
    }
}

fn shape_text(text: SharedString, size: f32, color: Hsla, window: &mut Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font(crate::fonts::UI),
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
fn paint_tip(hover: &Hover, bounds: Bounds<Pixels>, p: Palette, window: &mut Window, cx: &mut App) {
    if hover.tip.is_empty() {
        return;
    }
    let lines: Vec<ShapedLine> = hover
        .tip
        .iter()
        .take(TIP_LINES)
        .map(|l| shape_text(l.clone(), SMALL_PX, fill(p.ink), window))
        .collect();
    let widest = lines.iter().fold(px(0.0), |w, l| w.max(l.width));
    let area = size(
        widest + px(2.0 * TIP_PAD),
        px(lines.len() as f32 * LINE_H + 2.0 * TIP_PAD),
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
        window.paint_quad(boxy(tip, 0.0, fill(p.paper), Some(fill(p.hairline))));
        for (i, line) in lines.iter().enumerate() {
            let at = origin + point(px(TIP_PAD), px(TIP_PAD + i as f32 * LINE_H));
            let _ = line.paint(at, px(LINE_H), TextAlign::Left, None, window, cx);
        }
    });
}
