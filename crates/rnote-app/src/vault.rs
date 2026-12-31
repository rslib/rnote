//! One open vault as the views see it: the file list, the open notes, the pane
//! layout and the calls to the engine. Views read it and call its methods.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, EventEmitter, Global, SharedString, Task,
    WeakEntity,
};
use rnote_client::proto::{
    ChangeRecord, ErrorKind, Event, Op, Presence, Suggestion, TasksReply, UiAction,
};
use rnote_core::{
    CellRefusal, FileKind, PropNode, PropScalar, PropStep, Resolution, VaultConfig, is_bib_path,
    is_style_path,
};

use crate::engine::{
    Engine, EngineError, Feed, NoteText as Read, Opened, Renamed, Trashed, Watch, Written,
};
use crate::graph_view::is_graph_tab;
use crate::history_view;
use crate::note_tabs::{is_note_tab, note_of};
use crate::note_view::{self, Backlink};
use crate::paths::{NoteList, Paths};
use crate::sidebar::{recent, tree};
use crate::smoke;
use crate::state::{Saved, VaultState};
use crate::workspace::layout::{Layout, renamed};
use crate::workspace::{Workspace, is_note_path};

mod offers;
mod papers;
pub(crate) mod remember;
mod sealing;
pub(crate) use offers::offer_title;
pub use papers::{PaperRefresh, refreshed_paper};

#[cfg(test)]
thread_local! { static FOLDER_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// How long the "Starting" mark waits for the engine before it shows.
const SLOW_START: Duration = Duration::from_secs(1);
/// How many notes that only link cards read stay loaded.
pub(crate) const PEEK_KEEP: usize = 32;

/// How long a notice stays.
pub(crate) const NOTICE_FOR: Duration = Duration::from_secs(5);

/// The most change records one `history` call reads when the stream lagged.
const LAG_PAGE: usize = 200;

/// How long a catch-up waits before it reads `history` again after a failed read.
const CATCH_UP_RETRY: Duration = Duration::from_secs(1);

/// The start of the notice while `history` fails; the engine's error follows.
const NO_HISTORY: &str = "Cannot read the change history, so outside changes may not show: ";

/// One row of a `backlinks` reply; the app needs the linking note and where the link is.
#[derive(Debug, Clone, serde::Deserialize)]
struct BackRow {
    src: String,
    start: usize,
}

/// The backlinks of one note as last read. A change to another note makes them stale.
#[derive(Debug, Default)]
struct Backs {
    rows: Vec<Backlink>,
    fresh: bool,
    loading: bool,
}

/// The most change records a history tab lists.
const HISTORY_CAP: usize = 50;
/// The most bytes of note texts kept for diffs, and of one text among them.
const TEXTS_MAX: usize = 8 << 20;
const TEXT_MAX: usize = 1 << 20;

/// The most agent writes kept for the margin's change marks.
const AGENT_EDITS_MAX: usize = 200;

/// Note texts the app has read, by hash, oldest first, for the history's diffs:
/// the engine names the texts of a change record by hash only.
#[derive(Debug, Default)]
struct Texts {
    by_hash: HashMap<String, SharedString>,
    order: VecDeque<String>,
    bytes: usize,
    kept: u64,
}

impl Texts {
    fn keep(&mut self, hash: &str, text: SharedString) {
        if text.len() > TEXT_MAX || self.by_hash.contains_key(hash) {
            return;
        }
        self.kept += 1;
        self.bytes += text.len();
        self.order.push_back(hash.to_string());
        self.by_hash.insert(hash.to_string(), text);
        while self.bytes > TEXTS_MAX
            && let Some(old) = self.order.pop_front()
        {
            self.bytes -= self.by_hash.remove(&old).map_or(0, |t| t.len());
        }
    }
}

/// The change records of one note as last read, newest first.
#[derive(Debug, Default)]
struct NoteHistory {
    rows: Option<Arc<[ChangeRecord]>>,
    fresh: bool,
    loading: bool,
}

/// The tree's `List` calls: at most one runs, and a refresh asked for while it runs
/// makes one more run after it, since its reply may predate the change.
#[derive(Debug, Default)]
struct Refresh {
    running: bool,
    again: bool,
}

impl Refresh {
    /// True when a `List` may start now.
    fn begin(&mut self) -> bool {
        if self.running {
            self.again = true;
            return false;
        }
        self.running = true;
        true
    }

    /// Ends the `List` in flight. True when its reply is stale and another must run.
    fn end(&mut self) -> bool {
        self.running = false;
        std::mem::take(&mut self.again)
    }
}

/// The replay baseline: the newest `seq` before the stream started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Baseline {
    /// Not read yet. No note or tree is read before it, so a change the baseline
    /// covers is in every read.
    #[default]
    Waiting,
    /// `history` failed. Notes and the tree load anyway, and load again once the
    /// baseline is known, since a move meanwhile is never replayed.
    Degraded,
    Known(i64),
}

impl Baseline {
    fn seq(self) -> Option<i64> {
        match self {
            Baseline::Known(s) => Some(s),
            _ => None,
        }
    }

    fn lets_read(self) -> bool {
        self != Baseline::Waiting
    }

    /// After a failed `history` read. True the first time, when the reads start.
    fn failed(&mut self) -> bool {
        let first = *self == Baseline::Waiting;
        if first {
            *self = Baseline::Degraded;
        }
        first
    }

    /// Sets the baseline. True when notes or the tree were read before it.
    fn known(&mut self, at: i64) -> bool {
        let degraded = *self == Baseline::Degraded;
        *self = Baseline::Known(at);
        degraded
    }
}

/// A move or delete for the open editors to follow, in record order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathChange {
    Moved(String, String),
    Deleted(String),
}

/// What the vault tells every window that shows it, in record order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultEvent {
    /// The files at these paths changed, whoever wrote them.
    Changed(Vec<String>),
    /// Tabs, editors and the tree's selection follow it.
    Path(PathChange),
    /// Another writer changed a note: its path, text and hash, for its open editors.
    Disk {
        path: String,
        text: String,
        hash: String,
    },
    /// The first tree came from the engine: a main window with no tab opens a note.
    FirstTree,
    /// `rnote ctl` or an agent asks the main window to act.
    UiCommand(UiAction),
}

/// True when the app may rename or delete: the stream is live, no catch-up runs and
/// the replay cursor is known, so the record of its own change will come in order.
fn in_sync(live: bool, synced: bool, catching: bool, start: Baseline) -> bool {
    live && synced && !catching && start.seq().is_some()
}

/// Whether the stream is live after `feed`.
fn live_after(live: bool, feed: &Feed) -> bool {
    match feed {
        Feed::Connected => true,
        Feed::Dropped => false,
        Feed::Event(_) => live,
    }
}

/// What shows while renames and deletes wait for the stream.
const NOT_IN_SYNC: &str = "Wait until rnote is in sync with the vault.";

/// Paths of the app's own renames and deletes whose stream record has not come:
/// a save there waits, since the note may already be gone or moved.
#[derive(Debug, Default)]
struct Holds(Vec<Hold>);

#[derive(Debug)]
struct Hold {
    path: Arc<str>,
    lost_reply: bool,
}

impl Holds {
    fn hold(&mut self, path: &str) -> Arc<str> {
        let held = Arc::<str>::from(path);
        self.0.push(Hold {
            path: held.clone(),
            lost_reply: false,
        });
        held
    }

    fn release(&mut self, path: &str, to: Option<&str>) {
        if let Some(i) = self
            .0
            .iter()
            .position(|h| !h.lost_reply && h.path.as_ref() == path)
        {
            self.0.remove(i);
        }
        if let Some(to) = to {
            for h in &mut self.0 {
                if h.lost_reply && h.path.as_ref() == path {
                    h.path = Arc::from(to);
                }
            }
        }
    }

    /// Ends the hold when nothing moved. `outcome_unknown` keeps it until the next catch-up.
    fn refused(&mut self, held: &Arc<str>, e: &EngineError) {
        let Some(i) = self.0.iter().position(|h| Arc::ptr_eq(&h.path, held)) else {
            return;
        };
        // A kept delete also sends a record. Only that record ends the hold.
        if outcome_unknown(e) {
            self.0[i].lost_reply = true;
        } else if e.kind != Some(ErrorKind::Io) || !e.message.ends_with(history_view::UNVERIFIED) {
            self.0.remove(i);
        }
    }

    /// Ends `held` when its file did not move after all.
    fn end(&mut self, held: &Arc<str>) {
        self.0.retain(|h| !Arc::ptr_eq(&h.path, held));
    }

    fn replayed(&mut self) -> bool {
        let before = self.0.len();
        self.0.retain(|h| !h.lost_reply);
        self.0.len() != before
    }

    /// A lost reply holds the draft through all moves until replay ends.
    fn record(&mut self, r: &ChangeRecord) {
        if has_effect(r) && matches!(r.kind.as_str(), "move" | "delete") {
            self.release(&r.path, r.path2.as_deref());
        }
    }

    fn holds(&self, path: &str) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let held = |p: &str| self.0.iter().any(|h| rnote_core::is_at_or_in(p, &h.path));
        held(path) || rnote_pdf::pdf_of_sidecar(path).as_deref().is_some_and(held)
    }
}

/// Where `path` is after `changes`, in order; `None` once it is deleted.
pub fn followed(path: &str, changes: &[PathChange]) -> Option<String> {
    let mut at = path.to_string();
    for c in changes {
        match c {
            PathChange::Moved(from, to) => {
                if let Some(n) = renamed(&at, from, to) {
                    at = n;
                }
            }
            PathChange::Deleted(p) => {
                if at == *p || at.starts_with(&format!("{p}/")) {
                    return None;
                }
            }
        }
    }
    Some(at)
}

/// The connected agents, sorted: read each time the stream registers, then kept by
/// its events. A read that an event overtook is older, so it is dropped.
#[derive(Debug, Default)]
struct Agents {
    list: Vec<String>,
    read: u64,
    live: bool,
}

impl Agents {
    /// The stream registered: gives the id of the read to start.
    fn registered(&mut self) -> u64 {
        self.read += 1;
        self.live = false;
        self.read
    }

    /// The reply of read `id`. True when the list changed.
    fn reply(&mut self, id: u64, list: Vec<String>) -> bool {
        id == self.read && !self.live && self.set(list)
    }

    /// An `agents` event. True when the list changed.
    fn event(&mut self, list: Vec<String>) -> bool {
        self.live = true;
        self.set(list)
    }

    fn set(&mut self, list: Vec<String>) -> bool {
        let changed = list != self.list;
        self.list = list;
        changed
    }
}

/// The reads on the way, newest per path: an older reply, or one for a path that
/// moved or was deleted meanwhile, is dropped.
#[derive(Debug, Default)]
struct Reads {
    last: u64,
    /// Per path: the newest read and whether any read on the way was for the editors.
    open: HashMap<String, (u64, bool)>,
}

impl Reads {
    fn start(&mut self, path: &str, to_editors: bool) -> u64 {
        self.last += 1;
        let r = self.open.entry(path.to_string()).or_insert((0, false));
        r.0 = self.last;
        r.1 |= to_editors;
        self.last
    }

    /// Ends read `id` of `path`: whether its text goes to the editors, or `None`
    /// when the reply is stale.
    fn finish(&mut self, path: &str, id: u64) -> Option<bool> {
        match self.open.get(path) {
            Some(&(newest, to_editors)) if newest == id => {
                self.open.remove(path);
                Some(to_editors)
            }
            _ => None,
        }
    }

    /// Drops the reads of `path` and of the notes under it.
    fn forget(&mut self, path: &str) {
        let dir = format!("{path}/");
        self.open.retain(|p, _| p != path && !p.starts_with(&dir));
    }
}

/// True when the text of a read reply is not the bytes on disk. Without the
/// engine's word, a text that does not hash to `hash` is lossy.
fn is_lossy(n: &Read) -> bool {
    n.lossy
        .unwrap_or_else(|| rnote_core::hash(n.text.as_bytes()).hex() != n.hash.as_bytes())
}

/// The note a read reply shows, and the text and hash it gives open editors. A
/// lossy text is not the bytes on disk, so no editor takes it.
fn read_body(n: Read) -> (NoteBody, Option<(String, String)>) {
    if is_lossy(&n) {
        return (NoteBody::Lossy(n.text.into()), None);
    }
    let body = NoteBody::Text(n.text.clone().into(), n.hash.clone().into());
    (body, Some((n.text, n.hash)))
}

/// How a save ends after the engine refused it and the note was read: a lossy
/// text never merges.
pub(crate) fn after_refusal(n: Read) -> Save {
    if is_lossy(&n) {
        Save::Lossy(n.text)
    } else {
        Save::Conflict(n.text, n.hash)
    }
}

