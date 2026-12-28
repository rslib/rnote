//! What the functions of a skin drew for one window, and how it goes on the screen.
//!
//! A function runs in the script program, so a part that is new or that changed shows what it had
//! until the answer is here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, EventEmitter, Global, ObjectFit, RenderImage,
    SharedString, WeakEntity, canvas, div, img, point, px, size,
};
use rnote_client::script::theme::{
    Fit, NodeStyle, Picture, Place, SkinDraws, SkinNode, SkinNodeKind,
};
use rnote_client::script::{ExtError, Script, SkinAsk};
use serde_json::Value;

use crate::dress::wear;
use crate::theme::{self, Skin};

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
const MAX_SIDE: u32 = 4096;
const MAX_FILE_SIDE: u32 = 16_384;
/// The most memory that one picture takes while it loads.
const MAX_LOAD: u64 = 256 * 1024 * 1024;
/// The memory of all pictures. Over the first, those that no window shows go.
const KEEP_PICTURES: usize = 64 * 1024 * 1024;
const MAX_PICTURES: usize = 256 * 1024 * 1024;
/// The most times that a picture repeats in one box.
const MAX_TILES: usize = 4096;

/// A part that a function draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Window,
    Note,
    File,
    Tab,
    Settings,
    SettingsPage,
    Popup,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Part::Window => "window",
            Part::Note => "note",
            Part::File => "file",
            Part::Tab => "tab",
            Part::Settings => "settings",
            Part::SettingsPage => "settingsPage",
            Part::Popup => "popup",
        }
    }

    /// The native parts that its tree can hold.
    fn pieces(self) -> &'static [&'static str] {
        match self {
            Part::Window => &[
                "search",
                "lists",
                "files",
                "newNote",
                "openSettings",
                "tabs",
                "note",
            ],
            Part::Note => &["body", "scroll"],
            Part::File | Part::SettingsPage => &[],
            Part::Settings => &["pages", "page", "search", "scopes", "back"],
            Part::Popup => &["body"],
            Part::Tab => &["close"],
        }
    }

    /// The native part that its tree must hold, and how a skin writes it.
    fn must_hold(self) -> Option<(&'static str, &'static str)> {
        match self {
            Part::Window => Some(("note", "w.note")),
            Part::Note => Some(("body", "note.body")),
            Part::Settings => Some(("page", "settings.page")),
            Part::Popup => Some(("body", "popup.body")),
            Part::File | Part::Tab | Part::SettingsPage => None,
        }
    }
}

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
    /// The last problem, which is told once.
    failed: Option<String>,
}

