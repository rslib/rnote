//! What the functions of a skin drew for one window, and how it goes on the screen.
//!
//! A function runs in the script program, so a part that is new or that changed shows what it had
//! until the answer is here.

mod fade;

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, BoxShadow, Context, Corners, DevicePixels, Div, Entity, EntityId,
    EventEmitter, Global, MouseButton, ObjectFit, Pixels, RenderImage, SharedString, Size,
    Stateful, Task, WeakEntity, Window, canvas, div, point, px, size,
};
use rnote_client::safe_fs::read_limited;
use rnote_client::script::skins::MAX_PICTURE_BYTES;
pub use rnote_client::script::theme::DrawnPart as Part;
use rnote_client::script::theme::{
    Fit, NodeStyle, Picture, PictureFile, Place, Press, SkinDraws, SkinNode, SkinNodeKind,
    StyleLook,
};
use rnote_client::script::{ExtError, Script, SkinAsk};
use serde_json::Value;

use crate::actions;
use crate::commands::{self, When};
use crate::dress::wear;
use crate::frame;
use crate::paths::Paths;
use crate::sidebar::recent;
use crate::theme::{self, Color, Skin, tint};
use crate::workspace::layout::PaneId;
use crate::workspace::{NoteCopy, NoteKey, Workspace};

/// The most trees of one part that one question asks for.
const ASK_MOST: usize = 100;
/// The trees that stay, and those that are left after a clean up.
const KEEP: usize = 4096;
const KEEP_LEFT: usize = 2048;
/// The group of a part, whose nodes have a look while the mouse is over all of it.
pub const GROUP: &str = "skin-part";
/// The times that a question which got no answer goes out again, and the wait before the first.
const TRIES: u32 = 2;
const WAIT: Duration = Duration::from_millis(300);
/// The longest side of a picture on the screen and in its file, in px.
const MAX_SIDE: u32 = 4096 - 2 * FRAME;
const PREVIEW_SIDE: u32 = 640;
/// The frame that `framed` puts around a picture.
const FRAME: u32 = 1;
const MAX_FILE_SIDE: u32 = 16_384;
/// The most memory that one picture takes while it loads.
const MAX_LOAD: u64 = 256 * 1024 * 1024;
/// The memory of all pictures. Over the first, those that no window shows go.
const KEEP_PICTURES: usize = 64 * 1024 * 1024;
const MAX_PICTURES: usize = 256 * 1024 * 1024;
const MINUTE_MS: i64 = 60_000;
/// The pause between an edit and the count of its checkboxes.
const COUNT_WAIT: Duration = Duration::from_millis(300);
/// The longest text, in bytes, whose checkboxes are counted at once.
const COUNT_NOW: usize = 64 * 1024;
/// The most times that a picture repeats in one box.
const MAX_TILES: usize = 4096;

struct Entry {
    /// What the tree was drawn from.
    data: Value,
    tree: Option<Rc<SkinNode>>,
    /// The skins that drew it are not the ones of now.
    is_old: bool,
    used: u64,
}

/// A part went wrong. The text says where.
pub struct SkinFailed(pub String);

/// A click on a box of the skin opens this file.
pub struct SkinOpens(pub String);

/// The trees of one window.
#[derive(Default)]
pub struct Drawn {
    /// The vault of the window. Another one can be in front, with skins of its own.
    root: PathBuf,
    script: Option<Script>,
    draws: Arc<SkinDraws>,
    trees: HashMap<(Part, String), Entry>,
    /// What the window still needs, the newest last.
    waiting: Vec<(Part, String, Value)>,
    is_asking: bool,
    /// The window asks the user something, so no skin draws a box that is over it.
    pub has_question: bool,
    /// Goes up with each connection, so an answer for the one before does not count.
    epoch: u64,
    /// How often the question of now got no answer.
    tries: u32,
    /// Goes up with each tree that the window reads.
    clock: u64,
    /// The switches of the skin that somebody pressed.
    toggles: HashMap<String, bool>,
    /// What a command can need that the window has now.
    pub can: Vec<When>,
    /// The files that a click can open.
    pub files: Arc<Paths>,
    checkboxes: HashMap<PaneId, Checkboxes>,
    /// A clock shows, so the window draws again with the next minute.
    is_ticking: bool,
    /// The last problem, which is told once.
    failed: Option<String>,
}

impl EventEmitter<SkinFailed> for Drawn {}
impl EventEmitter<SkinOpens> for Drawn {}

/// The checkboxes of the note in one pane.
#[derive(Default)]
struct Checkboxes {
    path: String,
    /// The editor of the pane, which can have its own unsaved text.
    editor: Option<EntityId>,
    /// The edit that they are of.
    stamp: Option<u64>,
    done: usize,
    total: usize,
    counting: Option<Task<()>>,
}

impl Drawn {
    pub fn new(root: PathBuf) -> Self {
        Drawn {
            root,
            ..Drawn::default()
        }
    }

    /// Takes the connection to the scripts. What an old one drew stays until the new one draws.
    pub fn set_script(&mut self, script: Option<Script>, cx: &mut Context<Self>) {
        self.script = script;
        self.epoch += 1;
        (self.is_asking, self.tries) = (false, 0);
        self.draw_again(cx);
    }

    /// Asks for each tree again when the window next reads it.
    pub fn draw_again(&mut self, cx: &mut Context<Self>) {
        self.trees
            .values_mut()
            .for_each(|entry| entry.is_old = true);
        cx.notify();
    }

    /// Takes the skins of the look in use.
    fn sync(&mut self, cx: &App) {
        let draws = theme::draws_of(&self.root, cx);
        if Arc::ptr_eq(&self.draws, &draws) {
            return;
        }
        if self.draws != draws {
            self.waiting.clear();
            self.toggles.clear();
            self.failed = None;
            self.trees
                .values_mut()
                .for_each(|entry| entry.is_old = true);
            self.trees.retain(|(part, _), _| draws.has(part.name()));
        }
        self.draws = draws;
    }