/// Why a delete failed, for the error line.
fn delete_error(path: &str, e: &EngineError) -> String {
    let name = tree::file_name(path);
    let message = e.to_string();
    match e.kind {
        Some(ErrorKind::Conflict) => format!("{name} changed. Check it before you try again."),
        None => history_view::UNVERIFIED.into(),
        Some(ErrorKind::Io)
            if message.starts_with("Cannot move ")
                || message.starts_with("Could not verify the move.") =>
        {
            message
        }
        _ => format!("Cannot move {name} to Trash. {message}"),
    }
}

/// True when files may have moved: the reply was lost, or the engine undid only a part.
fn outcome_unknown(e: &EngineError) -> bool {
    e.kind.is_none()
        || ["Could not restore ", "Could not check "]
            .iter()
            .any(|part| e.message.contains(part))
}

/// True when the same undo can still work later.
fn may_undo_later(e: &EngineError) -> bool {
    e.kind == Some(ErrorKind::Io) || e.message.contains("the vault folder is missing")
}

fn undo_rename_error(e: &EngineError) -> String {
    let why = match e.kind {
        None => {
            return "Could not check whether the rename was undone. Look at the file tree.".into();
        }
        Some(ErrorKind::Conflict) => {
            "The note was renamed again, a file changed or the rename was already undone."
        }
        Some(ErrorKind::NotFound) if may_undo_later(e) => "The vault folder is missing.",
        Some(ErrorKind::NotFound) => "It is no longer in the history.",
        _ => &e.message,
    };
    let mut message = format!("Cannot undo the rename. {why}");
    if matches!(e.kind, Some(ErrorKind::Conflict | ErrorKind::NotFound))
        && let Some(at) = e
            .message
            .find("Could not restore ")
            .or_else(|| e.message.find("Could not check "))
    {
        message.push(' ');
        message.push_str(&e.message[at..]);
    }
    for prefix in [
        ". io: ",
        ". sqlite: ",
        ". bad request: ",
        ". denied: ",
        ". needs approval: ",
    ] {
        if message.contains(prefix) {
            message = message.replace(prefix, ". ");
        }
    }
    message
}

/// The engine, shared by every vault.
pub struct EngineHandle(pub Arc<Engine>);

impl Global for EngineHandle {}

/// The open vaults by real folder path, so every window on a folder shows one `Vault`.
#[derive(Default)]
struct Vaults(HashMap<String, WeakEntity<Vault>>);

impl Global for Vaults {}

/// The vault at `path`: the one a window shows now, else a new one. A vault drops with
/// its last window.
pub fn open(path: String, cx: &mut App) -> Entity<Vault> {
    // The real path names the vault everywhere, so its saved state and its place in
    // the recent list are the same through a link.
    let path = folder_key(&path);
    let live = cx
        .default_global::<Vaults>()
        .0
        .get(&path)
        .and_then(WeakEntity::upgrade);
    live.unwrap_or_else(|| {
        let vault = cx.new(|cx| Vault::new(path, cx));
        share(&vault, cx);
        vault
    })
}

/// Lets `open` give `vault` to the next window on its folder.
pub fn share(vault: &Entity<Vault>, cx: &mut App) {
    let key = folder_key(&vault.read(cx).path);
    let open = &mut cx.default_global::<Vaults>().0;
    open.retain(|_, v| v.upgrade().is_some());
    open.insert(key, vault.downgrade());
}

/// The registry key of a vault folder: its real path, so a link to the folder finds
/// the same vault. A path that does not resolve is its own key.
pub fn folder_key(path: &str) -> String {
    real_path(path).unwrap_or_else(|| path.to_string())
}

/// `path` with its links resolved, or none when it does not exist.
pub fn real_path(path: &str) -> Option<String> {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .ok()
}

/// The hash the engine gives `text` on disk, as hex.
pub fn text_hash(text: &str) -> String {
    String::from_utf8_lossy(&rnote_core::hash(text.as_bytes()).hex()).into_owned()
}

/// One edit of a note's front matter tree, applied by [`Vault::edit_front_matter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropOp {
    Set(Vec<PropStep>, PropNode),
    Remove(Vec<PropStep>),
    PushItem(Vec<PropStep>, PropNode),
    AddEntry(Vec<PropStep>, String, PropNode),
    /// `typed` over a table cell of `column` that showed `was`.
    Cell {
        column: String,
        was: String,
        typed: String,
    },
    /// Each edit after the one before; none when one of them fails.
    All(Vec<PropOp>),
}

impl PropOp {
    /// The column of a table that a cell edit changes.
    pub fn column(&self) -> Option<&str> {
        match self {
            PropOp::Cell { column, .. } => Some(column),
            _ => None,
        }
    }

    /// Gives the updated text or the reason the edit is unsafe.
    pub fn try_apply(&self, text: &str, today: &str) -> Result<String, &'static str> {
        rnote_core::try_front_matter_tree(text)?;
        let changed = |updated: String| {
            if updated == text {
                Err("Cannot edit the front matter of this note")
            } else {
                Ok(updated)
            }
        };
        let (column, was, typed) = match self {
            PropOp::Cell { column, was, typed } => (column, was, typed),
            PropOp::All(ops) => {
                return ops
                    .iter()
                    .try_fold(text.to_string(), |text, op| op.try_apply(&text, today));
            }
            PropOp::Set(path, node) => {
                if let ([PropStep::Key(key)], PropNode::Scalar(PropScalar::Text(s))) =
                    (path.as_slice(), node)
                    && key.eq_ignore_ascii_case("status")
                    && let Some(st) = rnote_core::TaskStatus::parse(s)
                {
                    return rnote_core::set_front_matter_status(text, st, today);
                }
                return node.clone().try_set_at(text, path);
            }
            PropOp::Remove(path) => return rnote_core::remove_prop_at(text, path),
            PropOp::PushItem(path, item) => {
                return changed(rnote_core::push_list_item(text, path, item.clone()));
            }
            PropOp::AddEntry(path, key, node) => {
                if path.is_empty()
                    && key.eq_ignore_ascii_case("status")
                    && let PropNode::Scalar(PropScalar::Text(s)) = node
                    && let Some(st) = rnote_core::TaskStatus::parse(s)
                {
                    if rnote_core::parse_front_matter_tree(text)
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case(key))
                    {
                        return Err("This note already has a status. Edit that property instead.");
                    }
                    return rnote_core::set_front_matter_status(text, st, today);
                }
                if path.is_empty()
                    && rnote_core::parse_front_matter_tree(text)
                        .iter()
                        .any(|(k, _)| k == key)
                {
                    return Err("This note already has this property. Edit it instead.");
                }
                return changed(rnote_core::add_map_entry(text, path, key, node.clone()));
            }
        };
        let edit = rnote_core::cell_edit(text, column, was, typed).map_err(|e| match e {
            CellRefusal::Changed => "The note changed since the table showed it",
            CellRefusal::Complex => "Open the note to edit this property",
        })?;
        let Some((key, node)) = edit else {
            return Ok(text.to_string());
        };
        let path = vec![PropStep::Key(key)];
        let op = match node {
            Some(node) => PropOp::Set(path, node),
            None => PropOp::Remove(path),
        };
        op.try_apply(text, today)
    }

    #[cfg(test)]
    fn apply(&self, text: &str, today: &str) -> String {
        self.try_apply(text, today)
            .unwrap_or_else(|_| text.to_string())
    }
}

/// The text of one note as far as it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteBody {
    Loading,
    /// The text and its hash on disk.
    Text(SharedString, SharedString),
    Sealed(SharedString, SharedString),
    /// The note holds bytes that are not valid UTF-8: shown read-only, never saved.
    Lossy(SharedString),
    Unreadable(SharedString),
    Gone,
}

/// How a save ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Save {
    /// The new hash.
    Saved(String),
    /// The note changed on disk: its text and hash now.
    Conflict(String, String),
    /// No note is at the path any more.
    Gone,
    /// The note on disk is not valid UTF-8: its text as read, with U+FFFD.
    Lossy(String),
    Failed,
}

/// What `rename` did, kept for Cmd+Z in the tree.
struct RenameUndo {
    record: i64,
    /// The note's path after the rename, where the undo moves it from.
    to: String,
    /// The new paths of the files that went along in its folder.
    along: Vec<String>,
}

pub struct Vault {
    pub(crate) sealing: HashSet<String>,
    pub(crate) remember: remember::Remember,
    pub(crate) secrets: crate::workspace::Session,
    hint_job: Option<Task<()>>,
    /// The vault's real folder path, with links resolved.
    pub path: String,
    /// The engine's name for the vault, once it has opened it.
    pub name: Option<String>,
    /// The note paths, sorted by the engine; shared with the tree cache and the finder.
    pub files: Arc<Paths>,
    /// The tree came from the engine, not from the cache.
    pub fresh: bool,
    /// Counts changes of `files` and of the folded folders, so the tree knows when to rebuild.
    pub tree_rev: u64,
    /// The folders that the extensions of a window set, or the defaults before they load.
    pub config: VaultConfig,
    /// Counts changes of the loaded notes' text, so a view that reads them knows to read again.
    content_rev: u64,
    /// Fold state and the last note; `layout` is the main window's, as saved.
    pub state: VaultState,
    pub notes: HashMap<String, NoteBody>,
    /// A short line about what the last action did.
    pub notice: Option<String>,
    pub(crate) moving: Vec<Arc<str>>,
    /// An error that stays until the next action.
    pub error: Option<String>,
    /// The engine did not answer within a second.
    pub slow_start: bool,
    /// The last writer other than the app of each note, as the change stream names it.
    pub writers: HashMap<String, String>,
    /// The windows that show the vault, oldest first: the first is the main window.
    windows: Vec<WeakEntity<Workspace>>,
    engine: Arc<Engine>,
    watch: Option<Watch>,
    /// The replay cursor of the last change record seen.
    seq: Option<i64>,
    /// The newest record before the stream started: where a catch-up starts when the
    /// stream lags before its first record.
    start: Baseline,
    /// While a catch-up reads `history`: the live records that came meanwhile, and
    /// whether the stream lagged again.
    catching: Option<(Vec<ChangeRecord>, bool)>,
    /// The first catch-up, from `start` once the stream is registered, is done.
    synced: bool,
    /// The stream is registered and has not dropped since.
    pub(crate) live: bool,
    /// The stream was live once, so a drop means the engine stopped.
    was_live: bool,
    refresh: Refresh,
    tasks_refresh: Refresh,
    #[cfg(test)]
    task_requests: Option<usize>,
    /// Cached task notes and inline dated checkboxes from the engine.
    pub tasks: Arc<TasksReply>,
    papers: papers::Papers,
    undo: Option<RenameUndo>,
    rename_rev: u64,
    holds: Holds,
    notice_task: Option<Task<()>>,
    _slow_task: Option<Task<()>>,
    /// Changes by you, other apps and agents, newest first, for the Recent view.
    pub recent: Vec<recent::Entry>,
    backlinks: HashMap<String, Backs>,
    histories: HashMap<String, NoteHistory>,
    texts: Texts,
    snaps_pending: HashSet<String>,
    snaps_missing: HashSet<String>,
    agents: Agents,
    /// The agents' edits that wait for a decision, by note.
    pub suggestions: HashMap<String, Vec<Suggestion>>,
    /// Where each agent last read or wrote.
    pub presence: Vec<Presence>,
    /// The last file of this vault that each connected agent used, which stays when `presence`
    /// ends.
    party: HashMap<String, Presence>,
    /// Agent writes from the change stream, oldest first.
    agent_edits: Vec<ChangeRecord>,
    /// The change records whose margin marks are done with.
    seen_changes: HashSet<i64>,
    /// Counts changes of the four fields above.
    collab_rev: u64,
    /// Live events so far: a reply that one overtook is read again.
    suggestion_events: u64,
    presence_events: u64,
    offers: offers::Offers,
    /// The carets `report_caret` took.
    #[cfg(test)]
    pub(crate) carets: Vec<(Option<String>, Option<usize>)>,
    reads: Reads,
    /// Card reads and new notes waiting for a tab, oldest first.
    peeked: VecDeque<String>,
    cards: Vec<WeakEntity<crate::peek::Peek>>,
    shown: HashSet<String>,
    trim_pending: bool,
}

/// The Recent row of a change. Your own highlight saves have none, and an agent's, which
/// Recent can undo, is named after its PDF.
fn recent_entry(record: &ChangeRecord, rows: &[ChangeRecord]) -> Option<recent::Entry> {
    let mut row = recent::entry(record)?;
    if rnote_pdf::is_highlights_sidecar(&row.path) {
        if row.kind == "delete" && row.group.is_some() {
            let pdf = rnote_pdf::pdf_of_sidecar(&row.path)?;
            if !rows.iter().any(|r| {
                r.group == row.group && r.path == pdf && r.kind == "delete" && r.state == "kept"
            }) || rows
                .iter()
                .any(|r| r.path == row.path && r.seq > record.seq)
            {
                return None;
            }
            row.group = None;
        } else if !row.is_agent() {
            return None;
        }
        let name = row.path.rsplit('/').next().unwrap_or(&row.path);
        let name = name.strip_prefix('.').unwrap_or(name);
        row.title = name.replace(".highlights.json", " highlights");
    }
    Some(row)
}

