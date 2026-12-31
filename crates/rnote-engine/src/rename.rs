//! Rename: one move and the link updates in other notes, as one group with a journal entry.

use std::collections::{BTreeSet, HashMap};

use rnote_client::proto::SuggestedAct;
use rnote_client::script::ChangeAction;
use rnote_core::Resolution;

use crate::history::{Journal, JournalMove, JournalNote, JournalState, Kind, State, Writer};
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
    pub record: i64,
    /// Notes whose links now name the new path.
    pub updated: Vec<String>,
    /// Notes whose links still name the old path after the rename.
    pub stale: Vec<String>,
    /// The old and new paths of the files that went along in the folder of the note.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<(String, String)>,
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

/// The new path of each file that moves, by its old path.
type Moves = HashMap<String, String>;

/// The folder that belongs to the note `path`: `A/X` for `A/X.md`.
fn folder_of(path: &str) -> Option<&str> {
    let plain = rnote_core::strip_enc(path);
    vault::is_note(plain).then(|| rnote_core::strip_md(plain))
}

impl Vault {
    /// True when `target` will resolve to `new` after `moves`.
    fn resolves_to(&self, target: &str, moves: &Moves, new: &str) -> Result<bool> {
        let key = rnote_core::link_key(target);
        let mut found: Vec<String> = self
            .index
            .named(rnote_core::name_key(&key))?
            .into_iter()
            .filter(|p| !moves.contains_key(p) && rnote_core::link_matches(&key, p))
            .collect();
        let moved = moves.values().filter(|p| rnote_core::link_matches(&key, p));
        found.extend(moved.cloned());
        found.sort();
        let refs: Vec<&str> = found.iter().map(String::as_str).collect();
        Ok(match rnote_core::pick(target, &refs) {
            Resolution::Found(p) | Resolution::Ambiguous { path: p, .. } => p == new,
            Resolution::Missing => false,
        })
    }

    fn target_for(&self, orig: &str, moves: &Moves, new: &str) -> Result<String> {
        let short = new_target(orig, new, false);
        if self.resolves_to(&short, moves, new)? {
            return Ok(short);
        }
        let full = new_target(orig, new, true);
        if vault::is_sealed(new) && !self.resolves_to(&full, moves, new)? {
            return Ok(new.to_string());
        }
        Ok(full)
    }

    /// Takes in files that changed on disk since the index last saw them, so a
    /// link the watch has not reported yet still gets its update.
    fn refresh(&self) -> Result<()> {
        for p in self.changed_files()? {
            self.observe_locked(&p)?;
        }
        Ok(())
    }

    /// The text of each note whose links point at a file in `moves`, before and after the rename.
    /// Paths are where each note will be after the move.
    fn link_updates(
        &self,
        j: &Judged<'_>,
        moves: &Moves,
        stale: &mut Vec<String>,
    ) -> Result<Vec<Relink>> {
        let mut out = Vec::new();
        let mut sources = BTreeSet::new();
        for (old, new) in moves {
            sources.extend(self.index.linking_notes(old)?);
            // A link to a file that stays can mean the moved one from now on.
            let key = rnote_core::link_key(new);
            for same in self.index.named(rnote_core::name_key(&key))? {
                sources.extend(self.index.linking_notes(&same)?);
            }
        }
        for src in sources {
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
            let mut is_stale = false;
            for l in note.links.iter().filter(|l| !l.target.is_empty()) {
                let (Resolution::Found(now) | Resolution::Ambiguous { path: now, .. }) =
                    self.index.resolve(&l.target)?
                else {
                    continue;
                };
                let new = match moves.get(&now) {
                    Some(new) => new,
                    None if self.resolves_to(&l.target, moves, &now)? => continue,
                    // The new text would name the hidden note to the agent.
                    None if j.hides(&now) => {
                        is_stale = true;
                        continue;
                    }
                    None => &now,
                };
                let target = self.target_for(&l.target, moves, new)?;
                if target != l.target {
                    edits.push((l.target_range.clone(), target));
                }
            }
            if is_stale {
                stale.push(moves.get(&src).unwrap_or(&src).clone());
            }
            if edits.is_empty() {
                continue;
            }
            let mut after = text.to_string();
            for (r, t) in edits.into_iter().rev() {
                after.replace_range(r, &t);
            }
            let at = moves.get(&src).cloned().unwrap_or(src);
            out.push((at, d.bytes, after.into_bytes()));
        }
        Ok(out)
    }