    /// True while a tree is on its way.
    #[cfg(test)]
    pub fn is_asking(&self) -> bool {
        self.is_asking || !self.waiting.is_empty()
    }

    /// True when a function of the skin draws `part`.
    pub fn draws(&self, part: Part, cx: &App) -> bool {
        theme::draws_of(&self.root, cx).has(part.name())
    }

    /// True when a function of the skin draws something.
    pub fn has_any(&self, cx: &App) -> bool {
        !theme::draws_of(&self.root, cx).sources.is_empty()
    }

    /// The last tree of a part that is once in the window.
    pub fn last(&self, part: Part, cx: &App) -> Option<&SkinNode> {
        let entry = self.trees.get(&(part, String::new()))?;
        entry.tree.as_deref().filter(|_| self.draws(part, cx))
    }

    fn can_press(&self, press: &Press) -> bool {
        match press {
            Press::Command(name) => {
                commands::needs_of(name).is_none_or(|when| self.can.contains(&when))
            }
            Press::Toggle { .. } => true,
            Press::Open(path) => self.files.contains(path),
        }
    }

    fn turn(&mut self, name: String, on: bool, cx: &mut Context<Self>) {
        self.toggles.insert(name, on);
        cx.notify();
    }

    fn open(&mut self, path: String, cx: &mut Context<Self>) {
        cx.emit(SkinOpens(path));
    }

    pub fn has_closed(&self, is_open: impl Fn(PaneId) -> bool) -> bool {
        self.checkboxes.keys().any(|pane| !is_open(*pane))
    }

    /// Drops the numbers of the panes that are closed.
    pub fn forget_closed(&mut self, is_open: impl Fn(PaneId) -> bool) {
        self.checkboxes.retain(|pane, _| is_open(*pane));
    }