/// True for a file of plain text, which a template is.
pub(crate) fn is_template_path(path: &str) -> bool {
    !is_binary_path(path) && !rnote_core::is_sealed_path(path) && !rnote_core::is_board_path(path)
}

/// True for known binary file extensions that should not be read into the text editor.
pub(crate) fn is_binary_path(path: &str) -> bool {
    let ext = path.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "tiff"
            | "ico"
            | "pdf"
            | "mp4"
            | "mov"
            | "mkv"
            | "avi"
            | "mp3"
            | "wav"
            | "flac"
            | "ogg"
            | "zip"
            | "tar"
            | "gz"
            | "7z"
            | "rar"
            | "dmg"
            | "exe"
            | "wasm"
            | "bin"
    )
}

/// The file of `files` that a wiki link `target` goes to, as the engine resolves it.
pub fn resolve_in(files: &Paths, target: &str) -> Option<String> {
    let key = rnote_core::link_key(target);
    if key.is_empty() {
        return None;
    }
    let found: Vec<&str> = files
        .iter()
        .filter(|p| rnote_core::link_matches(&key, p))
        .collect();
    match rnote_core::pick(target, &found) {
        Resolution::Found(p) | Resolution::Ambiguous { path: p, .. } => Some(p),
        Resolution::Missing => None,
    }
}

impl Vault {
    /// Sends the calls of the vault to `engine`, as if it had opened the vault.
    #[cfg(test)]
    pub(crate) fn use_engine(&mut self, engine: Arc<Engine>) {
        self.engine = engine;
        self.name = Some("test".into());
    }

    /// Shows the vault from what the app saved, and opens it in the engine.
    pub fn new(path: String, cx: &mut Context<Self>) -> Vault {
        let mut v = Vault::bare(path, cx);
        v.start(cx);
        v
    }

