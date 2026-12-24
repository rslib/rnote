//! `rnote rules check`: what the checks of a vault's config say about each note, and how many
//! files each rule matches.

use std::path::Path;
use std::time::Duration;

use rnote_client::Client;
use rnote_client::proto::{Op, ScriptReply};
use rnote_client::script::{RuleList, Script, ScriptEvent, ScriptState};
use rnote_core::{QueryNote, QuerySpec, fold, is_at_or_in, parse_query_spec};

use crate::engine::{NoteText, Opened};
use crate::workspace::is_note_path;

/// The time for the first load of the config.
const LOAD_WAIT: Duration = Duration::from_secs(30);

#[derive(serde::Deserialize)]
struct Listed {
    path: String,
}

/// One rule of the config and the files that it matches.
struct Row {
    name: String,
    kind: Kind,
    files: usize,
}

enum Kind {
    /// The folded path of a `hide`.
    Hide(String),
    Files(QuerySpec),
    Notes(QuerySpec),
}

fn rows(rules: &RuleList) -> Vec<Row> {
    let row = |name, kind| Row {
        name,
        kind,
        files: 0,
    };
    let hide = |at: &String| row(format!("hide {at}"), Kind::Hide(fold(at).into_owned()));
    let mut out: Vec<Row> = rules.hide.iter().map(hide).collect();
    for rule in &rules.allows {
        let actions = serde_json::to_value(&rule.actions).unwrap_or_default();
        let actions = (actions.as_array().into_iter().flatten())
            .filter_map(|a| a.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let kind = Kind::Files(parse_query_spec(&rule.query));
        out.push(row(format!("allow {actions} of {}", rule.query), kind));
    }
    for query in &rules.checks {
        let kind = Kind::Notes(parse_query_spec(query));
        out.push(row(format!("check {query}"), kind));
    }
    for query in &rules.guards {
        let kind = Kind::Files(parse_query_spec(query));
        out.push(row(format!("guard {query}"), kind));
    }
    out
}

impl Row {
    /// Counts `note` when the rule matches it.
    fn see(&mut self, note: &QueryNote) {
        let hit = match &self.kind {
            Kind::Hide(at) => is_at_or_in(&fold(&note.path), at),
            Kind::Files(spec) => spec.matches(note, true),
            Kind::Notes(spec) => spec.matches(note, false),
        };
        self.files += usize::from(hit);
    }

    fn line(&self) -> String {
        let of = match self.kind {
            Kind::Notes(_) => "note",
            _ => "file",
        };
        match self.files {
            0 => format!("{}: matches nothing", self.name),
            1 => format!("{}: 1 {of}", self.name),
            n => format!("{}: {n} {of}s", self.name),
        }
    }
}

/// Why the rules of `state` cannot be used, if so.
fn blocked(state: &ScriptState) -> Option<String> {
    if state.waiting.is_some() {
        return Some("the config waits for you: open the vault in rnote and allow it".into());
    }
    let why = state.notice.as_deref().unwrap_or("it did not load");
    state.failed.then(|| format!("the config failed: {why}"))
}

/// Prints what it finds. True when no note has a problem.
pub async fn check(vault: &Path) -> Result<bool, String> {
    let root = std::fs::canonicalize(vault).map_err(|e| format!("{}: {e}", vault.display()))?;
    if root.join(".rnote/rules.toml").symlink_metadata().is_ok() {
        return Err(
            "move the rules of .rnote/rules.toml to .rnote/config.ts, then delete it. \
            Until then agents can do nothing in this vault"
                .into(),
        );
    }
    let mut engine = Client::connect_or_spawn()
        .await
        .map_err(|e| format!("cannot start the engine: {e}"))?;
    let path = root.to_str().ok_or("the path is not UTF-8")?.to_string();
    let open = Op::OpenVault { path };
    let Opened { name } = (engine.call_as(None, None, &open).await).map_err(|e| e.to_string())?;
    let name = Some(name.as_str());
    let asked = Op::Script { again: false };
    let ScriptReply { socket } = (engine.call_as(name, None, &asked).await)
        .map_err(|e| format!("the scripts do not run: {e}"))?;
    let (script, mut events) = Script::connect(&socket)
        .await
        .map_err(|e| format!("the scripts do not run: {e}"))?;
    let first = async {
        loop {
            match events.recv().await {
                Some(ScriptEvent::State(state)) => return Ok(state),
                Some(_) => {}
                None => return Err("the scripts stopped".to_string()),
            }
        }
    };
    let state = (tokio::time::timeout(LOAD_WAIT, first).await)
        .map_err(|_| "the config takes too long to load".to_string())??;
    if let Some(why) = blocked(&state) {
        return Err(why);
    }
    let rules = &state.manifest.rules;
    if *rules == RuleList::default() {
        println!("This vault has no rules.");
        return Ok(true);
    }

    let mut rows = rows(rules);
    let all = Op::List {
        folder: String::new(),
    };
    let files: Vec<Listed> = (engine.call_as(name, None, &all).await).map_err(|e| e.to_string())?;
    let (mut problems, mut notes) = (0, 0);
    for Listed { path } in files {
        if !is_note_path(&path) {
            let file = QueryNote::named(&path);
            rows.iter_mut().for_each(|row| row.see(&file));
            continue;
        }
        let read = Op::Read { path: path.clone() };
        let NoteText { text, .. } = match engine.call_as(name, None, &read).await {
            Ok(note) => note,
            Err(e) => {
                println!("{path}: cannot be read: {e}");
                problems += 1;
                notes += 1;
                continue;
            }
        };
        let note = QueryNote::read(&path, &text);
        rows.iter_mut().for_each(|row| row.see(&note));
        let checked =
            |row: &Row| matches!(&row.kind, Kind::Notes(spec) if spec.matches(&note, false));
        if !rows.iter().any(checked) {
            continue;
        }
        let said = (script.problems(&path, &text).await).map_err(|e| e.to_string())?;
        for problem in &said {
            println!("{path}: {problem}");
        }
        problems += said.len();
        notes += usize::from(!said.is_empty());
    }
    if problems > 0 {
        println!();
    }
    for row in &rows {
        println!("{}", row.line());
    }
    let s = |n: usize| if n == 1 { "" } else { "s" };
    match problems {
        0 => println!("No problems."),
        n => println!("{n} problem{} in {notes} note{}.", s(n), s(notes)),
    }
    Ok(problems == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rnote_client::script::{AllowRule, ChangeAction};

    #[test]
    fn each_rule_counts_the_files_that_it_matches() {
        let rules = RuleList {
            hide: vec!["Private".into()],
            allows: vec![AllowRule {
                query: "type:any path:Inbox/".into(),
                actions: vec![ChangeAction::Rename, ChangeAction::Delete],
            }],
            checks: vec!["tag:paper".into()],
            guards: vec!["path:Old/".into()],
        };
        let mut rows = rows(&rules);
        for note in [
            QueryNote::read("private/a.md", "x"),
            QueryNote::read("Inbox/p.md", "#paper"),
            QueryNote::named("Inbox/scan.pdf"),
        ] {
            rows.iter_mut().for_each(|row| row.see(&note));
        }
        let lines: Vec<String> = rows.iter().map(Row::line).collect();
        assert_eq!(
            lines,
            [
                "hide Private: 1 file",
                "allow rename, delete of type:any path:Inbox/: 2 files",
                "check tag:paper: 1 note",
                "guard path:Old/: matches nothing",
            ]
        );
    }

    #[test]
    fn a_config_that_waits_or_failed_blocks_the_check() {
        let mut state = ScriptState::default();
        assert_eq!(blocked(&state), None);
        state.failed = true;
        state.notice = Some("x is not defined".into());
        assert_eq!(
            blocked(&state).as_deref(),
            Some("the config failed: x is not defined")
        );
    }
}
