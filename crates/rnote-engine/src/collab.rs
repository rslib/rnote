//! Collaboration state for a vault: pending suggestions, agent presence and
//! the user's active caret for the typing guard.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use rnote_client::proto::{Ask, Event, Presence, SuggestedAct, Suggestion};
use rnote_core::Hash;

use crate::history::{Writer, now_ms};
use crate::rules::Judged;
use crate::write::{Answer, Card, Change, Deleted, Outcome, Vault, Who, asks_only};
use crate::{Error, Result};

/// Presence entries older than this are pruned on read.
pub const PRESENCE_TTL_MS: i64 = 5 * 60 * 1000;
/// Active caret entries expire after this duration without updates.
pub const CARET_TTL: Duration = Duration::from_secs(3);

fn presence_key(p: &Presence) -> (&str, &str, &str, Option<usize>, bool) {
    (&p.agent, &p.path, &p.kind, p.line, p.left)
}
/// Maximum bytes allowed for one pending suggestion's text.
pub const MAX_SUGGESTION_BYTES: usize = 1024 * 1024;
/// Maximum pending suggestions kept per vault.
pub const MAX_PENDING_SUGGESTIONS: usize = 64;
/// Maximum total bytes across all pending suggestions in a vault.
pub const MAX_TOTAL_SUGGESTION_BYTES: usize = 16 * 1024 * 1024;

/// True when the changed line span between `old` and `new` overlaps `line` or its
/// immediate neighbor lines (+/- 1).
pub fn edits_overlap_line(old: &str, new: &str, line: usize) -> bool {
    if old == new {
        return false;
    }
    let old_lines: Vec<&str> = old.split('\n').collect();
    let new_lines: Vec<&str> = new.split('\n').collect();
    let min_len = old_lines.len().min(new_lines.len());
    let mut prefix = 0;
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < min_len - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_end = (old_lines.len() - suffix).max(prefix + 1);
    let guard_lo = line.saturating_sub(1);
    let guard_hi = line.saturating_add(1);
    prefix <= guard_hi && guard_lo < old_end
}

/// Fields needed to enqueue a new suggestion.
#[derive(Debug, Clone)]
pub struct NewSuggestion<'a> {
    pub act: SuggestedAct,
    pub path: &'a str,
    pub base: &'a str,
    pub text: &'a str,
    pub agent: &'a str,
    pub reason: Option<&'a str>,
    pub why: Vec<Ask>,
    pub time_ms: i64,
    pub held: bool,
}

/// In-memory collaboration state for one vault.
#[derive(Debug)]
pub struct CollabState {
    pub suggestions: Vec<Suggestion>,
    next_id: u64,
    pub presence: HashMap<String, Presence>,
    pub caret: Option<(String, usize, Instant)>,
}

impl Default for CollabState {
    fn default() -> Self {
        Self::new()
    }
}

impl CollabState {
    pub fn new() -> Self {
        Self {
            suggestions: Vec::new(),
            // Starts at the time, so an answer to a card of an engine that ended meets no new one.
            next_id: now_ms().max(1).cast_unsigned(),
            presence: HashMap::new(),
            caret: None,
        }
    }

    pub fn push_suggestion(
        &mut self,
        new: NewSuggestion<'_>,
    ) -> Result<(Suggestion, Vec<Suggestion>)> {
        if new.text.len() > MAX_SUGGESTION_BYTES {
            return Err(Error::Bad("suggestion exceeds 1 MiB".into()));
        }
        let mut replaced_count = 0usize;
        let mut replaced_bytes = 0usize;
        let mut total_bytes = 0usize;
        let replaces = |s: &Suggestion| {
            let same_act = std::mem::discriminant(&s.act) == std::mem::discriminant(&new.act);
            s.agent == new.agent && s.path == new.path && same_act
        };
        for s in &self.suggestions {
            total_bytes += s.text.len();
            if replaces(s) {
                replaced_count += 1;
                replaced_bytes += s.text.len();
            }
        }
        let next_count = self.suggestions.len() - replaced_count + 1;
        let next_bytes = total_bytes - replaced_bytes + new.text.len();
        if next_count > MAX_PENDING_SUGGESTIONS || next_bytes > MAX_TOTAL_SUGGESTION_BYTES {
            return Err(Error::Bad("too many pending suggestions".into()));
        }
        self.suggestions.retain(|s| !replaces(s));
        let id = self.next_id;
        self.next_id += 1;
        let path = new.path.to_string();
        let s = Suggestion {
            id,
            act: new.act,
            path: path.clone(),
            base: new.base.to_string(),
            text: new.text.to_string(),
            agent: new.agent.to_string(),
            reason: new.reason.map(str::to_string),
            why: new.why,
            time_ms: new.time_ms,
            held: new.held,
        };
        self.suggestions.push(s.clone());
        let list = self.suggestions_for(Some(&path));
        Ok((s, list))
    }

