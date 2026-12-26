//! Rename: one move and the link updates in other notes, as one group with a journal entry.

use std::collections::HashSet;

use rnote_client::proto::SuggestedAct;
use rnote_client::script::ChangeAction;
use rnote_core::Resolution;

use crate::history::{Journal, JournalNote, JournalState, Kind, State, Writer};
use crate::rules::{Judged, Ruling};
use crate::vault;
use crate::write::seal::regular;
use crate::write::{Answer, Card, Outcome, Vault, Who};
use crate::{Error, Result};

/// Characters a wiki link cannot carry in a file name, as in Obsidian.
const LINK_RESERVED: &[char] = &['#', '|', '[', ']', '^'];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Renamed {
    pub group: i64,
    /// The change record of the move.
    #[serde(skip)]
    pub record: i64,
    /// Notes whose links now name the new path.
    pub updated: Vec<String>,
    /// Notes whose links still name the old path after the rename.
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
    let new = if vault::is_sealed(orig) {
        new
    } else {
        rnote_core::strip_enc(new)
    };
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
        let full = new_target(orig, new, true);
        if vault::is_sealed(new) && !self.resolves_to(&full, old, new)? {
            return Ok(new.to_string());
        }
        Ok(full)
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
    fn link_updates(&self, old: &str, new: &str, stale: &mut Vec<String>) -> Result<Vec<Relink>> {
        let mut out = Vec::new();
        for src in self.index.linking_notes(old)? {
            let d = match self.read_exact(&src) {
                Ok(Some(d)) => d,
                Ok(None) => continue,
                Err(Error::Io(_)) => {
                    stale.push(src);
                    continue;
                }
                Err(e) => return Err(e),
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
        Ok(self.rename_inner(old, new, who, Answer::None)?.applied())
    }

    /// Like `rename`, and queues a `Suggestion` when a rule asks.
    pub fn rename_or_suggest(&self, old: &str, new: &str, who: &Who) -> Result<Outcome<Renamed>> {
        self.rename_inner(old, new, who, Answer::Later)
    }

    fn rename_inner(
        &self,
        old: &str,
        new: &str,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome<Renamed>> {
        let done = self.judged(who, |j| {
            let _w = self.lock();
            self.rename_locked(j, old, new, who, answer)
        })?;
        let _ = self.prune();
        Ok(done)
    }

    pub(crate) fn rename_locked(
        &self,
        j: &mut Judged<'_>,
        old: &str,
        new: &str,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome<Renamed>> {
        self.reach(old, who)?;
        self.reach(new, who)?;
        if vault::is_sealed(old) != vault::is_sealed(new) {
            return Err(Error::Bad(
                "A rename cannot add or remove encryption.".into(),
            ));
        }
        if old == new {
            return Err(Error::Bad("the new path is the old path".into()));
        }
        let name = new.rsplit('/').next().unwrap_or(new);
        if name.contains(LINK_RESERVED) {
            return Err(Error::Bad(format!(
                "{new}: a file name with # | [ ] or ^ cannot be linked"
            )));
        }
        self.refresh()?;
        self.check_destination(new, Some(old))?;
        let mut judged = None;
        if j.binds() {
            let limit = if vault::is_text(old) || vault::is_text(new) {
                vault::read_limit(old)
            } else {
                0
            };
            let (hash, bytes) = self.read_for_change(old, limit)?;
            judged = Some(hash);
            let (from, to) = (j.file(old, bytes.as_deref()), j.file(new, bytes.as_deref()));
            // With no ruling yet, the links go on, so one round judges all of it.
            if let Some(ruling) = j.ruling(ChangeAction::Rename, Some(from), Some(to)) {
                let act = SuggestedAct::Rename { to: new.into() };
                // The owner agrees to the names, so the text can change until then. A bot
                // agrees to the text too.
                let base = Some(hash);
                let (path, text) = (old, "");
                let card = Card {
                    act,
                    path,
                    base,
                    text,
                };
                if let Some(s) = self.answer_ruling(ruling, answer, card, who)? {
                    return Ok(Outcome::Suggested(s));
                }
            }
        }
        let sidecar_move = if rnote_pdf::is_pdf_path(old) && rnote_pdf::is_pdf_path(new) {
            let old_side = rnote_pdf::sidecar_path(old);
            if let Some(hash) = self.hash_exact(&old_side)? {
                let new_side = rnote_pdf::sidecar_path(new);
                self.full(&old_side)?;
                self.full(&new_side)?;
                self.check_destination(&new_side, Some(&old_side))?;
                Some((old_side, new_side, hash))
            } else {
                None
            }
        } else {
            None
        };
        let mut stale = Vec::new();
        let mut updates = Vec::new();
        let mut rulings = Vec::new();
        for u in self.link_updates(old, new, &mut stale)? {
            // The engine keeps the links of a hidden note whole; the agent does not hear of it.
            if j.hides(&u.0) {
                rulings.push((Some(Ruling::Allow), u));
                continue;
            }
            let (before, after) = (j.file(&u.0, Some(&u.1)), j.file(&u.0, Some(&u.2)));
            rulings.push((j.ruling(ChangeAction::Edit, Some(before), Some(after)), u));
        }
        j.settled()?;
        for (ruling, u) in rulings {
            match ruling {
                Some(Ruling::Allow) => updates.push(u),
                _ => stale.push(u.0),
            }
        }
        let group = self.history.new_group()?;
        let mut notes = Vec::new();
        for (path, before, after) in &updates {
            notes.push(JournalNote {
                path: path.clone(),
                before: self.keep(before)?,
                after: self.keep(after)?,
            });
        }
        self.history.journal_begin(&Journal {
            group,
            old: old.to_string(),
            new: new.to_string(),
            highlights: sidecar_move.as_ref().map(|(_, _, hash)| *hash),
            notes,
            state: JournalState::Running,
        })?;
        let record = match self.do_move(old, new, judged, Some(group), who) {
            Ok(record) => record,
            Err(e) => {
                // A move can land before its index update or publish fails.
                if self.history.group(group)?.is_empty() {
                    self.history.journal_set(group, JournalState::Aborted)?;
                }
                return Err(e);
            }
        };
        if let Answer::Given { card: s, .. } = answer {
            self.drop_suggestion(s.id);
        }
        self.rename_suggestions(old, new);
        self.stamps.moved(old, new);
        if let Some((old_side, new_side, hash)) = &sidecar_move {
            match self.do_move(old_side, new_side, Some(*hash), Some(group), who) {
                Ok(_) => self.rename_suggestions(old_side, new_side),
                Err(Error::Conflict(_) | Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        let mut r = Renamed {
            group,
            record,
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
        r.updated.retain(|path| !j.hides(path));
        r.stale.retain(|path| !j.hides(path));
        Ok(Outcome::Applied(r))
    }

    /// Finishes or aborts each rename a crash left running. Runs after pending
    /// recovery, with the writer and reason of the rename's move record.
    pub(crate) fn recover_renames(&self) -> Result<Replayed> {
        let mut rep = Replayed::default();
        for j in self.history.journal_running()? {
            let recs = self.history.group(j.group)?;
            // Its move waits for the next start after a disk error.
            if recs.iter().any(|r| r.state == State::Pending) {
                continue;
            }
            let Some(mv) = recs
                .iter()
                .find(|r| r.kind == Kind::Move && r.state == State::Done && r.path == j.old)
            else {
                self.history.journal_set(j.group, JournalState::Aborted)?;
                continue;
            };
            let moved = || -> Result<bool> {
                self.full(&j.old)?;
                Ok(!self.exists_exact(&j.old)?
                    && regular(&self.full(&j.new)?)?
                    && self.exists_exact(&j.new)?)
            };
            match moved() {
                Ok(true) => {}
                Err(Error::Io(e)) if !crate::recover::blocked(&e) => {
                    eprintln!("rnote-engine: retry rename of {}: {e}", j.old);
                    continue;
                }
                _ => {
                    self.history.journal_set(j.group, JournalState::Aborted)?;
                    continue;
                }
            }
            let who = Who {
                writer: Writer::from_label(&mv.writer),
                reason: mv.reason.clone(),
            };
            let mut retry = false;
            if let Some(hash) = j.highlights {
                let from = rnote_pdf::sidecar_path(&j.old);
                let to = rnote_pdf::sidecar_path(&j.new);
                if !recs.iter().any(|r| r.kind == Kind::Move && r.path == from) {
                    match self.do_move(&from, &to, Some(hash), Some(j.group), &who) {
                        Ok(_)
                        | Err(
                            Error::Conflict(_)
                            | Error::NotFound(_)
                            | Error::Bad(_)
                            | Error::Denied(_),
                        ) => {}
                        Err(Error::Io(e))
                            if crate::recover::blocked(&e)
                                || self
                                    .full(&from)
                                    .is_ok_and(|p| matches!(regular(&p), Ok(false))) => {}
                        Err(e) => {
                            eprintln!("rnote-engine: retry rename of {from}: {e}");
                            retry = true;
                        }
                    }
                }
            }
            for n in &j.notes {
                let written = recs
                    .iter()
                    .any(|r| r.kind == Kind::Write && r.state == State::Done && r.path == n.path);
                if written {
                    continue;
                }
                let cur = match self.read_exact(&n.path) {
                    Ok(Some(cur)) => cur,
                    Ok(None) | Err(Error::Bad(_)) => continue,
                    Err(e) => {
                        eprintln!("rnote-engine: retry rename of {}: {e}", n.path);
                        retry = true;
                        continue;
                    }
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
                    Err(e) => {
                        eprintln!("rnote-engine: retry rename of {}: {e}", n.path);
                        retry = true;
                    }
                }
            }
            if !retry {
                self.history.journal_set(j.group, JournalState::Done)?;
            }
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
        assert_eq!(new_target("Note", "A/New.md.enc", false), "New");
        assert_eq!(new_target("Note.md", "A/New.md.enc", false), "New.md");
        assert_eq!(new_target("Note.md.enc", "New.md.enc", false), "New.md.enc");
        assert_eq!(new_target("fig.png", "img/fig2.png", false), "fig2.png");
    }
}
