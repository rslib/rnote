//! What agents may do. The rules are in the config of the vault, so the script program gives
//! them and judges each change. See `gate.rs` for how they get here.

use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};

use rnote_client::proto::Ask;
use rnote_client::script::{ChangeAction, Proposal, ProposedFile, Saved, Verdict};
use rnote_core::{fold, is_at_or_in};

use crate::write::{Vault, Who};
use crate::{Error, Result};

/// More rounds mean that the files or the rules change faster than the rules answer.
const MAX_ROUNDS: usize = 8;

/// Gives the text of a saved note with its stamps, or `None` when they change nothing.
pub type Stamper = Arc<dyn Fn(&Saved) -> std::result::Result<Option<String>, String> + Send + Sync>;
pub type Judge = Arc<dyn Fn(&Proposal) -> std::result::Result<Verdict, String> + Send + Sync>;

/// The rules of one load of the config.
#[derive(Default)]
pub struct RuleSet {
    hide: Vec<String>,
    /// `None` when the config has no rule for a change.
    judge: Option<Judge>,
    /// `None` when the config has no stamp.
    pub(crate) stamper: Option<Stamper>,
}

impl RuleSet {
    /// `hide` has folders and files with no `/` at the ends.
    pub fn new(hide: &[String], judge: Option<Judge>) -> Self {
        let hide = hide.iter().map(|path| fold(path).into_owned()).collect();
        Self {
            hide,
            judge,
            stamper: None,
        }
    }

    pub fn with_stamper(self, stamper: Option<Stamper>) -> Self {
        Self { stamper, ..self }
    }

    /// True when agents cannot see `path`. The highlights of a PDF go with the PDF.
    pub fn hides(&self, path: &str) -> bool {
        if self.hide.is_empty() {
            return false;
        }
        let shown = shown(path);
        let path = fold(&shown);
        self.hide.iter().any(|at| is_at_or_in(&path, at))
    }

    /// True when agents see every file, so results need no filter.
    pub fn hides_nothing(&self) -> bool {
        self.hide.is_empty()
    }
}

fn shown(path: &str) -> Cow<'_, str> {
    rnote_pdf::pdf_of_sidecar(path).map_or(path.into(), Cow::Owned)
}

/// The rules of one vault as they are now, or why agents can do nothing.
pub struct Rules(Mutex<std::result::Result<Arc<RuleSet>, String>>);

impl Default for Rules {
    fn default() -> Self {
        Self(Mutex::new(Ok(Arc::default())))
    }
}

impl Rules {
    pub fn set(&self, rules: std::result::Result<RuleSet, String>) {
        self.share(rules.map(Arc::new));
    }

    pub(crate) fn share(&self, rules: std::result::Result<Arc<RuleSet>, String>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = rules;
    }

    pub fn now(&self) -> Result<Arc<RuleSet>> {
        let rules = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rules.clone().map_err(Error::Denied)
    }

    /// Fails when agents cannot see `path`.
    pub fn check_seen(&self, path: &str) -> Result<()> {
        if self.now()?.hides(path) {
            return Err(Error::Denied(format!("{path} is hidden from agents")));
        }
        Ok(())
    }
}

/// What happens to a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ruling {
    Allow,
    /// Someone must answer. It holds what the rules ask, nothing for a built-in `ask`.
    Ask(Vec<Ask>),
    Deny(String),
}

pub(crate) fn verb(action: ChangeAction) -> &'static str {
    match action {
        ChangeAction::Create => "create",
        ChangeAction::Edit => "edit",
        ChangeAction::Rename => "rename",
        ChangeAction::Delete => "delete",
    }
}