impl EventEmitter<SkinFailed> for Drawn {}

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
            self.failed = None;
            self.trees
                .values_mut()
                .for_each(|entry| entry.is_old = true);
            self.trees.retain(|(part, _), _| draws.has(part.name()));
        }
        self.draws = draws;
    }

    /// True when a function of the skin draws `part`.
    pub fn draws(&self, part: Part, cx: &App) -> bool {
        theme::draws_of(&self.root, cx).has(part.name())
    }

    /// The tree of the thing `id` with this data, or the last one while a new one is on its way.
    pub fn tree(
        &mut self,
        part: Part,
        id: &str,
        data: Value,
        cx: &mut Context<Self>,
    ) -> Option<Rc<SkinNode>> {
        self.sync(cx);
        if !self.draws.has(part.name()) {
            return None;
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

    /// True when a skin drew the window and nothing waits.
    #[cfg(all(test, target_os = "macos"))]
    pub fn is_settled(&self, cx: &App) -> bool {
        let has_window = self.trees.iter().any(|((part, _), entry)| {
            *part == Part::Window && entry.tree.is_some() && !entry.is_old
        });
        let pictures = cx.try_global::<Pictures>();
        let is_loaded = pictures.is_none_or(|all| !all.is_loading());
        has_window && is_loaded && !self.is_asking && self.waiting.is_empty()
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
                        let pieces = part.pieces();
                        let read = trees.iter().map(|tree| SkinNode::read(tree, pieces));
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
            let lost = |tree: &SkinNode| part.must_hold().filter(|(name, _)| !holds(tree, name));
            let tree = match tree {
                Ok(tree) => match lost(&tree) {
                    Some((_, said)) => {
                        failed = Some(format!("ui.{} must hold {said}", part.name()));
                        None
                    }
                    None => Some(Rc::new(tree)),
                },
                Err(why) => {
                    failed = Some(why);
                    None
                }
            };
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

/// True when the tree holds the part `name`, or all that rnote draws.
fn holds(tree: &SkinNode, name: &str) -> bool {
    tree.has_piece(name) || tree.has_piece("before")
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

    /// `body` on the paper, which draws nothing out of its own box.
    pub fn around(&self, body: Div, p: Skin, cx: &mut App) -> Div {
        let mut body = Some(body.w_full());
        let mut painter = Painter {
            skin: p,
            drawn: self.drawn.clone(),
            fills: &["body", "before"],
            in_col: false,
            piece: &mut |_, _, _, _| body.take().map(IntoElement::into_any_element),
        };
        let paper = painter.paint(&self.tree, cx).w_full();
        div().w_full().relative().overflow_hidden().child(paper)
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
    pub skin: Skin,
    pub drawn: WeakEntity<Drawn>,
    /// The native parts that take all the room there is in a direction with no size.
    pub fills: &'static [&'static str],
    /// The things that it paints now go one below the other.
    pub in_col: bool,
    pub piece: &'a mut PieceOf<'a>,
}

impl Painter<'_> {
    pub fn paint(&mut self, node: &SkinNode, cx: &mut App) -> Div {
        let in_col = std::mem::replace(&mut self.in_col, matches!(node.kind, SkinNodeKind::Col));
        let el = self.paint_in(node, in_col, cx);
        self.in_col = in_col;
        el
    }

    fn paint_in(&mut self, node: &SkinNode, in_col: bool, cx: &mut App) -> Div {
        let style = &node.style;
        let el = self.boxed(node, cx);
        let el = match &node.kind {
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
            SkinNodeKind::Piece(name) => {
                let children = self.children(node, cx);
                let fills = self.fills.contains(&name.as_str());
                let along = if in_col { style.height } else { style.width };
                el.flex()
                    .when(fills, |el| el.self_stretch())
                    .when(fills && along.is_none(), |el| {
                        el.flex_1().min_w_0().min_h_0()
                    })
                    .children((self.piece)(name, style, children, cx))
            }
        };
        place(el, style)
    }

    fn children(&mut self, node: &SkinNode, cx: &mut App) -> Vec<AnyElement> {
        let paint = |child| self.paint(child, cx).into_any_element();
        node.children.iter().map(paint).collect()
    }

    /// The box of a node with its fill, border and size.
    fn boxed(&mut self, node: &SkinNode, cx: &mut App) -> Div {
        let (style, skin) = (&node.style, self.skin);
        let mut el = wear(div().relative(), &style.look, skin);
        if style.look.border.is_some() && style.look.sides.is_none() {
            el = el.border_1();
        }
        if let Some(hover) = style.hover.clone() {
            el = el.group_hover(GROUP, move |el| wear(el, &hover, skin));
        }
        let [top, right, bottom, left] = style.pad;
        el = el.pt(px(top)).pr(px(right)).pb(px(bottom)).pl(px(left));
        if let Some(width) = style.width {
            el = el.w(px(width)).flex_none();
        }
        if let Some(height) = style.height {
            el = el.h(px(height)).flex_none();
        }
        match &style.picture {
            Some(picture) => el.children(self.picture(picture, cx)),
            None => el,
        }
    }

    fn picture(&self, picture: &Picture, cx: &mut App) -> Option<Div> {
        let image = Pictures::get(picture, &self.drawn, cx)?;
        let under = div().absolute().inset_0().overflow_hidden();
        let fit = match picture.fit {
            Fit::Cover => ObjectFit::Cover,
            Fit::Contain => ObjectFit::Contain,
            Fit::Stretch => ObjectFit::Fill,
            Fit::Tile => return Some(under.child(tiles(image))),
        };
        Some(under.child(img(image).size_full().object_fit(fit)))
    }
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

fn tiles(image: Arc<RenderImage>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let own = image.size(0);
            let (w, h) = (own.width.0 as f32, own.height.0 as f32);
            let columns = (bounds.size.width.as_f32() / w).ceil() as usize;
            let rows = (bounds.size.height.as_f32() / h).ceil() as usize;
            for at in 0..(columns * rows).min(MAX_TILES) {
                let (x, y) = ((at % columns) as f32 * w, (at / columns) as f32 * h);
                let origin = bounds.origin + point(px(x), px(y));
                let tile = gpui_kit::Bounds::new(origin, size(px(w), px(h)));
                // A tile that the GPU refuses leaves a gap.
                let _ = window.paint_image(tile, tile, Default::default(), image.clone(), 0, false);
            }
        },
    )
    .size_full()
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
    #[cfg(all(test, target_os = "macos"))]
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
    fn get(picture: &Picture, drawn: &WeakEntity<Drawn>, cx: &mut App) -> Option<Arc<RenderImage>> {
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
        picture: &Picture,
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

fn read(path: &std::path::Path) -> Result<Arc<RenderImage>, String> {
    // One at a time, because a big one takes up to `MAX_LOAD`.
    static LOADS: Mutex<()> = Mutex::new(());
    let _one = LOADS.lock().unwrap_or_else(|e| e.into_inner());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let wrong = |e: String| format!("The skin cannot show {name}: {e}");
    let reader = image::ImageReader::open(path).map_err(|e| wrong(e.to_string()))?;
    let mut reader = reader
        .with_guessed_format()
        .map_err(|e| wrong(e.to_string()))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_FILE_SIDE);
    limits.max_image_height = Some(MAX_FILE_SIDE);
    limits.max_alloc = Some(MAX_LOAD);
    reader.limits(limits);
    let mut image = reader.decode().map_err(|e| wrong(e.to_string()))?;
    if image.width().max(image.height()) > MAX_SIDE {
        image = image.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    let mut bytes = image.into_rgba8();
    // The GPU takes blue first.
    bytes.pixels_mut().for_each(|px| px.0.swap(0, 2));
    let frame = image::Frame::new(bytes);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}
