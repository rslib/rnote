//! A flamegraph that the user can zoom, search and show over the whole window. The script gives
//! the boxes once, and rnote does the rest.

mod compare;
mod draw;
mod full;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Point,
    Subscription, Window,
};
use regex::Regex;
use rnote_core::plot::flame::{
    self, FLAME_FOOT, FLAME_ROW, FlameColors, FlameScene, FlameTree, Found, Joined,
};
use rnote_core::plot::{Plot, PlotLook};
use tokio::sync::mpsc::UnboundedSender;

pub(super) use self::draw::element;
use self::full::Full;
use super::canvas::{CanvasAsk, flame_look};
use crate::theme::Skin;

/// How much one press of a button or a key zooms.
const STEP: f64 = 0.6;
/// The least part of the whole that can fill the width.
const MIN_PART: f64 = 1e-7;
/// A match that is narrower than this part of the view zooms in.
const NARROW: f64 = 0.04;
/// A drag shorter than this (in px) is still a click.
const CLICK_SLOP: f32 = 4.0;
const WHOLE: [f64; 2] = [0.0, 1.0];

/// Where the last frame drew the boxes. Each pane that shows the plot has its own.
type Seen = Rc<RefCell<Drawn>>;

#[derive(Default)]
struct Drawn {
    bounds: Bounds<Pixels>,
    scene: FlameScene,
    /// The boxes that `scene` shows. New data can come before the next frame does.
    tree: Option<Rc<FlameTree>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Under {
    Box(u32),
    Joined(Joined),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Hover {
    at: Point<Pixels>,
    on: Under,
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    from: Point<Pixels>,
    range: [f64; 2],
    top: f32,
    hit: Option<Under>,
    moved: bool,
}

/// What the user looks for: a part of a name, or a pattern between two slashes.
#[derive(Debug)]
struct Find {
    field: Entity<InputState>,
    _events: Subscription,
    text: String,
    /// `text` is the whole name of one function.
    exact: bool,
    /// `None` for a pattern that is wrong.
    found: Option<Found>,
    /// The match that the user went to last.
    now: Option<usize>,
}

pub(crate) enum FlameEvent {
    /// The user leaves the whole window, or the plot is gone.
    Close,
}

/// One flamegraph: in its note, or over the whole window.
pub struct FlamePlot {
    focus: FocusHandle,
    send: UnboundedSender<CanvasAsk>,
    plot: Arc<Plot>,
    tree: Rc<FlameTree>,
    colors: Option<(PlotLook, Rc<FlameColors>)>,
    /// The part of the whole that fills the width.
    range: [f64; 2],
    /// The px of the rows that are over the top.
    top: f32,
    size: [f32; 2],
    picked: Option<u32>,
    hover: Option<Hover>,
    drag: Option<Drag>,
    /// The pointer is on the plot, on its buttons and on the switch over it.
    over: [bool; 3],
    find: Option<Find>,
    full: Option<Full>,
}

impl EventEmitter<FlameEvent> for FlamePlot {}

impl Focusable for FlamePlot {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn tree_of(plot: &Plot) -> Result<FlameTree, String> {
    let flame = plot.flame.clone().ok_or("no boxes to draw")?;
    let tree = FlameTree::new(flame)?;
    // A wrong color shows in place of the plot, not in each frame.
    tree.colors(&plot.settings, &flame_look(Default::default()))?;
    Ok(tree)
}

type Matcher = Box<dyn Fn(&str) -> bool>;

/// Says which names `text` is for. `None` for a pattern that is wrong.
fn matcher(text: &str, exact: bool) -> Option<Matcher> {
    let pattern = text.strip_prefix('/').and_then(|t| t.strip_suffix('/'));
    match pattern.filter(|p| !p.is_empty()) {
        _ if exact => {
            let text = text.to_string();
            Some(Box::new(move |name| name == text))
        }
        Some(pattern) => {
            let pattern = Regex::new(pattern).ok()?;
            Some(Box::new(move |name| pattern.is_match(name)))
        }
        None => {
            let text = text.to_lowercase();
            Some(Box::new(move |name| name.to_lowercase().contains(&text)))
        }
    }
}

impl FlamePlot {
    pub(super) fn new(
        send: UnboundedSender<CanvasAsk>,
        plot: Arc<Plot>,
        cx: &mut App,
    ) -> Result<Entity<Self>, String> {
        let tree = Rc::new(tree_of(&plot)?);
        Ok(cx.new(|cx| Self {
            focus: cx.focus_handle(),
            send,
            plot,
            tree,
            colors: None,
            range: WHOLE,
            top: 0.0,
            size: [0.0; 2],
            picked: None,
            hover: None,
            drag: None,
            over: [false; 3],
            find: None,
            full: None,
        }))
    }

    /// Takes a new draw of the script. The zoom stays on the box that the user chose.
    pub(super) fn take(&mut self, plot: Arc<Plot>, cx: &mut Context<Self>) -> Result<(), String> {
        let mut tree = tree_of(&plot)?;
        if tree.compares() {
            tree = tree.seen_as(self.tree.versus());
        }
        self.plot = plot;
        self.colors = None;
        self.set_tree(tree);
        cx.notify();
        Ok(())
    }

    fn set_tree(&mut self, tree: FlameTree) {
        let mut tree = Rc::new(tree);
        if let Some(full) = &mut self.full {
            tree = full.set_tree(tree);
        }
        self.show_tree(tree);
    }

    fn show_tree(&mut self, tree: Rc<FlameTree>) {
        let old = std::mem::replace(&mut self.tree, tree);
        if let Some(full) = &mut self.full {
            let name = |i: u32| old.flame().names().get(i as usize);
            let is_same = |name: &String| self.tree.flame().names().iter().position(|n| n == name);
            full.chosen = full
                .chosen
                .and_then(name)
                .and_then(is_same)
                .map(|i| i as u32);
        }
        let is_on = self.picked.is_some_and(|i| old.is_range(i, self.range));
        self.picked = self.picked.and_then(|i| self.tree.same_box(&old, i));
        if is_on {
            let range = |i| self.tree.range(self.tree.seen(i));
            self.range = self.picked.map_or(WHOLE, range);
        }
        (self.hover, self.drag) = (None, None);
        // The switch goes away with no word that the pointer left it.
        self.over[2] &= self.tree.compares() && !self.tree.is_empty();
        self.set_top(self.top);
        self.search();
        self.refresh_functions();
    }

    fn colors(&mut self, p: Skin) -> Option<Rc<FlameColors>> {
        let look = flame_look(p);
        if self.colors.as_ref().is_none_or(|(old, _)| *old != look) {
            let colors = self.tree.colors(&self.plot.settings, &look).ok()?;
            self.colors = Some((look, Rc::new(colors)));
        }
        self.colors.as_ref().map(|(_, colors)| colors.clone())
    }

    fn set_top(&mut self, top: f32) {
        let room = self.size[1] - FLAME_FOOT;
        let over = (self.tree.rows() as f32 * FLAME_ROW - room).max(0.0);
        self.top = top.clamp(0.0, over);
    }

    /// Fills the width with the `part` that starts at `from`, kept inside the whole.
    fn set_range(&mut self, from: f64, part: f64) {
        let part = part.clamp(MIN_PART, 1.0);
        let from = from.clamp(0.0, 1.0 - part);
        self.range = [from, from + part];
        self.hover = None;
    }

    /// Zooms with the point `at`, from 0 to 1 of the width, held still.
    fn zoom_at(&mut self, at: f64, factor: f64) {
        let part = self.range[1] - self.range[0];
        let new = (part * factor).clamp(MIN_PART, 1.0);
        self.set_range(self.range[0] + at * (part - new), new);
    }

    fn show_all(&mut self) {
        (self.range, self.top, self.hover) = (WHOLE, 0.0, None);
    }

    /// A click on a box makes it fill the width.
    fn click(&mut self, on: Under) {
        let range = match on {
            Under::Box(i) => {
                self.picked = Some(i);
                self.tree.range(i)
            }
            Under::Joined(joined) => joined.range,
        };
        self.set_range(range[0], range[1] - range[0]);
    }

    /// Brings box `i` into view.
    fn go_to(&mut self, i: u32) {
        self.show_run_of(i);
        self.picked = Some(i);
        let [from, to] = self.tree.range(i);
        let is_in = from >= self.range[0] && to <= self.range[1];
        if !is_in || (to - from) / (self.range[1] - self.range[0]) < NARROW {
            self.set_range(from, to - from);
        }
        let middle = (self.size[1] - FLAME_FOOT) / 2.0;
        self.set_top(self.tree.row(i) as f32 * FLAME_ROW - middle);
        self.hover = None;
    }

    fn search(&mut self) {
        let Some(find) = &mut self.find else {
            return;
        };
        find.now = None;
        find.found = match find.text.is_empty() {
            true => Some(Found::default()),
            false => matcher(&find.text, find.exact).map(|m| self.tree.find(m)),
        };
    }

    /// The names that keep their color, or `None` for all.
    fn found(&self) -> Option<&[bool]> {
        let find = self.find.as_ref().filter(|f| !f.text.is_empty())?;
        Some(&find.found.as_ref()?.names)
    }

    fn find_text(&mut self, text: &str, exact: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.make_find(window, cx);
        if let Some(find) = &mut self.find {
            (find.text, find.exact) = (text.into(), exact);
            let field = find.field.clone();
            field.update(cx, |f, cx| f.set_value(text.to_string(), window, cx));
        }
        self.search();
        self.refresh_functions();
    }

    fn make_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            return;
        }
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let events = cx.subscribe_in(&field, window, |this, field, ev, window, cx| {
            match ev {
                InputEvent::Change => {
                    let text = field.read(cx).value().to_string();
                    let find = this.find.as_mut().filter(|f| f.text != text);
                    let Some(find) = find else {
                        return;
                    };
                    (find.text, find.exact) = (text, false);
                    this.search();
                    this.refresh_functions();
                }
                InputEvent::PressEnter { .. } if this.lists() => this.show_in_graph(window, cx),
                InputEvent::PressEnter { shift, .. } => this.step(!shift),
                _ => return,
            }
            window.refresh();
            cx.notify();
        });
        self.find = Some(Find {
            field,
            _events: events,
            text: String::new(),
            exact: false,
            found: Some(Found::default()),
            now: None,
        });
    }

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.make_find(window, cx);
        if let Some(find) = &self.find {
            find.field.update(cx, |f, cx| {
                f.select_all(window, cx);
                f.focus(window, cx);
            });
        }
        window.refresh();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.refresh_functions();
        window.focus(&self.focus, cx);
        window.refresh();
    }

