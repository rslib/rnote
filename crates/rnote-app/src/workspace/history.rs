//! Back and forward: the notes each pane showed, in order.

use std::collections::HashMap;

use super::layout::{Layout, PaneId};

/// The most notes one pane remembers behind it.
const MAX_BACK: usize = 50;

/// One pane's notes before and after the one it shows.
#[derive(Debug, Default, Clone, PartialEq)]
struct Trail {
    back: Vec<String>,
    forward: Vec<String>,
    /// The note the pane showed at the last `track`.
    shown: Option<String>,
}

/// The trails of a window's panes, by pane.
#[derive(Debug, Default)]
pub struct History(HashMap<PaneId, Trail>);

/// Which way to walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Walk {
    Back,
    Forward,
}

impl History {
    /// Notes what each pane of `layout` shows now: a pane that shows another note than
    /// before puts the old one behind it and forgets the notes ahead.
    pub fn track(&mut self, layout: &Layout) {
        self.0.retain(|id, _| layout.pane(*id).is_some());
        for p in &layout.panes {
            let now = p.tabs.get(p.active).cloned();
            let t = self.0.entry(p.id).or_default();
            if t.shown == now {
                continue;
            }
            if let Some(old) = t.shown.take() {
                t.back.push(old);
                if t.back.len() > MAX_BACK {
                    t.back.remove(0);
                }
                t.forward.clear();
            }
            t.shown = now;
        }
    }

    /// Takes one step `way` in pane `id` and gives the note to show there, which
    /// counts as shown. None when nothing is that way.
    pub fn walk(&mut self, id: PaneId, way: Walk) -> Option<String> {
        let t = self.0.get_mut(&id)?;
        let (from, to) = match way {
            Walk::Back => (&mut t.back, &mut t.forward),
            Walk::Forward => (&mut t.forward, &mut t.back),
        };
        let next = from.pop()?;
        to.extend(t.shown.replace(next.clone()));
        Some(next)
    }

    /// A note moved: every trail names it by its new path.
    pub fn rename(&mut self, from: &str, to: &str) {
        self.each_path(|p| {
            if let Some(n) = super::layout::renamed(p, from, to) {
                *p = n;
            }
        });
    }

    /// A note or folder went: every trail forgets it, and a step that would show the
    /// same note twice in a row goes.
    pub fn remove(&mut self, path: &str) {
        let gone = |p: &String| p == path || p.starts_with(&format!("{path}/"));
        for t in self.0.values_mut() {
            for list in [&mut t.back, &mut t.forward] {
                list.retain(|p| !gone(p));
                list.dedup();
            }
            if t.shown.as_ref().is_some_and(gone) {
                t.shown = None;
            }
            if t.back.last() == t.shown.as_ref() {
                t.back.pop();
            }
            if t.forward.last() == t.shown.as_ref() {
                t.forward.pop();
            }
        }
    }

    fn each_path(&mut self, mut f: impl FnMut(&mut String)) {
        for t in self.0.values_mut() {
            t.back
                .iter_mut()
                .chain(&mut t.forward)
                .chain(&mut t.shown)
                .for_each(&mut f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(l: &mut Layout, h: &mut History, path: &str) {
        l.open(path);
        h.track(l);
    }

    #[test]
    fn back_and_forward_walk_the_notes_a_pane_showed() {
        let (mut l, mut h) = (Layout::default(), History::default());
        for p in ["a.md", "b.md", "c.md"] {
            shown(&mut l, &mut h, p);
        }
        let id = l.focused;
        assert_eq!(h.walk(id, Walk::Back).as_deref(), Some("b.md"));
        assert_eq!(h.walk(id, Walk::Back).as_deref(), Some("a.md"));
        assert_eq!(h.walk(id, Walk::Back), None);
        assert_eq!(h.walk(id, Walk::Forward).as_deref(), Some("b.md"));
        // The window shows the note the walk gave; a new note forgets the notes ahead.
        l.select_tab(2);
        h.track(&l);
        shown(&mut l, &mut h, "d.md");
        assert_eq!(h.walk(id, Walk::Forward), None);
        assert_eq!(h.walk(id, Walk::Back).as_deref(), Some("b.md"));
    }

    #[test]
    fn a_trail_follows_a_rename_and_forgets_a_delete() {
        let (mut l, mut h) = (Layout::default(), History::default());
        for p in ["a.md", "b.md", "a2.md", "b.md", "c.md"] {
            shown(&mut l, &mut h, p);
        }
        h.rename("b.md", "Docs/b.md");
        h.remove("a2.md");
        h.remove("a.md");
        let id = l.focused;
        assert_eq!(h.walk(id, Walk::Back).as_deref(), Some("Docs/b.md"));
        assert_eq!(h.walk(id, Walk::Back), None, "b twice in a row is one step");
    }

    #[test]
    fn a_closed_pane_drops_its_trail() {
        let (mut l, mut h) = (Layout::default(), History::default());
        shown(&mut l, &mut h, "a.md");
        l.split(super::super::layout::Axis::Row);
        shown(&mut l, &mut h, "b.md");
        assert_eq!(h.0.len(), 2);
        l.close_tab();
        h.track(&l);
        assert_eq!(l.panes.len(), 1);
        assert_eq!(h.0.len(), 1);
    }
}