    /// The checkboxes in the note `key` of a pane, whose text is `copy`: the done ones and all of
    /// them. A long note and one with a new edit have the old numbers until a count off the main
    /// thread is done. A secret note has none.
    pub fn checkboxes(
        &mut self,
        pane: PaneId,
        key: Option<NoteKey>,
        copy: &dyn Fn(&App) -> Option<NoteCopy>,
        ws: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        let Some((path, editor, stamp)) = key else {
            self.checkboxes.remove(&pane);
            return (0, 0);
        };
        let now = self.checkboxes.entry(pane).or_default();
        let is_new = now.path != path || now.editor != editor;
        if is_new {
            let has_numbers = now.path == path;
            let (done, total) = if has_numbers {
                (now.done, now.total)
            } else {
                (0, 0)
            };
            *now = Checkboxes {
                path: path.clone(),
                editor,
                done,
                total,
                ..Checkboxes::default()
            };
            if let Some(text) = copy(cx).filter(|text| text.len() <= COUNT_NOW) {
                (now.done, now.total) = rnote_core::count_checkboxes(&text.text());
                now.stamp = Some(stamp);
            }
        }
        if now.stamp != Some(stamp) && now.counting.is_none() {
            let wait = if is_new { Duration::ZERO } else { COUNT_WAIT };
            now.counting = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let note = ws.read_with(cx, |w, cx| {
                    let key = w.note_key(pane, &path, cx);
                    key.zip(w.note_copy(pane, &path, cx))
                });
                let found = match note.ok().flatten() {
                    Some((key, text)) => {
                        let count = async move { rnote_core::count_checkboxes(&text.text()) };
                        Some((key, cx.background_spawn(count).await))
                    }
                    None => None,
                };
                this.update(cx, |this, cx| {
                    let Some(now) = this.checkboxes.get_mut(&pane) else {
                        return;
                    };
                    now.counting = None;
                    if let Some(((path, editor, stamp), numbers)) = found
                        && (path == now.path && editor == now.editor)
                    {
                        now.stamp = Some(stamp);
                        (now.done, now.total) = numbers;
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
        (now.done, now.total)
    }

    /// Draws the window again when the minute is over.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_ticking, true) {
            return;
        }
        let left = MINUTE_MS - recent::now_ms().rem_euclid(MINUTE_MS);
        let wait = Duration::from_millis(left as u64);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.is_ticking = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The tree of the thing `id` with this data, or the last one while a new one is on its way.
    pub fn tree(
        &mut self,
        part: Part,
        id: &str,
        mut data: Value,
        cx: &mut Context<Self>,
    ) -> Option<Rc<SkinNode>> {
        self.sync(cx);
        if !self.draws.has(part.name()) {
            return None;
        }
        if part.takes_clicks() && !self.toggles.is_empty() {
            data["toggles"] = serde_json::json!(self.toggles);
        }
        self.clock += 1;
        let key = (part, id.to_string());
        let entry = self.trees.get_mut(&key);
        let tree = entry.as_ref().and_then(|entry| entry.tree.clone());
        if let Some(entry) = entry {
            entry.used = self.clock;
            if !entry.is_old && entry.data == data {
                return tree;
            }
        }
        let (part, id) = key;
        let is_same = |w: &(Part, String, Value)| w.0 == part && w.1 == id;
        if let Some(at) = self.waiting.iter().rposition(is_same) {
            self.waiting.remove(at);
        }
        self.waiting.push((part, id, data));
        self.ask(cx);
        tree
    }

    /// What it has and what it waits for.
    #[cfg(all(test, target_os = "macos"))]
    pub fn state(&self, cx: &App) -> String {
        let window = self.trees.get(&(Part::Window, String::new()));
        let has_tree = window.map(|entry| (entry.tree.is_some(), entry.is_old));
        let is_loading = cx
            .try_global::<Pictures>()
            .is_some_and(Pictures::is_loading);
        let waits: Vec<_> = self.waiting.iter().map(|w| (w.0.name(), &w.1)).collect();
        let draws = theme::draws_of(&self.root, cx).sources.len();
        format!(
            "skins {draws}, window {has_tree:?}, loading {is_loading}, asking {}, waiting {waits:?}, {:?}",
            self.is_asking, self.failed
        )
    }

    /// True when a skin drew the window and nothing waits.
    #[cfg(all(test, target_os = "macos"))]
    pub fn is_settled(&self, cx: &App) -> bool {
        let has_window = self.trees.iter().any(|((part, _), entry)| {
            *part == Part::Window && entry.tree.is_some() && !entry.is_old
        });
        has_window && !self.is_busy(cx)
    }

    /// A part or a picture of a skin is on its way.
    pub fn is_busy(&self, cx: &App) -> bool {
        let pictures = cx.try_global::<Pictures>();
        self.is_asking || !self.waiting.is_empty() || pictures.is_some_and(Pictures::is_loading)
    }

    /// Asks for the parts that wait, once this frame named them all.
    fn ask(&mut self, cx: &mut Context<Self>) {
        if self.is_asking || self.waiting.is_empty() || self.script.is_none() {
            return;
        }
        self.is_asking = true;
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            while let Ok(Some((part, asked, trees))) =
                this.update(cx, |this, _| this.question(epoch))
            {
                let trees = trees.await;
                if matches!(&trees, Err(ExtError::Timeout(_) | ExtError::Host(_)))
                    && let Ok(Some(wait)) =
                        this.update(cx, |this, _| this.put_back(part, &asked, epoch))
                {
                    cx.background_executor().timer(wait).await;
                    continue;
                }
                let trees = trees.map_err(|e| e.to_string());
                let read = cx.background_spawn(async move {
                    trees.map(|trees| {
                        let read = trees.iter().map(|tree| part.read(tree));
                        read.collect::<Vec<_>>()
                    })
                });
                let read = read.await;
                if this
                    .update(cx, |this, cx| this.take(part, asked, read, epoch, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    /// The next question: the newest part that waits, with others of its kind.
    #[allow(clippy::type_complexity)]
    fn question(
        &mut self,
        epoch: u64,
    ) -> Option<(
        Part,
        Asked,
        impl Future<Output = Result<Vec<Value>, ExtError>> + use<>,
    )> {
        if self.epoch != epoch {
            return None;
        }
        let script = self.script.clone();
        let (Some(script), Some((part, ..))) = (script, self.waiting.last()) else {
            self.is_asking = false;
            return None;
        };
        let part = *part;
        let mut items = Vec::new();
        for at in (0..self.waiting.len()).rev() {
            if self.waiting[at].0 == part && items.len() < ASK_MOST {
                let (_, id, data) = self.waiting.remove(at);
                items.push((id, data));
            }
        }
        let ask = SkinAsk {
            sources: self.draws.sources.clone(),
            part: part.name().into(),
            items: items.iter().map(|(_, data)| data.clone()).collect(),
        };
        let asked = Asked {
            items,
            draws: self.draws.clone(),
        };
        Some((part, asked, script.skin(ask)))
    }

    /// Keeps a question that got no answer for later. Gives how long to wait for that.
    fn put_back(&mut self, part: Part, asked: &Asked, epoch: u64) -> Option<Duration> {
        if self.epoch != epoch || asked.draws != self.draws || self.tries == TRIES {
            return None;
        }
        self.tries += 1;
        for (id, data) in &asked.items {
            let is_there = self.waiting.iter().any(|(p, i, _)| *p == part && i == id);
            if !is_there {
                self.waiting.push((part, id.clone(), data.clone()));
            }
        }
        Some(WAIT * self.tries)
    }

    fn take(
        &mut self,
        part: Part,
        asked: Asked,
        trees: Result<Vec<Result<SkinNode, String>>, String>,
        epoch: u64,
        cx: &mut Context<Self>,
    ) {
        if asked.draws != self.draws || self.epoch != epoch {
            return;
        }
        self.tries = 0;
        let count = asked.items.len();
        let mut trees = match trees {
            Ok(trees) => trees,
            Err(why) => vec![Err(why); count],
        };
        trees.resize_with(count, || Err("the skin gave no box".into()));
        let mut failed = None;
        for ((id, data), tree) in asked.items.into_iter().zip(trees) {
            let tree = tree.map_err(|why| failed = Some(why)).ok().map(Rc::new);
            let used = self.clock;
            let entry = self.trees.entry((part, id)).or_insert(Entry {
                data: Value::Null,
                tree: None,
                is_old: false,
                used,
            });
            // The last good tree stays when the function fails.
            entry.tree = tree.or(entry.tree.take());
            (entry.data, entry.is_old) = (data, false);
        }
        if self.trees.len() > KEEP {
            let mut used: Vec<u64> = self.trees.values().map(|entry| entry.used).collect();
            used.sort_unstable();
            let first = used[used.len() - KEEP_LEFT];
            self.trees.retain(|_, entry| entry.used >= first);
        }
        if let Some(why) = failed.filter(|why| self.failed.as_ref() != Some(why)) {
            self.failed = Some(why.clone());
            cx.emit(SkinFailed(format!("The skin did not draw: {why}")));
        }
        cx.notify();
    }
}

/// The paper that a skin puts behind the search or a message.
pub struct Paper {
    tree: Rc<SkinNode>,
    drawn: WeakEntity<Drawn>,
}

impl Paper {
    pub fn new(kind: &str, drawn: &Entity<Drawn>, cx: &mut App) -> Option<Paper> {
        if drawn.read(cx).has_question {
            return None;
        }
        let data = serde_json::json!({ "kind": kind });
        let tree = drawn.update(cx, |d, cx| d.tree(Part::Popup, kind, data, cx))?;
        let drawn = drawn.downgrade();
        Some(Paper { tree, drawn })
    }

    pub fn height_around(&self) -> f32 {
        height_around_body(&self.tree).unwrap_or_default()
    }

    /// `body` on the paper, which draws nothing out of its own box.
    /// `close` runs with a click on the close button that the skin placed.
    pub fn around(
        &self,
        body: Div,
        p: Skin,
        shadow: BoxShadow,
        close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut App,
    ) -> Div {
        let mut body = Some(body.w_full());
        let mut close = Some(close);
        let mut piece = |name: &str, _: &NodeStyle, own: Vec<AnyElement>, _: &mut App| {
            if name != "close" {
                return body.take().map(IntoElement::into_any_element);
            }
            let close = close.take()?;
            let has_own = !own.is_empty();
            let button = div()
                .id("popup-close")
                .debug_selector(|| "popup-close".into())
                // A click counts on the whole box that the skin gave it.
                .flex()
                .flex_grow(1.)
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.opacity(0.7))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| close(window, cx))
                .children(own)
                .when(!has_own, |d| {
                    d.child(gpui_kit::component::Icon::new(
                        gpui_kit::component::IconName::Close,
                    ))
                });
            Some(button.into_any_element())
        };
        let fills = &["body", "before"];
        let mut painter = Painter::new(p, self.drawn.clone(), fills, &mut piece);
        let paper = painter.paint(&self.tree, cx).w_full();
        let style = &self.tree.style;
        let [top_left, top_right, bottom_right, bottom_left] =
            style.look.round.unwrap_or_default().map(px);
        (div().w_full().relative().overflow_hidden())
            .when(has_ground(style), |d| {
                (d.rounded_tl(top_left).rounded_tr(top_right))
                    .rounded_br(bottom_right)
                    .rounded_bl(bottom_left)
                    .shadow(vec![shadow])
            })
            .child(paper)
    }
}

struct Asked {
    items: Vec<(String, Value)>,
    draws: Arc<SkinDraws>,
}

/// The things of a part as rnote draws them, for its own box or for `before()` of a skin.
#[derive(Default)]
pub struct Words(pub Vec<AnyElement>);

impl ParentElement for Words {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.0.extend(elements);
    }
}

impl gpui_kit::prelude::FluentBuilder for Words {}

/// Gives the native part with this name. What the skin puts in it comes with its style.
pub type PieceOf<'a> =
    dyn FnMut(&str, &NodeStyle, Vec<AnyElement>, &mut App) -> Option<AnyElement> + 'a;

/// Puts a tree on the screen. `piece` gives the native parts by name.
pub struct Painter<'a> {
    skin: Skin,
    drawn: WeakEntity<Drawn>,
    /// The native parts that take all the room there is in a direction with no size.
    fills: &'static [&'static str],
    /// The things that it paints now go one below the other.
    in_col: bool,
    /// The box around them moves the window.
    in_mover: bool,
    /// The box whose `hover` they follow.
    group: SharedString,
    /// The commands of the boxes that take clicks, as far as it painted.
    presses: Vec<SharedString>,
    piece: &'a mut PieceOf<'a>,
}

impl<'a> Painter<'a> {
    pub fn new(
        skin: Skin,
        drawn: WeakEntity<Drawn>,
        fills: &'static [&'static str],
        piece: &'a mut PieceOf<'a>,
    ) -> Self {
        Painter {
            skin,
            drawn,
            fills,
            in_col: false,
            in_mover: false,
            group: GROUP.into(),
            presses: Vec::new(),
            piece,
        }
    }

    pub fn paint(&mut self, node: &SkinNode, cx: &mut App) -> Div {
        let in_col = std::mem::replace(&mut self.in_col, matches!(node.kind, SkinNodeKind::Col));
        let in_mover = self.in_mover;
        self.in_mover |= node.style.moves_window;
        let press = node.style.press.as_ref().map(|press| {
            let id = self.press_id(press);
            let own = format!("{}-{}", id.0, id.1).into();
            (press, id, std::mem::replace(&mut self.group, own))
        });
        let el = self.paint_in(node, in_col, cx);
        let el = if node.style.moves_window {
            frame::moves(el)
        } else {
            el
        };
        let el = match press {
            Some((press, id, around)) => {
                // The box of a click has an id, so what is around it gives the place.
                let el = el.flex_1().min_w_0().min_h_0();
                let el = self.clicked(el, press, id, &node.style, cx);
                self.group = around;
                sized(div().flex(), &node.style).child(el)
            }
            None => el,
        };
        (self.in_col, self.in_mover) = (in_col, in_mover);
        place(el, &node.style)
    }

    /// The name of a press and its place among those with the same name.
    fn press_id(&mut self, press: &Press) -> (SharedString, usize) {
        let name = match press {
            Press::Command(name) => format!("press-{name}"),
            Press::Toggle { name, .. } => format!("toggle-{name}"),
            Press::Open(path) => format!("open-{path}"),
        };
        let name = SharedString::from(name);
        let count = self.presses.iter().filter(|other| **other == name).count();
        self.presses.push(name.clone());
        (name, count)
    }

    /// `el` with its click and the looks of its states.
    fn clicked(
        &self,
        el: Div,
        press: &Press,
        id: (SharedString, usize),
        style: &NodeStyle,
        cx: &App,
    ) -> Stateful<Div> {
        let skin = self.skin;
        let can = self.drawn.read_with(cx, |d, _| d.can_press(press));
        let name = id.0.clone();
        let el = el
            .id(id)
            .debug_selector(move || name.to_string())
            // What is under it gets no click, and the note keeps the keyboard.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
        if !can.unwrap_or(false) {
            return match &style.disabled {
                Some(look) => wear(el, look, skin),
                None => el,
            };
        }
        let el = el.group(self.group.clone());
        let el = match style.hover.clone() {
            Some(hover) => el.hover(move |el| wear(el, &hover, skin)),
            None => el,
        };
        let el = match style.pressed.clone() {
            Some(pressed) => el.active(move |el| wear(el, &pressed, skin)),
            None => el,
        };
        let el = el.cursor_pointer();
        match press.clone() {
            Press::Command(name) => el.on_click(move |_, window, cx| {
                window.dispatch_action(actions::named(&name), cx);
            }),
            Press::Toggle { name, on } => {
                let drawn = self.drawn.clone();
                el.on_click(move |_, _, cx| {
                    // The window can be gone.
                    drawn.update(cx, |d, cx| d.turn(name.clone(), on, cx)).ok();
                })
            }
            Press::Open(path) => {
                let drawn = self.drawn.clone();
                el.on_click(move |_, _, cx| {
                    drawn.update(cx, |d, cx| d.open(path.clone(), cx)).ok();
                })
            }
        }
    }

    fn paint_in(&mut self, node: &SkinNode, in_col: bool, cx: &mut App) -> Div {
        let style = &node.style;
        let el = self.boxed(node, cx);
        match &node.kind {
            SkinNodeKind::Row => {
                let el = el.flex().flex_row();
                along(
                    el.when(style.align.is_none(), |el| el.items_center()),
                    style,
                )
                .children(self.children(node, cx))
            }
            SkinNodeKind::Col => {
                along(el.flex().flex_col(), style).children(self.children(node, cx))
            }
            SkinNodeKind::Box => {
                // The first child with no place of its own gives the box its size.
                let first = node
                    .children
                    .iter()
                    .position(|child| child.style.at.is_none());
                let children = node.children.iter().enumerate().map(|(i, child)| {
                    let el = self.paint(child, cx);
                    if child.style.at.is_some() {
                        return el;
                    }
                    let is_free = child.style.width.is_none();
                    let el = el.when(is_free, |el| el.flex_1().min_w_0().min_h_0());
                    match Some(i) == first {
                        true => el,
                        false => div().absolute().inset_0().flex().child(el),
                    }
                });
                let children: Vec<_> = children.collect();
                el.flex().children(children)
            }
            SkinNodeKind::Label(text) => label(el, text, style.spacing),
            SkinNodeKind::Clock => {
                self.drawn.update(cx, |d, cx| d.tick(cx)).ok();
                let now = recent::now_ms();
                let time = recent::clock(now, recent::local_offset(now));
                label(el, &time, style.spacing)
            }
            SkinNodeKind::Piece(name) => {
                let children = self.children(node, cx);
                let fills = self.fills.contains(&name.as_str());
                let along = if in_col { style.height } else { style.width };
                // The room beside the tabs moves the window as the header row of rnote does.
                let el = match name.as_str() {
                    "tabs" => el,
                    _ => frame::takes_press(el),
                };
                el.flex()
                    .when(self.in_mover, |el| el.occlude())
                    .when(fills, |el| el.self_stretch())
                    .when(fills && along.is_none(), |el| {
                        el.flex_1().min_w_0().min_h_0()
                    })
                    .children((self.piece)(name, style, children, cx))
            }
        }
    }

    fn children(&mut self, node: &SkinNode, cx: &mut App) -> Vec<AnyElement> {
        let paint = |child| self.paint(child, cx).into_any_element();
        node.children.iter().map(paint).collect()
    }

    /// The box of a node with its fill and border, and its size when nothing is around it.
    fn boxed(&mut self, node: &SkinNode, cx: &mut App) -> Div {
        let (style, skin) = (&node.style, self.skin);
        let mut el = wear(div().relative(), &style.look, skin);
        if style.look.border.is_some() && style.look.sides.is_none() {
            el = el.border_1();
        }
        if style.has_shadow {
            el = el.shadow(vec![shadow()]);
        }
        if let Some(hover) = style.hover.clone().filter(|_| style.press.is_none()) {
            el = el.group_hover(self.group.clone(), move |el| wear(el, &hover, skin));
        }
        let [top, right, bottom, left] = style.pad;
        el = el.pt(px(top)).pr(px(right)).pb(px(bottom)).pl(px(left));
        if style.press.is_none() {
            el = sized(el, style);
        }
        el = el.children(self.long_fade(style, cx));
        match &style.picture {
            Some(picture) => el.children(self.picture(picture, style, cx)),
            None => el,
        }
    }

    /// The fade that a style alone cannot paint. It goes away under the fill of a state.
    fn long_fade(&self, style: &NodeStyle, cx: &mut App) -> Option<AnyElement> {
        let look = &style.look;
        let fade = look.fade.as_ref().filter(|_| look.has_long_fade())?;
        let has_fill =
            |state: &Option<StyleLook>| state.as_ref().is_some_and(|look| look.fill.is_some());
        let can = |press| self.drawn.read_with(cx, |d, _| d.can_press(press));
        let is_off = (style.press.as_ref()).is_some_and(|press| !can(press).unwrap_or(false));
        if is_off && has_fill(&style.disabled) {
            return None;
        }
        let layer = fade::layer(fade, inner_round(look), self.skin, cx);
        let layer = div().absolute().inset_0().child(layer);
        let group = self.group.clone();
        let layer = match has_fill(&style.hover) && !is_off {
            true => layer.group_hover(group.clone(), |el| el.opacity(0.0)),
            false => layer,
        };
        Some(match has_fill(&style.pressed) && !is_off {
            true => (layer.id("fade").group_active(group, |el| el.opacity(0.0))).into_any_element(),
            false => layer.into_any_element(),
        })
    }

    fn picture(&self, picture: &Picture, style: &NodeStyle, cx: &mut App) -> Option<Div> {
        let image = Pictures::get(picture.of(self.skin.is_dark), &self.drawn, cx)?;
        let fit = object_fit(picture.fit);
        // Only a stretched picture ends where its box ends.
        let round = match picture.fit {
            Fit::Stretch => inner_round(&style.look),
            _ => [0.0; 4],
        };
        let under = div().absolute().inset_0().overflow_hidden();
        Some(under.child(shown(image, fit, round)))
    }
}

/// The corners of what is inside the border.
fn inner_round(look: &StyleLook) -> [f32; 4] {
    let border = match (look.sides, look.border) {
        (Some(sides), _) => sides.into_iter().fold(0.0, f32::max),
        (None, border) => f32::from(u8::from(border.is_some())),
    };
    (look.round.unwrap_or_default()).map(|round| (round - border).max(0.0))
}

/// Under a box that paints nothing itself, a shadow would show.
fn has_ground(style: &NodeStyle) -> bool {
    style.look.fill.is_some() || style.look.fade.is_some() || style.picture.is_some()
}

/// The height that a skin takes around the body of a popup, as far as its sizes tell it.
fn height_around_body(node: &SkinNode) -> Option<f32> {
    if matches!(&node.kind, SkinNodeKind::Piece(name) if name == "body" || name == "before") {
        return Some(node.style.pad[0] + node.style.pad[2]);
    }
    let (at, inside) = (node.children.iter().enumerate())
        .find_map(|(i, child)| Some((i, height_around_body(child)?)))?;
    let mut height = inside + node.style.pad[0] + node.style.pad[2];
    if node.kind == SkinNodeKind::Col {
        let in_flow = |child: &&SkinNode| child.style.at.is_none();
        let others = node.children.iter().enumerate().filter(|(i, _)| *i != at);
        height += others
            .map(|(_, child)| child)
            .filter(in_flow)
            .map(|child| child.style.height.unwrap_or_default() + node.style.gap)
            .sum::<f32>();
    }
    Some(height)
}

/// `image` with sides up to `most`. A clear pixel does not change the color of the others.
fn smaller(mut image: image::RgbaImage, most: u32) -> image::RgbaImage {
    let part = |c: u8, of: u8| ((u32::from(c) * u32::from(of) + 127) / 255) as u8;
    for px in image.pixels_mut() {
        let [r, g, b, a] = px.0;
        px.0 = [part(r, a), part(g, a), part(b, a), a];
    }
    let mut image = image::DynamicImage::from(image)
        .thumbnail(most, most)
        .into_rgba8();
    let whole = |c: u8, of: u8| (u32::from(c) * 255 / u32::from(of).max(1)).min(255) as u8;
    for px in image.pixels_mut() {
        let [r, g, b, a] = px.0;
        px.0 = [whole(r, a), whole(g, a), whole(b, a), a];
    }
    image
}

/// Puts the pixels at the edge around `image` once more. All pictures share one texture, so a
/// scaled one would mix with its neighbor there.
fn framed(image: &image::RgbaImage) -> image::RgbaImage {
    let (width, height) = image.dimensions();
    let inside = |at: u32, side: u32| at.saturating_sub(FRAME).min(side - 1);
    image::RgbaImage::from_fn(width + 2 * FRAME, height + 2 * FRAME, |x, y| {
        *image.get_pixel(inside(x, width), inside(y, height))
    })
}

/// Gives each clear pixel at an edge the color beside it, because a scaled picture mixes the two.
fn bleed(image: &mut image::RgbaImage) {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let bytes: &mut [u8] = image;
    for y in 0..height {
        let rows = y.saturating_sub(1)..(y + 2).min(height);
        for x in 0..width {
            let at = (y * width + x) * 4;
            if bytes[at + 3] != 0 {
                continue;
            }
            let (mut sum, mut count) = ([0u32; 3], 0);
            for row in rows.clone() {
                let from = (row * width + x.saturating_sub(1)) * 4;
                let to = (row * width + (x + 2).min(width)) * 4;
                let (pixels, _) = bytes[from..to].as_chunks::<4>();
                for px in pixels.iter().filter(|px| px[3] != 0) {
                    sum.iter_mut()
                        .zip(px)
                        .for_each(|(s, c)| *s += u32::from(*c));
                    count += 1;
                }
            }
            if count > 0 {
                (0..3).for_each(|i| bytes[at + i] = (sum[i] / count) as u8);
            }
        }
    }
}

pub fn shadow() -> BoxShadow {
    BoxShadow {
        color: tint(Color(0x000000), 0.32),
        offset: point(px(0.0), px(3.0)),
        blur_radius: px(12.0),
        spread_radius: px(0.0),
        inset: false,
    }
}

fn sized(mut el: Div, style: &NodeStyle) -> Div {
    if let Some(width) = style.width {
        el = el.w(px(width)).flex_none();
    }
    if let Some(height) = style.height {
        el = el.h(px(height)).flex_none();
    }
    el
}

fn along(el: Div, style: &NodeStyle) -> Div {
    let el = el.gap(px(style.gap));
    let el = match style.align {
        Some(Place::Start) => el.items_start(),
        Some(Place::Center) => el.items_center(),
        Some(Place::End) => el.items_end(),
        Some(Place::Stretch) => el.items_stretch(),
        Some(Place::Between) | None => el,
    };
    match style.spread {
        Some(Place::Start) => el.justify_start(),
        Some(Place::Center) => el.justify_center(),
        Some(Place::End) => el.justify_end(),
        Some(Place::Between) => el.justify_between(),
        Some(Place::Stretch) | None => el,
    }
}

/// Where a node goes in the box around it.
fn place(el: Div, style: &NodeStyle) -> Div {
    let mut el = if style.grow {
        el.flex_1().min_w_0().min_h_0()
    } else {
        el
    };
    let Some([top, right, bottom, left]) = style.at else {
        return el;
    };
    el = el.absolute();
    if let Some(top) = top {
        el = el.top(px(top));
    }
    if let Some(right) = right {
        el = el.right(px(right));
    }
    if let Some(bottom) = bottom {
        el = el.bottom(px(bottom));
    }
    if let Some(left) = left {
        el = el.left(px(left));
    }
    el
}

fn label(el: Div, text: &str, spacing: f32) -> Div {
    if spacing > 0.0 {
        // The text system has no room between letters, so each letter is a box.
        let letters = text.chars().map(|c| SharedString::from(c.to_string()));
        let line = h_flex().flex_none().gap(px(spacing));
        return el.child(line.children(letters.map(|c| match c.as_ref() {
            " " => div().w(px(2.0 * spacing)).into_any_element(),
            _ => c.into_any_element(),
        })));
    }
    el.min_w_0()
        .child(div().truncate().child(SharedString::from(text.to_string())))
}

/// `None` for a picture that repeats at its own size.
pub(crate) fn object_fit(fit: Fit) -> Option<ObjectFit> {
    match fit {
        Fit::Cover => Some(ObjectFit::Cover),
        Fit::Contain => Some(ObjectFit::Contain),
        Fit::Stretch => Some(ObjectFit::Fill),
        Fit::Tile => None,
    }
}

/// The picture of `file` to paint in a note, once it is loaded.
pub(crate) fn picture_of(file: &PictureFile, cx: &mut App) -> Option<Arc<RenderImage>> {
    Pictures::get(file, &WeakEntity::new_invalid(), cx)
}

/// `image` in the box, over and over at its own size when it has no `fit`.
fn shown(image: Arc<RenderImage>, fit: Option<ObjectFit>, round: [f32; 4]) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        paint_picture(&image, bounds, fit, round, window);
    };
    canvas(|_, _, _| {}, paint).size_full()
}