    pub fn get_suggestion(&self, id: u64) -> Option<Suggestion> {
        self.suggestions.iter().find(|s| s.id == id).cloned()
    }

    pub fn remove_suggestion(&mut self, id: u64) -> Option<(Suggestion, Vec<Suggestion>)> {
        let pos = self.suggestions.iter().position(|s| s.id == id)?;
        let removed = self.suggestions.remove(pos);
        let list = self.suggestions_for(Some(&removed.path));
        Some((removed, list))
    }

    pub fn rename_path(&mut self, from: &str, to: &str) -> Option<Vec<Suggestion>> {
        if from == to {
            return None;
        }
        let moved_agents: Vec<String> = self
            .suggestions
            .iter()
            .filter(|s| s.path == from)
            .map(|s| s.agent.clone())
            .collect();
        if moved_agents.is_empty() {
            return None;
        }
        self.suggestions
            .retain(|s| !(s.path == to && moved_agents.contains(&s.agent)));
        for s in &mut self.suggestions {
            if s.path == from {
                // The owner saw the old name, so an answer to that card no longer counts.
                s.id = self.next_id;
                self.next_id += 1;
                s.path = to.to_string();
            }
        }
        Some(self.suggestions_for(Some(to)))
    }

    pub fn clear_path(&mut self, path: &str) -> bool {
        #[cfg(test)]
        crate::write_tests::CLEAR_CALLS.set(crate::write_tests::CLEAR_CALLS.get() + 1);
        let before = self.suggestions.len();
        self.suggestions.retain(|s| s.path != path);
        self.suggestions.len() != before
    }

    pub fn suggestions_for(&self, path: Option<&str>) -> Vec<Suggestion> {
        self.suggestions
            .iter()
            .filter(|s| path.is_none_or(|p| s.path == p))
            .cloned()
            .collect()
    }

    pub fn record_presence_if_changed(
        &mut self,
        agent: &str,
        path: &str,
        kind: &str,
        line: Option<usize>,
        time_ms: i64,
    ) -> Option<Vec<Presence>> {
        let mut before: Vec<Presence> = self.presence.values().cloned().collect();
        before.sort_by(|a, b| a.agent.cmp(&b.agent));
        let after = self.record_presence(agent, path, kind, line, time_ms);
        let changed = before.len() != after.len()
            || before
                .iter()
                .zip(after.iter())
                .any(|(a, b)| presence_key(a) != presence_key(b));
        changed.then_some(after)
    }

    pub fn record_presence(
        &mut self,
        agent: &str,
        path: &str,
        kind: &str,
        line: Option<usize>,
        time_ms: i64,
    ) -> Vec<Presence> {
        self.presence.insert(
            agent.to_string(),
            Presence {
                agent: agent.to_string(),
                path: path.to_string(),
                kind: kind.to_string(),
                line,
                time_ms,
                left: false,
            },
        );
        self.active_presence(time_ms)
    }

    pub fn active_presence(&mut self, now: i64) -> Vec<Presence> {
        let cutoff = now.saturating_sub(PRESENCE_TTL_MS);
        self.presence.retain(|_, p| p.time_ms >= cutoff);
        let mut out: Vec<Presence> = self.presence.values().cloned().collect();
        out.sort_by(|a, b| a.agent.cmp(&b.agent));
        out
    }

    pub fn set_caret(&mut self, path: Option<String>, line: Option<usize>) {
        self.caret = match (path, line) {
            (Some(p), Some(l)) => Some((p, l, Instant::now())),
            _ => None,
        };
    }

    pub fn caret_overlaps(&mut self, path: &str, old: &str, new: &str) -> bool {
        self.caret_overlaps_at(path, old, new, Instant::now())
    }

