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

impl Trail {
    /// No note twice in a row, and no step to the note on screen.
    fn clean(&mut self) {
        for list in [&mut self.back, &mut self.forward] {
            list.dedup();
            while list.last().is_some() && list.last() == self.shown.as_ref() {
                list.pop();
            }
        }
    }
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
            t.clean();
        }
    }

    pub fn can_walk(&self, id: PaneId, way: Walk) -> bool {
        self.0.get(&id).is_some_and(|t| match way {
            Walk::Back => !t.back.is_empty(),
            Walk::Forward => !t.forward.is_empty(),
        })
    }

    /// Takes one step `way` in pane `id` and gives the note to show there, which
    /// counts as shown. Notes that `keep` refuses on the way are forgotten. None, with
    /// the trail as it was but for those notes and the note on screen, when nothing is
    /// that way.
    pub fn walk(&mut self, id: PaneId, way: Walk, keep: impl Fn(&str) -> bool) -> Option<String> {
        let t = self.0.get_mut(&id)?;
        let (from, to) = match way {
            Walk::Back => (&mut t.back, &mut t.forward),
            Walk::Forward => (&mut t.forward, &mut t.back),
        };
        let next = loop {
            let p = from.pop()?;
            if t.shown.as_deref() != Some(p.as_str()) && keep(&p) {
                break p;
            }
        };
        to.extend(t.shown.replace(next.clone()));
        t.clean();
        Some(next)
    }

    /// A note moved: every trail names it by its new path.
    pub fn rename(&mut self, from: &str, to: &str) {
        self.each_path(|p| {
            if let Some(n) = super::layout::renamed(p, from, to) {
                *p = n;
            }
        });
        self.0.values_mut().for_each(Trail::clean);
    }

    /// A note or folder went: every trail forgets it, and a step that would show the
    /// same note twice in a row goes.
    pub fn remove(&mut self, path: &str) {
        let gone = |p: &String| p == path || p.starts_with(&format!("{path}/"));
        for t in self.0.values_mut() {
            for list in [&mut t.back, &mut t.forward] {
                list.retain(|p| !gone(p));
            }
            if t.shown.as_ref().is_some_and(gone) {
                t.shown = None;
            }
            t.clean();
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
        assert_eq!(h.walk(id, Walk::Back, |_| true).as_deref(), Some("b.md"));
        assert_eq!(h.walk(id, Walk::Back, |_| true).as_deref(), Some("a.md"));
        assert_eq!(h.walk(id, Walk::Back, |_| true), None);
        assert_eq!(h.walk(id, Walk::Forward, |_| true).as_deref(), Some("b.md"));
        // The window shows the note the walk gave; a new note forgets the notes ahead.
        l.select_tab(2);
        h.track(&l);
        shown(&mut l, &mut h, "d.md");
        assert_eq!(h.walk(id, Walk::Forward, |_| true), None);
        assert_eq!(h.walk(id, Walk::Back, |_| true).as_deref(), Some("b.md"));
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
        assert_eq!(
            h.walk(id, Walk::Back, |_| true).as_deref(),
            Some("Docs/b.md")
        );
        assert_eq!(
            h.walk(id, Walk::Back, |_| true),
            None,
            "b twice in a row is one step"
        );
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

    #[test]
    fn a_walk_past_only_gone_notes_leaves_the_trail_as_it_was() {
        let (mut l, mut h) = (Layout::default(), History::default());
        for p in ["a.md", "gone.md", "c.md"] {
            shown(&mut l, &mut h, p);
        }
        let id = l.focused;
        let keep = |p: &str| p != "gone.md";
        assert_eq!(
            h.walk(id, Walk::Back, keep).as_deref(),
            Some("a.md"),
            "gone is skipped"
        );
        assert_eq!(h.walk(id, Walk::Back, keep), None);
        assert_eq!(h.walk(id, Walk::Forward, keep).as_deref(), Some("c.md"));
        // Only gone notes behind: nothing moves, and c stays the note on screen.
        let (mut l, mut h) = (Layout::default(), History::default());
        for p in ["gone.md", "c.md"] {
            shown(&mut l, &mut h, p);
        }
        let id = l.focused;
        assert_eq!(h.walk(id, Walk::Back, keep), None);
        assert_eq!(
            h.walk(id, Walk::Forward, keep),
            None,
            "c is not ahead of itself"
        );
        shown(&mut l, &mut h, "d.md");
        assert_eq!(h.walk(id, Walk::Back, keep).as_deref(), Some("c.md"));
        // A skip that lands on the note on screen walks on past it.
        let (mut l, mut h) = (Layout::default(), History::default());
        for p in ["x.md", "a.md", "gone.md", "a.md"] {
            shown(&mut l, &mut h, p);
        }
        let id = l.focused;
        assert_eq!(h.walk(id, Walk::Back, keep).as_deref(), Some("x.md"));
    }

    #[test]
    fn a_deleted_note_on_screen_leaves_no_step_to_the_tab_that_takes_its_place() {
        let (mut l, mut h) = (Layout::default(), History::default());
        for p in ["a.md", "b.md", "c.md"] {
            shown(&mut l, &mut h, p);
        }
        h.remove("c.md");
        l.remove_path("c.md");
        h.track(&l);
        let id = l.focused;
        assert_eq!(l.current(), Some("b.md"));
        assert_eq!(
            h.walk(id, Walk::Back, |_| true).as_deref(),
            Some("a.md"),
            "not b again"
        );
        // A rename onto the note on screen leaves no step to it either.
        let (mut l, mut h) = (Layout::default(), History::default());
        for p in ["a.md", "b.md"] {
            shown(&mut l, &mut h, p);
        }
        h.rename("a.md", "b.md");
        assert_eq!(h.walk(l.focused, Walk::Back, |_| true), None);
    }
}