pub(crate) fn paint_picture(
    image: &Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    fit: Option<ObjectFit>,
    round: [f32; 4],
    window: &mut Window,
) {
    let own = own_size(image);
    let (w, h) = (own.width.0 as f32, own.height.0 as f32);
    let mut show = |at: Bounds<Pixels>, round: [f32; 4]| {
        let (x, y) = (at.size.width / w, at.size.height / h);
        let framed = Bounds::new(at.origin - point(x, y), at.size + size(x * 2.0, y * 2.0));
        let [top_left, top_right, bottom_right, bottom_left] = round.map(px);
        let round = Corners {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        };
        // A picture that the GPU refuses leaves a gap.
        let _ = window.paint_image(at, framed, round, image.clone(), 0, false);
    };
    if let Some(fit) = fit {
        return show(fit.get_bounds(bounds, own), round);
    }
    let columns = (bounds.size.width.as_f32() / w).ceil() as usize;
    let rows = (bounds.size.height.as_f32() / h).ceil() as usize;
    for at in 0..(columns * rows).min(MAX_TILES) {
        let (x, y) = ((at % columns) as f32 * w, (at / columns) as f32 * h);
        let origin = bounds.origin + point(px(x), px(y));
        show(Bounds::new(origin, size(px(w), px(h))), [0.0; 4]);
    }
}