    /// The vault as `new` shows it, before the engine is asked to open it.
    pub(crate) fn bare(path: String, cx: &mut Context<Self>) -> Vault {
        let engine = cx.global::<EngineHandle>().0.clone();
        let saved = cx.global::<Saved>();
        // State saved under a link to this folder, before vaults took their real path.
        let state = saved
            .app
            .vaults
            .get(&path)
            .or_else(|| {
                let mut old = saved.app.vaults.iter();
                old.find(|(k, _)| folder_key(k) == path).map(|(_, s)| s)
            })
            .cloned()
            .unwrap_or_default();
        let files = saved.tree.trees.get(&path).cloned().unwrap_or_default();
        let mut v = Vault {
            sealing: HashSet::new(),
            remember: remember::Remember::new(&path, cx),
            secrets: Default::default(),
            hint_job: None,
            path,
            name: None,
            files,
            fresh: false,
            tree_rev: 0,
            config: VaultConfig::default(),
            content_rev: 0,
            state,
            notes: HashMap::new(),
            notice: None,
            moving: Vec::new(),
            error: None,
            slow_start: false,
            writers: HashMap::new(),
            windows: Vec::new(),
            engine,
            watch: None,
            seq: None,
            start: Baseline::Waiting,
            catching: None,
            synced: false,
            live: false,
            was_live: false,
            refresh: Refresh::default(),
            tasks_refresh: Refresh::default(),
            #[cfg(test)]
            task_requests: None,
            tasks: Arc::new(TasksReply::default()),
            papers: Default::default(),
            undo: None,
            rename_rev: 0,
            holds: Holds::default(),
            notice_task: None,
            _slow_task: None,
            recent: Vec::new(),
            backlinks: HashMap::new(),
            histories: HashMap::new(),
            texts: Texts::default(),
            snaps_pending: HashSet::new(),
            snaps_missing: HashSet::new(),
            agents: Agents::default(),
            suggestions: HashMap::new(),
            presence: Vec::new(),
            party: HashMap::new(),
            agent_edits: Vec::new(),
            seen_changes: HashSet::new(),
            collab_rev: 0,
            suggestion_events: 0,
            presence_events: 0,
            offers: Default::default(),
            #[cfg(test)]
            carets: Vec::new(),
            reads: Reads::default(),
            peeked: VecDeque::new(),
            cards: Vec::new(),
            shown: HashSet::new(),
            trim_pending: false,
        };
        v.recover_password(cx);
        for p in v.state.layout.paths() {
            let p = note_of(p);
            if !crate::tasks_view::is_tasks_tab(p) && !is_graph_tab(p) {
                v.notes.insert(p.to_string(), NoteBody::Loading);
            }
        }
        v._slow_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW_START).await;
            this.update(cx, |v, cx| {
                v.slow_start = v.name.is_none();
                cx.notify();
            })
            .ok();
        }));
        v
    }

    /// The vault's name for the title: its folder name.
    pub fn title(&self) -> String {
        self.path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or(&self.path)
            .to_string()
    }

    pub(crate) fn call<T>(&self, op: Op) -> impl Future<Output = Result<T, EngineError>> + use<T>
    where
        T: serde::de::DeserializeOwned + Send + 'static,
    {
        self.engine.call::<T>(self.name.as_deref(), op)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let open = self.engine.call::<Opened>(
            None,
            Op::OpenVault {
                path: self.path.clone(),
            },
        );
        cx.spawn(async move |this, cx| {
            let r = open.await;
            this.update(cx, |v, cx| match r {
                Ok(o) => {
                    v.name = Some(o.name);
                    v.slow_start = false;
                    smoke::mark(cx, "engine");
                    v.watch_events(cx);
                    v.load_recent(cx);
                    cx.notify();
                }
                Err(e) => v.fail(format!("Cannot open the vault: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn fail(&mut self, msg: String, cx: &mut Context<Self>) {
        smoke::fail(cx, &msg);
        self.error = Some(msg);
        cx.notify();
    }

    fn call_moving(
        &self,
        op: Op,
        path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Task<Result<serde_json::Value, EngineError>> {
        let call = self.call(op);
        let notice =
            path.map(|p| Arc::<str>::from(format!("Moving {} to Trash...", tree::file_name(p))));
        let delayed = notice.clone().map(|msg| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                this.update(cx, |v, cx| {
                    v.moving.push(msg);
                    cx.notify();
                })
                .ok();
            })
        });
        cx.spawn(async move |this, cx| {
            let result = call.await;
            drop(delayed);
            this.update(cx, |v, cx| {
                let msg = notice.as_ref();
                let shown = |n: &Arc<str>| msg.is_some_and(|m| Arc::ptr_eq(n, m));
                if let Some(i) = v.moving.iter().position(shown) {
                    v.moving.remove(i);
                    cx.notify();
                }
            })
            .ok();
            result
        })
    }

    fn move_failed(&mut self, held: &[Arc<str>], e: &EngineError, cx: &mut Context<Self>) {
        for hold in held {
            self.holds.refused(hold, e);
        }
        if outcome_unknown(e) {
            if let Some((_, lagged)) = &mut self.catching {
                *lagged = true;
            } else {
                self.catch_up(cx);
            }
        }
    }

    pub fn set_notice(&mut self, msg: String, cx: &mut Context<Self>) {
        self.notice = Some(msg);
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            this.update(cx, |v, cx| {
                v.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The windows that show the vault, the main window first.
    pub fn windows(&self) -> impl Iterator<Item = Entity<Workspace>> + '_ {
        self.windows.iter().filter_map(WeakEntity::upgrade)
    }

    /// The main window: the only one whose layout is saved.
    pub fn main_window(&self) -> Option<EntityId> {
        self.windows
            .iter()
            .find(|w| w.upgrade().is_some())
            .map(|w| w.entity_id())
    }

    /// `window` shows the vault from now on.
    pub fn join(&mut self, window: WeakEntity<Workspace>) {
        if !self.windows.contains(&window) {
            self.windows.push(window);
        }
    }

    /// Window `id` no longer shows the vault. Gives the new main window when the
    /// main window left and another stays.
    pub fn leave(&mut self, id: EntityId) -> Option<WeakEntity<Workspace>> {
        self.remember.leave_source(id);
        self.secrets.leave(id);
        // A window leaves while it is released, so its own entry no longer upgrades.
        let main = self
            .windows
            .iter()
            .find(|w| w.entity_id() == id || w.upgrade().is_some())
            .is_some_and(|w| w.entity_id() == id);
        self.windows
            .retain(|w| w.entity_id() != id && w.upgrade().is_some());
        if self.windows.is_empty() {
            if self.secrets.has_password() {
                self.remember.block();
            } else {
                self.remember.cancel_read();
            }
            self.secrets = Default::default();
        }
        main.then(|| self.windows.first().cloned()).flatten()
    }

    /// Keeps the folded lines of the note at `path` for the next time it opens.
    pub fn keep_folds(&mut self, path: &str, folds: Vec<(usize, String)>, cx: &mut App) {
        if self.state.folds.get(path).map_or(&[][..], Vec::as_slice) == folds {
            return;
        }
        match folds.is_empty() {
            true => self.state.folds.remove(path),
            false => self.state.folds.insert(path.to_string(), folds),
        };
        self.persist(cx);
    }

    /// Saves the vault's state, with `layout` as the main window's when it is given.
    pub fn keep_state(&mut self, layout: Option<Layout>, cx: &mut App) {
        if let Some(l) = layout {
            self.state.layout = l;
        }
        self.persist(cx);
    }

    /// A window opened the vault: it goes to the top of the recent vaults, saved.
    pub fn touch_recent(&self, cx: &mut App) {
        let app = &mut cx.global_mut::<Saved>().app;
        // A link to this folder, saved before vaults took their real path, goes.
        let link = |r: &String| *r != self.path && folder_key(r) == self.path;
        let had = (app.recent.len(), app.vaults.len());
        app.recent.retain(|r| !link(r));
        app.vaults.retain(|k, _| !link(k));
        if app.recent.first() == Some(&self.path) && (app.recent.len(), app.vaults.len()) == had {
            self.persist(cx);
            return;
        }
        app.touch_recent(&self.path);
        self.write_state(cx);
    }

    /// Saves the vault's state when it changed since the last save.
    fn persist(&self, cx: &mut App) {
        if cx.global::<Saved>().app.vaults.get(&self.path) != Some(&self.state) {
            self.write_state(cx);
        }
    }

    /// Writes the app state with this vault's state in it, changed or not.
    fn write_state(&self, cx: &mut App) {
        let saved = cx.global_mut::<Saved>();
        *saved.app.vault_mut(&self.path) = self.state.clone();
        saved.save_app();
    }

    fn set_files(&mut self, files: Paths, cx: &mut Context<Self>) {
        let first = !self.fresh;
        self.fresh = true;
        let bibs_changed = if first {
            papers::bib_files(&files).next().is_some()
        } else {
            !papers::bib_files(&self.files).eq(papers::bib_files(&files))
        };
        if bibs_changed {
            self.forget_entries(cx);
            self.refresh_papers(cx);
        } else if first {
            self.has_no_papers();
        }
        if *self.files != files {
            self.files = Arc::new(files);
            self.tree_rev += 1;
        } else if first {
            self.tree_rev += 1;
        }
        self.cache_tree(cx);
        if first {
            cx.emit(VaultEvent::FirstTree);
        }
        cx.notify();
    }

    /// Points the tree cache at `files`, so the two share one list, and saves it off
    /// the UI thread when its paths changed.
    fn cache_tree(&self, cx: &mut App) {
        let saved = cx.global_mut::<Saved>();
        let (same, equal) = match saved.tree.trees.get(&self.path) {
            Some(t) => (Arc::ptr_eq(t, &self.files), **t == *self.files),
            None => (false, false),
        };
        if !same {
            saved
                .tree
                .trees
                .insert(self.path.clone(), self.files.clone());
        }
        if !equal {
            Saved::save_tree(cx);
        }
    }

    pub fn set_config(&mut self, config: VaultConfig, cx: &mut Context<Self>) {
        if self.config.attachments_dir != config.attachments_dir {
            self.tree_rev += 1;
            cx.notify();
        }
        if self.config.password != config.password {
            self.remember.change_source(config.password.as_ref());
            cx.notify();
        }
        self.config = config;
    }

    /// The note a window with no tab opens: the last note, else the first of the tree.
    pub fn first_note(&self) -> Option<String> {
        let last = self
            .state
            .last_note
            .clone()
            .filter(|p| self.files.contains(p) && !is_binary_path(p));
        last.or_else(|| self.first_plain_note())
    }

    /// The first note of the tree that is not secret.
    pub fn first_plain_note(&self) -> Option<String> {
        tree::first_note(&self.files, &self.config.attachments_dir).map(str::to_string)
    }

    /// Lists the vault. Before the replay baseline is known it waits: a move between
    /// the list and the baseline would never be replayed.
    pub fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        self.refresh_tasks(cx);
        self.list_files(cx);
    }

    fn list_files(&mut self, cx: &mut Context<Self>) {
        if self.name.is_none() || !self.start.lets_read() || !self.refresh.begin() {
            return;
        }
        let list = self.call::<NoteList>(Op::List {
            folder: String::new(),
        });
        cx.spawn(async move |this, cx| {
            let r = list.await;
            this.update(cx, |v, cx| {
                let stale = v.refresh.end();
                match r {
                    Ok(_) if stale => {}
                    Ok(NoteList(files)) => v.set_files(files, cx),
                    Err(e) => v.fail(format!("Cannot list the vault: {e}"), cx),
                }
                if stale {
                    v.list_files(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the vault's task notes and dated checkboxes from the engine.
    pub fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        if self.name.is_none() || !self.start.lets_read() || !self.tasks_refresh.begin() {
            return;
        }
        #[cfg(test)]
        if let Some(n) = &mut self.task_requests {
            *n += 1;
            return;
        }
        let call = self.call::<TasksReply>(Op::Tasks);
        cx.spawn(async move |this, cx| {
            let r = call.await;
            this.update(cx, |v, cx| {
                let stale = v.tasks_refresh.end();
                match r {
                    Ok(_) if stale => {}
                    Ok(tasks) => {
                        v.tasks = Arc::new(tasks);
                        cx.notify();
                    }
                    Err(e) => v.fail(format!("Cannot load tasks: {e}"), cx),
                }
                if stale {
                    v.refresh_tasks(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Cycles a task note's `status` in YAML front matter (`todo` -> `in-progress` -> `done` -> `todo`).
    pub fn cycle_task_status(&mut self, path: &str, cx: &mut Context<Self>) {
        self.error = None;
        let today = crate::tasks_view::today_ymd();
        let path = path.to_string();
        let read = self.call::<Read>(Op::Read { path: path.clone() });
        cx.spawn(async move |this, cx| {
            let note = match read.await {
                Ok(n) => n,
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        v.fail(format!("Cannot read task: {e}"), cx);
                        v.refresh_tasks(cx);
                    });
                    return;
                }
            };
            if note.lossy == Some(true) {
                return;
            }
            let Some(current) = rnote_core::front_matter_status(&note.text) else {
                let _ = this.update(cx, |v, cx| v.refresh_tasks(cx));
                return;
            };
            let next = current.next_cycle();
            let updated = match rnote_core::set_front_matter_status(&note.text, next, &today) {
                Ok(updated) => updated,
                Err(why) => {
                    let _ = this.update(cx, |v, cx| v.fail(why.into(), cx));
                    return;
                }
            };
            let write = this
                .update(cx, |v, _| {
                    v.call::<Written>(Op::Write {
                        path: path.clone(),
                        base: note.hash,
                        text: updated,
                        reason: None,
                        lossy: false,
                    })
                })
                .ok();
            if let Some(write) = write {
                match write.await {
                    Ok(_) => {
                        let _ = this.update(cx, |v, cx| v.refresh_tasks(cx));
                    }
                    Err(e) => {
                        let _ = this.update(cx, |v, cx| {
                            v.fail(format!("Cannot update task: {e}"), cx);
                            v.refresh_tasks(cx);
                        });
                    }
                }
            }
        })
        .detach();
    }

    /// Applies `op` to the front matter tree of `path` and writes the note back.
    pub fn edit_front_matter(&mut self, path: &str, op: PropOp, cx: &mut Context<Self>) {
        self.error = None;
        let path = path.to_string();
        let read = self.call::<Read>(Op::Read { path: path.clone() });
        cx.spawn(async move |this, cx| {
            let note = match read.await {
                Ok(n) => n,
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        v.fail(format!("Cannot read note: {e}"), cx);
                    });
                    return;
                }
            };
            if note.lossy == Some(true) {
                let _ = this.update(cx, |v, cx| v.fail("Cannot edit read-only note".into(), cx));
                return;
            }
            let updated = match op.try_apply(&note.text, &crate::tasks_view::today_ymd()) {
                Ok(updated) => updated,
                Err(why) => {
                    let _ = this.update(cx, |v, cx| v.fail(why.into(), cx));
                    return;
                }
            };
            if updated == note.text {
                return;
            }
            let write = this
                .update(cx, |v, _| {
                    v.call::<Written>(Op::Write {
                        path: path.clone(),
                        base: note.hash,
                        text: updated,
                        reason: None,
                        lossy: false,
                    })
                })
                .ok();
            if let Some(write) = write {
                match write.await {
                    Ok(_) => {
                        let _ = this.update(cx, |v, cx| v.refresh_tasks(cx));
                    }
                    Err(e) => {
                        let _ = this.update(cx, |v, cx| {
                            v.fail(format!("Cannot update property: {e}"), cx);
                            v.refresh_tasks(cx);
                        });
                    }
                }
            }
        })
        .detach();
    }

    /// Makes a task note in the vault root titled `title`, with `status` and an
    /// optional `scheduled` date in its front matter. An empty title makes nothing.
    pub fn create_task(
        &mut self,
        title: &str,
        status: rnote_core::TaskStatus,
        scheduled: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = crate::tasks_view::task_note_path(title, |p| {
            self.files.iter().any(|f| f.eq_ignore_ascii_case(p))
        }) else {
            return;
        };
        let text = crate::tasks_view::task_note_text(status, scheduled);
        let made = self.create(path, text, cx);
        cx.spawn(async move |this, cx| {
            if made.await.is_some() {
                let _ = this.update(cx, |v, cx| v.refresh_tasks(cx));
            }
        })
        .detach();
    }

    /// Toggles an inline `- [ ]` / `- [x]` checkbox on `line` (1-based) in `path`
    /// only when its cleaned text and inline dates still match.
    pub fn toggle_task_item(
        &mut self,
        path: &str,
        line: usize,
        expected_text: &str,
        expected_scheduled: Option<&str>,
        expected_deadline: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let path = path.to_string();
        let expected = expected_text.to_string();
        let expected_sched = expected_scheduled.map(str::to_string);
        let expected_due = expected_deadline.map(str::to_string);
        let read = self.call::<Read>(Op::Read { path: path.clone() });
        cx.spawn(async move |this, cx| {
            let note = match read.await {
                Ok(n) => n,
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        v.fail(format!("Cannot read note: {e}"), cx);
                        v.refresh_tasks(cx);
                    });
                    return;
                }
            };
            if note.lossy == Some(true) {
                return;
            }
            let Some(updated) = rnote_core::toggle_checkbox_line_matching(
                &note.text,
                line,
                &expected,
                expected_sched.as_deref(),
                expected_due.as_deref(),
            ) else {
                let _ = this.update(cx, |v, cx| v.refresh_tasks(cx));
                return;
            };
            let write = this
                .update(cx, |v, _| {
                    v.call::<Written>(Op::Write {
                        path: path.clone(),
                        base: note.hash,
                        text: updated,
                        reason: None,
                        lossy: false,
                    })
                })
                .ok();
            if let Some(write) = write {
                match write.await {
                    Ok(_) => {
                        let _ = this.update(cx, |v, cx| v.refresh_tasks(cx));
                    }
                    Err(e) => {
                        let _ = this.update(cx, |v, cx| {
                            v.fail(format!("Cannot update task item: {e}"), cx);
                            v.refresh_tasks(cx);
                        });
                    }
                }
            }
        })
        .detach();
    }

    /// Takes the highest `seq` as the baseline, then subscribes, then reads the open
    /// notes and the tree. The stream sends `Lagged` once the engine has registered
    /// it, so the first catch-up replays from the baseline what came before the
    /// stream, ahead of any live record. No note is read before the baseline, so a
    /// change the baseline covers is in every read. A failed read is tried again: a
    /// baseline of 0 would replay old moves. Meanwhile the error shows and notes and
    /// the tree load anyway; once the baseline is known they load again.
    fn watch_events(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.name.clone() else {
            return;
        };
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let at = loop {
                let newest = engine
                    .call::<Vec<ChangeRecord>>(
                        Some(&name),
                        Op::History {
                            path: None,
                            limit: 1,
                            after: None,
                        },
                    )
                    .await;
                match newest {
                    Ok(rows) => break baseline(&rows),
                    Err(e) => {
                        let shown = this.update(cx, |v, cx| {
                            if v.start.failed() {
                                v.notice = Some(format!("{NO_HISTORY}{e}"));
                                v.notice_task = None;
                                v.load_open_notes(cx);
                                v.refresh_tree(cx);
                                cx.notify();
                            }
                        });
                        if shown.is_err() {
                            return;
                        }
                        cx.background_executor().timer(CATCH_UP_RETRY).await;
                    }
                }
            };
            let Ok(mut rx) = this.update(cx, |v, cx| {
                let degraded = v.start.known(at);
                let (watch, rx) = v.engine.subscribe(&name);
                v.watch = Some(watch);
                if degraded {
                    if v.notice
                        .as_deref()
                        .is_some_and(|n| n.starts_with(NO_HISTORY))
                    {
                        v.notice = None;
                    }
                    v.reread_open(cx);
                } else {
                    v.load_open_notes(cx);
                    v.refresh_tree(cx);
                }
                cx.notify();
                rx
            }) else {
                return;
            };
            while let Some(feed) = rx.recv().await {
                if this.update(cx, |v, cx| v.on_feed(feed, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn on_feed(&mut self, feed: Feed, cx: &mut Context<Self>) {
        if matches!(feed, Feed::Dropped) {
            self.secrets.drop_readers();
            cx.notify();
        }
        let live = live_after(self.live, &feed);
        if live != self.live {
            self.live = live;
            self.was_live |= live;
            cx.notify();
        }
        if let Feed::Event(ev) = feed {
            self.on_event(ev, cx);
        }
    }

    pub(crate) fn on_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        // The stream sends `Lagged` each time it registers, the first time included.
        match ev {
            Event::SecretRead { .. } => {
                if let Some(answer) = self.secret_read(ev, cx) {
                    drop(self.call::<serde::de::IgnoredAny>(answer));
                }
                return;
            }
            Event::AgentLeft { conn } => return self.agent_left(conn, cx),
            Event::Agents { agents } => {
                if self.agents.event(agents) {
                    self.trim_party();
                    cx.notify();
                }
                return;
            }
            Event::Suggestions { path, suggestions } => {
                self.suggestion_events += 1;
                self.set_suggestions(path, suggestions, cx);
                return;
            }
            Event::Presence { presence } => {
                self.presence_events += 1;
                self.set_presence(presence, cx);
                return;
            }
            Event::SettingsCards { cards } => return self.offers_came(cards, cx),
            Event::UiCommand { action } => {
                cx.emit(VaultEvent::UiCommand(action));
                return;
            }
            Event::Lagged => {
                self.secrets.drop_readers();
                cx.notify();
                self.load_agents(cx);
                self.load_suggestions(cx);
                self.load_presence(cx);
                self.load_offers(cx);
            }
            Event::Change { .. } => {}
        }
        // A catch-up plays history first; live records wait so the cursor never passes
        // a record it has not played.
        if let Some((held, lagged)) = &mut self.catching {
            match ev {
                Event::Lagged => *lagged = true,
                Event::Change { record } => held.push(*record),
                Event::SecretRead { .. }
                | Event::AgentLeft { .. }
                | Event::Agents { .. }
                | Event::Suggestions { .. }
                | Event::Presence { .. }
                | Event::SettingsCards { .. }
                | Event::UiCommand { .. } => {}
            }
            return;
        }
        match ev {
            Event::Lagged => self.catch_up(cx),
            Event::Change { record } => self.on_change(*record, false, cx),
            Event::SecretRead { .. }
            | Event::AgentLeft { .. }
            | Event::Agents { .. }
            | Event::Suggestions { .. }
            | Event::Presence { .. }
            | Event::SettingsCards { .. }
            | Event::UiCommand { .. } => {}
        }
    }

    /// Follows one change record. A `replay` from `catch_up` reads no note: the
    /// catch-up reads the notes once after the last record, at their final paths.
    pub(crate) fn on_change(&mut self, record: ChangeRecord, replay: bool, cx: &mut Context<Self>) {
        if !is_new(self.seq, &record) {
            return;
        }
        if record.seq.is_some() {
            self.seq = record.seq;
        }
        if !has_effect(&record) {
            return;
        }
        self.note_change(&record, cx);
        let paths = std::iter::once(record.path.clone()).chain(record.path2.clone());
        cx.emit(VaultEvent::Changed(paths.collect()));
        self.holds.record(&record);
        let sidecar = rnote_pdf::is_highlights_sidecar(&record.path);
        let updates_tree = match record.kind.as_str() {
            "create" => !sidecar,
            "move" | "delete" => true,
            _ => false,
        };
        if !replay && !updates_tree {
            self.refresh_tasks(cx);
        }
        // With no papers, only a `.bib` file can change the list.
        let bib = is_bib_path(&record.path) || record.path2.as_deref().is_some_and(is_bib_path);
        let note = !replay
            && !self.papers().papers.is_empty()
            && (is_note_path(&record.path) || matches!(record.kind.as_str(), "move" | "delete"));
        if bib {
            self.forget_entries(cx);
        }
        if bib || note {
            self.refresh_papers(cx);
        }
        if is_style_path(&record.path) || record.path2.as_deref().is_some_and(is_style_path) {
            self.content_rev = self.content_rev.wrapping_add(1);
            cx.notify();
        }
        // Moves and deletes, the app's own included, take effect only here, in record
        // order: a reply could land after a later record and undo it.
        match record.kind.as_str() {
            // The file list leaves out a sidecar, so no tree change tells its views.
            "create" if sidecar => {
                if !replay && self.notes.contains_key(&record.path) {
                    self.read_note(&record.path, false, cx);
                }
                self.content_rev = self.content_rev.wrapping_add(1);
                cx.notify();
            }
            "create" => self.refresh_tree(cx),
            "delete" if record.state == "kept" => {
                if !replay && self.notes.contains_key(&record.path) {
                    self.read_note(&record.path, true, cx);
                }
                self.refresh_tree(cx);
            }
            "delete" => {
                self.forget(&record.path, cx);
                self.refresh_tree(cx);
            }
            "move" => {
                match &record.path2 {
                    Some(to) => self.moved(&record.path, to, !replay, cx),
                    None => self.refresh_tree(cx),
                }
                cx.notify();
            }
            "write" if self.notes.contains_key(&record.path) => {
                if record.writer != "app" {
                    self.writers
                        .insert(record.path.clone(), record.writer.clone());
                }
                // App writes go to the editors too: a rename rewrites links in other
                // notes, and another pane may hold the note. An editor skips its own save.
                if !replay {
                    self.read_note(&record.path, true, cx);
                }
            }
            "write"
                if rnote_pdf::is_pdf_path(&record.path)
                    || rnote_pdf::is_highlights_sidecar(&record.path) =>
            {
                self.content_rev = self.content_rev.wrapping_add(1);
                cx.notify();
            }
            _ => {}
        }
    }

    /// The stream lagged or just started: plays the records it missed, in order, so
    /// tabs and drafts follow each move, then reads notes again at their final paths:
    /// after a lag every open note, on the first catch-up the open notes its records
    /// wrote or moved. Without a cursor it only reads them again. When `history`
    /// fails the cursor and the held records stay and it tries again.
    fn catch_up(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.seq.or(self.start.seq()) else {
            self.caught_up(cx);
            self.reread_open(cx);
            return;
        };
        // A retry keeps what the failed read held, and whether the stream lagged.
        self.catching.get_or_insert_default();
        let engine = self.engine.clone();
        let name = self.name.clone();
        cx.spawn(async move |this, cx| {
            let mut rows = Vec::new();
            let mut after = Some(from);
            let mut ok = true;
            while let Some(a) = after {
                let page = engine
                    .call::<Vec<ChangeRecord>>(
                        name.as_deref(),
                        Op::History {
                            path: None,
                            limit: LAG_PAGE,
                            after: Some(a),
                        },
                    )
                    .await;
                match page {
                    Ok(page) => {
                        after = next_page(&page, LAG_PAGE);
                        rows.extend(page);
                    }
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                cx.background_executor().timer(CATCH_UP_RETRY).await;
                this.update(cx, |v, cx| v.catch_up(cx)).ok();
                return;
            }
            this.update(cx, |v, cx| {
                let (held, lagged) = v.catching.take().unwrap_or_default();
                let first = !v.synced;
                let play = to_play(rows, held, lagged, from);
                let open: Vec<String> = v.notes.keys().cloned().collect();
                let touched = rereads(&play, &open);
                for r in play {
                    v.on_change(r, true, cx);
                }
                if first {
                    for p in touched {
                        if v.notes.contains_key(&p) {
                            v.read_note(&p, true, cx);
                        }
                    }
                }
                if lagged {
                    v.catch_up(cx);
                } else {
                    v.caught_up(cx);
                    if !first {
                        v.reread_open(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn caught_up(&mut self, cx: &mut Context<Self>) {
        self.synced = true;
        if self.holds.replayed() {
            cx.notify();
        }
    }

    fn reread_open(&mut self, cx: &mut Context<Self>) {
        self.refresh_tree(cx);
        // A lag can hide an edit inside a `.bib` file, which changes no file list.
        if papers::bib_files(&self.files).next().is_some() {
            self.forget_entries(cx);
            self.refresh_papers(cx);
        }
        let open: Vec<String> = self.notes.keys().cloned().collect();
        for p in open {
            self.read_note(&p, true, cx);
        }
    }

    fn put_body(&mut self, path: String, body: NoteBody, cx: &mut Context<Self>) {
        self.shown.insert(path.clone());
        self.notes.insert(path, body);
        self.content_rev += 1;
        self.trim_later(cx);
    }

    /// Reads each note a view waits for, once the baseline is known.
    fn load_open_notes(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.notes.keys().cloned().collect();
        for p in paths {
            self.load_note(&p, cx);
        }
    }

    /// Reads a note from the engine. The text on screen stays until the reply comes.
    pub fn load_note(&mut self, path: &str, cx: &mut Context<Self>) {
        self.read_note(path, false, cx);
    }

    /// `load_note`; with `to_editors` the text also goes to `disk` for open editors.
    pub fn read_note(&mut self, path: &str, to_editors: bool, cx: &mut Context<Self>) {
        if is_graph_tab(path) || is_binary_path(path) {
            return;
        }
        if crate::tasks_view::is_tasks_tab(path) {
            self.refresh_tasks(cx);
            return;
        }
        // A history tab needs the note's text for its diffs.
        let path = note_of(path);
        if !self.notes.contains_key(path) {
            self.put_body(path.to_string(), NoteBody::Loading, cx);
        }
        // `watch_events` reads every waiting note once the baseline is known.
        if self.name.is_none() || !self.start.lets_read() {
            return;
        }
        let read = self.call::<Read>(Op::Read {
            path: path.to_string(),
        });
        let id = self.reads.start(path, to_editors);
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let r = read.await;
            this.update(cx, |v, cx| v.read_done(&path, id, r, cx)).ok();
        })
        .detach();
    }

    /// The reply of read `id` of `path`; with `to_editors` its text goes to the
    /// open editors of every window.
    fn read_done(
        &mut self,
        path: &str,
        id: u64,
        r: Result<Read, EngineError>,
        cx: &mut Context<Self>,
    ) {
        let Some(to_editors) = self.reads.finish(path, id) else {
            return;
        };
        let lossy = r.as_ref().is_ok_and(is_lossy);
        let body = match r {
            Ok(n) if rnote_core::is_sealed_path(path) => {
                if to_editors {
                    cx.emit(VaultEvent::Disk {
                        path: path.to_string(),
                        text: n.text.clone(),
                        hash: n.hash.clone(),
                    });
                }
                NoteBody::Sealed(n.text.into(), n.hash.into())
            }
            Ok(n) => {
                let (body, text) = read_body(n);
                if to_editors && let Some((text, hash)) = text {
                    cx.emit(VaultEvent::Disk {
                        path: path.to_string(),
                        text,
                        hash,
                    });
                }
                body
            }
            Err(e) if e.kind == Some(ErrorKind::Bad) && !rnote_core::is_sealed_path(path) => {
                NoteBody::Unreadable(e.to_string().into())
            }
            Err(e)
                if rnote_pdf::is_highlights_sidecar(path)
                    && e.kind != Some(ErrorKind::NotFound) =>
            {
                return;
            }
            Err(_) => NoteBody::Gone,
        };
        if let NoteBody::Text(text, hash) | NoteBody::Sealed(text, hash) = &body
            && !lossy
        {
            self.texts.keep(hash, text.clone());
        }
        if let Some(slot) = self.notes.get_mut(path) {
            *slot = body;
            self.content_rev += 1;
            cx.notify();
        }
    }

    /// Reads `path` for a link card. The note leaves the loaded notes once
    /// `PEEK_KEEP` newer cards read theirs, unless a window shows it by then.
    pub fn peek_note(
        &mut self,
        path: &str,
        card: WeakEntity<crate::peek::Peek>,
        cx: &mut Context<Self>,
    ) {
        if rnote_core::is_sealed_path(path) {
            return;
        }
        self.cards.push(card);
        if let Some(i) = self.peeked.iter().position(|p| p == path) {
            self.peeked.remove(i);
        } else if self.notes.contains_key(path) {
            return;
        }
        if !self.notes.contains_key(path) {
            self.load_note(path, cx);
        }
        self.peeked.push_back(path.to_string());
        if self.peeked.len() > PEEK_KEEP {
            self.trim_later(cx);
        }
    }

    pub(crate) fn trim_later(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.trim_pending, true) {
            return;
        }
        // A window can still be updating its tabs when it asks.
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            this.update(cx, |v, cx| v.trim_peeked(cx)).ok();
        });
    }

    fn trim_peeked(&mut self, cx: &mut Context<Self>) {
        self.trim_pending = false;
        let mut shown = HashSet::new();
        for window in self.windows() {
            window.read(cx).keep_bodies(&mut shown, cx);
        }
        self.cards.retain(|card| {
            let Some(card) = card.upgrade() else {
                return false;
            };
            shown.insert(card.read(cx).path().to_string());
            true
        });
        while self.peeked.len() > PEEK_KEEP {
            if let Some(path) = self.peeked.pop_front() {
                self.shown.insert(path);
            }
        }
        for path in self.shown.difference(&shown) {
            if !self.peeked.contains(path) && self.notes.remove(path).is_some() {
                self.reads.open.remove(path);
            }
        }
        self.shown = shown;
    }

    /// A window opened `path`: it is the last note, and it loads.
    pub fn opened(&mut self, path: &str, cx: &mut Context<Self>) {
        if is_graph_tab(path) || is_binary_path(path) {
            return;
        }
        if crate::tasks_view::is_tasks_tab(path) {
            self.refresh_tasks(cx);
            return;
        }
        self.shown.insert(note_of(path).to_string());
        if is_note_tab(path) {
            let note = note_of(path);
            self.peeked.retain(|p| p != note);
            // Opening the tab again retries a failed read.
            if let Some(h) = self.histories.get_mut(note) {
                h.fresh = false;
            }
            self.load_note(note, cx);
            return;
        }
        self.peeked.retain(|p| p != path);
        self.state.last_note = Some(path.to_string());
        self.load_note(path, cx);
    }

    /// An editor saved `text` over `path` and has no edit since, so a new editor of
    /// the note starts from it.
    pub fn took_save(&mut self, path: &str, text: String) {
        let hash = text_hash(&text);
        self.peeked.retain(|p| p != path);
        let (text, hash): (SharedString, SharedString) = (text.into(), hash.into());
        if rnote_core::is_sealed_path(path) {
            self.notes
                .insert(path.to_string(), NoteBody::Sealed(text, hash));
            self.content_rev += 1;
            return;
        }
        self.texts.keep(&hash, text.clone());
        self.notes
            .insert(path.to_string(), NoteBody::Text(text, hash));
        self.content_rev += 1;
    }

    /// Moves with each change of a file, also of one that is not loaded.
    pub fn last_change(&self) -> Option<i64> {
        self.seq
    }

    /// How many times the loaded notes' text changed.
    pub fn content_rev(&self) -> u64 {
        self.content_rev
    }

    /// True when `path` is exactly a file of the vault.
    pub fn has_note(&self, path: &str) -> bool {
        self.files.contains(path)
    }

    /// The note a wiki link `target` goes to, as the engine resolves it.
    pub fn resolve_link(&self, target: &str) -> Option<String> {
        resolve_in(&self.files, target)
    }

    /// Writes `text` over `path` if its hash is still `base`. On a conflict it reads
    /// the note, so the editor can merge with what is on disk. Before the engine has
    /// opened the vault there is no vault to write to, so the save fails.
    pub fn save(
        &self,
        path: &str,
        text: String,
        base: String,
    ) -> impl Future<Output = Save> + use<> {
        let write = self.name.is_some().then(|| {
            self.call::<Written>(Op::Write {
                path: path.to_string(),
                base,
                text,
                reason: None,
                lossy: false,
            })
        });
        let engine = self.engine.clone();
        let name = self.name.clone();
        let path = path.to_string();
        async move {
            let Some(write) = write else {
                return Save::Failed;
            };
            match write.await {
                Ok(w) => match w.hash {
                    Some(h) => Save::Saved(h),
                    None => Save::Failed,
                },
                Err(e) if e.kind == Some(ErrorKind::NotFound) => Save::Gone,
                // `bad` is also how the engine refuses a write over bytes that are
                // not UTF-8; the read tells that apart.
                Err(e) if matches!(e.kind, Some(ErrorKind::Conflict | ErrorKind::Bad)) => {
                    let conflict = e.kind == Some(ErrorKind::Conflict);
                    match engine
                        .call::<Read>(name.as_deref(), Op::Read { path })
                        .await
                    {
                        Ok(n) if conflict || is_lossy(&n) => after_refusal(n),
                        _ => Save::Failed,
                    }
                }
                Err(_) => Save::Failed,
            }
        }
    }

    /// Writes what `change` makes of the note `path`, which no editor has open. Gives whether it
    /// is on disk.
    pub fn change_closed(
        &mut self,
        path: &str,
        change: impl FnOnce(&str) -> String + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let path = path.to_string();
        let read = self.call::<Read>(Op::Read { path: path.clone() });
        cx.spawn(async move |this, cx| {
            let note = match read.await {
                Ok(note) if note.lossy != Some(true) => note,
                _ => return false,
            };
            let new = change(&note.text);
            let save = this.update(cx, |v, _| v.save(&path, new, note.hash));
            match save {
                Ok(save) => matches!(save.await, Save::Saved(_)),
                Err(_) => false,
            }
        })
    }

    /// Cmd+N: makes the first free `Untitled.md` in the vault root. Gives its path
    /// once it is made.
    pub fn new_note(&mut self, cx: &mut Context<Self>) -> Task<Option<String>> {
        let path = tree::untitled(&self.files);
        self.create(path, String::new(), cx)
    }

    /// Makes the note `path` with `text`. Gives `path` once it is made.
    pub fn create(
        &mut self,
        path: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        let made = self.create_with_record(path, text, cx);
        cx.background_executor()
            .spawn(async move { made.await.map(|(path, _)| path) })
    }

    /// Like [`Self::create`], with the change record.
    pub fn create_with_record(
        &mut self,
        path: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Option<(String, Option<i64>)>> {
        self.error = None;
        let create = self.call::<Written>(Op::Create {
            path: path.clone(),
            text: text.clone(),
            reason: None,
        });
        cx.spawn(async move |this, cx| {
            let r = create.await;
            if r.is_ok() && rnote_core::is_sealed_path(&path) {
                let read = this
                    .update(cx, |v, _| v.call::<Read>(Op::Read { path: path.clone() }))
                    .ok()?;
                if !read.await.is_ok_and(|n| n.text == text) {
                    this.update(cx, |v, cx| {
                        v.refresh_tree(cx);
                        v.fail("The note was created but could not be verified.".into(), cx);
                    })
                    .ok();
                    return None;
                }
            }
            this.update(cx, |v, cx| match r {
                Ok(w) => {
                    let listed = !rnote_pdf::is_highlights_sidecar(&path);
                    if listed && !v.files.contains(&path) {
                        v.files = Arc::new(v.files.with_inserted(&path));
                        v.tree_rev += 1;
                    }
                    let hash = w.hash.unwrap_or_default();
                    let body = if rnote_core::is_sealed_path(&path) {
                        NoteBody::Sealed(text.into(), hash.into())
                    } else {
                        NoteBody::Text(text.into(), hash.into())
                    };
                    if listed {
                        v.peeked.retain(|p| p != &path);
                        v.peeked.push_back(path.clone());
                    }
                    v.put_body(path.clone(), body, cx);
                    v.refresh_tree(cx);
                    Some((path, w.record))
                }
                Err(e) => {
                    v.fail(format!("Cannot make {path}: {e}"), cx);
                    None
                }
            })
            .ok()
            .flatten()
        })
    }

    /// True when the app may rename or delete now; else shows why not.
    fn may_change_paths(&mut self, cx: &mut Context<Self>) -> bool {
        let ok = in_sync(self.live, self.synced, self.catching.is_some(), self.start);
        if !ok {
            self.set_notice(NOT_IN_SYNC.to_string(), cx);
        }
        ok
    }

    /// True while an own rename or delete of `path` waits for its stream record:
    /// a save there must wait too.
    pub fn holds_saves(&self, path: &str) -> bool {
        self.holds.holds(path)
    }

    /// True when a move or delete of `path` may start now.
    pub fn may_move(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        if !self.may_change_paths(cx) {
            return false;
        }
        if self.holds.holds(path) {
            self.set_notice(NOT_IN_SYNC.to_string(), cx);
            return false;
        }
        true
    }

    pub fn rename_note(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if from == to || !self.may_move(from, cx) {
            return;
        }
        self.error = None;
        self.undo = None;
        self.rename_rev += 1;
        let rev = self.rename_rev;
        let folder = tree::folder_beside(&self.files, from, &self.config.attachments_dir);
        let along = folder
            .as_deref()
            .map(|dir| tree::files_in(&self.files, dir));
        let mut held = vec![self.holds.hold(from)];
        held.extend(along.iter().flatten().map(|file| self.holds.hold(file)));
        let rename = self.call::<Renamed>(Op::Rename {
            from: from.to_string(),
            to: to.to_string(),
            folder,
            reason: None,
        });
        let (from, to) = (from.to_string(), to.to_string());
        cx.spawn(async move |this, cx| {
            let r = rename.await;
            this.update(cx, |v, cx| match r {
                Ok(done) => {
                    let n = done.updated.len();
                    v.set_notice(
                        format!("{n} {} updated", if n == 1 { "link" } else { "links" }),
                        cx,
                    );
                    let moved: HashSet<_> = done.moved.iter().map(|(from, _)| &**from).collect();
                    for file in held[1..].iter().filter(|file| !moved.contains(&***file)) {
                        v.holds.end(file);
                    }
                    if v.rename_rev == rev {
                        v.undo = Some(RenameUndo {
                            record: done.record,
                            to,
                            along: done.moved.into_iter().map(|(_, to)| to).collect(),
                        });
                    }
                }
                Err(e) => {
                    v.move_failed(&held, &e, cx);
                    let message = if e.kind.is_none() {
                        let name = tree::file_name(&from);
                        format!(
                            "Could not check whether {name} was renamed. Look at the file tree."
                        )
                    } else {
                        format!("Cannot rename {from}: {e}")
                    };
                    v.fail(message, cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Moves or drops the password and the hint of `from`, or of the notes in it.
    fn follow_secret(&mut self, from: &str, change: &PathChange, cx: &mut Context<Self>) {
        self.secrets.follow(change);
        if rnote_core::strip_md(from) != from {
            return;
        }
        let (root, change) = (std::path::PathBuf::from(&self.path), change.clone());
        let sealed = rnote_core::is_sealed_path(from);
        let before = self.hint_job.take();
        self.hint_job = Some(cx.spawn(async move |this, cx| {
            if let Some(job) = before {
                job.await;
            }
            let moved = cx
                .background_executor()
                .spawn(async move { crate::secret::follow_hints(&root, &change) })
                .await;
            if moved.is_err() && sealed {
                this.update(cx, |v, cx| {
                    v.set_notice("Could not update the password hint.".into(), cx)
                })
                .ok();
            }
        }));
    }

    fn move_loaded(&mut self, from: &str, to: &str, read: bool, cx: &mut Context<Self>) {
        self.reads.forget(from);
        // A move of a note that is not loaded over a card's note leaves that entry.
        if let Some(b) = self.notes.remove(from) {
            self.put_body(to.to_string(), b, cx);
            self.peeked.retain(|p| p != to);
            for p in self.peeked.iter_mut().filter(|p| *p == from) {
                *p = to.to_string();
            }
        }
        if let Some(w) = self.writers.remove(from) {
            self.writers.insert(to.to_string(), w);
        }
        if read && self.notes.contains_key(to) {
            self.read_note(to, true, cx);
        }
    }

    /// Follows a move in the loaded notes and the tree, and tells the windows. A read
    /// of the old path is dropped; with `read` an open note is read at the new path.
    fn moved(&mut self, from: &str, to: &str, read: bool, cx: &mut Context<Self>) {
        if let Some(folder) = tree::folder_beside(&self.files, from, &self.config.attachments_dir)
            && let Some(new) = tree::folder_of(to)
        {
            let open = self.state.open_folders.iter();
            let open: Vec<_> = open.filter_map(|dir| renamed(dir, &folder, new)).collect();
            self.state.open_folders.extend(open);
        }
        let change = PathChange::Moved(from.to_string(), to.to_string());
        self.follow_secret(from, &change, cx);
        cx.emit(VaultEvent::Path(change));
        if let Some(last) = &mut self.state.last_note
            && let Some(next) = renamed(last, from, to)
        {
            *last = next;
        }
        let folds = std::mem::take(&mut self.state.folds).into_iter();
        // The words of a note that is secret now stay out of the state.
        let folds = folds
            .map(|(path, folds)| (renamed(&path, from, to).unwrap_or(path), folds))
            .filter(|(path, _)| path != to || !to.ends_with(".enc"));
        self.state.folds = folds.collect();
        if !self.notes.contains_key(from) {
            let children: Vec<_> = self
                .notes
                .keys()
                .filter_map(|p| renamed(p, from, to).map(|new| (p.clone(), new)))
                .collect();
            for (old, new) in children {
                self.move_loaded(&old, &new, read, cx);
            }
        }
        self.move_loaded(from, to, read, cx);
        for p in self.presence.iter_mut().chain(self.party.values_mut()) {
            if let Some(n) = renamed(&p.path, from, to) {
                p.path = n;
                self.collab_rev += 1;
            }
        }
        for e in &mut self.agent_edits {
            if let Some(n) = renamed(&e.path, from, to) {
                e.path = n;
                self.collab_rev += 1;
            }
        }
        if let Some(files) = self.files.with_renamed(from, to) {
            self.files = Arc::new(files);
            self.tree_rev += 1;
        }
        self.persist(cx);
        self.refresh_tree(cx);
        cx.notify();
    }

    /// A save found `path` not valid UTF-8: it shows read-only from now on.
    pub fn show_lossy(&mut self, path: &str, text: String, cx: &mut Context<Self>) {
        if let Some(slot) = self.notes.get_mut(path) {
            *slot = NoteBody::Lossy(text.into());
            self.content_rev += 1;
        }
        cx.notify();
    }

    /// The hash of `path` as the app shows it: the loaded text's, else a fresh read's.
    /// `None` when it cannot be read.
    pub fn hash_of(&self, path: &str) -> impl Future<Output = Option<String>> + use<> {
        let known = match self.notes.get(path) {
            Some(NoteBody::Text(_, h) | NoteBody::Sealed(_, h)) => Some(h.to_string()),
            _ => None,
        };
        let read = known.is_none().then(|| {
            self.call::<Read>(Op::Read {
                path: path.to_string(),
            })
        });
        async move {
            match known {
                Some(h) => Some(h),
                None => read?.await.ok().map(|n| n.hash),
            }
        }
    }

    /// Deletes `path` if its hash is still `base`, the one the user saw when asked.
    /// Without a hash nothing is deleted. The files `with` go with it. Gives the change record.
    pub fn delete_note(
        &mut self,
        path: &str,
        base: Option<String>,
        with: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Task<Option<i64>> {
        self.error = None;
        let Some(base) = base else {
            self.fail(
                format!("Cannot read {path}. The file was not moved to Trash."),
                cx,
            );
            return Task::ready(None);
        };
        if !self.may_move(path, cx) {
            return Task::ready(None);
        }
        let mut held = vec![self.holds.hold(path)];
        held.extend(with.iter().map(|file| self.holds.hold(file)));
        let delete = self.call_moving(
            Op::Delete {
                path: path.to_string(),
                base: Some(base),
                with,
                reason: None,
            },
            Some(path),
            cx,
        );
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let r = delete.await;
            this.update(cx, |v, cx| match r {
                Ok(done) => {
                    let done: Trashed = serde_json::from_value(done).unwrap_or_default();
                    // No record comes for a file that was gone already.
                    let gone: HashSet<_> = done.files.iter().map(String::as_str).collect();
                    for file in held[1..].iter().filter(|file| !gone.contains(&***file)) {
                        v.holds.end(file);
                    }
                    done.record
                }
                Err(e) => {
                    if held.len() > 1 && e.kind.is_some() {
                        // It stopped at one file, and the ones after it send no record.
                        held.iter().for_each(|file| v.holds.end(file));
                    }
                    v.move_failed(&held, &e, cx);
                    v.fail(delete_error(&path, &e), cx);
                    None
                }
            })
            .ok()
            .flatten()
        })
    }

    /// Whether [`Self::undo_whole_note`] can start now.
    pub fn may_undo_note(&self, path: &str, is_there: bool) -> bool {
        in_sync(self.live, self.synced, self.catching.is_some(), self.start)
            && !(is_there && self.holds.holds(path))
    }

    /// Rolls back the change `record`, which made the note `path` or moved it to Trash. Gives the
    /// record of the rollback, or whether a later try can still work.
    pub fn undo_whole_note(
        &mut self,
        record: i64,
        path: &str,
        is_there: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<i64, bool>> {
        self.error = None;
        let held: Vec<_> = is_there
            .then(|| self.holds.hold(path))
            .into_iter()
            .collect();
        let moving = is_there.then_some(path);
        let rollback = self.call_moving(Op::Rollback { change: record }, moving, cx);
        let name = tree::title(path).to_string();
        cx.spawn(async move |this, cx| {
            let r = rollback.await;
            let done = this.update(cx, |v, cx| match r {
                Ok(new) => {
                    v.refresh_tree(cx);
                    let new: Vec<i64> = serde_json::from_value(new).unwrap_or_default();
                    new.first().copied().ok_or(false)
                }
                Err(e) => {
                    v.move_failed(&held, &e, cx);
                    let why = match (is_there, e.kind) {
                        (true, Some(ErrorKind::Conflict)) => {
                            format!("The note {name} stays, because it changed.")
                        }
                        (true, _) => format!("The note {name} stays. {e}"),
                        (false, _) => format!("Cannot put the note {name} back. It is in Trash."),
                    };
                    v.set_notice(why, cx);
                    Err(!matches!(
                        e.kind,
                        Some(ErrorKind::Conflict | ErrorKind::NotFound)
                    ))
                }
            });
            done.unwrap_or(Err(false))
        })
    }

    /// Drops a deleted note from the loaded notes and the tree, and tells the windows.
    /// Its editors go with their tabs; one with unsaved edits keeps them.
    fn forget(&mut self, path: &str, cx: &mut Context<Self>) {
        let change = PathChange::Deleted(path.to_string());
        self.follow_secret(path, &change, cx);
        cx.emit(VaultEvent::Path(change));
        self.reads.forget(path);
        self.notes.remove(path);
        self.content_rev += 1;
        self.peeked.retain(|p| p != path);
        self.writers.remove(path);
        self.agent_edits.retain(|e| e.path != path);
        self.party.retain(|_, p| p.path != path);
        self.collab_rev += 1;
        if let Some(files) = self.files.with_removed(path) {
            self.files = Arc::new(files);
            self.tree_rev += 1;
        }
        if self.state.last_note.as_deref() == Some(path) {
            self.state.last_note = None;
        }
        self.state.folds.remove(path);
        self.persist(cx);
        cx.notify();
    }

    pub fn can_undo_rename(&self) -> bool {
        self.undo.is_some()
    }

    #[cfg(test)]
    pub fn renamed(&mut self, to: &str) {
        let to = to.to_string();
        self.undo = Some(RenameUndo {
            record: 1,
            to,
            along: vec![],
        });
    }

    /// Cmd+Z in the tree: rolls back the last rename, with its link updates.
    pub fn undo_rename(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.undo.take() else { return };
        if !self.may_move(&u.to, cx) {
            self.undo = Some(u);
            return;
        }
        let rev = self.rename_rev;
        self.error = None;
        let mut held = vec![self.holds.hold(&u.to)];
        held.extend(u.along.iter().map(|file| self.holds.hold(file)));
        let rollback = self.call_moving(Op::Rollback { change: u.record }, None, cx);
        cx.spawn(async move |this, cx| {
            let r = rollback.await;
            this.update(cx, |v, cx| match r {
                Ok(_) => {
                    v.set_notice("Rename undone".to_string(), cx);
                }
                Err(e) => {
                    v.move_failed(&held, &e, cx);
                    if may_undo_later(&e) && v.undo.is_none() && v.rename_rev == rev {
                        v.undo = Some(u);
                    }
                    v.fail(undo_rename_error(&e), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Folds or unfolds a folder; with `all`, every folder inside it too.
    pub fn toggle_folder(&mut self, path: &str, all: bool, cx: &mut Context<Self>) {
        let open = self.state.open_folders.contains(path);
        let inside = format!("{path}/");
        let mut nested = HashSet::new();
        if all {
            let range = self.files.prefix_range(0..self.files.len(), &inside);
            for i in range {
                let mut dir = &self.files[i];
                while let Some((d, _)) = dir.rsplit_once('/') {
                    if d == path {
                        break;
                    }
                    #[cfg(test)]
                    FOLDER_CHECKS.set(FOLDER_CHECKS.get() + 1);
                    if !nested.insert(d) {
                        break;
                    }
                    dir = d;
                }
            }
        }
        if open {
            self.state.open_folders.remove(path);
            for n in nested {
                self.state.open_folders.remove(n);
            }
        } else {
            self.state.open_folders.insert(path.to_string());
            self.state
                .open_folders
                .extend(nested.into_iter().map(str::to_owned));
        }
        self.tree_rev += 1;
        self.persist(cx);
        cx.notify();
    }

    /// Unfolds every folder of `paths` in one change.
    pub fn open_folders<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        let before = self.state.open_folders.len();
        self.state
            .open_folders
            .extend(paths.into_iter().map(str::to_string));
        if self.state.open_folders.len() != before {
            self.tree_rev += 1;
            self.persist(cx);
            cx.notify();
        }
    }

    pub fn set_folder_open(&mut self, path: &str, open: bool, cx: &mut Context<Self>) {
        if self.state.open_folders.contains(path) != open {
            self.toggle_folder(path, false, cx);
        }
    }
}

impl EventEmitter<VaultEvent> for Vault {}

impl Vault {
    /// Reads the newest changes for the Recent view; live ones join from the stream.
    fn load_recent(&mut self, cx: &mut Context<Self>) {
        let history = self.call::<Vec<ChangeRecord>>(Op::History {
            path: None,
            limit: recent::CAP,
            after: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(rows) = history.await else { return };
            this.update(cx, |v, cx| {
                recent::merge(
                    &mut v.recent,
                    rows.iter().filter_map(|r| recent_entry(r, &rows)),
                    recent::CAP,
                );
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the connected agents after the stream registered: its events carry
    /// each change after that.
    fn load_agents(&mut self, cx: &mut Context<Self>) {
        let id = self.agents.registered();
        let list = self.engine.call::<Vec<String>>(None, Op::Agents);
        cx.spawn(async move |this, cx| {
            let Ok(list) = list.await else { return };
            this.update(cx, |v, cx| {
                if v.agents.reply(id, list) {
                    v.trim_party();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The agents connected to the engine, sorted.
    pub fn agents(&self) -> &[String] {
        &self.agents.list
    }

    /// Reads every pending suggestion: the stream's events carry each change after.
    fn load_suggestions(&mut self, cx: &mut Context<Self>) {
        if self.name.is_none() {
            return;
        }
        let seen = self.suggestion_events;
        let list = self.call::<Vec<Suggestion>>(Op::Suggestions { path: None });
        cx.spawn(async move |this, cx| {
            let Ok(list) = list.await else { return };
            this.update(cx, |v, cx| {
                if v.suggestion_events != seen {
                    v.load_suggestions(cx);
                    return;
                }
                let mut by_path: HashMap<String, Vec<Suggestion>> = HashMap::new();
                for s in list {
                    by_path.entry(s.path.clone()).or_default().push(s);
                }
                if by_path != v.suggestions {
                    v.suggestions = by_path;
                    v.collab_rev += 1;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn load_presence(&mut self, cx: &mut Context<Self>) {
        if self.name.is_none() {
            return;
        }
        let seen = self.presence_events;
        let list = self.call::<Vec<Presence>>(Op::Presence);
        cx.spawn(async move |this, cx| {
            let Ok(list) = list.await else { return };
            this.update(cx, |v, cx| {
                if v.presence_events != seen {
                    v.load_presence(cx);
                    return;
                }
                v.set_presence(list, cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_suggestions(&mut self, path: String, list: Vec<Suggestion>, cx: &mut Context<Self>) {
        if list.is_empty() {
            self.suggestions.remove(&path);
        } else {
            self.suggestions.insert(path, list);
        }
        self.collab_rev += 1;
        cx.notify();
    }

    /// Forgets the agents that are not connected.
    fn trim_party(&mut self) {
        let agents = &self.agents.list;
        self.party.retain(|name, _| agents.contains(name));
    }

    /// The connected agents that used a file of this vault, sorted, with the last use of each.
    pub fn party(&self) -> impl Iterator<Item = &Presence> {
        let all = self.agents.list.iter();
        all.filter_map(|name| self.party.get(name))
            .filter(|p| self.has_note(&p.path))
    }

    fn set_presence(&mut self, list: Vec<Presence>, cx: &mut Context<Self>) {
        for p in &list {
            if p.left {
                self.party.remove(&p.agent);
            } else {
                self.party.insert(p.agent.clone(), p.clone());
            }
        }
        if list != self.presence {
            self.presence = list;
            self.collab_rev += 1;
            cx.notify();
        }
    }

    /// The pending suggestions of `path`, oldest first.
    pub fn suggestions_for(&self, path: &str) -> &[Suggestion] {
        self.suggestions.get(path).map_or(&[], Vec::as_slice)
    }

    /// A pending suggestion of a file that is not in `shown`, and how many there are. It is one
    /// that `stays`, else the oldest.
    pub fn suggestion_away_from(
        &self,
        shown: &[&str],
        stays: impl Fn(&Suggestion) -> bool,
    ) -> Option<(&Suggestion, usize)> {
        let away = || {
            let lists = self.suggestions.iter();
            lists
                .filter(|(path, _)| !shown.contains(&path.as_str()))
                .flat_map(|(_, list)| list)
        };
        let first = away().find(|s| stays(s));
        Some((
            first.or_else(|| away().min_by_key(|s| s.id))?,
            away().count(),
        ))
    }

    /// The agents whose last read or write was of `path`.
    pub fn presence_for(&self, path: &str) -> Vec<&Presence> {
        self.presence.iter().filter(|p| p.path == path).collect()
    }

    /// The agent writes of `path` whose marks are not done with, oldest first.
    pub fn unseen_edits<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a ChangeRecord> {
        self.agent_edits
            .iter()
            .filter(move |e| e.path == path && !self.seen_changes.contains(&e.id))
    }

    /// Drops the margin mark of change `id` for good.
    pub fn mark_seen(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.seen_changes.insert(id) {
            self.collab_rev += 1;
            cx.notify();
        }
    }

    /// Changes when the marks or the suggestions of some note may have.
    pub fn margin_rev(&self) -> (u64, u64) {
        (self.collab_rev, self.texts.kept)
    }

    pub fn accept_suggestion(&mut self, id: u64, cx: &mut Context<Self>) {
        self.decide_suggestion(Op::AcceptSuggestion { id }, cx);
    }

    pub fn reject_suggestion(&mut self, id: u64, cx: &mut Context<Self>) {
        self.decide_suggestion(Op::RejectSuggestion { id }, cx);
    }

    /// The stream brings the new suggestion list, and after an accept the change.
    fn decide_suggestion(&mut self, op: Op, cx: &mut Context<Self>) {
        self.error = None;
        let applying = matches!(op, Op::AcceptSuggestion { .. });
        let path = match &op {
            Op::AcceptSuggestion { id } => self
                .suggestions
                .values()
                .flatten()
                .find(|s| s.id == *id && matches!(s.act, rnote_client::proto::SuggestedAct::Delete))
                .map(|s| s.path.as_str()),
            _ => None,
        };
        let call = self.call_moving(op, path, cx);
        cx.spawn(async move |this, cx| {
            let Err(e) = call.await else { return };
            this.update(cx, |v, cx| {
                v.move_failed(&[], &e, cx);
                let message = match (e.kind, applying) {
                    (None, true) => "Could not check whether the suggestion was applied. Look at the note and the file tree.".into(),
                    (None, false) => "Could not check whether the suggestion was dismissed. Check the suggestions.".into(),
                    (Some(_), true) => format!("Cannot apply the suggestion: {e}"),
                    (Some(_), false) => format!("Cannot dismiss the suggestion: {e}"),
                };
                v.fail(message, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Tells the engine where the user types, or with none that the typing stopped,
    /// so it holds agent edits there. A failed report only loses the guard.
    pub fn report_caret(
        &mut self,
        path: Option<String>,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(test)]
        self.carets.push((path.clone(), line));
        if self.name.is_none() {
            return;
        }
        let call = self.call::<serde_json::Value>(Op::Caret { path, line });
        cx.background_executor()
            .spawn(async move {
                call.await.ok();
            })
            .detach();
    }

    /// Stands in for a note read that keeps a text for diffs.
    #[cfg(test)]
    pub(crate) fn keep_text(&mut self, hash: &str, text: &str) {
        self.texts.keep(hash, text.to_string().into());
    }

    /// The stream was live and has dropped: the engine stopped or restarts.
    pub fn engine_down(&self) -> bool {
        self.was_live && !self.live
    }

    /// Adds a change to Recent and marks the backlinks it can change as stale.
    fn note_change(&mut self, record: &ChangeRecord, cx: &mut Context<Self>) {
        if record.kind == "delete"
            && record.state == "kept"
            && record.group.is_some()
            && rnote_pdf::is_pdf_path(&record.path)
        {
            self.load_recent(cx);
        }
        if rnote_pdf::is_highlights_sidecar(&record.path) {
            self.recent
                .retain(|r| r.path != record.path || r.kind != "delete");
        }
        recent::merge(&mut self.recent, recent_entry(record, &[]), recent::CAP);
        if record.writer.starts_with("agent:") && matches!(record.kind.as_str(), "write" | "create")
        {
            if self.agent_edits.len() == AGENT_EDITS_MAX {
                self.agent_edits.remove(0);
            }
            self.agent_edits.push(record.clone());
            self.collab_rev += 1;
        }
        for (path, h) in self.histories.iter_mut() {
            if record.path == *path || record.path2.as_deref() == Some(path.as_str()) {
                h.fresh = false;
            }
        }
        let own = (record.kind == "write").then_some(record.path.as_str());
        for (path, b) in self.backlinks.iter_mut() {
            // A note's own text holds no link to it, so its own writes keep its backlinks.
            if Some(path.as_str()) != own {
                b.fresh = false;
            }
        }
        cx.notify();
    }

    /// The file note of `path` that the index and the notes themselves know, the first by path.
    pub fn file_note_of(
        &mut self,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<Option<String>, EngineError>> {
        let back = self.call::<Vec<BackRow>>(Op::Backlinks {
            path: path.to_string(),
        });
        let (engine, name) = (self.engine.clone(), self.name.clone());
        let (files, path) = (self.files.clone(), path.to_string());
        cx.background_executor().spawn(async move {
            let mut srcs: Vec<String> = back.await?.into_iter().map(|r| r.src).collect();
            srcs.sort();
            srcs.dedup();
            for src in srcs {
                let op = Op::Read { path: src.clone() };
                let note = engine.call::<Read>(name.as_deref(), op).await?;
                let note = rnote_core::parse(&note.text);
                let first = rnote_core::file_note_targets(&note)
                    .iter()
                    .filter_map(|t| resolve_in(&files, t))
                    .find(|p| FileKind::of(p) != FileKind::Note);
                if first.as_deref() == Some(&path) {
                    return Ok(Some(src));
                }
            }
            Ok(None)
        })
    }

    /// The text of the note `path` on the disk and its hash.
    pub fn read_text(&self, path: &str) -> impl Future<Output = Option<(String, String)>> + use<> {
        let read = self.call::<Read>(Op::Read { path: path.into() });
        async move {
            let note = read.await.ok()?;
            (note.lossy != Some(true)).then_some((note.text, note.hash))
        }
    }

    /// The notes that link to `path` now, or nothing when that is not known.
    pub fn notes_linking_to(
        &self,
        path: &str,
    ) -> impl Future<Output = Option<Vec<String>>> + use<> {
        let back = self.call::<Vec<BackRow>>(Op::Backlinks { path: path.into() });
        async move {
            let mut notes: Vec<_> = back.await.ok()?.into_iter().map(|r| r.src).collect();
            notes.sort();
            notes.dedup();
            Some(notes)
        }
    }

    /// The notes that link to `path`, as last read; reads them again when they are
    /// stale. New rows notify the vault.
    pub fn backlinks(&mut self, path: &str, cx: &mut Context<Self>) -> Vec<Backlink> {
        // The right panel asks for the focused tab, which may be no file.
        if is_note_tab(path) || is_graph_tab(path) {
            return Vec::new();
        }
        let b = self.backlinks.entry(path.to_string()).or_default();
        let rows = b.rows.clone();
        if b.fresh || b.loading || self.name.is_none() {
            return rows;
        }
        b.loading = true;
        b.fresh = true;
        let back = self.call::<Vec<BackRow>>(Op::Backlinks {
            path: path.to_string(),
        });
        let engine = self.engine.clone();
        let name = self.name.clone();
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let found = match back.await {
                Ok(rows) => {
                    let srcs = note_view::sources(rows.into_iter().map(|r| (r.src, r.start)));
                    let reads: Vec<_> = srcs
                        .iter()
                        .map(|(src, _)| {
                            engine.call::<Read>(name.as_deref(), Op::Read { path: src.clone() })
                        })
                        .collect();
                    let mut out = Vec::new();
                    for ((src, at), read) in srcs.into_iter().zip(reads) {
                        let line = match read.await {
                            Ok(n) => note_view::cut(
                                &note_view::plain(note_view::line_at(&n.text, at)),
                                note_view::LINE_MAX,
                            ),
                            Err(_) => String::new(),
                        };
                        out.push(Backlink {
                            title: tree::title(&src).to_string(),
                            path: src,
                            line,
                        });
                    }
                    Some(out)
                }
                Err(_) => None,
            };
            this.update(cx, |v, cx| {
                if let Some(b) = v.backlinks.get_mut(&path) {
                    b.loading = false;
                    match found {
                        Some(rows) => {
                            b.rows = rows
                                .into_iter()
                                .filter(|row| v.files.contains(&row.path))
                                .collect();
                            cx.notify();
                        }
                        // The next frame asks again. A notify would make that frame now,
                        // and again after each failure, for as long as the engine is down.
                        None => b.fresh = false,
                    }
                }
            })
            .ok();
        })
        .detach();
        rows
    }

    /// The backlinks of `path` as last read, without reading them again.
    pub fn loaded_backlinks(&self, path: &str) -> &[Backlink] {
        self.backlinks.get(path).map_or(&[], |b| &b.rows)
    }

    /// The change records of `path`, newest first, as last read; reads them again when
    /// they are stale. None until the first reply, which notifies the vault.
    pub fn history_of(
        &mut self,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Option<Arc<[ChangeRecord]>> {
        let h = self.histories.entry(path.to_string()).or_default();
        let rows = h.rows.clone();
        if h.fresh || h.loading || self.name.is_none() {
            return rows;
        }
        h.loading = true;
        h.fresh = true;
        let read = self.call::<Vec<ChangeRecord>>(Op::History {
            path: Some(path.to_string()),
            limit: HISTORY_CAP,
            after: None,
        });
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let r = read.await;
            this.update(cx, |v, cx| {
                let Some(h) = v.histories.get_mut(&path) else {
                    return;
                };
                h.loading = false;
                match r {
                    Ok(rows) => h.rows = Some(rows.into()),
                    // It stays fresh, so a frame does not ask again at once.
                    Err(e) => v.fail(format!("Cannot read the history of {path}: {e}"), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        rows
    }

    /// Stands in for a `history` reply.
    #[cfg(test)]
    pub(crate) fn set_history(&mut self, path: &str, rows: Vec<ChangeRecord>) {
        let h = self.histories.entry(path.to_string()).or_default();
        h.rows = Some(rows.into());
        h.fresh = true;
    }

    /// The text that hashes to `hash`, when the app has read it.
    pub fn text_of(&self, hash: &str) -> Option<SharedString> {
        self.texts.by_hash.get(hash).cloned()
    }

    /// Loads one snapshot from the engine's store by hash into the diff cache when absent.
    pub fn ensure_snapshot(&mut self, hash: &str, cx: &mut Context<Self>) {
        if self.texts.by_hash.contains_key(hash)
            || self.snaps_pending.contains(hash)
            || self.snaps_missing.contains(hash)
        {
            return;
        }
        let key = hash.to_string();
        self.snaps_pending.insert(key.clone());
        let fut =
            self.call::<rnote_client::proto::SnapshotReply>(Op::Snapshot { hash: key.clone() });
        cx.spawn(async move |this, cx| {
            let reply = fut.await;
            let _ = this.update(cx, |v, cx| {
                if !v.snaps_pending.remove(&key) {
                    return;
                }
                match reply {
                    Ok(rnote_client::proto::SnapshotReply { text: Some(t) })
                        if t.len() <= TEXT_MAX =>
                    {
                        v.texts.keep(&key, t.into());
                        cx.notify();
                    }
                    _ => {
                        v.snaps_missing.insert(key);
                    }
                }
            });
        })
        .detach();
    }

    /// Undo on an agent row of Recent: rolls back that change. The engine's error,
    /// such as a later edit on top or a rule that asks first, shows as the notice.
    pub fn undo_change(&mut self, id: i64, cx: &mut Context<Self>) {
        self.roll_back(id, "undo", Self::set_notice, cx);
    }

    /// Rollback in a history tab: the engine's error stays until the next action.
    pub fn rollback(&mut self, id: i64, cx: &mut Context<Self>) {
        self.roll_back(id, "roll back", Self::fail, cx);
    }

    /// The paths that a rollback of record `id` moves or deletes: undoing a move moves
    /// the note back and undoing a create deletes it. A group goes as a whole.
    fn paths_undone_by(&self, id: i64) -> Vec<recent::Entry> {
        let listed = self.histories.values().filter_map(|h| h.rows.as_deref());
        let mut known: Vec<recent::Entry> = self.recent.clone();
        known.extend(listed.flatten().filter_map(recent::entry));
        // Each record once: a hold is released once per record.
        known.sort_by_key(|e| e.id);
        known.dedup_by_key(|e| e.id);
        let group = known.iter().find(|e| e.id == id).and_then(|e| e.group);
        known
            .into_iter()
            .filter(|e| e.id == id || (group.is_some() && e.group == group))
            .filter(|e| matches!(e.kind.as_str(), "move" | "create"))
            .collect()
    }

    fn roll_back(
        &mut self,
        id: i64,
        verb: &'static str,
        refused: fn(&mut Vault, String, &mut Context<Vault>),
        cx: &mut Context<Self>,
    ) {
        if !self.may_change_paths(cx) {
            return;
        }
        self.error = None;
        let paths = self.paths_undone_by(id);
        if paths.iter().any(|r| self.holds.holds(&r.path)) {
            self.set_notice(NOT_IN_SYNC.to_string(), cx);
            return;
        }
        let held: Vec<_> = paths.iter().map(|r| self.holds.hold(&r.path)).collect();
        let moving = paths
            .iter()
            .find(|r| r.kind == "create" && !rnote_pdf::is_highlights_sidecar(&r.path));
        let rollback = self.call_moving(
            Op::Rollback { change: id },
            moving.map(|r| r.path.as_str()),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let r = rollback.await;
            this.update(cx, |v, cx| {
                if let Err(e) = r {
                    v.move_failed(&held, &e, cx);
                    let message = if e.kind.is_none() {
                        "Could not check whether the change was undone. Look at the note and the file tree."
                            .into()
                    } else {
                        format!("Cannot {verb}: {e}")
                    };
                    refused(v, message, cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

/// The replay cursor to start from: the highest `seq` in a newest-first `history`
/// reply. `history` puts records with no `seq` last, so 0 means no final record.
fn baseline(rows: &[ChangeRecord]) -> i64 {
    rows.first().and_then(|r| r.seq).unwrap_or(0)
}

/// False for a record recovery aborted: the change never happened, so only the
/// cursor moves past it.
fn has_effect(r: &ChangeRecord) -> bool {
    r.state != "aborted"
}

/// The notes of `open` to read again after a replay of `records`, at their final
/// paths: each one a record wrote or moved. A moved note may still wait for its
/// first read, which went to the old path.
fn rereads(records: &[ChangeRecord], open: &[String]) -> Vec<String> {
    let mut open: Vec<String> = open.to_vec();
    let mut out: Vec<String> = Vec::new();
    for r in records.iter().filter(|r| has_effect(r)) {
        match (r.kind.as_str(), &r.path2) {
            ("delete", _) if r.state != "kept" => {
                open.retain(|p| *p != r.path);
                out.retain(|p| *p != r.path);
            }
            ("write" | "delete", _) => {
                if open.contains(&r.path) && !out.contains(&r.path) {
                    out.push(r.path.clone());
                }
            }
            ("move", Some(to)) if open.contains(&r.path) => {
                open.retain(|p| p != &r.path && p != to);
                open.push(to.clone());
                out.retain(|p| p != &r.path && p != to);
                out.push(to.clone());
            }
            // A note that is not loaded moved over a loaded one: its text replaces it.
            ("move", Some(to)) if open.contains(to) => {
                out.retain(|p| p != to);
                out.push(to.clone());
            }
            _ => {}
        }
    }
    out
}

/// False for a record at or before the cursor `seen`: the stream or a replay played it.
fn is_new(seen: Option<i64>, r: &ChangeRecord) -> bool {
    match (seen, r.seq) {
        (Some(s), Some(n)) => n > s,
        _ => true,
    }
}

/// The records a catch-up plays, in order: what `history` returned after `from`,
/// then the live records held meanwhile, each once. After another lag a held record
/// past the end of `history` waits for the next read, since the stream may have
/// missed one before it. The replay and `rereads` both take this one list.
fn to_play(
    rows: Vec<ChangeRecord>,
    held: Vec<ChangeRecord>,
    lagged: bool,
    from: i64,
) -> Vec<ChangeRecord> {
    let top = rows.iter().filter_map(|r| r.seq).max().unwrap_or(from);
    let mut cursor = from;
    rows.into_iter()
        .chain(
            held.into_iter()
                .filter(|r| !lagged || r.seq.is_none_or(|s| s <= top)),
        )
        .filter(|r| {
            let new = is_new(Some(cursor), r);
            if new && let Some(s) = r.seq {
                cursor = s;
            }
            new
        })
        .collect()
}

/// The cursor for the next `history` page after `page`, or `None` when it was the last.
fn next_page(page: &[ChangeRecord], limit: usize) -> Option<i64> {
    if page.len() < limit {
        return None;
    }
    page.last().and_then(|r| r.seq)
}

#[cfg(test)]
pub(crate) mod tests;