/// The verdicts for one request. A rule can take seconds, so none runs under the lock of the
/// vault: a request that meets a change with no verdict ends before its first write, and
/// [`Vault::judged`] runs it again when the verdicts are there. A verdict holds for exactly the
/// change that it judged, so a file that changed in between is judged anew.
pub(crate) struct Judged<'a> {
    who: &'a Who,
    /// `None` when the writer is not an agent, whom no rule binds.
    rules: Option<Arc<RuleSet>>,
    known: Vec<(Proposal, Verdict)>,
    missing: Vec<Proposal>,
    stamped: Vec<(Saved, std::result::Result<Option<String>, String>)>,
    unstamped: Option<Saved>,
}

impl Judged<'_> {
    pub(crate) fn binds(&self) -> bool {
        self.rules.is_some()
    }

    pub(crate) fn hides(&self, path: &str) -> bool {
        self.rules.as_ref().is_some_and(|rules| rules.hides(path))
    }

    /// The file at `path` for a proposal, with its text only when a rule may want it.
    pub(crate) fn file(&self, path: &str, bytes: Option<&[u8]>) -> ProposedFile {
        let wants = self.rules.as_ref().is_some_and(|r| r.judge.is_some());
        let sidecar = rnote_pdf::is_highlights_sidecar(path);
        let bytes = bytes.filter(|_| wants && !sidecar && crate::vault::is_text(path));
        ProposedFile {
            path: shown(path).into_owned(),
            text: bytes.map(|b| String::from_utf8_lossy(b).into_owned()),
        }
    }

    /// `text` with the stamps of the config, for a save of an agent. They run before the rules,
    /// so the rules and the owner see what lands. Like a verdict, one holds for one change.
    pub(crate) fn stamp<'t>(
        &mut self,
        path: &str,
        before: Option<&[u8]>,
        text: &'t str,
    ) -> Result<Cow<'t, str>> {
        let stamps = self.rules.as_ref().is_some_and(|r| r.stamper.is_some());
        if !stamps || !crate::vault::is_note(path) || crate::vault::is_ignored(path) {
            return Ok(text.into());
        }
        let saved = Saved {
            path: path.into(),
            before: before.map(|b| String::from_utf8_lossy(b).into_owned()),
            text: text.into(),
            agent: self.who.agent_name().map(str::to_string),
        };
        match self.stamped.iter().find(|(known, _)| *known == saved) {
            Some((_, Ok(new))) => Ok(new.clone().map_or(text.into(), Cow::Owned)),
            Some((_, Err(e))) => Err(Error::Denied(format!("a stamp of this vault failed: {e}"))),
            None => {
                self.unstamped = Some(saved);
                Err(Error::Unjudged)
            }
        }
    }

    /// The ruling on a change, or `None` when it must be judged first. See [`Judged::settled`].
    pub(crate) fn ruling(
        &mut self,
        action: ChangeAction,
        before: Option<ProposedFile>,
        after: Option<ProposedFile>,
    ) -> Option<Ruling> {
        let Some(rules) = &self.rules else {
            return Some(Ruling::Allow);
        };
        let at = |file: &ProposedFile| format!("{} {}", verb(action), file.path);
        for file in [&before, &after].into_iter().flatten() {
            if rules.hides(&file.path) {
                return Some(Ruling::Deny(format!("{}: hidden from agents", at(file))));
            }
            if file.path == ".rnote" || fold(&file.path).starts_with(".rnote/") {
                return Some(Ruling::Deny(at(file)));
            }
        }
        let what = before.as_ref().or(after.as_ref()).map(at);
        let verdict = if rules.judge.is_some() {
            let change = Proposal {
                action,
                agent: self.who.agent_name().unwrap_or_default().into(),
                reason: self.who.reason.clone(),
                before,
                after,
            };
            match self.known.iter().find(|(known, _)| *known == change) {
                Some((_, verdict)) => verdict.clone(),
                None => {
                    self.missing.push(change);
                    return None;
                }
            }
        } else {
            Verdict::default()
        };
        let asks = matches!(action, ChangeAction::Rename | ChangeAction::Delete);
        let owner = asks && !verdict.allowed;
        let mut ask = verdict.ask;
        if owner && !ask.is_empty() && ask.iter().all(|a| a.to.is_some()) {
            // A bot answers what a rule asks it, not what every agent must ask the owner.
            ask.push(Ask::owner(format!("A {} needs the owner.", verb(action))));
        }
        Some(if !verdict.deny.is_empty() {
            let what = what.unwrap_or_default();
            Ruling::Deny(format!("{what}: {}", verdict.deny.join(" ")))
        } else if owner || !ask.is_empty() {
            Ruling::Ask(ask)
        } else {
            Ruling::Allow
        })
    }

    /// Ends the round when a ruling is missing.
    pub(crate) fn settled(&self) -> Result<()> {
        match self.missing.is_empty() {
            true => Ok(()),
            false => Err(Error::Unjudged),
        }
    }

    /// Like [`Judged::ruling`] for a request with one change.
    pub(crate) fn rule(
        &mut self,
        action: ChangeAction,
        before: Option<ProposedFile>,
        after: Option<ProposedFile>,
    ) -> Result<Ruling> {
        self.ruling(action, before, after).ok_or(Error::Unjudged)
    }
}