/// The size of a picture with no frame around it.
fn own_size(image: &RenderImage) -> Size<DevicePixels> {
    let edge = DevicePixels(2 * FRAME as i32);
    image.size(0).map(|side| side - edge)
}

/// The pictures of the skins, for all windows.
#[derive(Default)]
struct Pictures {
    /// By the file, then by its stamp.
    all: HashMap<PathBuf, HashMap<String, Loaded>>,
    /// Goes up with each picture that a window reads.
    clock: u64,
}

#[derive(Default)]
struct Loaded {
    /// `None` while it loads and when it is no picture.
    image: Option<Arc<RenderImage>>,
    is_done: bool,
    used: u64,
}

impl Global for Pictures {}

fn weight(image: &RenderImage) -> usize {
    let size = image.size(0);
    size.width.0 as usize * size.height.0 as usize * 4
}

impl Pictures {
    fn is_loading(&self) -> bool {
        self.all
            .values()
            .flat_map(HashMap::values)
            .any(|one| !one.is_done)
    }

    fn weight(&self) -> usize {
        let all = self.all.values().flat_map(HashMap::values);
        all.filter_map(|one| one.image.as_deref()).map(weight).sum()
    }

    /// The picture, or an older one of the same file while it loads.
    fn get(
        picture: &PictureFile,
        drawn: &WeakEntity<Drawn>,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let pictures = cx.default_global::<Pictures>();
        pictures.clock += 1;
        let clock = pictures.clock;
        let stamps = pictures.all.entry(picture.path.clone()).or_default();
        let mut is_new = false;
        let entry = stamps.entry(picture.stamp.clone()).or_insert_with(|| {
            is_new = true;
            Loaded::default()
        });
        entry.used = clock;
        let image = entry.image.clone().or_else(|| {
            let old = stamps.values().filter(|one| one.image.is_some());
            old.max_by_key(|one| one.used)?.image.clone()
        });
        if is_new {
            let (picture, drawn) = (picture.clone(), drawn.clone());
            cx.spawn(async move |cx| {
                let path = picture.path.clone();
                let image = cx.background_spawn(async move { read(&path) }).await;
                let shown = cx.update(|cx| Self::put(&picture, image, &drawn, cx));
                // Each window reads what it shows before the others go.
                cx.background_executor().timer(Duration::from_secs(1)).await;
                cx.update(|cx| Self::sweep(shown, cx));
            })
            .detach();
        }
        image
    }

