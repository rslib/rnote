//! Rename: one move and the link updates in other notes, as one group with a journal entry.

use std::collections::HashSet;

use rnote_core::Resolution;

use crate::history::{Journal, JournalNote, JournalState, Kind, State, Writer};
use crate::rules::Action;
use crate::vault;
use crate::write::{Vault, Who};
use crate::{Error, Result};

/// Characters a wiki link cannot carry in a file name, as in Obsidian.
const LINK_RESERVED: &[char] = &['#', '|', '[', ']', '^'];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Renamed {
    pub group: i64,
    /// Notes whose links now name the new path.
    pub updated: Vec<String>,
    /// Notes whose links still name the old path: they changed while the rename
    /// ran, or a folder rule keeps the agent from editing them.
    pub stale: Vec<String>,
}

/// What recovery did with running renames.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Replayed {
    pub relinked: Vec<String>,
    /// Notes whose new text was not in the store, so their links stay old.
    pub missing: Vec<String>,
}

/// The link target to write for a link `orig` that pointed at the file now at
/// `new`: the new name, or with `full` the new path, in the form `orig` used.
fn new_target(orig: &str, new: &str, full: bool) -> String {
    let keep_md = rnote_core::strip_md(orig).len() < orig.len();
    let path = if vault::is_note(new) && !keep_md {
        rnote_core::strip_md(new)
    } else {
        new
    };
    let lead = if orig.starts_with('/') { "/" } else { "" };
    if orig.contains('/') || full {
        format!("{lead}{path}")
    } else {
        path.rsplit('/').next().unwrap_or(path).to_string()
    }
}

/// A note path with its text before and after a rename.
type Relink = (String, Vec<u8>, Vec<u8>);

impl Vault {
    /// True when `target` will resolve to `new` once `old` is moved there.
    fn resolves_to(&self, target: &str, old: &str, new: &str) -> Result<bool> {
        let key = rnote_core::link_key(target);
        let mut found: Vec<String> = self
            .index
            .named(rnote_core::name_key(&key))?
            .into_iter()
            .filter(|p| p != old && rnote_core::link_matches(&key, p))
            .collect();
        if rnote_core::link_matches(&key, new) {
            found.push(new.to_string());
        }
        found.sort();
        let refs: Vec<&str> = found.iter().map(String::as_str).collect();
        Ok(match rnote_core::pick(target, &refs) {
            Resolution::Found(p) | Resolution::Ambiguous { path: p, .. } => p == new,
            Resolution::Missing => false,
        })
    }

    fn target_for(&self, orig: &str, old: &str, new: &str) -> Result<String> {
        let short = new_target(orig, new, false);
        if self.resolves_to(&short, old, new)? {
            return Ok(short);
        }
        Ok(new_target(orig, new, true))
    }

    /// Takes in files that changed on disk since the index last saw them, so a
    /// link the watch has not reported yet still gets its update.
    fn refresh(&self) -> Result<()> {
        let rows = self.index.files()?;
        let mut seen = HashSet::new();
        for e in vault::walk(&self.root) {
            let same = rows
                .get(&e.path)
                .is_some_and(|r| r.size == e.meta.size && r.mtime_ns == e.meta.mtime_ns);
            if !same {
                self.observe_locked(&e.path)?;
            }
            seen.insert(e.path);
        }
        for p in rows.keys().filter(|p| !seen.contains(*p)) {
            self.observe_locked(p)?;
        }
        Ok(())
    }