impl Vault {
    /// Runs `run`, which asks `Judged` before its first write, until each verdict is there.
    /// `run` takes the lock of the vault itself.
    pub(crate) fn judged<T>(
        &self,
        who: &Who,
        mut run: impl FnMut(&mut Judged<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut judged = Judged {
            who,
            rules: None,
            known: Vec::new(),
            missing: Vec::new(),
            stamped: Vec::new(),
            unstamped: None,
        };
        for _ in 0..MAX_ROUNDS {
            if who.agent_name().is_some() {
                let now = self.rules.now()?;
                if !judged
                    .rules
                    .as_ref()
                    .is_some_and(|old| Arc::ptr_eq(old, &now))
                {
                    judged.known.clear();
                    judged.stamped.clear();
                    judged.rules = Some(now);
                }
            }
            match run(&mut judged) {
                Err(Error::Unjudged) => {}
                done => return done,
            }
            let stamper = judged.rules.as_ref().and_then(|r| r.stamper.clone());
            if let (Some(saved), Some(stamper)) = (judged.unstamped.take(), stamper) {
                let stamped = stamper(&saved);
                judged.stamped.push((saved, stamped));
            }
            let judge = judged.rules.as_ref().and_then(|r| r.judge.clone());
            for change in std::mem::take(&mut judged.missing) {
                let verdict = match &judge {
                    Some(judge) => judge(&change).unwrap_or_else(|e| Verdict {
                        deny: vec![format!("a rule of this vault failed: {e}")],
                        ..Default::default()
                    }),
                    None => Verdict::default(),
                };
                judged.known.push((change, verdict));
            }
        }
        Err(Error::Conflict(
            "the files changed while the rules judged them; try again".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_ends_at_folder_borders_and_takes_any_spelling() {
        let set = RuleSet::new(&["Private".into(), "Caf\u{e9}/a.pdf".into()], None);
        for path in [
            "Private",
            "Private/a.md",
            "PRIVATE/x/scan.pdf",
            "Cafe\u{301}/a.pdf",
            "Caf\u{e9}/.a.pdf.highlights.json",
        ] {
            assert!(set.hides(path), "{path}");
        }
        for path in [
            "Private.md",
            "Privates/a.md",
            "x/Private/a.md",
            "Caf\u{e9}/b.pdf",
            "",
        ] {
            assert!(!set.hides(path), "{path}");
        }
    }

    #[test]
    fn rules_that_did_not_load_stop_every_look() {
        let rules = Rules::default();
        rules.check_seen("a.md").unwrap();
        rules.set(Err("config.ts did not load".into()));
        assert!(
            matches!(rules.check_seen("a.md"), Err(Error::Denied(why)) if why.contains("did not load"))
        );
    }
}