    /// Renames a file and updates every wiki link to it in other notes.
    pub fn rename(&self, old: &str, new: &str, who: &Who) -> Result<Renamed> {
        let done = self.rename_inner(old, new, None, who, Answer::None)?;
        Ok(done.applied())
    }

    /// Like `rename`, and each file in `folder` goes along to the folder of the note `new`, in
    /// the same group.
    pub fn rename_with_folder(
        &self,
        old: &str,
        new: &str,
        folder: &str,
        who: &Who,
    ) -> Result<Renamed> {
        if who.agent_name().is_some() {
            return Err(Error::Denied(
                "An agent moves the files of a folder one by one.".into(),
            ));
        }
        let done = self.rename_inner(old, new, Some(folder), who, Answer::None)?;
        Ok(done.applied())
    }

    /// Like `rename`, and queues a `Suggestion` when a rule asks.
    pub fn rename_or_suggest(&self, old: &str, new: &str, who: &Who) -> Result<Outcome<Renamed>> {
        self.rename_inner(old, new, None, who, Answer::Later)
    }

    fn rename_inner(
        &self,
        old: &str,
        new: &str,
        folder: Option<&str>,
        who: &Who,
        answer: Answer<'_>,
    ) -> Result<Outcome<Renamed>> {
        let done = self.judged(who, |j| {
            let _w = self.lock();
            self.rename_locked(j, old, new, folder, who, answer)
        })?;
        let _ = self.prune();
        Ok(done)
    }

    /// Where each file in `folder` goes when its note moves to `new`. They stay when only the
    /// case of the name changes, as the folder still belongs to the note then.
    fn folder_moves(&self, old: &str, folder: &str, new: &str) -> Result<Vec<JournalMove>> {
        let same = |a: &str, b: &str| rnote_core::fold(a) == rnote_core::fold(b);
        if !folder_of(old).is_some_and(|own| same(own, folder)) {
            return Err(Error::Bad(format!("{folder} is not the folder of {old}")));
        }
        let to = folder_of(new).ok_or_else(|| Error::Bad(format!("{new} is not a note")))?;
        if same(to, folder) {
            return Ok(Vec::new());
        }
        if rnote_core::is_at_or_in(&rnote_core::fold(to), &rnote_core::fold(folder)) {
            return Err(Error::Bad("A note cannot go into its own folder.".into()));
        }
        let mut moves = Vec::new();
        for file in self.index.list(folder)? {
            let to = format!("{to}{}", &file.path[folder.len()..]);
            self.full(&file.path)?;
            self.full(&to)?;
            self.check_destination(&to, None)?;
            moves.push(JournalMove {
                from: file.path,
                to,
                hash: None,
            });
        }
        Ok(moves)
    }