    fn caret_overlaps_at(&mut self, path: &str, old: &str, new: &str, now: Instant) -> bool {
        let Some((caret_path, caret_line, at)) = &self.caret else {
            return false;
        };
        if now.saturating_duration_since(*at) > CARET_TTL {
            self.caret = None;
            return false;
        }
        caret_path == path && edits_overlap_line(old, new, *caret_line)
    }
}

/// True when `s` names a path that agents cannot see.
pub(crate) fn hides_card(rules: &crate::rules::RuleSet, s: &Suggestion) -> bool {
    let to = match &s.act {
        SuggestedAct::Rename { to } => Some(to),
        _ => None,
    };
    std::iter::once(&s.path).chain(to).any(|p| rules.hides(p))
}

/// True when `bot` may answer `s`: every rule asks this bot, and the change is not its own. A
/// change that is held shows no question, as it waits for the owner to stop typing.
fn waits_for(s: &Suggestion, bot: &str) -> bool {
    !s.held && s.agent != bot && asks_only(&s.why, bot)
}

enum Applied {
    Change(Change),
    Delete(Deleted),
}

fn base_of(s: &Suggestion) -> Result<Hash> {
    let base = s.base.parse();
    base.map_err(|e: String| Error::Bad(format!("hash: {e}")))
}

impl Vault {
    pub(crate) fn lock_collab(&self) -> std::sync::MutexGuard<'_, CollabState> {
        self.collab.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Subscribes to live suggestion and presence broadcasts for this vault.
    pub fn collab_events(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.collab_events.subscribe()
    }

    pub(crate) fn queue_suggestion(
        &self,
        card: Card<'_>,
        who: &Who,
        why: Vec<Ask>,
        held: bool,
    ) -> Result<Suggestion> {
        let base = card.base.map(|base| base.to_string());
        let mut c = self.lock_collab();
        let (s, list) = c.push_suggestion(NewSuggestion {
            act: card.act,
            path: card.path,
            base: base.as_deref().unwrap_or_default(),
            text: card.text,
            agent: who.agent_name().unwrap_or_default(),
            reason: who.reason.as_deref(),
            why,
            time_ms: now_ms(),
            held,
        })?;
        self.tell_suggestions(card.path, list);
        Ok(s)
    }

    /// Shows the change of `old` as it is now, so the owner can answer again. The new ID keeps an
    /// answer to the old one, such as a second click, from counting for it.
    pub(crate) fn renew_suggestion(&self, old: &Suggestion, card: Card<'_>, why: Vec<Ask>) {
        let mut c = self.lock_collab();
        let id = c.next_id;
        c.next_id += 1;
        if let Some(s) = c.suggestions.iter_mut().find(|s| s.id == old.id) {
            s.id = id;
            s.base = card.base.map(|b| b.to_string()).unwrap_or_default();
            s.text = card.text.into();
            s.why = why;
            s.held = false;
        }
        let list = c.suggestions_for(Some(&old.path));
        self.tell_suggestions(&old.path, list);
    }

    pub(crate) fn drop_suggestion(&self, id: u64) {
        let mut c = self.lock_collab();
        if let Some((gone, list)) = c.remove_suggestion(id) {
            self.tell_suggestions(&gone.path, list);
        }
    }

    fn tell_suggestions(&self, path: &str, suggestions: Vec<Suggestion>) {
        let path = path.to_string();
        let _ = self
            .collab_events
            .send(Event::Suggestions { path, suggestions });
    }

    pub(crate) fn rename_suggestions(&self, from: &str, to: &str) {
        let mut c = self.lock_collab();
        if let Some(updated) = c.rename_path(from, to) {
            let _ = self.collab_events.send(Event::Suggestions {
                path: from.to_string(),
                suggestions: Vec::new(),
            });
            let _ = self.collab_events.send(Event::Suggestions {
                path: to.to_string(),
                suggestions: updated,
            });
        }
    }

    pub(crate) fn clear_suggestions_for(&self, paths: &[&str]) {
        let mut c = self.lock_collab();
        if c.suggestions.is_empty() {
            return;
        }
        let mut queued: std::collections::HashSet<_> =
            c.suggestions.iter().map(|s| s.path.clone()).collect();
        for &p in paths {
            if let Some(path) = queued.take(p) {
                c.clear_path(&path);
                let _ = self.collab_events.send(Event::Suggestions {
                    path,
                    suggestions: Vec::new(),
                });
                if queued.is_empty() {
                    break;
                }
            }
        }
    }

