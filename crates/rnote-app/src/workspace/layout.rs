//! The pane tree: nested splits, tabs per pane and which pane has the focus.
//! Plain data, so it is saved in the state file and tested without a window.

use serde::{Deserialize, Serialize};

pub type PaneId = u32;

/// Which way a split lays its two sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    /// Side by side.
    Row,
    /// Stacked.
    Column,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Pane(PaneId),
    Split {
        axis: Axis,
        first: Box<Node>,
        second: Box<Node>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub id: PaneId,
    /// Vault-relative note paths.
    pub tabs: Vec<String>,
    pub active: usize,
    /// The tab that the next note opened in this pane replaces: the copy a new split
    /// starts with, until the user types in it or double-clicks its tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// The least size of a pane, in px: a narrower split stacks, a lower one is refused.
pub const PANE_MIN_W: f32 = 480.0;
pub const PANE_MIN_H: f32 = 280.0;

/// The way to split a pane of `w` x `h` px when the user asks for `asked`: that way
/// when both halves keep the least size, else the other way when that fits, else none.
pub fn split_room(w: f32, h: f32, asked: Axis) -> Option<Axis> {
    let fits = |a: Axis| match a {
        Axis::Row => w / 2.0 >= PANE_MIN_W,
        Axis::Column => h / 2.0 >= PANE_MIN_H,
    };
    let other = match asked {
        Axis::Row => Axis::Column,
        Axis::Column => Axis::Row,
    };
    [asked, other].into_iter().find(|&a| fits(a))
}

/// A pane's place in the window, as fractions of its width and height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub root: Node,
    pub panes: Vec<Pane>,
    pub focused: PaneId,
    next: PaneId,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            root: Node::Pane(0),
            panes: vec![Pane {
                id: 0,
                tabs: Vec::new(),
                active: 0,
                preview: None,
            }],
            focused: 0,
            next: 1,
        }
    }
}

fn leaves(n: &Node, out: &mut Vec<PaneId>) {
    match n {
        Node::Pane(id) => out.push(*id),
        Node::Split { first, second, .. } => {
            leaves(first, out);
            leaves(second, out);
        }
    }
}

fn place(n: &Node, r: Rect, out: &mut Vec<(PaneId, Rect)>) {
    match n {
        Node::Pane(id) => out.push((*id, r)),
        Node::Split {
            axis,
            first,
            second,
        } => {
            let (a, b) = match axis {
                Axis::Row => (
                    Rect { w: r.w / 2.0, ..r },
                    Rect {
                        x: r.x + r.w / 2.0,
                        w: r.w / 2.0,
                        ..r
                    },
                ),
                Axis::Column => (
                    Rect { h: r.h / 2.0, ..r },
                    Rect {
                        y: r.y + r.h / 2.0,
                        h: r.h / 2.0,
                        ..r
                    },
                ),
            };
            place(first, a, out);
            place(second, b, out);
        }
    }
}

/// Each pane of `n` and its place, as fractions of the whole.
pub fn rects_of(n: &Node) -> Vec<(PaneId, Rect)> {
    let mut out = Vec::new();
    place(
        n,
        Rect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
        &mut out,
    );
    out
}

fn holds(n: &Node, id: PaneId) -> bool {
    match n {
        Node::Pane(p) => *p == id,
        Node::Split { first, second, .. } => holds(first, id) || holds(second, id),
    }
}

/// `n` as `w` x `h` px show it: a split turns the other way when only that way
/// keeps the least pane size, and with no room either way shows the side that
/// holds `focused`.
fn shown(n: &Node, w: f32, h: f32, focused: PaneId) -> Node {
    let Node::Split {
        axis,
        first,
        second,
    } = n
    else {
        return n.clone();
    };
    match split_room(w, h, *axis) {
        Some(a) => {
            let (sw, sh) = match a {
                Axis::Row => (w / 2.0, h),
                Axis::Column => (w, h / 2.0),
            };
            Node::Split {
                axis: a,
                first: Box::new(shown(first, sw, sh, focused)),
                second: Box::new(shown(second, sw, sh, focused)),
            }
        }
        None if holds(second, focused) => shown(second, w, h, focused),
        None => shown(first, w, h, focused),
    }
}