    pub(super) fn types(&self, window: &Window, cx: &App) -> bool {
        let field = self.find.as_ref().map(|f| f.field.read(cx));
        field.is_some_and(|f| f.focus_handle(cx).is_focused(window))
    }

    /// Goes to the next match, or to the one before.
    fn step(&mut self, next: bool) {
        let Some(find) = &mut self.find else {
            return;
        };
        let boxes = find.found.as_ref().map_or(&[][..], |f| &f.boxes);
        let count = boxes.len();
        if count == 0 {
            return;
        }
        let now = match (find.now, next) {
            (None, true) => 0,
            (Some(i), true) => (i + 1) % count,
            (None | Some(0), false) => count - 1,
            (Some(i), false) => i - 1,
        };
        find.now = Some(now);
        let to = boxes[now];
        self.go_to(to);
    }

    /// What the field of the search says about its matches.
    fn find_count(&self) -> String {
        let Some(find) = self.find.as_ref().filter(|f| !f.text.is_empty()) else {
            return String::new();
        };
        let Some(found) = &find.found else {
            return "Not a pattern".into();
        };
        let count = found.boxes.len();
        let share = flame::percent(found.share);
        match find.now {
            _ if count == 0 => "No match".into(),
            Some(now) => format!("{} / {count} \u{b7} {share}", now + 1),
            None => format!("{count} \u{b7} {share}"),
        }
    }

    #[cfg(test)]
    pub(crate) fn view(&self) -> ([f64; 2], f32, Option<String>) {
        let picked = self.picked.map(|i| self.tree.name(i).to_string());
        (self.range, self.top, picked)
    }
}
