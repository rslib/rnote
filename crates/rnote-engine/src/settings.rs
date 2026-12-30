//! The settings of a vault for its agents: what they can read, and the themes that they suggest.
//! The owner answers a suggestion in the app, which also writes the config.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rnote_client::proto::{SettingsOutcome, SettingsSuggestion};
use rnote_client::script::config_edit::{self, Config, Current, STARTER};
use rnote_client::script::settings::{
    ATTACHMENTS, DAILY_DIR, DAILY_FORMAT, DAILY_TEMPLATE, SETTINGS, Setting, TEMPLATES,
};
use rnote_client::script::theme::{
    BASES, FULL, InUse, Kind, LIST_LINES, Part, SizeName, Source, Suggested, ThemeValues,
    is_hard_to_read, nearest, suggest,
};
use rnote_client::script::{ConfigHashes, ConfigScope};
use rnote_client::{agent_label, is_hidden_char};
use rnote_core::hash;
use serde_json::{Map, Value, json};

use crate::gate::Loaded;
use crate::history::now_ms;
use crate::rules::RuleSet;
use crate::{Error, Result};

const MOST_CARDS: usize = 4;
/// The least time between two suggestions of one agent, so the owner can answer the first.
const PAUSE: Duration = Duration::from_secs(3);
/// The agents whose last answer the engine remembers.
const MOST_ANSWERS: usize = 64;
const LONGEST_NAME: usize = 60;
const LONGEST_AGENT: usize = 128;
/// The names of one read.
const MOST_NAMES: usize = 64;
/// No agent and no theme has the name of the app, so a card never looks like one of its own.
const APP_NAME: &str = "rnote";
const FAILED: &str = "rnote could not write the config.ts of this vault";

/// The folders and names that agents can read. A change of one could move private notes to a
/// place that agents see, so none can be suggested.
const PLACES: [&str; 5] = [
    DAILY_DIR,
    DAILY_FORMAT,
    DAILY_TEMPLATE,
    TEMPLATES,
    ATTACHMENTS,
];

/// The suggestions of one vault, in memory only.
pub(crate) struct Queue {
    next_id: u64,
    cards: Vec<SettingsSuggestion>,
    /// When each agent of `cards` suggested last.
    since: Vec<Instant>,
    /// The last one of each agent that the owner answered.
    answers: VecDeque<(SettingsSuggestion, SettingsOutcome)>,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            // Starts at the time, so an answer to a card of an engine that ended meets no new one.
            next_id: now_ms().max(1).cast_unsigned(),
            cards: Vec::new(),
            since: Vec::new(),
            answers: VecDeque::new(),
        }
    }
}

impl Queue {
    pub(crate) fn cards(&self) -> &[SettingsSuggestion] {
        &self.cards
    }

    /// Adds a suggestion, in the place of the one that waits of the same agent. Gives its ID.
    /// With no place left, an agent with a key takes the one of the oldest without.
    pub(crate) fn push(
        &mut self,
        agent: String,
        keyed: bool,
        name: String,
        changes: Map<String, Value>,
        now: Instant,
    ) -> Result<u64> {
        let own = self.cards.iter().position(|card| card.agent == agent);
        if own.is_some_and(|at| now.duration_since(self.since[at]) < PAUSE) {
            return Err(Error::Bad(format!(
                "your last suggestion is new; wait {} seconds before the next one",
                PAUSE.as_secs()
            )));
        }
        if own.is_none() && self.cards.len() >= MOST_CARDS {
            let keyless = self.cards.iter().position(|card| !card.keyed);
            let Some(at) = keyless.filter(|_| keyed) else {
                return Err(Error::Bad(format!(
                    "{MOST_CARDS} suggestions of other agents wait; try again when the owner answered"
                )));
            };
            self.take(at);
        }
        // So an agent that loses its place does not read the answer to an older one.
        self.answers.retain(|(old, _)| old.agent != agent);
        let id = self.next_id;
        self.next_id += 1;
        let card = SettingsSuggestion {
            id,
            agent,
            keyed,
            name,
            changes,
        };
        match own {
            Some(at) => (self.cards[at], self.since[at]) = (card, now),
            None => {
                self.cards.push(card);
                self.since.push(now);
            }
        }
        Ok(id)
    }

    fn take(&mut self, at: usize) -> SettingsSuggestion {
        self.since.remove(at);
        self.cards.remove(at)
    }

    pub(crate) fn answer(&mut self, id: u64, outcome: SettingsOutcome) -> Result<()> {
        let at = self.cards.iter().position(|card| card.id == id);
        let at = at.ok_or_else(|| Error::NotFound("this suggestion does not wait".into()))?;
        let mut card = self.take(at);
        card.changes = Map::new();
        self.answers.retain(|(old, _)| old.agent != card.agent);
        self.answers.push_back((card, outcome));
        if self.answers.len() > MOST_ANSWERS {
            self.answers.pop_front();
        }
        Ok(())
    }