    pub(crate) fn pending_base_hashes(&self) -> std::collections::HashSet<Hash> {
        self.lock_collab()
            .suggestions
            .iter()
            .filter_map(|s| s.base.parse().ok())
            .collect()
    }

    /// Pending suggestions, filtered by `path` and the caller's read rules.
    pub fn suggestions(&self, path: Option<&str>, who: &Who) -> Result<Vec<Suggestion>> {
        let filter = who.read_filter(&self.rules)?;
        let mut list = self.lock_collab().suggestions_for(path);
        if let Some(f) = filter {
            list.retain(|s| !hides_card(&f, s));
        }
        Ok(list)
    }

    fn apply_edit(
        &self,
        j: &mut Judged<'_>,
        s: &Suggestion,
        author: &Who,
        by: Option<&str>,
    ) -> Result<Change> {
        author.check_access(&self.rules, &s.path)?;
        let base_hash = base_of(s)?;
        let cur = self
            .read_exact(&s.path)?
            .ok_or_else(|| Error::NotFound(s.path.clone()))?;
        let text = if cur.hash == base_hash {
            s.text.clone()
        } else {
            let base_bytes = match self.store.get(&base_hash) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(Error::Conflict(format!(
                        "{}: the note changed and the suggestion base is missing",
                        s.path
                    )));
                }
                Err(e) => return Err(e.into()),
            };
            let not_text = |_| {
                Error::Conflict(format!(
                    "{}: the note is not valid UTF-8; cannot rebase suggestion",
                    s.path
                ))
            };
            let base_text = std::str::from_utf8(&base_bytes).map_err(not_text)?;
            let cur_text = std::str::from_utf8(&cur.bytes).map_err(not_text)?;
            crate::write::merge_three_way(base_text, cur_text, &s.text)
                .map_err(|why| Error::Conflict(format!("{}: {why}", s.path)))?
        };
        let answer = Answer::Given { card: s, by };
        self.suggest_edit(j, &s.path, &cur, &text, author, answer)?;
        let bytes = text.as_bytes();
        let record = self.do_write(&s.path, cur.hash, bytes, false, None, author)?;
        Ok(Change {
            record,
            hash: Some(rnote_core::hash(bytes)),
        })
    }

    fn apply_suggestion(
        &self,
        j: &mut Judged<'_>,
        s: &Suggestion,
        author: &Who,
        by: Option<&str>,
    ) -> Result<Applied> {
        let answer = Answer::Given { card: s, by };
        Ok(match &s.act {
            SuggestedAct::Edit => Applied::Change(self.apply_edit(j, s, author, by)?),
            SuggestedAct::Create => {
                let text = s.text.as_bytes();
                let done = self.create_locked(j, &s.path, text, author, answer)?;
                Applied::Change(done.applied())
            }
            SuggestedAct::Rename { to } => {
                let done = self.rename_locked(j, &s.path, to, None, author, answer)?;
                Applied::Change(Change {
                    record: done.applied().record,
                    hash: None,
                })
            }
            SuggestedAct::Delete => {
                let done = self.delete_locked(j, &s.path, None, author, answer)?;
                Applied::Delete(done.applied())
            }
        })
    }

    /// The suggestions that wait for the bot `who`.
    pub fn reviews(&self, who: &Who) -> Result<Vec<Suggestion>> {
        let mut list = self.suggestions(None, who)?;
        list.retain(|s| who.agent_name().is_some_and(|bot| waits_for(s, bot)));
        Ok(list)
    }

    /// The suggestion `id` for `who` to answer.
    fn to_answer(&self, id: u64, who: &Who) -> Result<Suggestion> {
        let s = self.lock_collab().get_suggestion(id);
        let s = s.ok_or_else(|| Error::NotFound(format!("suggestion {id}")))?;
        let Some(bot) = who.agent_name() else {
            return Ok(s);
        };
        let hidden = who.read_filter(&self.rules)?;
        if hidden.is_some_and(|f| hides_card(&f, &s)) || !waits_for(&s, bot) {
            return Err(Error::Denied(format!(
                "suggestion {id} does not wait for {bot}"
            )));
        }
        Ok(s)
    }

    /// Applies a pending suggestion with the proposing agent's attribution. The rules judge it
    /// again, and only a question that the suggestion does not show stops it.
    pub fn accept_suggestion(&self, id: u64, who: &Who) -> Result<Change> {
        let s = self.to_answer(id, who)?;
        let by = who.agent_name();
        let author = Who::agent(&s.agent, s.reason.as_deref());
        let signed = match (by, &s.reason) {
            (None, _) => author.clone(),
            (Some(bot), None) => Who::agent(&s.agent, Some(&format!("accepted by {bot}"))),
            (Some(bot), Some(why)) => {
                Who::agent(&s.agent, Some(&format!("{why} (accepted by {bot})")))
            }
        };
        let done = self.judged(&author, |j| {
            let _w = self.lock();
            let s = self.lock_collab().get_suggestion(id);
            let s = s.ok_or_else(|| Error::NotFound(format!("suggestion {id}")))?;
            let done = self.apply_suggestion(j, &s, &signed, by)?;
            // A delete drops it itself, and keeps it when the file could not go.
            if matches!(done, Applied::Change(_)) {
                self.drop_suggestion(id);
            }
            Ok(done)
        })?;
        let change = match done {
            Applied::Change(change) => change,
            Applied::Delete(done) => self.finish_delete(Outcome::Applied(done))?.applied(),
        };
        self.after_write();
        Ok(change)
    }

    /// Drops a pending suggestion without writing to disk.
    pub fn reject_suggestion(&self, id: u64, who: &Who) -> Result<()> {
        let _w = self.lock();
        self.to_answer(id, who)?;
        let mut c = self.lock_collab();
        let (removed, remaining) = c
            .remove_suggestion(id)
            .ok_or_else(|| Error::NotFound(format!("suggestion {id}")))?;
        let _ = self.collab_events.send(Event::Suggestions {
            path: removed.path,
            suggestions: remaining,
        });
        Ok(())
    }

    /// Records an agent's read or edit presence and broadcasts the active list.
    pub fn record_presence(&self, agent: &str, path: &str, kind: &str, line: Option<usize>) {
        let mut c = self.lock_collab();
        if let Some(list) = c.record_presence_if_changed(agent, path, kind, line, now_ms()) {
            let _ = self.collab_events.send(Event::Presence { presence: list });
        }
    }

    /// The next file that `agent` uses is news again, also when it is the same one.
    pub(crate) fn agent_left(&self, agent: &str) {
        if let Some(p) = self.lock_collab().presence.get_mut(agent) {
            p.left = true;
        }
    }

    pub(crate) fn move_presence(&self, from: &str, to: &str) {
        let mut c = self.lock_collab();
        let mut is_moved = false;
        for p in c.presence.values_mut().filter(|p| p.path == from) {
            p.path = to.to_string();
            is_moved = true;
        }
        if is_moved {
            let presence = c.active_presence(now_ms());
            let _ = self.collab_events.send(Event::Presence { presence });
        }
    }

    pub(crate) fn forget_presence(&self, path: &str) {
        self.lock_collab().presence.retain(|_, p| p.path != path);
    }

    /// Active agent presence entries, pruned and filtered by the caller's read rules.
    pub fn presence(&self, who: &Who) -> Result<Vec<Presence>> {
        let filter = who.read_filter(&self.rules)?;
        let mut list = self.lock_collab().active_presence(now_ms());
        if let Some(f) = filter {
            list.retain(|p| !f.hides(&p.path));
        }
        Ok(list)
    }

    /// App-only: updates or clears the user's active caret position.
    pub fn set_caret(&self, path: Option<String>, line: Option<usize>, who: &Who) -> Result<()> {
        if !matches!(who.writer, Writer::App) {
            return Err(Error::Denied("caret".into()));
        }
        self.lock_collab().set_caret(path, line);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_overlap_line_detects_changed_range_and_neighbors() {
        let old = "l0\nl1\nl2\nl3\nl4\n";
        let edit_l1 = "l0\nL1\nl2\nl3\nl4\n";
        assert!(!edits_overlap_line(old, old, 1));
        assert!(edits_overlap_line(old, edit_l1, 0));
        assert!(edits_overlap_line(old, edit_l1, 1));
        assert!(edits_overlap_line(old, edit_l1, 2));
        assert!(!edits_overlap_line(old, edit_l1, 3));
        assert!(!edits_overlap_line(old, edit_l1, 4));

        // Pure insertion between line 2 and line 3 (at index 3).
        let insert_l3 = "l0\nl1\nl2\nnew\nl3\nl4\n";
        assert!(!edits_overlap_line(old, insert_l3, 1));
        assert!(edits_overlap_line(old, insert_l3, 2));
        assert!(edits_overlap_line(old, insert_l3, 3));
        assert!(edits_overlap_line(old, insert_l3, 4));
        assert!(!edits_overlap_line(old, insert_l3, 5));

        // Deletion of line 3.
        let delete_l3 = "l0\nl1\nl2\nl4\n";
        assert!(!edits_overlap_line(old, delete_l3, 1));
        assert!(edits_overlap_line(old, delete_l3, 2));
        assert!(edits_overlap_line(old, delete_l3, 3));
        assert!(edits_overlap_line(old, delete_l3, 4));
        assert!(!edits_overlap_line(old, delete_l3, 5));
    }

    #[test]
    fn suggestion_queue_assigns_ids_and_removes_by_id() {
        let mut st = CollabState::new();
        let (s1, list1) = st
            .push_suggestion(NewSuggestion {
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: "a.md",
                base: "h1",
                text: "t1",
                agent: "bot1",
                reason: Some("r"),
                time_ms: 100,
                held: false,
            })
            .unwrap();
        let (s2, list2) = st
            .push_suggestion(NewSuggestion {
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: "a.md",
                base: "h1",
                text: "t2",
                agent: "bot2",
                reason: None,
                time_ms: 101,
                held: true,
            })
            .unwrap();
        let (s3, _) = st
            .push_suggestion(NewSuggestion {
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: "b.md",
                base: "h2",
                text: "t3",
                agent: "bot1",
                reason: None,
                time_ms: 102,
                held: false,
            })
            .unwrap();
        assert!(s1.id > 1);
        assert_eq!(s2.id, s1.id + 1);
        assert_eq!(s3.id, s1.id + 2);
        assert_eq!(list1.len(), 1);
        assert_eq!(list2.len(), 2);
        assert_eq!(st.suggestions_for(None).len(), 3);
        assert_eq!(st.suggestions_for(Some("b.md")).len(), 1);

        let (removed, remaining) = st.remove_suggestion(s1.id).unwrap();
        assert_eq!(removed.id, s1.id);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, s2.id);
        assert!(st.remove_suggestion(999).is_none());
    }

    #[test]
    fn same_agent_same_path_supersedes_and_caps_enforce_limits() {
        let mut st = CollabState::new();
        let oversized = "x".repeat(MAX_SUGGESTION_BYTES + 1);
        assert!(matches!(
            st.push_suggestion(NewSuggestion {
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: "a.md",
                base: "h",
                text: &oversized,
                agent: "bot",
                reason: None,
                time_ms: 1,
                held: false,
            }),
            Err(Error::Bad(_))
        ));

        let (s1, _) = st
            .push_suggestion(NewSuggestion {
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: "a.md",
                base: "h1",
                text: "first",
                agent: "bot",
                reason: None,
                time_ms: 1,
                held: false,
            })
            .unwrap();
        let (s2, list) = st
            .push_suggestion(NewSuggestion {
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: "a.md",
                base: "h2",
                text: "second",
                agent: "bot",
                reason: None,
                time_ms: 2,
                held: false,
            })
            .unwrap();
        assert_ne!(s1.id, s2.id);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].text, "second");

        for i in 1..MAX_PENDING_SUGGESTIONS {
            let path = format!("n{i}.md");
            st.push_suggestion(NewSuggestion {
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: &path,
                base: "h",
                text: "ok",
                agent: "bot",
                reason: None,
                time_ms: 3,
                held: false,
            })
            .unwrap();
        }
        assert!(matches!(
                   st.push_suggestion(NewSuggestion {
        act: SuggestedAct::Edit,
        why: Vec::new(),
                       path: "overflow.md",
                       base: "h",
                       text: "ok",
                       agent: "bot",
                       reason: None,
                       time_ms: 4,
                       held: false,
                   }),
                   Err(Error::Bad(msg)) if msg.contains("too many pending suggestions")
               ));

        // 16 MiB total bytes cap across 17 suggestions of 1 MiB each.
        let mut st_bytes = CollabState::new();
        let one_mib = "x".repeat(MAX_SUGGESTION_BYTES);
        for i in 0..16 {
            let path = format!("b{i}.md");
            st_bytes
                .push_suggestion(NewSuggestion {
                    act: SuggestedAct::Edit,
                    why: Vec::new(),
                    path: &path,
                    base: "h",
                    text: &one_mib,
                    agent: "bot",
                    reason: None,
                    time_ms: 1,
                    held: false,
                })
                .unwrap();
        }
        assert!(matches!(
                   st_bytes.push_suggestion(NewSuggestion {
        act: SuggestedAct::Edit,
        why: Vec::new(),
                       path: "b16.md",
                       base: "h",
                       text: "a",
                       agent: "bot",
                       reason: None,
                       time_ms: 2,
                       held: false,
                   }),
                   Err(Error::Bad(msg)) if msg.contains("too many pending suggestions")
               ));
    }

    #[test]
    fn record_presence_ignores_time_only_churn_and_broadcasts_expiry() {
        let mut st = CollabState::new();
        let t0 = 1_000_000;
        assert!(
            st.record_presence_if_changed("a", "n.md", "read", None, t0)
                .is_some()
        );
        assert!(
            st.record_presence_if_changed("a", "n.md", "read", None, t0 + 100)
                .is_none()
        );
        assert!(
            st.record_presence_if_changed("a", "n.md", "edit", Some(2), t0 + 200)
                .is_some()
        );
        assert!(
            st.record_presence_if_changed("b", "m.md", "read", None, t0 + 250)
                .is_some()
        );
        // Entry `a` expires after PRESENCE_TTL_MS without updates, so `b` updating triggers broadcast.
        let pruned = st
            .record_presence_if_changed("b", "m.md", "read", None, t0 + 200 + PRESENCE_TTL_MS + 1)
            .unwrap();
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].agent, "b");
    }

    #[test]
    fn rename_and_clear_path_update_suggestions() {
        let mut st = CollabState::new();
        st.push_suggestion(NewSuggestion {
            act: SuggestedAct::Edit,
            why: Vec::new(),
            path: "a.md",
            base: "h",
            text: "t",
            agent: "bot",
            reason: None,
            time_ms: 1,
            held: false,
        })
        .unwrap();
        assert!(st.rename_path("missing.md", "x.md").is_none());
        let moved = st.rename_path("a.md", "b.md").unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].path, "b.md");
        assert!(st.suggestions_for(Some("a.md")).is_empty());

        assert!(!st.clear_path("a.md"));
        assert!(st.clear_path("b.md"));
        assert!(st.suggestions_for(None).is_empty());
    }

    #[test]
    fn presence_prunes_entries_older_than_five_minutes() {
        let mut st = CollabState::new();
        let t0 = 1_000_000;
        st.record_presence("stale", "a.md", "read", None, t0);
        st.record_presence("fresh", "b.md", "edit", Some(4), t0 + PRESENCE_TTL_MS);
        let active = st.active_presence(t0 + PRESENCE_TTL_MS + 1);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].agent, "fresh");
    }

    #[test]
    fn caret_expires_after_ttl() {
        let mut st = CollabState::new();
        let t0 = Instant::now();
        st.caret = Some(("a.md".into(), 1, t0));
        assert!(st.caret_overlaps_at(
            "a.md",
            "0\n1\n2\n",
            "0\nX\n2\n",
            t0 + Duration::from_secs(2)
        ));
        assert!(!st.caret_overlaps_at(
            "a.md",
            "0\n1\n2\n",
            "0\nX\n2\n",
            t0 + Duration::from_secs(4)
        ));
        assert!(st.caret.is_none());
    }

    #[test]
    fn accept_missing_base_conflicts_and_reject_missing_id_does_not_broadcast() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("n.md"), "cur\n").unwrap();
        let v = Vault::open(root.path(), data.path()).unwrap();
        let mut rx = v.collab_events();

        let missing_base = rnote_core::hash(b"missing base");
        let s = v
            .queue_suggestion(
                Card {
                    act: SuggestedAct::Edit,
                    path: "n.md",
                    base: Some(missing_base),
                    text: "prop\n",
                },
                &Who::agent("bot", None),
                Vec::new(),
                false,
            )
            .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Event::Suggestions { .. })));

        assert!(matches!(
            v.accept_suggestion(s.id, &Who::app()),
            Err(Error::Conflict(_))
        ));
        assert_eq!(v.suggestions(None, &Who::app()).unwrap().len(), 1);
        assert!(rx.try_recv().is_err());

        assert!(matches!(
            v.reject_suggestion(999, &Who::app()),
            Err(Error::NotFound(_))
        ));
        assert!(rx.try_recv().is_err());
    }
}
