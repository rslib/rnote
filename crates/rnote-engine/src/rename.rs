//! Rename: one move and the link updates in other notes, as one group with a journal entry.

use rnote_core::Resolution;

use crate::history::{Journal, JournalNote, JournalState, Kind, State};
use crate::rules::Action;
use crate::vault;
use crate::write::{Vault, Who};
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Renamed {
    pub group: i64,
    /// Notes whose links now name the new path.
    pub updated: Vec<String>,
    /// Notes that changed while the rename ran, so their links still name the old path.
    pub stale: Vec<String>,
}

/// The link target to write for a link `orig` that pointed at the file now at `new`.
/// A target with a folder gets the new full path; a bare name gets the new name,
/// or the full path when that name would match another file.
fn new_target(orig: &str, new: &str, name_taken: bool) -> String {
    let keep_md = rnote_core::strip_md(orig).len() < orig.len();
    let path = if vault::is_note(new) && !keep_md {
        rnote_core::strip_md(new)
    } else {
        new
    };
    let lead = if orig.starts_with('/') { "/" } else { "" };
    if orig.contains('/') || name_taken {
        format!("{lead}{path}")
    } else {
        path.rsplit('/').next().unwrap_or(path).to_string()
    }
}

/// A note path with its text before and after a rename.
type Relink = (String, Vec<u8>, Vec<u8>);

impl Vault {
    /// The text of each note whose links point at `old`, before and after the rename.
    /// Paths are where each note will be after the move.
    fn link_updates(&self, old: &str, new: &str) -> Result<Vec<Relink>> {
        let new_name = rnote_core::name_key(&rnote_core::note_key(new)).to_string();
        let name_taken = self.index.named(&new_name)?.iter().any(|p| p != old);
        let mut out = Vec::new();
        for src in self.index.linking_notes(old)? {
            let Some(d) = self.read_disk(&src)? else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&d.bytes) else {
                continue;
            };
            let note = rnote_core::parse(text);
            let mut edits = Vec::new();
            for l in note.links.iter().filter(|l| !l.target.is_empty()) {
                let to_old = match self.index.resolve(&l.target)? {
                    Resolution::Found(p) | Resolution::Ambiguous { path: p, .. } => p == old,
                    Resolution::Missing => false,
                };
                if to_old {
                    edits.push((
                        l.target_range.clone(),
                        new_target(&l.target, new, name_taken),
                    ));
                }
            }
            if edits.is_empty() {
                continue;
            }
            let mut after = text.to_string();
            for (r, t) in edits.into_iter().rev() {
                after.replace_range(r, &t);
            }
            let at = if src == old { new.to_string() } else { src };
            out.push((at, d.bytes, after.into_bytes()));
        }
        Ok(out)
    }

    /// Renames a file and updates every wiki link to it in other notes.
    pub fn rename(&self, old: &str, new: &str, who: &Who) -> Result<Renamed> {
        who.check(&self.rules, old, Action::Rename)?;
        who.check(&self.rules, new, Action::Rename)?;
        if old == new {
            return Err(Error::Bad("the new path is the old path".into()));
        }
        self.full(old)?;
        self.full(new)?;
        let out = {
            let _w = self.lock();
            let updates = self.link_updates(old, new)?;
            let group = self.history.new_group()?;
            let mut notes = Vec::new();
            for (path, before, after) in &updates {
                self.snap(after)?;
                notes.push(JournalNote {
                    path: path.clone(),
                    before: rnote_core::hash(before),
                    after: rnote_core::hash(after),
                });
            }
            self.history.journal_begin(&Journal {
                group,
                old: old.to_string(),
                new: new.to_string(),
                notes,
                state: JournalState::Running,
            })?;
            if let Err(e) = self.do_move(old, new, None, Some(group), who) {
                self.history.journal_set(group, JournalState::Aborted)?;
                return Err(e);
            }
            let mut r = Renamed {
                group,
                updated: Vec::new(),
                stale: Vec::new(),
            };
            for (path, before, after) in &updates {
                match self.do_write(path, rnote_core::hash(before), after, Some(group), who) {
                    Ok(_) => r.updated.push(path.clone()),
                    Err(Error::Conflict(_) | Error::NotFound(_)) => r.stale.push(path.clone()),
                    Err(e) => return Err(e),
                }
            }
            self.history.journal_set(group, JournalState::Done)?;
            r
        };
        let _ = self.prune();
        Ok(out)
    }

    /// Finishes or aborts each rename a crash left running. Runs after pending recovery.
    pub(crate) fn recover_renames(&self) -> Result<Vec<String>> {
        let mut touched = Vec::new();
        let who = Who::app();
        for j in self.history.journal_running()? {
            let moved = self
                .history
                .group(j.group)?
                .into_iter()
                .any(|r| r.kind == Kind::Move && r.state == State::Done);
            if !moved {
                self.history.journal_set(j.group, JournalState::Aborted)?;
                continue;
            }
            for n in &j.notes {
                let Some(cur) = self.read_disk(&n.path)? else {
                    continue;
                };
                if cur.hash != n.before {
                    continue;
                }
                let Ok(after) = self.store.get(&n.after) else {
                    continue;
                };
                match self.do_write(&n.path, n.before, &after, Some(j.group), &who) {
                    Ok(_) => touched.push(n.path.clone()),
                    Err(Error::Conflict(_) | Error::NotFound(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            self.history.journal_set(j.group, JournalState::Done)?;
        }
        Ok(touched)
    }
}

#[cfg(test)]
mod tests {
    use super::new_target;

    #[test]
    fn new_targets_keep_the_link_form() {
        assert_eq!(new_target("Note", "A/New.md", false), "New");
        assert_eq!(new_target("note.md", "A/New.md", false), "New.md");
        assert_eq!(new_target("Old/Note", "A/New.md", false), "A/New");
        assert_eq!(new_target("/Old/Note", "A/New.md", false), "/A/New");
        assert_eq!(new_target("Note", "A/New.md", true), "A/New");
        assert_eq!(new_target("fig.png", "img/fig2.png", false), "fig2.png");
    }
}