    /// Keeps what `picture` loaded as. Gives the clock from before the windows draw it.
    fn put(
        picture: &PictureFile,
        image: Result<Arc<RenderImage>, String>,
        drawn: &WeakEntity<Drawn>,
        cx: &mut App,
    ) -> u64 {
        let pictures = cx.default_global::<Pictures>();
        let all = pictures.weight();
        let image = image.and_then(|image| match all + weight(&image) > MAX_PICTURES {
            true => Err("The pictures of the skin need too much memory".to_string()),
            false => Ok(image),
        });
        let stamps = pictures.all.get_mut(&picture.path);
        if let Some(entry) = stamps.and_then(|stamps| stamps.get_mut(&picture.stamp)) {
            (entry.image, entry.is_done) = (image.as_ref().ok().cloned(), true);
        }
        let clock = pictures.clock;
        let told = drawn.update(cx, |_, cx| {
            if let Err(why) = image {
                cx.emit(SkinFailed(why));
            }
            cx.notify();
        });
        // The window can be gone.
        told.ok();
        cx.refresh_windows();
        clock
    }

    /// Drops what no window read since `shown`: the older ones of a file, and all of them when
    /// there are too many.
    fn sweep(shown: u64, cx: &mut App) {
        let pictures = cx.default_global::<Pictures>();
        let is_full = pictures.weight() > KEEP_PICTURES;
        let mut old = Vec::new();
        pictures.all.retain(|_, stamps| {
            let newest = stamps.values().map(|one| one.used).max();
            stamps.retain(|_, one| {
                let is_older = Some(one.used) != newest;
                let stays = one.used > shown || !one.is_done || !(is_full || is_older);
                if !stays {
                    old.extend(one.image.take());
                }
                stays
            });
            !stamps.is_empty()
        });
        for image in old {
            cx.drop_image(image, None);
        }
    }
}

