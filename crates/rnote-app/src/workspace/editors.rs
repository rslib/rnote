//! Which editor belongs to which tab, and how editors follow moves and deletes.
//! Generic over the view so the rules test without a window.

use std::collections::{HashMap, HashSet};

use gpui_kit::Subscription;

use super::layout::{PaneId, renamed};
use crate::vault::PathChange;

/// An editor is per pane and note, so a note in two panes has two carets and two scroll spots.
pub type EdKey = (PaneId, String);

pub struct Ed<V> {
    /// Where the editor is now; a rename moves it.
    pub key: EdKey,
    /// The path where its last save found no note. It keeps its edit until a move
    /// tells where the note went, or the user drops it at quit.
    pub gone: Option<String>,
    /// Its note was deleted, or a move put another note at its path. Its draft stays
    /// until quit, but it never saves, follows a move or opens for another note.
    pub orphan: bool,
    pub view: V,
    pub _subs: Vec<Subscription>,
}

impl<V> Ed<V> {
    pub fn new(key: EdKey, view: V, subs: Vec<Subscription>) -> Ed<V> {
        Ed {
            key,
            gone: None,
            orphan: false,
            view,
            _subs: subs,
        }
    }
}

pub struct Editors<V> {
    /// The editor of each open tab that has been shown.
    pub open: HashMap<EdKey, Ed<V>>,
    /// Editors of closed tabs, and of deleted notes, that may still hold edits.
    pub retiring: Vec<Ed<V>>,
    /// Tabs whose save is late or failed; they show a dot.
    pub late: HashSet<EdKey>,
    /// Tabs whose edits wait on a conflict; they show the banner.
    pub stuck: HashSet<EdKey>,
    /// The conflict that each banner shows, by its index in `conflicts()`.
    pub shown: HashMap<EdKey, usize>,
}

impl<V> Default for Editors<V> {
    fn default() -> Self {
        Editors {
            open: HashMap::new(),
            retiring: Vec::new(),
            late: HashSet::new(),
            stuck: HashSet::new(),
            shown: HashMap::new(),
        }
    }
}

impl<V: Clone> Editors<V> {
    /// Moves the editor of `k` to the retiring list. With `orphan` its draft no
    /// longer belongs to the note at its path.
    pub fn retire(&mut self, k: &EdKey, orphan: bool) {
        self.late.remove(k);
        self.stuck.remove(k);
        self.shown.remove(k);
        if let Some(mut ed) = self.open.remove(k) {
            ed.orphan |= orphan;
            self.retiring.push(ed);
        }
    }

    /// Plays the moves and deletes in record order: editors follow their note, and an
    /// editor of a deleted or replaced note retires as an orphan. Gives the editors
    /// whose save found no note and that a move has since sent somewhere else.
    pub fn follow(&mut self, changes: Vec<PathChange>) -> Vec<V> {
        for c in changes {
            match c {
                PathChange::Deleted(path) => self.deleted(&path),
                PathChange::Moved(from, to) => self.moved(&from, &to),
            }
        }
        self.open
            .values_mut()
            .chain(&mut self.retiring)
            .filter(|ed| !ed.orphan && ed.gone.as_ref().is_some_and(|g| *g != ed.key.1))
            .map(|ed| {
                ed.gone = None;
                ed.view.clone()
            })
            .collect()
    }

    fn deleted(&mut self, path: &str) {
        let dir = format!("{path}/");
        let hit = |p: &str| p == path || p.starts_with(&dir);
        let keys: Vec<EdKey> = self.open.keys().filter(|k| hit(&k.1)).cloned().collect();
        for k in keys {
            self.retire(&k, true);
        }
        for ed in &mut self.retiring {
            if hit(&ed.key.1) {
                ed.orphan = true;
            }
        }
    }

    fn moved(&mut self, from: &str, to: &str) {
        let mut keys: Vec<(EdKey, EdKey)> = self
            .open
            .keys()
            .filter_map(|k| Some((k.clone(), (k.0, renamed(&k.1, from, to)?))))
            .collect();
        keys.sort();
        let mut moving = Vec::with_capacity(keys.len());
        for (k, nk) in keys {
            if let Some(ed) = self.open.remove(&k) {
                let marks = (
                    self.late.remove(&k),
                    self.stuck.remove(&k),
                    self.shown.remove(&k),
                );
                moving.push((nk, ed, marks));
            }
        }
        for (nk, mut ed, (late, stuck, shown)) in moving {
            // A note already open at the new path was replaced: keep its draft apart.
            self.retire(&nk, true);
            if late {
                self.late.insert(nk.clone());
            }
            if stuck {
                self.stuck.insert(nk.clone());
            }
            if let Some(i) = shown {
                self.shown.insert(nk.clone(), i);
            }
            ed.key = nk.clone();
            self.open.insert(nk, ed);
        }
        for ed in self.retiring.iter_mut().filter(|ed| !ed.orphan) {
            if let Some(path) = renamed(&ed.key.1, from, to) {
                ed.key.1 = path;
            } else if ed.key.1 == to {
                ed.orphan = true;
            }
        }
    }

    /// The tab of `view`, when it is the editor of an open tab.
    pub fn open_key(&self, view: &V) -> Option<EdKey>
    where
        V: PartialEq,
    {
        self.open
            .values()
            .find(|ed| ed.view == *view)
            .map(|ed| ed.key.clone())
    }