    /// The text of each note whose links point at `old`, before and after the rename.
    /// Paths are where each note will be after the move.
    fn link_updates(&self, old: &str, new: &str) -> Result<Vec<Relink>> {
        let mut out = Vec::new();
        for src in self.index.linking_notes(old)? {
            let Some(d) = self.read_exact(&src)? else {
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
                        self.target_for(&l.target, old, new)?,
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
        let name = new.rsplit('/').next().unwrap_or(new);
        if name.contains(LINK_RESERVED) {
            return Err(Error::Bad(format!(
                "{new}: a file name with # | [ ] or ^ cannot be linked"
            )));
        }
        self.full(old)?;
        self.full(new)?;
        let out = {
            let _w = self.lock();
            self.refresh()?;
            let sidecar_move = if rnote_pdf::is_pdf_path(old) && rnote_pdf::is_pdf_path(new) {
                let old_side = rnote_pdf::sidecar_path(old);
                if self.exists_exact(&old_side)? {
                    let new_side = rnote_pdf::sidecar_path(new);
                    who.check(&self.rules, &old_side, Action::Rename)?;
                    who.check(&self.rules, &new_side, Action::Rename)?;
                    self.full(&old_side)?;
                    self.full(&new_side)?;
                    let side_case_only =
                        old_side != new_side && old_side.to_lowercase() == new_side.to_lowercase();
                    if let Some(other) =
                        self.clash(&new_side, side_case_only.then_some(old_side.as_str()))?
                    {
                        return Err(Error::Conflict(format!(
                            "{new_side}: {other} already exists"
                        )));
                    }
                    Some((old_side, new_side))
                } else {
                    None
                }
            } else {
                None
            };
            let mut stale = Vec::new();
            let mut updates = Vec::new();
            for u in self.link_updates(old, new)? {
                let at = if u.0 == new { old } else { u.0.as_str() };
                if who.allowed(&self.rules, at, Action::Edit)? {
                    updates.push(u);
                } else {
                    stale.push(u.0);
                }
            }
            let group = self.history.new_group()?;
            let mut notes = Vec::new();
            for (path, before, after) in &updates {
                notes.push(JournalNote {
                    path: path.clone(),
                    before: rnote_core::hash(before),
                    after: self.keep(after)?,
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
                // A move record still pending means the file may have moved;
                // recovery settles it and then this journal.
                let pending = self
                    .history
                    .group(group)?
                    .iter()
                    .any(|r| r.state == State::Pending);
                if !pending {
                    self.history.journal_set(group, JournalState::Aborted)?;
                }
                return Err(e);
            }
            self.rename_suggestions(old, new);
            if let Some((old_side, new_side)) = &sidecar_move {
                self.do_move(old_side, new_side, None, Some(group), who)?;
                self.rename_suggestions(old_side, new_side);
            }
            let mut r = Renamed {
                group,
                updated: Vec::new(),
                stale,
            };
            for (path, before, after) in &updates {
                match self.do_write(
                    path,
                    rnote_core::hash(before),
                    after,
                    false,
                    Some(group),
                    who,
                ) {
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

    /// Finishes or aborts each rename a crash left running. Runs after pending
    /// recovery, with the writer and reason of the rename's move record.
    pub(crate) fn recover_renames(&self) -> Result<Replayed> {
        let mut rep = Replayed::default();
        for j in self.history.journal_running()? {
            let recs = self.history.group(j.group)?;
            let Some(mv) = recs
                .iter()
                .find(|r| r.kind == Kind::Move && r.state == State::Done)
            else {
                self.history.journal_set(j.group, JournalState::Aborted)?;
                continue;
            };
            let who = Who {
                writer: Writer::from_label(&mv.writer),
                reason: mv.reason.clone(),
            };
            for n in &j.notes {
                let written = recs
                    .iter()
                    .any(|r| r.kind == Kind::Write && r.state == State::Done && r.path == n.path);
                if written {
                    continue;
                }
                let Some(cur) = self.read_exact(&n.path)? else {
                    continue;
                };
                if cur.hash != n.before {
                    continue;
                }
                let Ok(after) = self.store.get(&n.after) else {
                    rep.missing.push(n.path.clone());
                    continue;
                };
                match self.do_write(&n.path, n.before, &after, false, Some(j.group), &who) {
                    Ok(_) => rep.relinked.push(n.path.clone()),
                    Err(Error::Conflict(_) | Error::NotFound(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            self.history.journal_set(j.group, JournalState::Done)?;
        }
        Ok(rep)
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