/// The picture of a file in a size for a small preview.
pub(crate) fn preview(path: &std::path::Path) -> Result<Arc<RenderImage>, String> {
    load(path, PREVIEW_SIDE)
}

/// `image` over all of a box, with round corners.
pub(crate) fn cover(image: Arc<RenderImage>, round: f32) -> impl IntoElement {
    shown(image, Some(ObjectFit::Cover), [round; 4])
}

fn read(path: &std::path::Path) -> Result<Arc<RenderImage>, String> {
    load(path, MAX_SIDE)
}

/// The picture with sides up to `most`.
fn load(path: &std::path::Path, most: u32) -> Result<Arc<RenderImage>, String> {
    // One at a time, because a big one takes up to `MAX_LOAD`.
    static LOADS: Mutex<()> = Mutex::new(());
    let _one = LOADS.lock().unwrap_or_else(|e| e.into_inner());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let wrong = |e: String| format!("The skin cannot show {name}: {e}");
    let bytes = match rnote_client::script::skins::picture(path) {
        Some(bytes) => Cow::Borrowed(bytes),
        None => {
            let read = std::fs::File::open(path);
            let read = read.and_then(|file| read_limited(&file, MAX_PICTURE_BYTES));
            let bytes = read.map_err(|e| wrong(e.to_string()))?;
            Cow::Owned(bytes.ok_or_else(|| wrong("it is too big".into()))?)
        }
    };
    let reader = image::ImageReader::new(Cursor::new(bytes));
    let mut reader = reader
        .with_guessed_format()
        .map_err(|e| wrong(e.to_string()))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_FILE_SIDE);
    limits.max_image_height = Some(MAX_FILE_SIDE);
    limits.max_alloc = Some(MAX_LOAD);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| wrong(e.to_string()))?;
    let has_alpha = image.color().has_alpha();
    let is_big = image.width().max(image.height()) > most;
    let mut bytes = match (is_big, has_alpha) {
        // A picture in gray is four times as big in colors, so it gets smaller first.
        (true, false) => framed(&image.thumbnail(most, most).into_rgba8()),
        (true, true) => framed(&smaller(image.into_rgba8(), most)),
        (false, _) => framed(&image.into_rgba8()),
    };
    if has_alpha {
        bleed(&mut bytes);
    }
    // The GPU takes blue first.
    bytes.pixels_mut().for_each(|px| px.0.swap(0, 2));
    let frame = image::Frame::new(bytes);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}