    /// Removes the folders beside the note `note` that `files` left empty.
    pub(crate) fn drop_empty_folders<'a>(
        &self,
        note: &str,
        files: impl IntoIterator<Item = &'a str>,
    ) {
        let beside = note.rfind('/').map_or(0, |at| at + 1);
        let mut dirs = BTreeSet::new();
        for file in files {
            if file.get(..beside) != Some(&note[..beside]) {
                continue;
            }
            let mut dir = file;
            while let Some((up, _)) = dir.rsplit_once('/')
                && up.len() > beside
            {
                dirs.insert(up);
                dir = up;
            }
        }
        for dir in dirs.iter().rev() {
            // It fails for a folder that still has a file, which stays.
            if let Ok(full) = self.full(dir) {
                let _ = std::fs::remove_dir(full);
            }
        }
    }

    fn has_moved(&self, from: &str, to: &str) -> bool {
        let there = |path: &str| self.exists_exact(path).ok();
        there(from) == Some(false) && there(to) == Some(true)
    }

    /// Puts a note and the files `moved` of its folder back after a disk error. When that fails
    /// too, the journal stays, so the next start finishes the rename.
    fn move_back(&self, old: &str, new: &str, moved: &[(String, String)], group: i64, who: &Who) {
        let files = moved.iter().rev().map(|(from, to)| (&**from, &**to));
        for (from, to) in files.chain([(old, new)]) {
            if let Err(e) = self.do_move(to, from, None, Some(group), who) {
                eprintln!("rnote-engine: cannot put {from} back: {e}");
                return;
            }
            self.rename_suggestions(to, from);
            self.stamps.moved(to, from);
        }
        if let Err(e) = self.history.journal_set(group, JournalState::Aborted) {
            eprintln!("rnote-engine: cannot end the rename of {old}: {e}");
        }
    }

    pub(crate) fn rename_locked(
        &self,
        j: &mut Judged<'_>,
        old: &str,
        new: &str,
        folder: Option<&str>,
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
        let mut also = Vec::new();
        if rnote_pdf::is_pdf_path(old) && rnote_pdf::is_pdf_path(new) {
            let old_side = rnote_pdf::sidecar_path(old);
            if let Some(hash) = self.hash_exact(&old_side)? {
                let new_side = rnote_pdf::sidecar_path(new);
                self.full(&old_side)?;
                self.full(&new_side)?;
                self.check_destination(&new_side, Some(&old_side))?;
                also.push(JournalMove {
                    from: old_side,
                    to: new_side,
                    hash: Some(hash),
                });
            }
        }
        if let Some(folder) = folder {
            also.extend(self.folder_moves(old, folder, new)?);
        }
        let mut moves = Moves::from([(old.to_string(), new.to_string())]);
        moves.extend(also.iter().map(|m| (m.from.clone(), m.to.clone())));
        let mut stale = Vec::new();
        let mut updates = Vec::new();
        let mut rulings = Vec::new();
        for u in self.link_updates(j, &moves, &mut stale)? {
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
            also: also.clone(),
            notes,
            state: JournalState::Running,
        })?;
        let record = match self.do_move(old, new, judged, Some(group), who) {
            Ok(record) => record,
            Err(e) => {
                // A move can land before its index update or publish fails.
                if self.history.group(group)?.is_empty() {
                    self.history.journal_set(group, JournalState::Aborted)?;
                } else if folder.is_some() && self.has_moved(old, new) {
                    self.move_back(old, new, &[], group, who);
                }
                return Err(e);
            }
        };
        if let Answer::Given { card: s, .. } = answer {
            self.drop_suggestion(s.id);
        }
        self.rename_suggestions(old, new);
        self.stamps.moved(old, new);
        let mut moved = Vec::new();
        for m in also {
            match self.do_move(&m.from, &m.to, m.hash, Some(group), who) {
                Ok(_) => {
                    self.rename_suggestions(&m.from, &m.to);
                    self.stamps.moved(&m.from, &m.to);
                    moved.push((m.from, m.to));
                }
                Err(Error::Conflict(_) | Error::NotFound(_)) => {}
                Err(e) => {
                    if folder.is_some() {
                        if self.has_moved(&m.from, &m.to) {
                            moved.push((m.from, m.to));
                        }
                        self.move_back(old, new, &moved, group, who);
                        self.drop_empty_folders(new, moves.values().map(String::as_str));
                    }
                    return Err(e);
                }
            }
        }
        if folder.is_some() {
            self.drop_empty_folders(old, moved.iter().map(|(from, _)| from.as_str()));
        } else {
            moved.clear();
        }
        let mut r = Renamed {
            group,
            record,
            updated: Vec::new(),
            stale,
            moved,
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
        r.stale.sort();
        r.stale.dedup();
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
            for JournalMove { from, to, hash } in &j.also {
                let is_moved = recs.iter().any(|r| r.kind == Kind::Move && r.path == *from);
                // A disk error can have put it back.
                if !is_moved || self.has_moved(to, from) {
                    match self.do_move(from, to, *hash, Some(j.group), &who) {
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
                                    .full(from)
                                    .is_ok_and(|p| matches!(regular(&p), Ok(false))) => {}
                        Err(e) => {
                            eprintln!("rnote-engine: retry rename of {from}: {e}");
                            retry = true;
                        }
                    }
                }
            }
            self.drop_empty_folders(&j.old, j.also.iter().map(|m| m.from.as_str()));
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