    /// The retiring editor of `path` that can open again for its note, if any.
    pub fn revivable(&self, path: &str) -> Option<usize> {
        self.retiring
            .iter()
            .position(|ed| !ed.orphan && ed.key.1 == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(pane: PaneId, p: &str) -> EdKey {
        (pane, p.to_string())
    }

    fn eds(open: &[(PaneId, &str, u32)]) -> Editors<u32> {
        let mut e = Editors::default();
        for &(pane, p, v) in open {
            e.open
                .insert(key(pane, p), Ed::new(key(pane, p), v, Vec::new()));
        }
        e
    }

    fn at(e: &Editors<u32>, pane: PaneId, p: &str) -> Option<u32> {
        e.open.get(&key(pane, p)).map(|ed| ed.view)
    }

    fn orphans(e: &Editors<u32>) -> Vec<(u32, String)> {
        e.retiring
            .iter()
            .filter(|ed| ed.orphan)
            .map(|ed| (ed.view, ed.key.1.clone()))
            .collect()
    }

    #[test]
    fn a_delete_then_a_move_onto_its_path_keeps_both_editors() {
        // A.md is editor 1, B.md (with a draft) is editor 2, in one pane.
        let mut e = eds(&[(0, "A.md", 1), (0, "B.md", 2)]);
        e.stuck.insert(key(0, "B.md"));
        e.follow(vec![
            PathChange::Deleted("B.md".into()),
            PathChange::Moved("A.md".into(), "B.md".into()),
        ]);
        assert_eq!(at(&e, 0, "B.md"), Some(1), "A's editor follows its note");
        assert_eq!(orphans(&e), [(2, "B.md".to_string())], "B's draft stays");
        assert!(!e.stuck.contains(&key(0, "B.md")), "A's tab is not stuck");
        assert_eq!(e.revivable("B.md"), None, "the draft never opens for A");
    }

    #[test]
    fn a_move_onto_an_open_editor_retires_that_editor() {
        let mut e = eds(&[(0, "A.md", 1), (0, "B.md", 2), (1, "B.md", 3)]);
        e.follow(vec![PathChange::Moved("A.md".into(), "B.md".into())]);
        assert_eq!(at(&e, 0, "B.md"), Some(1));
        assert_eq!(at(&e, 1, "B.md"), Some(3), "another pane keeps its editor");
        assert_eq!(orphans(&e), [(2, "B.md".to_string())]);
    }

    #[test]
    fn a_moved_editor_keeps_its_marks_over_a_replaced_one() {
        let mut e = eds(&[(0, "A.md", 1), (0, "B.md", 2)]);
        e.late.insert(key(0, "A.md"));
        e.stuck.insert(key(0, "A.md"));
        e.shown.insert(key(0, "A.md"), 2);
        e.shown.insert(key(0, "B.md"), 5);
        e.follow(vec![PathChange::Moved("A.md".into(), "B.md".into())]);
        assert_eq!(at(&e, 0, "B.md"), Some(1));
        assert!(e.late.contains(&key(0, "B.md")));
        assert!(e.stuck.contains(&key(0, "B.md")));
        assert_eq!(e.shown.get(&key(0, "B.md")), Some(&2));
        assert!(!e.late.contains(&key(0, "A.md")) && !e.shown.contains_key(&key(0, "A.md")));
    }

    #[test]
    fn a_closing_editor_has_no_tab_key() {
        let mut e = eds(&[(0, "A.md", 1), (0, "B.md", 2)]);
        e.retire(&key(0, "B.md"), false);
        assert_eq!(e.open_key(&1), Some(key(0, "A.md")));
        assert_eq!(e.open_key(&2), None, "a retiring editor marks no tab");
    }

    #[test]
    fn a_closed_draft_follows_a_move_and_retires_on_a_delete() {
        let mut e = eds(&[(0, "A.md", 1), (0, "C.md", 3)]);
        e.retire(&key(0, "A.md"), false);
        e.retire(&key(0, "C.md"), false);
        e.follow(vec![PathChange::Moved("A.md".into(), "B.md".into())]);
        assert_eq!(e.revivable("B.md"), Some(0), "it follows its note");
        e.follow(vec![PathChange::Deleted("B.md".into())]);
        assert_eq!(e.revivable("B.md"), None);
        e.follow(vec![PathChange::Moved("X.md".into(), "C.md".into())]);
        assert_eq!(e.revivable("C.md"), None, "another note took its path");
        e.follow(vec![PathChange::Moved("B.md".into(), "D.md".into())]);
        assert_eq!(
            orphans(&e),
            [(1, "B.md".to_string()), (3, "C.md".to_string())],
            "an orphan never moves"
        );
    }

    #[test]
    fn a_gone_save_goes_again_once_a_move_names_the_new_path() {
        let mut e = eds(&[(0, "A.md", 1), (0, "B.md", 2)]);
        for k in ["A.md", "B.md"] {
            e.open.get_mut(&key(0, k)).unwrap().gone = Some(k.to_string());
        }
        assert!(e.follow(Vec::new()).is_empty());
        let found = e.follow(vec![
            PathChange::Moved("A.md".into(), "A2.md".into()),
            PathChange::Deleted("B.md".into()),
        ]);
        assert_eq!(found, [1], "a deleted note's draft does not save");
    }
}