#[cfg(test)]
mod tests {
    use rnote_client::script::theme::Ink;

    use super::*;

    fn boxed(kind: SkinNodeKind, style: NodeStyle, children: Vec<SkinNode>) -> SkinNode {
        SkinNode {
            kind,
            style: Box::new(style),
            children,
        }
    }

    #[test]
    fn a_popup_with_no_ground_has_no_shadow() {
        let mut style = NodeStyle::default();
        assert!(!has_ground(&style));
        style.has_shadow = true;
        assert!(!has_ground(&style));
        style.look.fill = Some(Ink::Own(Color(0xffffff)));
        assert!(has_ground(&style));
    }

    #[test]
    fn a_stretched_picture_ends_inside_the_border() {
        let mut look = StyleLook {
            round: Some([20.0, 20.0, 0.0, 4.0]),
            ..Default::default()
        };
        assert_eq!(inner_round(&look), [20.0, 20.0, 0.0, 4.0]);
        look.sides = Some([8.0, 0.0, 0.0, 0.0]);
        assert_eq!(inner_round(&look), [12.0, 12.0, 0.0, 0.0]);
    }

    #[test]
    fn the_height_around_the_body_counts_pads_and_what_is_above() {
        let style = |height, pad| NodeStyle {
            height,
            pad,
            ..Default::default()
        };
        let piece = |name: &str| SkinNodeKind::Piece(name.into());
        let body = boxed(piece("body"), style(None, [2.0; 4]), Vec::new());
        let title = boxed(SkinNodeKind::Row, style(Some(30.0), [0.0; 4]), Vec::new());
        let mut pig = title.clone();
        pig.style.at = Some([Some(0.0); 4]);
        let inside = style(None, [82.0, 9.0, 20.0, 9.0]);
        let tree = boxed(SkinNodeKind::Col, inside, vec![title.clone(), body, pig]);
        assert_eq!(height_around_body(&tree), Some(136.0));
        assert_eq!(height_around_body(&title), None);
    }

    #[test]
    fn a_picture_has_its_edge_twice() {
        let image = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba([x as u8 + 1; 4]));
        let framed = framed(&image);
        assert_eq!(framed.dimensions(), (4, 3));
        let row: Vec<u8> = (0..4).map(|x| framed.get_pixel(x, 2).0[0]).collect();
        assert_eq!(row, [1, 1, 2, 2]);
    }

    #[test]
    fn a_big_picture_gets_smaller_with_no_dark_edge() {
        let image = image::RgbaImage::from_fn(MAX_SIDE * 2, 2, |x, _| {
            image::Rgba(if x % 2 == 0 {
                [200, 100, 50, 255]
            } else {
                [0; 4]
            })
        });
        let small = smaller(image, MAX_SIDE);
        assert_eq!(small.width(), MAX_SIDE);
        let [r, g, b, a] = small.get_pixel(9, 0).0;
        assert!(r.abs_diff(200) < 3 && g.abs_diff(100) < 3 && b.abs_diff(50) < 3 && a > 100);
    }

    #[test]
    fn a_clear_pixel_beside_a_color_takes_it_and_stays_clear() {
        let mut image = image::RgbaImage::new(4, 2);
        image.put_pixel(0, 0, image::Rgba([200, 100, 50, 255]));
        image.put_pixel(0, 1, image::Rgba([100, 0, 50, 9]));
        bleed(&mut image);
        assert_eq!(image.get_pixel(0, 0).0, [200, 100, 50, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [150, 50, 50, 0]);
        assert_eq!(image.get_pixel(1, 1).0, [150, 50, 50, 0]);
        assert_eq!(image.get_pixel(2, 0).0, [0; 4]);
    }
}