fn split_at(n: &mut Node, at: PaneId, axis: Axis, new: PaneId) {
    match n {
        Node::Pane(id) if *id == at => {
            *n = Node::Split {
                axis,
                first: Box::new(Node::Pane(at)),
                second: Box::new(Node::Pane(new)),
            };
        }
        Node::Pane(_) => {}
        Node::Split { first, second, .. } => {
            split_at(first, at, axis, new);
            split_at(second, at, axis, new);
        }
    }
}

/// The tree without pane `id`; its sibling takes the split's place.
fn without(n: Node, id: PaneId) -> Option<Node> {
    match n {
        Node::Pane(p) if p == id => None,
        Node::Pane(_) => Some(n),
        Node::Split {
            axis,
            first,
            second,
        } => match (without(*first, id), without(*second, id)) {
            (Some(a), Some(b)) => Some(Node::Split {
                axis,
                first: Box::new(a),
                second: Box::new(b),
            }),
            (a, b) => a.or(b),
        },
    }
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

impl Layout {
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    pub fn focused_pane(&self) -> &Pane {
        // Kept valid by `is_valid` on load and by every method.
        self.pane(self.focused).unwrap_or(&self.panes[0])
    }

    /// The path of the focused pane's open tab.
    pub fn current(&self) -> Option<&str> {
        let p = self.focused_pane();
        p.tabs.get(p.active).map(String::as_str)
    }

    /// Whether a layout read from disk can be used: every pane in the tree has
    /// its record once, the focus is on a pane and each active tab exists.
    pub fn is_valid(&self) -> bool {
        let mut ids = Vec::new();
        leaves(&self.root, &mut ids);
        let mut have: Vec<PaneId> = self.panes.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        have.sort_unstable();
        !ids.is_empty()
            && ids == have
            && ids.windows(2).all(|w| w[0] != w[1])
            && ids.contains(&self.focused)
            && self.next > *ids.last().unwrap_or(&0)
            && self
                .panes
                .iter()
                .all(|p| p.tabs.is_empty() && p.active == 0 || p.active < p.tabs.len())
    }

    pub fn rects(&self) -> Vec<(PaneId, Rect)> {
        rects_of(&self.root)
    }

    /// The pane tree as an area of `w` x `h` px shows it, so a narrow window stacks
    /// the splits it has no width for. The saved tree stays as it is.
    pub fn view(&self, w: f32, h: f32) -> Node {
        shown(&self.root, w, h, self.focused)
    }

    pub(super) fn for_storage(&self) -> Self {
        let mut saved = self.clone();
        if self
            .panes
            .iter()
            .any(|p| p.tabs.iter().any(|path| path == super::secret::NEW))
        {
            saved.remove_path(super::secret::NEW);
        }
        if self.paths().contains(&super::secret::CHANGE) {
            saved.remove_path(super::secret::CHANGE);
        }
        saved
    }

    /// Every path that a tab holds, once.
    pub fn paths(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self
            .panes
            .iter()
            .flat_map(|p| p.tabs.iter().map(String::as_str))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Opens `path` in the focused pane: switches to its tab, else takes the place of
    /// the pane's preview tab, else adds a tab.
    pub fn open(&mut self, path: &str) {
        let f = self.focused;
        let Some(p) = self.pane_mut(f) else { return };
        if let Some(i) = p.tabs.iter().position(|t| t == path) {
            p.active = i;
            return;
        }
        let preview = p.preview.take();
        match preview.and_then(|v| p.tabs.iter().position(|t| *t == v)) {
            Some(i) => {
                p.tabs[i] = path.to_string();
                p.active = i;
            }
            None => {
                p.tabs.push(path.to_string());
                p.active = p.tabs.len() - 1;
            }
        }
    }

    /// Opens `path` as the focused pane's preview tab: as `open`, and a new tab is the
    /// preview that the next note takes the place of. A tab that is open stays as it is.
    pub fn open_preview(&mut self, path: &str) {
        let had = self.focused_pane().tabs.iter().any(|t| t == path);
        self.open(path);
        if !had && let Some(p) = self.pane_mut(self.focused) {
            p.preview = Some(path.to_string());
        }
    }

    /// Makes the preview tab `path` of pane `id` a normal tab. Returns false when it was
    /// not the preview.
    pub fn keep(&mut self, id: PaneId, path: &str) -> bool {
        match self.pane_mut(id) {
            Some(p) if p.preview.as_deref() == Some(path) => {
                p.preview = None;
                true
            }
            _ => false,
        }
    }

    /// Splits the focused pane in a window area of `w` x `h` px, on the axis that
    /// `split_room` picks. Returns that axis, or none and changes nothing.
    pub fn split_in(&mut self, asked: Axis, w: f32, h: f32) -> Option<Axis> {
        let r = self
            .rects()
            .into_iter()
            .find(|(id, _)| *id == self.focused)
            .map(|(_, r)| r)?;
        let axis = split_room(w * r.w, h * r.h, asked)?;
        self.split(axis);
        Some(axis)
    }

    /// Cmd+1 to Cmd+8 pick that tab; 9 picks the last.
    pub fn select_tab(&mut self, n: usize) {
        let f = self.focused;
        let Some(p) = self.pane_mut(f) else { return };
        if p.tabs.is_empty() {
            return;
        }
        p.active = if n >= 9 {
            p.tabs.len() - 1
        } else {
            (n.max(1) - 1).min(p.tabs.len() - 1)
        };
    }

    pub fn focus(&mut self, id: PaneId) {
        if self.pane(id).is_some() {
            self.focused = id;
        }
    }

    pub fn focus_tab(&mut self, pane: PaneId, tab: usize) {
        if let Some(p) = self.pane_mut(pane)
            && tab < p.tabs.len()
        {
            p.active = tab;
            self.focused = pane;
        }
    }

    /// Splits the focused pane. The new pane shows the same note and takes the focus.
    pub fn split(&mut self, axis: Axis) {
        let at = self.focused;
        let new = self.next;
        self.next += 1;
        let copy = self.current().map(|s| s.to_string());
        split_at(&mut self.root, at, axis, new);
        self.panes.push(Pane {
            id: new,
            tabs: copy.iter().cloned().collect(),
            active: 0,
            preview: copy,
        });
        self.focused = new;
    }

    /// Closes the open tab of the focused pane. A pane with no tab left closes,
    /// except the last pane. Returns whether a pane closed.
    pub fn close_tab(&mut self) -> bool {
        let f = self.focused;
        let p = self.focused_pane();
        match p.tabs.get(p.active).cloned() {
            Some(path) => self.close(f, &path),
            None => self.close_pane(f),
        }
    }

    /// Closes tab `path` of pane `id` by the rules of `close_tab`, whether or not the
    /// pane has the focus. Returns whether a pane closed.
    pub fn close(&mut self, id: PaneId, path: &str) -> bool {
        let Some(p) = self.pane_mut(id) else {
            return false;
        };
        let Some(i) = p.tabs.iter().position(|t| t == path) else {
            return false;
        };
        p.tabs.remove(i);
        if p.preview.as_deref() == Some(path) {
            p.preview = None;
        }
        if i < p.active {
            p.active -= 1;
        }
        p.active = p.active.min(p.tabs.len().saturating_sub(1));
        if p.tabs.is_empty() {
            return self.close_pane(id);
        }
        false
    }

    /// Closes every tab in pane `id` except `path`.
    pub fn close_others(&mut self, id: PaneId, path: &str) {
        let Some(p) = self.pane_mut(id) else {
            return;
        };
        if !p.tabs.iter().any(|t| t == path) {
            return;
        }
        p.tabs.retain(|t| t == path);
        if p.preview.as_deref() != Some(path) {
            p.preview = None;
        }
        p.active = 0;
    }

    /// Closes every tab to the left of `path` in pane `id`.
    pub fn close_left(&mut self, id: PaneId, path: &str) {
        let Some(p) = self.pane_mut(id) else {
            return;
        };
        let Some(i) = p.tabs.iter().position(|t| t == path) else {
            return;
        };
        if i == 0 {
            return;
        }
        p.tabs.drain(0..i);
        if p.preview
            .as_deref()
            .is_some_and(|pr| !p.tabs.iter().any(|t| t == pr))
        {
            p.preview = None;
        }
        p.active = p.active.saturating_sub(i);
    }

    /// Closes every tab to the right of `path` in pane `id`.
    pub fn close_right(&mut self, id: PaneId, path: &str) {
        let Some(p) = self.pane_mut(id) else {
            return;
        };
        let Some(i) = p.tabs.iter().position(|t| t == path) else {
            return;
        };
        if i + 1 >= p.tabs.len() {
            return;
        }
        p.tabs.truncate(i + 1);
        if p.preview
            .as_deref()
            .is_some_and(|pr| !p.tabs.iter().any(|t| t == pr))
        {
            p.preview = None;
        }
        p.active = p.active.min(i);
    }

    /// Closes every tab in pane `id`, closing the pane too when it is not the last.
    pub fn close_all(&mut self, id: PaneId) -> bool {
        let Some(p) = self.pane_mut(id) else {
            return false;
        };
        p.tabs.clear();
        p.preview = None;
        p.active = 0;
        self.close_pane(id)
    }

    fn close_pane(&mut self, id: PaneId) -> bool {
        if self.panes.len() < 2 {
            return false;
        }
        let was = self.rects().into_iter().find(|(p, _)| *p == id);
        let Some(root) = without(self.root.clone(), id) else {
            return false;
        };
        self.root = root;
        self.panes.retain(|p| p.id != id);
        if self.focused == id {
            let was = was.map(|(_, r)| r);
            let best = self.rects().into_iter().max_by(|(_, a), (_, b)| {
                let area = |r: &Rect| {
                    was.map_or(0.0, |w| {
                        overlap(r.x, r.x + r.w, w.x, w.x + w.w)
                            * overlap(r.y, r.y + r.h, w.y, w.y + w.h)
                    })
                };
                area(a).total_cmp(&area(b))
            });
            self.focused = best.map_or(self.panes[0].id, |(p, _)| p);
        }
        true
    }

    /// Moves the focus to the neighbor pane in `dir`, if there is one.
    #[cfg(test)]
    pub fn move_focus(&mut self, dir: Dir) {
        self.move_focus_in(dir, None);
    }

    /// `move_focus` among the panes as an area of `area` px shows them: a stacked
    /// view moves up and down. A view that hides a pane moves among the saved panes,
    /// so every pane stays in reach.
    pub fn move_focus_in(&mut self, dir: Dir, area: Option<(f32, f32)>) {
        const EPS: f32 = 1e-4;
        let shown = area.map(|(w, h)| rects_of(&self.view(w, h)));
        let rects = match shown {
            Some(r) if r.len() == self.panes.len() => r,
            _ => self.rects(),
        };
        let Some((_, me)) = rects.iter().find(|(id, _)| *id == self.focused).copied() else {
            return;
        };
        let best = rects
            .iter()
            .filter(|(id, _)| *id != self.focused)
            .filter_map(|(id, r)| {
                let (gap, across) = match dir {
                    Dir::Left => (
                        me.x - (r.x + r.w),
                        overlap(me.y, me.y + me.h, r.y, r.y + r.h),
                    ),
                    Dir::Right => (
                        r.x - (me.x + me.w),
                        overlap(me.y, me.y + me.h, r.y, r.y + r.h),
                    ),
                    Dir::Up => (
                        me.y - (r.y + r.h),
                        overlap(me.x, me.x + me.w, r.x, r.x + r.w),
                    ),
                    Dir::Down => (
                        r.y - (me.y + me.h),
                        overlap(me.x, me.x + me.w, r.x, r.x + r.w),
                    ),
                };
                (gap > -EPS && across > EPS).then_some((*id, gap, across))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)));
        if let Some((id, ..)) = best {
            self.focused = id;
        }
    }

    /// A rename moved `from` to `to`; tabs follow it. A folder moves its notes.
    pub fn rename_path(&mut self, from: &str, to: &str) {
        for p in &mut self.panes {
            let mut active = p.tabs.get(p.active).cloned();
            if let Some(n) = active.as_deref().and_then(|a| renamed(a, from, to)) {
                active = Some(n);
            }
            let mut tabs: Vec<String> = Vec::with_capacity(p.tabs.len());
            for t in p.tabs.drain(..) {
                let t = renamed(&t, from, to).unwrap_or(t);
                if !tabs.contains(&t) {
                    tabs.push(t);
                }
            }
            p.tabs = tabs;
            p.active = active
                .and_then(|a| p.tabs.iter().position(|t| *t == a))
                .unwrap_or(0);
            if let Some(n) = p.preview.as_deref().and_then(|v| renamed(v, from, to)) {
                p.preview = Some(n);
            }
        }
    }

    /// A delete removed `path` (or a folder); its tabs close, and so do panes left empty.
    pub fn remove_path(&mut self, path: &str) {
        let dir = format!("{path}/");
        let gone = |t: &String| t == path || t.starts_with(&dir);
        for p in &mut self.panes {
            let open = p.tabs.get(p.active).cloned();
            p.tabs.retain(|t| !gone(t));
            if p.preview.as_ref().is_some_and(gone) {
                p.preview = None;
            }
            p.active = match open {
                Some(o) if !gone(&o) => p.tabs.iter().position(|t| *t == o).unwrap_or(0),
                _ => p.active.min(p.tabs.len().saturating_sub(1)),
            };
        }
        let empty: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|p| p.tabs.is_empty())
            .map(|p| p.id)
            .collect();
        for id in empty {
            self.close_pane(id);
        }
    }
}