    /// What became of the last suggestion of `agent`.
    pub(crate) fn last(&self, agent: &str) -> Option<Value> {
        let waits = self.cards.iter().find(|card| card.agent == agent);
        if let Some(card) = waits {
            return Some(json!({ "id": card.id, "name": card.name, "state": "waiting" }));
        }
        let (card, outcome) = self.answers.iter().find(|(card, _)| card.agent == agent)?;
        let mut last = json!({ "id": card.id, "name": card.name, "state": outcome });
        if *outcome == SettingsOutcome::Failed {
            last["reason"] = FAILED.into();
        }
        Some(last)
    }
}

/// Fails for a text that cannot stand on a card.
fn check_text(what: &str, text: &str, most: usize) -> Result<()> {
    if text.chars().nth(most).is_some() {
        return Err(Error::Bad(format!("{what} has more than {most} letters")));
    }
    // A card shows the label, which is only the start of a long name.
    if agent_label(text).eq_ignore_ascii_case(APP_NAME) {
        return Err(Error::Bad(format!("{what} cannot be {APP_NAME}")));
    }
    let has_gap = text.split(char::is_whitespace).any(str::is_empty);
    if has_gap || text.contains(is_hidden_char) || text.contains('"') {
        return Err(Error::Bad(format!(
            "{what} must be one line of plain text with single spaces and no quote"
        )));
    }
    Ok(())
}

/// Fails when a read asks for too many names.
pub(crate) fn check_asked(names: &[String]) -> Result<()> {
    match names.len() > MOST_NAMES {
        true => Err(Error::Bad(format!("give at most {MOST_NAMES} names"))),
        false => Ok(()),
    }
}

pub(crate) fn check_names(agent: &str, name: &str) -> Result<()> {
    check_text("the name of an agent that suggests", agent, LONGEST_AGENT)?;
    check_text("name", name, LONGEST_NAME)
}

/// The settings of a vault from its files and its loaded scripts, which know the same text.
pub(crate) struct Facts {
    vault: Config,
    global: Config,
    text: String,
    loaded: Loaded,
    given: ThemeValues,
    theme: InUse,
}

fn said(file: &Config, path: &str) -> Option<Current> {
    match file.get(path) {
        // The file can have settings that the reader does not see.
        Current::Unset if file.refused.is_some() => None,
        current => Some(current),
    }
}

impl Facts {
    /// Fails when the scripts do not have the texts of `vault` and `global` loaded, as the rules
    /// can then also be old. `given` is the theme that the scripts gave.
    pub(crate) fn new(
        vault: Option<String>,
        global: Option<String>,
        loaded: Loaded,
        given: ThemeValues,
    ) -> Result<Self> {
        let hashed = |text: &Option<String>| text.as_ref().map(|text| hash(text.as_bytes()));
        let configs = ConfigHashes {
            vault: hashed(&vault),
            global: hashed(&global),
        };
        if configs != loaded.configs {
            return Err(Error::Conflict(
                "the settings changed and are not loaded yet; try again".into(),
            ));
        }
        let text = vault.unwrap_or_else(|| STARTER.into());
        let mut facts = Self {
            vault: config_edit::read(&text),
            global: config_edit::read(global.as_deref().unwrap_or(STARTER)),
            text,
            loaded,
            given,
            theme: InUse::default(),
        };
        let scope = ConfigScope::Vault;
        facts.theme = InUse::read(scope, None, Some(&facts.given), |scope, path| {
            facts.said(scope, path)
        });
        facts.theme.follow(scope, &facts.given, |_, _| false);
        Ok(facts)
    }

    fn said(&self, scope: ConfigScope, path: &str) -> Option<Current> {
        match scope {
            ConfigScope::Vault => said(&self.vault, path),
            ConfigScope::Global => said(&self.global, path),
        }
    }

    /// The rules of the scripts that gave these facts.
    pub(crate) fn rules(&self) -> Result<Arc<RuleSet>> {
        self.loaded.rules.now()
    }

    /// Checks `changes`. An error has a line for each one that is wrong.
    pub(crate) fn suggest(&self, changes: &Map<String, Value>) -> Result<Suggested> {
        let said = |scope, path: &str| self.said(scope, path);
        suggest(changes, &self.text, &self.theme, Some(&self.given), said)
            .map_err(|errors| Error::Bad(format!("nothing was suggested\n{}", errors.join("\n"))))
    }

