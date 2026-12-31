//! The engine protocol: one JSON object per line each way over the local socket.
//! Each request has an `id`, and its reply carries the same `id`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Raised when an `Op` or its reply changes in a way an older engine cannot serve.
/// A client restarts an engine that reports a lower number in its `status` reply.
pub const PROTOCOL_VERSION: u32 = 1;

/// Also used by tools that check paths before sending a request.
pub const SEALED_DENIAL: &str = "Only the app can access encrypted notes.";

/// A single read reply. Keep the plaintext out of diagnostics.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretText(pub zeroize::Zeroizing<String>);

impl From<String> for SecretText {
    fn from(text: String) -> Self {
        Self(zeroize::Zeroizing::new(text))
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// The part of the `status` reply that a client reads. An engine from before the
/// check sends no `protocol`, which reads as 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct StatusReply {
    #[serde(default)]
    pub protocol: u32,
    /// [`crate::release::time`] of the engine.
    #[serde(default)]
    pub time: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    /// The vault name from `vaults.json`; not needed for `open_vault`, `status` and `shutdown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
    /// The agent ID of an MCP client; none for the app. The rules of a vault bind agents only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    OpenVault {
        path: String,
    },
    Status,
    Shutdown,
    List {
        #[serde(default)]
        folder: String,
    },
    Read {
        path: String,
    },
    /// Only an app can answer an outstanding read.
    SecretText {
        #[serde(rename = "read_id")]
        id: String,
        /// None when the owner said no.
        text: Option<SecretText>,
    },
    Search {
        query: String,
        #[serde(default = "default_limit")]
        limit: usize,
    },
    /// Only the app can drop older versions. Each note goes with the hash it must still have.
    PurgeVersions {
        notes: Vec<(String, String)>,
    },
    /// Record a pending purge before writing a verified secret part.
    SealPart {
        path: String,
        base: String,
        text: SecretText,
    },
    /// Only the app can replace a clear note with verified armor.
    SealNote {
        path: String,
        base: String,
        armor: SecretText,
    },
    Create {
        path: String,
        text: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Write {
        path: String,
        base: String,
        text: String,
        #[serde(default)]
        reason: Option<String>,
        /// Allows replacing stored bytes that are not valid UTF-8, such as after a
        /// read whose reply said `lossy`; without it such a write is refused.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lossy: bool,
    },
    Edit {
        path: String,
        base: String,
        old: String,
        new: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Rename {
        from: String,
        to: String,
        /// The folder of the note `from`, whose files go along to the folder of `to`. Not for
        /// agents.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    },
    Delete {
        path: String,
        #[serde(default)]
        base: Option<String>,
        /// More files that go to Trash in the same group. Not for agents.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        with: Vec<String>,
        #[serde(default)]
        reason: Option<String>,
    },
    Backlinks {
        path: String,
    },
    Outlinks {
        path: String,
    },
    Nearby {
        path: String,
        #[serde(default = "default_depth")]
        depth: usize,
    },
    Tags,
    Tasks,
    History {
        #[serde(default)]
        path: Option<String>,
        #[serde(default = "default_limit")]
        limit: usize,
        /// Records whose `seq` is above this one, by `seq`, in place of the newest first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<i64>,
    },
    Rollback {
        change: i64,
    },
    /// Reads one snapshot's UTF-8 text by blake3 hash for the app's history diff view.
    Snapshot {
        hash: String,
    },
    /// Turns the connection into a stream of `Event` lines for the vault. The
    /// reply comes first; after it the connection takes no more requests.
    Subscribe,
    /// Names the request's `agent` as the agent of this connection, so `agents`
    /// lists it while the connection stays open. A name with a key needs it here.
    Hello {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    /// The agents with an open connection, sorted. A `subscribe` stream then
    /// sends `Event::Agents` on each change of this list.
    Agents,
    /// Lists pending suggestions, optionally filtered to one note path.
    Suggestions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// The pending suggestions that wait for the request's `agent`.
    Reviews,
    /// For the app, or the bot that every rule asks: applies a pending suggestion with the
    /// attribution of its agent.
    AcceptSuggestion {
        #[serde(rename = "suggestion")]
        id: u64,
    },
    /// For the app, or the bot that every rule asks: drops a pending suggestion.
    RejectSuggestion {
        #[serde(rename = "suggestion")]
        id: u64,
    },
    /// Lists active agent presence entries.
    Presence,
    /// App-only: reports or clears the user's active caret position for the typing guard.
    Caret {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    /// Broadcasts a UI command to subscribed app windows on this vault.
    UiCommand {
        action: UiAction,
    },
    /// Every paper of the vault's `.bib` files, as a [`PapersReply`].
    Papers,
    /// Links that cite the paper `key`, in the shape that `backlinks` gives.
    CitedBy {
        key: String,
    },
    /// App-only: the PDF outside the vault that the `.bib` entry of `key` names, as a
    /// [`PaperPdfReply`].
    PaperPdf {
        key: String,
    },
    /// The whole entries of papers, by their exact keys, for a list of references. The app
    /// alone may ask. Reply: a list of [`PaperEntry`].
    PaperEntries {
        keys: Vec<String>,
    },
    /// App-only: the socket of the vault's script program, as a [`ScriptReply`]. Starts the
    /// program when it does not run.
    Script {
        /// The user asked for it, so earlier crashes do not count.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        again: bool,
    },
    /// Agent-only: the settings of the vault that an agent may see, all of them or those whose
    /// name is one of `names` or starts with one and a dot.
    SettingsRead {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        names: Vec<String>,
    },
    /// Agent-only: offers a change of the theme, which the owner keeps or discards in the app.
    /// `changes` has a value by the name of its setting, or null for the default.
    SettingsSuggest {
        name: String,
        changes: Map<String, Value>,
    },
    /// App-only: the settings that agents suggest, as `Event::SettingsCards` has them.
    SettingsCards,
    /// App-only: what the owner did with a suggestion for the settings.
    SettingsAnswer {
        #[serde(rename = "suggestion")]
        id: u64,
        outcome: SettingsOutcome,
    },
}

/// A theme that an agent suggests, until the owner answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsSuggestion {
    pub id: u64,
    pub agent: String,
    /// The agent proved its name with a key.
    pub keyed: bool,
    /// What the agent calls it, one line.
    pub name: String,
    /// See `Op::SettingsSuggest`.
    pub changes: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsOutcome {
    /// The config has the changes.
    Kept,
    Discarded,
    /// The owner kept it, and the write of the config did not work.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptReply {
    pub socket: std::path::PathBuf,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PapersReply {
    /// Sorted by key. A key that two entries share comes once, from the first entry.
    pub papers: Vec<PaperRow>,
    pub problems: Vec<BibProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperRow {
    #[serde(flatten)]
    pub paper: rnote_core::Paper,
    /// The `.bib` file that holds the entry, as a vault path.
    pub bib: String,
    /// The note whose `citekey` property is this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An entry that was left out, or a whole file when `line` is 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibProblem {
    pub bib: String,
    /// Counted from 1.
    pub line: usize,
    pub message: String,
}

/// One entry of a `.bib` file with the fields that it takes from others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperEntry {
    pub key: String,
    /// In BibLaTeX.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperPdfReply {
    /// An absolute path; none when the entry names no PDF that exists.
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UiAction {
    OpenTab {
        path: String,
        #[serde(default)]
        split: Option<String>,
    },
    CloseTab {
        #[serde(default)]
        path: Option<String>,
    },
    Split {
        direction: String,
    },
    FocusPane {
        direction: String,
    },
    ToggleSidebar {
        #[serde(default)]
        open: Option<bool>,
    },
    ToggleRightPanel {
        #[serde(default)]
        open: Option<bool>,
    },
    ToggleBottomPanel {
        #[serde(default)]
        open: Option<bool>,
    },
    OpenPane {
        id: String,
        #[serde(default)]
        split: Option<String>,
    },
    ReloadExtensions {
        /// The engine sets it for each agent.
        #[serde(default)]
        by_agent: bool,
    },
    RunCommand {
        name: String,
    },
    Notice {
        message: String,
    },
}

/// One line of a `subscribe` stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// App only. The id expires with this read.
    SecretRead {
        id: String,
        conn: u64,
        agent: String,
        keyed: bool,
        path: String,
    },
    /// A connection can no longer use its approvals.
    AgentLeft { conn: u64 },
    /// A change record became final.
    Change { record: Box<ChangeRecord> },
    /// The subscriber fell behind and lost events; read `history` with `after`.
    Lagged,
    /// The list that `agents` returns changed. Sent once per burst of changes,
    /// with the list as it is after the burst.
    Agents { agents: Vec<String> },
    /// Pending suggestions for `path` changed.
    Suggestions {
        path: String,
        suggestions: Vec<Suggestion>,
    },
    /// Active agent presence list changed.
    Presence { presence: Vec<Presence> },
    /// A UI command broadcast to subscribed app windows on this vault.
    UiCommand { action: UiAction },
    /// App only. The settings that agents suggest changed; these wait now, oldest first.
    SettingsCards { cards: Vec<SettingsSuggestion> },
}

/// What a [`Suggestion`] does when the user accepts it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SuggestedAct {
    #[default]
    Edit,
    Create,
    Rename {
        to: String,
    },
    Delete,
}

/// What a rule asks about a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub text: String,
    /// The bot that may answer in place of the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

impl Ask {
    /// An ask that only the owner answers.
    pub fn owner(text: impl Into<String>) -> Self {
        let text = text.into();
        Self { text, to: None }
    }
}

/// A queued agent change awaiting user approval or delayed by the typing guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: u64,
    #[serde(default)]
    pub act: SuggestedAct,
    pub path: String,
    /// The hash of the file that the agent saw; empty for a create.
    pub base: String,
    /// The new text; empty for a rename and a delete.
    pub text: String,
    pub agent: String,
    #[serde(default)]
    pub reason: Option<String>,
    /// What the rules of the vault ask about it.
    #[serde(default)]
    pub why: Vec<Ask>,
    pub time_ms: i64,
    pub held: bool,
}

/// The most recent note an agent read or edited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub agent: String,
    pub path: String,
    pub kind: String,
    #[serde(default)]
    pub line: Option<usize>,
    pub time_ms: i64,
    /// Its last connection ended after this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
}

/// A change record as the engine sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub id: i64,
    pub group: Option<i64>,
    /// `write`, `create`, `delete` or `move`.
    pub kind: String,
    pub path: String,
    /// The new path of a move.
    pub path2: Option<String>,
    /// The hash before the change, as hex.
    pub parent: Option<String>,
    /// The hash after the change, as hex.
    pub new: Option<String>,
    /// `app`, `outside` or `agent:<id>`.
    pub writer: String,
    pub reason: Option<String>,
    pub time_ms: i64,
    /// `done`, `kept` or `aborted`.
    pub state: String,
    /// The replay cursor: give the last one seen to `history` as `after`.
    #[serde(default)]
    pub seq: Option<i64>,
}

fn default_limit() -> usize {
    50
}

fn default_depth() -> usize {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    NotFound,
    Conflict,
    NeedsApproval,
    Denied,
    Bad,
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub kind: ErrorKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNote {
    pub path: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskItemRow {
    pub path: String,
    pub line: usize,
    pub done: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotReply {
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TasksReply {
    pub notes: Vec<TaskNote>,
    pub items: Vec<TaskItemRow>,
}

/// One reply line. `ok` borrows the raw JSON text of the result from the line.
#[derive(Debug, Serialize, Deserialize)]
pub struct Response<'a> {
    pub id: u64,
    #[serde(default, borrow, skip_serializing_if = "Option::is_none")]
    pub ok: Option<&'a serde_json::value::RawValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip() {
        let line = r#"{"id":3,"vault":"Notes","agent":"codex","op":"edit","path":"a.md","base":"ab","old":"x","new":"y"}"#;
        let r: Request = serde_json::from_str(line).unwrap();
        assert_eq!(r.agent.as_deref(), Some("codex"));
        assert!(matches!(&r.op, Op::Edit { old, reason: None, .. } if old == "x"));
        let back: Request = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
        let s: Request = serde_json::from_str(r#"{"id":1,"op":"search","query":"q"}"#).unwrap();
        assert_eq!(
            s.op,
            Op::Search {
                query: "q".into(),
                limit: 50
            }
        );
        let acc = Request {
            id: 9,
            vault: Some("Notes".into()),
            agent: None,
            op: Op::AcceptSuggestion { id: 42 },
        };
        let acc_back: Request =
            serde_json::from_str(&serde_json::to_string(&acc).unwrap()).unwrap();
        assert_eq!(acc_back, acc);
        let line = r##"{"id":4,"op":"settings_suggest","name":"Warm","changes":{"theme.light.page":"#fff","theme.mode":null}}"##;
        let offer: Request = serde_json::from_str(line).unwrap();
        assert!(matches!(&offer.op, Op::SettingsSuggest { changes, .. } if changes.len() == 2));
        let answer = r#"{"id":5,"op":"settings_answer","suggestion":7,"outcome":"kept"}"#;
        let answer: Request = serde_json::from_str(answer).unwrap();
        let outcome = SettingsOutcome::Kept;
        assert_eq!(
            (answer.id, answer.op),
            (5, Op::SettingsAnswer { id: 7, outcome })
        );
    }
}