/// Where `path` is after a rename of `from` (a note or a folder) to `to`; none if it did not move.
pub fn renamed(path: &str, from: &str, to: &str) -> Option<String> {
    if path == from {
        return Some(to.to_string());
    }
    let rest = path.strip_prefix(from)?.strip_prefix('/')?;
    Some(format!("{to}/{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_notes() -> Layout {
        let mut l = Layout::default();
        l.open("a.md");
        l.open("b.md");
        l
    }

    #[test]
    fn a_split_starts_with_a_preview_that_the_next_note_replaces() {
        let mut l = Layout::default();
        l.open("a.md");
        l.split(Axis::Row);
        assert_eq!(l.focused_pane().preview.as_deref(), Some("a.md"));
        l.open("b.md");
        assert_eq!(
            l.focused_pane().tabs,
            ["b.md"],
            "b takes the preview's place"
        );
        assert_eq!(l.focused_pane().preview, None);
        l.open("c.md");
        assert_eq!(l.focused_pane().tabs, ["b.md", "c.md"], "b is a normal tab");
        // A kept preview stays when the next note opens.
        l.split(Axis::Row);
        let id = l.focused;
        assert!(l.keep(id, "c.md"));
        l.open("d.md");
        assert_eq!(l.focused_pane().tabs, ["c.md", "d.md"]);
        // Opening a note that is already a tab only switches to it.
        l.split(Axis::Row);
        l.open("d.md");
        assert_eq!(l.focused_pane().tabs, ["d.md"]);
        assert_eq!(l.focused_pane().preview.as_deref(), Some("d.md"));
        // The preview follows a rename and goes with a delete.
        l.rename_path("d.md", "e.md");
        assert_eq!(l.focused_pane().preview.as_deref(), Some("e.md"));
        l.open("f.md");
        assert_eq!(l.focused_pane().tabs, ["f.md"]);
        let back = serde_json::from_str::<Layout>(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
    }

    #[test]
    fn a_preview_open_replaces_the_last_preview_and_leaves_open_tabs() {
        let mut l = Layout::default();
        l.open("a.md");
        l.open_preview("b.md");
        l.open_preview("c.md");
        assert_eq!(l.focused_pane().tabs, ["a.md", "c.md"], "c takes b's place");
        assert_eq!(l.focused_pane().preview.as_deref(), Some("c.md"));
        l.open_preview("a.md");
        assert_eq!(l.focused_pane().active, 0, "an open tab only gets focus");
        assert_eq!(l.focused_pane().preview.as_deref(), Some("c.md"));
        assert!(l.keep(l.focused, "c.md"));
        l.open_preview("d.md");
        assert_eq!(l.focused_pane().tabs, ["a.md", "c.md", "d.md"]);
    }

    #[test]
    fn an_old_state_file_has_no_preview() {
        let json = r#"{"root":{"Pane":0},"panes":[{"id":0,"tabs":["a.md"],"active":0}],"focused":0,"next":1}"#;
        let l: Layout = serde_json::from_str(json).unwrap();
        assert!(l.is_valid());
        assert_eq!(l.panes[0].preview, None);
    }

    /// The window area left for panes: the window less the sidebar when it is beside
    /// the page (the 975 px rule), with the full height.
    fn area(w: f32, h: f32) -> (f32, f32) {
        let side = if crate::style::sidebar_docked(w) {
            crate::style::SIDEBAR_W
        } else {
            0.0
        };
        (w - side, h)
    }

    /// What 1, 2 and 3 notes in splits become, each split asked side by side.
    fn splits(w: f32, h: f32) -> Vec<Option<Axis>> {
        let (w, h) = area(w, h);
        let mut l = Layout::default();
        l.open("a.md");
        (0..2).map(|_| l.split_in(Axis::Row, w, h)).collect()
    }

    #[test]
    fn a_split_keeps_each_pane_at_least_480_by_280() {
        // 1280x820: 1030 px beside the sidebar, so two panes sit side by side; a third stacks.
        assert_eq!(splits(1280.0, 820.0), [Some(Axis::Row), Some(Axis::Column)]);
        // 800x820: the sidebar hides; 800 px still stacks, and a third has no room.
        assert_eq!(splits(800.0, 820.0), [Some(Axis::Column), None]);
        // 2560x1440: 2310 px beside the sidebar, so three notes sit side by side at 577 px.
        assert_eq!(splits(2560.0, 1440.0), [Some(Axis::Row), Some(Axis::Row)]);
        let (w, h) = area(2560.0, 1440.0);
        let mut l = Layout::default();
        l.open("a.md");
        l.split_in(Axis::Row, w, h);
        l.split_in(Axis::Row, w, h);
        assert_eq!(l.panes.len(), 3);
        assert_eq!(
            l.split_in(Axis::Row, w, h),
            Some(Axis::Column),
            "a 577 px pane stacks"
        );
        // One pane is always fine; a refused split changes nothing.
        let mut l = Layout::default();
        let before = l.clone();
        assert_eq!(l.split_in(Axis::Row, 600.0, 500.0), None);
        assert_eq!(l, before);
        // A stack asked for goes side by side when only that fits.
        assert_eq!(split_room(1100.0, 500.0, Axis::Column), Some(Axis::Row));
        assert_eq!(split_room(960.0, 560.0, Axis::Row), Some(Axis::Row));
        assert_eq!(split_room(959.0, 560.0, Axis::Row), Some(Axis::Column));
        assert_eq!(split_room(959.0, 559.0, Axis::Row), None);
    }

    #[test]
    fn a_narrow_area_stacks_a_split_or_shows_the_focused_side() {
        let mut l = Layout::default();
        l.open("a.md");
        l.split(Axis::Row);
        let row = l.root.clone();
        assert_eq!(l.view(960.0, 560.0), row, "wide enough: as saved");
        let Node::Split { axis, .. } = l.view(959.0, 560.0) else {
            panic!("still two panes");
        };
        assert_eq!(axis, Axis::Column, "too narrow: stacked");
        assert_eq!(
            l.view(959.0, 559.0),
            Node::Pane(l.focused),
            "no room: the focused side"
        );
        l.move_focus(Dir::Left);
        assert_eq!(l.view(959.0, 559.0), Node::Pane(l.focused));
        assert_eq!(l.root, row, "the saved tree stays");
        // Nested: a split inside a stack keeps its own room rule.
        l.split(Axis::Column);
        let Node::Split { axis, first, .. } = l.view(959.0, 1200.0) else {
            panic!("a split");
        };
        assert_eq!(axis, Axis::Column);
        assert!(matches!(
            *first,
            Node::Split {
                axis: Axis::Column,
                ..
            }
        ));
    }

    #[test]
    fn the_focus_moves_the_way_a_narrow_area_shows_the_panes() {
        let mut l = Layout::default();
        l.open("a.md");
        l.split(Axis::Row);
        let right = l.focused;
        let stacked = Some((959.0, 560.0));
        l.move_focus_in(Dir::Up, stacked);
        assert_ne!(l.focused, right, "up reaches the pane shown above");
        l.move_focus_in(Dir::Down, stacked);
        assert_eq!(l.focused, right);
        // One pane shown: the saved panes still let the other one come forward.
        l.move_focus_in(Dir::Left, Some((959.0, 559.0)));
        assert_ne!(l.focused, right);
        // Three panes, the top pair hidden to one: its other side stays in reach.
        let mut l = Layout::default();
        l.open("a.md");
        l.split(Axis::Row);
        let (left, right) = (l.panes[0].id, l.focused);
        l.move_focus(Dir::Left);
        l.split(Axis::Column);
        l.focus(right);
        let small = Some((900.0, 600.0));
        assert_eq!(rects_of(&l.view(900.0, 600.0)).len(), 2, "one pane hidden");
        l.move_focus_in(Dir::Left, small);
        assert_eq!(l.focused, left);
    }

    #[test]
    fn open_adds_a_tab_or_switches() {
        let mut l = two_notes();
        assert_eq!(l.current(), Some("b.md"));
        l.open("a.md");
        assert_eq!(l.current(), Some("a.md"));
        assert_eq!(l.focused_pane().tabs, ["a.md", "b.md"]);
    }

    #[test]
    fn number_keys_pick_tabs_and_nine_is_last() {
        let mut l = Layout::default();
        for n in ["a", "b", "c", "d"] {
            l.open(&format!("{n}.md"));
        }
        l.select_tab(2);
        assert_eq!(l.current(), Some("b.md"));
        l.select_tab(9);
        assert_eq!(l.current(), Some("d.md"));
        l.select_tab(7);
        assert_eq!(l.current(), Some("d.md"));
        l.select_tab(1);
        assert_eq!(l.current(), Some("a.md"));
    }

    #[test]
    fn closing_the_last_tab_closes_the_pane() {
        let mut l = two_notes();
        l.split(Axis::Row);
        assert_eq!(l.panes.len(), 2);
        assert!(l.close_tab(), "the split pane had one tab");
        assert_eq!(l.panes.len(), 1);
        assert_eq!(l.root, Node::Pane(0));
        assert_eq!(l.focused, 0);
        assert!(l.is_valid());
        assert!(!l.close_tab(), "pane 0 still has a second tab");
        assert_eq!(l.current(), Some("a.md"));
    }

    #[test]
    fn a_tab_closes_in_a_pane_without_the_focus() {
        let mut l = Layout::default();
        l.open("a.md");
        l.open("b.md");
        l.open("c.md");
        l.split(Axis::Row);
        assert!(!l.close(0, "a.md"));
        assert_eq!(l.pane(0).unwrap().tabs, ["b.md", "c.md"]);
        assert_eq!(l.pane(0).unwrap().active, 1, "c stays the open tab");
        assert_eq!(l.focused, 1, "the focus stays");
        assert!(!l.close(0, "x.md"), "no such tab");
        l.close(0, "c.md");
        assert!(l.close(0, "b.md"), "the emptied pane closes");
        assert_eq!(l.panes.len(), 1);
        assert!(l.is_valid());
    }

    #[test]
    fn the_last_pane_stays_open_and_empty() {
        let mut l = Layout::default();
        l.open("a.md");
        assert!(!l.close_tab());
        assert_eq!(l.panes.len(), 1);
        assert_eq!(l.current(), None);
        assert!(!l.close_tab());
        assert!(l.is_valid());
    }

    #[test]
    fn splits_nest_and_rects_halve() {
        let mut l = two_notes();
        l.split(Axis::Row);
        l.split(Axis::Column);
        let r = l.rects();
        assert_eq!(r.len(), 3);
        let by = |id| r.iter().find(|(p, _)| *p == id).unwrap().1;
        assert_eq!(by(0).w, 0.5);
        assert_eq!((by(1).h, by(2).h), (0.5, 0.5));
        assert_eq!(by(2).y, 0.5);
        assert_eq!(l.focused, 2);
    }

    #[test]
    fn focus_moves_by_geometry() {
        let mut l = two_notes();
        l.split(Axis::Row); // 0 | 1
        l.split(Axis::Column); // 0 | (1 over 2)
        l.move_focus(Dir::Up);
        assert_eq!(l.focused, 1);
        l.move_focus(Dir::Down);
        assert_eq!(l.focused, 2);
        l.move_focus(Dir::Left);
        assert_eq!(l.focused, 0);
        l.move_focus(Dir::Left);
        assert_eq!(l.focused, 0, "no pane further left");
        l.move_focus(Dir::Right);
        assert!([1, 2].contains(&l.focused));
    }

    #[test]
    fn closing_a_pane_focuses_its_neighbor() {
        let mut l = two_notes();
        l.split(Axis::Row);
        l.split(Axis::Column);
        assert!(l.close_tab());
        assert_eq!(l.focused, 1);
        assert_eq!(l.panes.len(), 2);
    }

    #[test]
    fn a_rename_moves_the_note_and_the_notes_in_a_folder_only() {
        assert_eq!(renamed("a.md", "a.md", "b.md").as_deref(), Some("b.md"));
        assert_eq!(renamed("d/x.md", "d", "e").as_deref(), Some("e/x.md"));
        assert_eq!(renamed("dx/x.md", "d", "e"), None);
        assert_eq!(renamed("d.md", "d", "e"), None);
        assert_eq!(renamed("x.md", "a.md", "b.md"), None);
    }

    #[test]
    fn rename_and_delete_follow_the_tabs() {
        let mut l = Layout::default();
        l.open("dir/a.md");
        l.open("b.md");
        l.rename_path("dir", "other");
        assert_eq!(l.focused_pane().tabs, ["other/a.md", "b.md"]);
        l.rename_path("b.md", "c.md");
        assert_eq!(l.current(), Some("c.md"));
        l.remove_path("c.md");
        assert_eq!(l.current(), Some("other/a.md"));
        l.remove_path("other");
        assert_eq!(l.current(), None);
        assert!(l.is_valid());
    }

    #[test]
    fn json_round_trip_and_broken_layouts() {
        let mut l = two_notes();
        l.split(Axis::Column);
        let back: Layout = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        assert!(back.is_valid());
        let mut bad = l.clone();
        bad.focused = 99;
        assert!(!bad.is_valid());
        let mut bad = l.clone();
        bad.panes[0].active = 5;
        assert!(!bad.is_valid());
        let mut bad = l;
        bad.panes.pop();
        assert!(!bad.is_valid());
    }

    #[test]
    fn a_move_onto_an_open_tab_leaves_one_tab() {
        let mut l = Layout::default();
        l.open("a.md");
        l.open("b.md");
        l.open("c.md");
        l.focus_tab(l.focused, 0);
        l.rename_path("a.md", "b.md");
        assert_eq!(l.focused_pane().tabs, ["b.md", "c.md"]);
        assert_eq!(l.current(), Some("b.md"));
        l.focus_tab(l.focused, 1);
        l.rename_path("b.md", "c.md");
        assert_eq!(l.focused_pane().tabs, ["c.md"]);
        assert_eq!(l.current(), Some("c.md"));
        assert!(l.is_valid());
    }

    #[test]
    fn close_others_left_right_and_all() {
        let mut l = Layout::default();
        for name in ["a.md", "b.md", "c.md", "d.md"] {
            l.open(name);
        }
        let id = l.focused;
        l.focus_tab(id, 2);

        l.close_left(id, "b.md");
        assert_eq!(l.focused_pane().tabs, ["b.md", "c.md", "d.md"]);
        assert_eq!(l.current(), Some("c.md"));

        l.close_right(id, "c.md");
        assert_eq!(l.focused_pane().tabs, ["b.md", "c.md"]);
        assert_eq!(l.current(), Some("c.md"));

        l.open("e.md");
        l.close_others(id, "c.md");
        assert_eq!(l.focused_pane().tabs, ["c.md"]);
        assert_eq!(l.current(), Some("c.md"));

        assert!(!l.close_all(id));
        assert!(l.focused_pane().tabs.is_empty());
        assert!(l.is_valid());

        l.open("a.md");
        l.split(Axis::Column);
        let split_id = l.focused;
        l.open("b.md");
        assert!(l.close_all(split_id));
        assert_eq!(l.panes.len(), 1);
        assert!(l.is_valid());
    }
}