    /// The settings with a name in `names` or under one of them. All of them for no name.
    pub(crate) fn rows(&self, names: &[String], rules: &RuleSet) -> Result<Vec<Value>> {
        let places = || SETTINGS.iter().filter(|s| PLACES.contains(&s.path));
        let all = || {
            Part::all()
                .map(Part::path)
                .chain(places().map(|s| s.path.into()))
        };
        let is_in = |path: &str, name: &str| {
            path.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        for name in names {
            if !all().any(|path| is_in(&path, name)) {
                let short: String = name.chars().take(LONGEST_NAME).collect();
                let near = nearest(&short, all());
                return Err(Error::Bad(format!(
                    "no setting has the name {short:?}.{near}"
                )));
            }
        }
        let is_asked = |path: &str| names.is_empty() || names.iter().any(|name| is_in(path, name));
        let theme = Part::all().filter(|part| is_asked(&part.path()));
        let places = places().filter(|s| is_asked(s.path));
        Ok(theme
            .map(|part| self.theme_row(part))
            .chain(places.map(|setting| self.place_row(setting, rules)))
            .collect())
    }

    fn theme_row(&self, part: Part) -> Value {
        let setting = part.setting();
        let values = &self.theme.values;
        let by_code = self.theme.is_by_code(part);
        let mut row = json!({
            "name": part.path(),
            "help": setting.doc,
            "value": values.shown(part),
            "set_by": match self.theme.source(part) {
                Source::Own | Source::Code(ConfigScope::Vault, _) => "vault",
                Source::Code(ConfigScope::Global, _) => "all vaults",
                Source::Below if values.get(part).is_some() => "all vaults",
                Source::Below => "default",
            },
            "can_suggest": part.can_suggest() && !by_code,
        });
        if by_code {
            row["by_code"] = true.into();
        }
        let mut start = ThemeValues::default();
        if part != Part::Base {
            let base = values.get(Part::Base);
            start.put(Part::Base, base.as_ref()).ok();
        }
        row["default"] = start.shown(part);
        match setting.kind {
            Kind::Mode => {
                row["kind"] = "choice".into();
                row["choices"] = json!(["system", "light", "dark"]);
            }
            Kind::Base => {
                row["kind"] = "choice".into();
                row["choices"] = BASES.iter().map(|base| base.name).collect();
            }
            Kind::ListLines => {
                row["kind"] = "choice".into();
                row["choices"] = LIST_LINES.iter().map(|lines| lines.0).collect();
            }
            Kind::Font(..) => row["kind"] = "font".into(),
            Kind::Size {
                name,
                min,
                max,
                step,
                unit,
                ..
            } => {
                let number = rnote_client::script::theme::size_value;
                row["kind"] = "number".into();
                row["min"] = number(min);
                row["max"] = number(max);
                row["step"] = number(step);
                if !unit.is_empty() {
                    row["unit"] = unit.into();
                }
                if name == SizeName::LineWidth {
                    row["or"] = FULL.into();
                }
            }
            Kind::Color(..) | Kind::Colors => row["kind"] = "color".into(),
        }
        if let Part::Color { dark, name } = part
            && name.need().is_some()
        {
            let colors = values.colors(dark);
            let (color, page) = (colors[name as usize], colors[0]);
            row["contrast"] = short(color.contrast(page));
            if is_hard_to_read(name, color, page) {
                row["low_contrast"] = true.into();
            }
        }
        row
    }

    fn place_row(&self, setting: &Setting, rules: &RuleSet) -> Value {
        let in_use = &self.loaded.settings;
        let mut set_by = "default";
        let mut value = Some(setting.default.to_string());
        for (scope, name) in [
            (ConfigScope::Global, "all vaults"),
            (ConfigScope::Vault, "vault"),
        ] {
            value = match self.said(scope, setting.path) {
                Some(Current::Unset) => continue,
                Some(Current::Plain { value, .. }) => setting
                    .show(&value)
                    .and_then(|text| setting.check(&text).ok()),
                _ => None,
            };
            set_by = name;
        }
        let by_code = match setting.path {
            ATTACHMENTS => self.loaded.attachments_by_code,
            path => path.starts_with("daily.") && self.loaded.daily_by_code,
        };
        let value = value.filter(|text| !by_code && setting.agrees(text, in_use));
        let mut row = json!({
            "name": setting.path,
            "help": setting.help,
            "kind": "text",
            "default": setting.default,
            "set_by": set_by,
            "can_suggest": false,
        });
        let under = |folder: &str, text: &str| format!("{folder}/{text}");
        let hides = |text: &str| match setting.path {
            DAILY_FORMAT => {
                rules.hides(&in_use.daily_dir) || rules.hides(&under(&in_use.daily_dir, text))
            }
            DAILY_TEMPLATE => rules.hides(text) || rules.hides(&under(&in_use.templates_dir, text)),
            _ => rules.hides(text),
        };
        match value {
            None => row["by_code"] = true.into(),
            Some(text) if hides(&text) => row["hidden"] = true.into(),
            Some(text) => row["value"] = text.into(),
        }
        row
    }
}

/// The contrast with two digits.
fn short(contrast: f64) -> Value {
    ((contrast * 100.0).round() / 100.0).into()
}

/// The reply to a suggestion that waits for the owner now.
pub(crate) fn told(id: u64, suggested: &Suggested) -> Value {
    let steps = suggested.steps.iter();
    let low = suggested.low_contrast.iter();
    json!({
        "id": id,
        "state": "waiting",
        "changes": steps
            .map(|s| json!({ "name": s.part.path(), "from": s.from, "to": s.to }))
            .collect::<Value>(),
        "low_contrast": low
            .map(|l| json!({
                "name": l.part.path(),
                "contrast": short(l.contrast),
                "readable": l.fix.hex(),
            }))
            .collect::<Value>(),
    })
}

#[cfg(test)]
mod tests;
