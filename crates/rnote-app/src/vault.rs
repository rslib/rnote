//! One open vault as the views see it: the file list, the open notes, the pane
//! layout and the calls to the engine. Views read it and call its methods.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{App, Context, Global, SharedString, Task};
use rnote_client::proto::{ChangeRecord, ErrorKind, Event, Op};
use rnote_core::Resolution;

use crate::engine::{
    Deleted, Engine, EngineError, HistoryRow, NoteText as Read, Opened, Renamed, Watch, Written,
};
use crate::note_view::{self, Backlink};
use crate::paths::{NoteList, Paths};
use crate::sidebar::{recent, tree};
use crate::smoke;
use crate::state::{Saved, VaultState};
use crate::workspace::layout::{Axis, Dir, PaneId};

/// How long the "Starting" mark waits for the engine before it shows.
const SLOW_START: Duration = Duration::from_secs(1);

/// How long a notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(5);

/// The most change records one `history` call reads when the stream lagged.
const LAG_PAGE: usize = 200;

/// How long a catch-up waits before it reads `history` again after a failed read.
const CATCH_UP_RETRY: Duration = Duration::from_secs(1);

/// The start of the notice while `history` fails; the engine's error follows.
const NO_HISTORY: &str = "Cannot read the change history, so outside changes may not show: ";

/// How many moves and deletes from the stream a later reply of the app's own
/// change is checked against.
const STREAMED_KEEP: usize = 256;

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

/// A change record or a group of them, as a reply or the stream names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Mark {
    Record(i64),
    Group(i64),
}

/// The app's own moves and deletes take effect once: from the reply or from the
/// stream, whichever comes first.
#[derive(Debug, Default)]
struct Applied {
    /// Applied from a reply; the stream skips them.
    local: HashSet<Mark>,
    /// Applied from the stream, newest last; a later reply skips them.
    streamed: VecDeque<Mark>,
}

impl Applied {
    /// A reply of the app's own change, as its records or group. True when the reply
    /// takes effect now, false when the stream applied it first.
    fn reply(&mut self, marks: &[Mark]) -> bool {
        let mut fresh = true;
        for m in marks {
            if let Some(i) = self.streamed.iter().position(|s| s == m) {
                self.streamed.remove(i);
                fresh = false;
            } else {
                self.local.insert(*m);
            }
        }
        fresh
    }

    /// A record from the stream or a replay. True when it takes effect now, false
    /// when a reply applied it.
    fn record(&mut self, r: &ChangeRecord) -> bool {
        // A group (a rename) may hold many records, so its mark stays.
        let group = r.group.map(Mark::Group);
        if self.local.remove(&Mark::Record(r.id)) || group.is_some_and(|g| self.local.contains(&g))
        {
            return false;
        }
        for m in std::iter::once(Mark::Record(r.id)).chain(group) {
            if !self.streamed.contains(&m) {
                self.streamed.push_back(m);
            }
        }
        while self.streamed.len() > STREAMED_KEEP {
            self.streamed.pop_front();
        }
        true
    }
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

/// The note a read reply shows, and the text and hash it gives open editors. A
/// lossy text is not the bytes on disk, so no editor takes it.
fn read_body(n: Read) -> (NoteBody, Option<(String, String)>) {
    if n.lossy {
        return (NoteBody::Lossy(n.text.into()), None);
    }
    let body = NoteBody::Text(n.text.clone().into(), n.hash.clone().into());
    (body, Some((n.text, n.hash)))
}

/// Why a delete failed, for the error line.
fn delete_error(path: &str, e: &EngineError) -> String {
    match e.kind {
        Some(ErrorKind::Conflict) => {
            format!("{path} changed since you asked to delete it, so it was not deleted.")
        }
        _ => format!("Cannot delete {path}: {e}"),
    }
}

/// The ids in a `rollback` reply; empty when it holds none.
fn rollback_ids(v: &serde_json::Value) -> Vec<i64> {
    v.as_array()
        .map(|a| a.iter().filter_map(serde_json::Value::as_i64).collect())
        .unwrap_or_default()
}

/// The engine, shared by every vault.
pub struct EngineHandle(pub Arc<Engine>);

impl Global for EngineHandle {}

/// The text of one note as far as it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteBody {
    Loading,
    /// The text and its hash on disk.
    Text(SharedString, SharedString),
    /// The note holds bytes that are not valid UTF-8: shown read-only, never saved.
    Lossy(SharedString),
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
    Failed,
}

/// What `rename` did, kept for Cmd+Z in the tree.
struct RenameUndo {
    group: i64,
    from: String,
    to: String,
}

pub struct Vault {
    /// The folder, as the user opened it.
    pub path: String,
    /// The engine's name for the vault, once it has opened it.
    pub name: Option<String>,
    /// The note paths, sorted by the engine; shared with the tree cache and the finder.
    pub files: Arc<Paths>,
    /// The tree came from the engine, not from the cache.
    pub fresh: bool,
    /// Counts changes of `files` and of the folded folders, so the tree knows when to rebuild.
    pub tree_rev: u64,
    pub state: VaultState,
    pub notes: HashMap<String, NoteBody>,
    /// A short line about what the last action did.
    pub notice: Option<String>,
    /// An error that stays until the next action.
    pub error: Option<String>,
    /// The engine did not answer within a second.
    pub slow_start: bool,
    /// Moves and deletes since the workspace last looked, so open editors follow
    /// their note.
    pub path_changes: Vec<PathChange>,
    /// Notes another writer changed since the workspace last looked: path, text and
    /// hash, so open editors take the change.
    pub disk: Vec<(String, String, String)>,
    /// The last writer other than the app of each note, as the change stream names it.
    pub writers: HashMap<String, String>,
    /// The focused pane's editor takes the keyboard when it shows: set by an action on
    /// the panes, cleared when the tree takes the keyboard.
    pub focus_note: bool,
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
    refresh: Refresh,
    undo: Option<RenameUndo>,
    notice_task: Option<Task<()>>,
    _slow_task: Option<Task<()>>,
    /// Changes by you, other apps and agents, newest first, for the Recent view.
    pub recent: Vec<recent::Entry>,
    backlinks: HashMap<String, Backs>,
    agents: Agents,
    applied: Applied,
    reads: Reads,
}

impl Vault {
    /// Shows the vault from what the app saved, and opens it in the engine.
    pub fn new(path: String, cx: &mut Context<Self>) -> Vault {
        let engine = cx.global::<EngineHandle>().0.clone();
        let saved = cx.global::<Saved>();
        let state = saved.app.vaults.get(&path).cloned().unwrap_or_default();
        let files = saved.tree.trees.get(&path).cloned().unwrap_or_default();
        let mut v = Vault {
            path,
            name: None,
            files,
            fresh: false,
            tree_rev: 0,
            state,
            notes: HashMap::new(),
            notice: None,
            error: None,
            slow_start: false,
            path_changes: Vec::new(),
            disk: Vec::new(),
            writers: HashMap::new(),
            focus_note: true,
            engine,
            watch: None,
            seq: None,
            start: Baseline::Waiting,
            catching: None,
            synced: false,
            refresh: Refresh::default(),
            undo: None,
            notice_task: None,
            _slow_task: None,
            recent: Vec::new(),
            backlinks: HashMap::new(),
            agents: Agents::default(),
            applied: Applied::default(),
            reads: Reads::default(),
        };
        let path = v.path.clone();
        cx.global_mut::<Saved>().app.touch_recent(&path);
        v.persist(cx);
        for p in v.state.layout.paths() {
            v.notes.insert(p.to_string(), NoteBody::Loading);
        }
        v._slow_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW_START).await;
            this.update(cx, |v, cx| {
                v.slow_start = v.name.is_none();
                cx.notify();
            })
            .ok();
        }));
        v.start(cx);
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

    fn call<T>(&self, op: Op) -> impl Future<Output = Result<T, EngineError>> + use<T>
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

    fn fail(&mut self, msg: String, cx: &mut Context<Self>) {
        smoke::fail(cx, &msg);
        self.error = Some(msg);
        cx.notify();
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

    fn persist(&self, cx: &mut App) {
        let state = self.state.clone();
        let saved = cx.global_mut::<Saved>();
        *saved.app.vault_mut(&self.path) = state;
        saved.save_app();
    }

    fn set_files(&mut self, files: Paths, cx: &mut Context<Self>) {
        let first = !self.fresh;
        self.fresh = true;
        if *self.files != files {
            self.files = Arc::new(files);
            self.tree_rev += 1;
        } else if first {
            self.tree_rev += 1;
        }
        self.cache_tree(cx);
        if first {
            self.pick_first_note(cx);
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

    /// With no tab restored, opens the last note, else the first note of the tree.
    fn pick_first_note(&mut self, cx: &mut Context<Self>) {
        if !self.state.layout.paths().is_empty() {
            return;
        }
        let last = self
            .state
            .last_note
            .clone()
            .filter(|p| self.files.contains(p));
        let pick = last.or_else(|| tree::first_note(&self.files).map(str::to_string));
        if let Some(p) = pick {
            self.open_note(&p, cx);
        }
    }

    /// Lists the vault. Before the replay baseline is known it waits: a move between
    /// the list and the baseline would never be replayed.
    pub fn refresh_tree(&mut self, cx: &mut Context<Self>) {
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
                    v.refresh_tree(cx);
                }
            })
            .ok();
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
            while let Some(ev) = rx.recv().await {
                if this.update(cx, |v, cx| v.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        // The stream sends `Lagged` each time it registers, the first time included.
        match ev {
            Event::Agents { agents } => {
                if self.agents.event(agents) {
                    cx.notify();
                }
                return;
            }
            Event::Lagged => self.load_agents(cx),
            Event::Change { .. } => {}
        }
        // A catch-up plays history first; live records wait so the cursor never passes
        // a record it has not played.
        if let Some((held, lagged)) = &mut self.catching {
            match ev {
                Event::Lagged => *lagged = true,
                Event::Change { record } => held.push(*record),
                Event::Agents { .. } => {}
            }
            return;
        }
        match ev {
            Event::Lagged => self.catch_up(cx),
            Event::Change { record } => self.on_change(*record, false, cx),
            Event::Agents { .. } => {}
        }
    }

    /// Follows one change record. A `replay` from `catch_up` reads no note: the
    /// catch-up reads the notes once after the last record, at their final paths.
    fn on_change(&mut self, record: ChangeRecord, replay: bool, cx: &mut Context<Self>) {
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
        // A move or delete the app made took effect when its reply came.
        let fresh = self.applied.record(&record);
        match record.kind.as_str() {
            "create" => self.refresh_tree(cx),
            "delete" => {
                if fresh {
                    self.forget(&record.path, cx);
                }
                self.refresh_tree(cx);
            }
            "move" => {
                match &record.path2 {
                    Some(to) if fresh => self.moved(&record.path, to, !replay, cx),
                    _ => self.refresh_tree(cx),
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
            self.synced = true;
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
                    v.synced = true;
                    if !first {
                        v.reread_open(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn reread_open(&mut self, cx: &mut Context<Self>) {
        self.refresh_tree(cx);
        let open: Vec<String> = self.notes.keys().cloned().collect();
        for p in open {
            self.read_note(&p, true, cx);
        }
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
        self.notes
            .entry(path.to_string())
            .or_insert(NoteBody::Loading);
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
            this.update(cx, |v, cx| {
                let Some(to_editors) = v.reads.finish(&path, id) else {
                    return;
                };
                let body = match r {
                    Ok(n) => {
                        let (body, text) = read_body(n);
                        if to_editors && let Some((text, hash)) = text {
                            v.disk.push((path.clone(), text, hash));
                        }
                        body
                    }
                    Err(_) => NoteBody::Gone,
                };
                if let Some(slot) = v.notes.get_mut(&path) {
                    *slot = body;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn open_note(&mut self, path: &str, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.state.layout.open(path);
        self.state.last_note = Some(path.to_string());
        self.load_note(path, cx);
        self.persist(cx);
        cx.notify();
    }

    /// The note a wiki link `target` goes to, as the engine resolves it.
    pub fn resolve_link(&self, target: &str) -> Option<String> {
        let key = rnote_core::link_key(target);
        if key.is_empty() {
            return None;
        }
        let found: Vec<&str> = self
            .files
            .iter()
            .filter(|p| rnote_core::link_matches(&key, p))
            .collect();
        match rnote_core::pick(target, &found) {
            Resolution::Found(p) | Resolution::Ambiguous { path: p, .. } => Some(p),
            Resolution::Missing => None,
        }
    }

    /// Cmd+click on a link: opens its note in a new tab, or in a new pane with `split`.
    pub fn open_link(&mut self, target: &str, split: bool, cx: &mut Context<Self>) {
        let Some(path) = self.resolve_link(target) else {
            self.set_notice(format!("No note named {target}."), cx);
            return;
        };
        if split {
            self.split(Axis::Row, cx);
        }
        self.open_note(&path, cx);
    }

    /// Writes `text` over `path` if its hash is still `base`. On a conflict it reads
    /// the note, so the editor can merge with what is on disk.
    pub fn save(
        &self,
        path: &str,
        text: String,
        base: String,
    ) -> impl Future<Output = Save> + use<> {
        let write = self.call::<Written>(Op::Write {
            path: path.to_string(),
            base,
            text,
            reason: None,
            lossy: false,
        });
        let engine = self.engine.clone();
        let name = self.name.clone();
        let path = path.to_string();
        async move {
            match write.await {
                Ok(w) => match w.hash {
                    Some(h) => Save::Saved(h),
                    None => Save::Failed,
                },
                Err(e) if e.kind == Some(ErrorKind::NotFound) => Save::Gone,
                Err(e) if e.kind == Some(ErrorKind::Conflict) => {
                    match engine
                        .call::<Read>(name.as_deref(), Op::Read { path })
                        .await
                    {
                        Ok(n) => Save::Conflict(n.text, n.hash),
                        Err(_) => Save::Failed,
                    }
                }
                Err(_) => Save::Failed,
            }
        }
    }

    /// Cmd+N: makes the first free `Untitled.md` in the vault root and opens it.
    pub fn new_note(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let path = tree::untitled(&self.files);
        let create = self.call::<Written>(Op::Create {
            path: path.clone(),
            text: String::new(),
            reason: None,
        });
        cx.spawn(async move |this, cx| {
            let r = create.await;
            this.update(cx, |v, cx| match r {
                Ok(w) => {
                    if !v.files.contains(&path) {
                        v.files = Arc::new(v.files.with_inserted(&path));
                        v.tree_rev += 1;
                    }
                    let hash = w.hash.unwrap_or_default();
                    v.notes
                        .insert(path.clone(), NoteBody::Text("".into(), hash.into()));
                    v.open_note(&path, cx);
                    v.refresh_tree(cx);
                }
                Err(e) => v.fail(format!("Cannot make {path}: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn rename_note(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        self.error = None;
        let rename = self.call::<Renamed>(Op::Rename {
            from: from.to_string(),
            to: to.to_string(),
            reason: None,
        });
        let (from, to) = (from.to_string(), to.to_string());
        cx.spawn(async move |this, cx| {
            let r = rename.await;
            this.update(cx, |v, cx| match r {
                Ok(done) => {
                    if v.applied.reply(&[Mark::Group(done.group)]) {
                        v.moved(&from, &to, true, cx);
                    }
                    let n = done.updated.len();
                    v.set_notice(
                        format!("{n} {} updated", if n == 1 { "link" } else { "links" }),
                        cx,
                    );
                    v.undo = Some(RenameUndo {
                        group: done.group,
                        from,
                        to,
                    });
                }
                Err(e) => v.fail(format!("Cannot rename {from}: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Follows a move in the open tabs, the loaded notes and the tree. A read of the
    /// old path is dropped; with `read` an open note is read at the new path.
    fn moved(&mut self, from: &str, to: &str, read: bool, cx: &mut Context<Self>) {
        self.state.layout.rename_path(from, to);
        self.path_changes
            .push(PathChange::Moved(from.to_string(), to.to_string()));
        self.reads.forget(from);
        self.state.last_note = self
            .state
            .last_note
            .take()
            .map(|l| if l == from { to.to_string() } else { l });
        if let Some(b) = self.notes.remove(from) {
            self.notes.insert(to.to_string(), b);
        }
        if let Some(w) = self.writers.remove(from) {
            self.writers.insert(to.to_string(), w);
        }
        if let Some(files) = self.files.with_renamed(from, to) {
            self.files = Arc::new(files);
            self.tree_rev += 1;
        }
        if read && self.notes.contains_key(to) {
            self.read_note(to, true, cx);
        }
        self.persist(cx);
        self.refresh_tree(cx);
        cx.notify();
    }

    /// The hash of `path` as the app shows it: the loaded text's, else a fresh read's.
    /// `None` when it cannot be read.
    pub fn hash_of(&self, path: &str) -> impl Future<Output = Option<String>> + use<> {
        let known = match self.notes.get(path) {
            Some(NoteBody::Text(_, h)) => Some(h.to_string()),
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
    /// Without a hash nothing is deleted.
    pub fn delete_note(&mut self, path: &str, base: Option<String>, cx: &mut Context<Self>) {
        self.error = None;
        let Some(base) = base else {
            self.fail(format!("Cannot read {path}, so it was not deleted."), cx);
            return;
        };
        let delete = self.call::<Deleted>(Op::Delete {
            path: path.to_string(),
            base: Some(base),
            reason: None,
        });
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let r = delete.await;
            this.update(cx, |v, cx| match r {
                Ok(d) => {
                    if v.applied.reply(&[Mark::Record(d.record)]) {
                        v.forget(&path, cx);
                    }
                    v.refresh_tree(cx);
                }
                Err(e) => v.fail(delete_error(&path, &e), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Drops a deleted note from the tabs, the loaded notes and the tree. Its editors
    /// go with their tabs; one with unsaved edits keeps them.
    fn forget(&mut self, path: &str, cx: &mut Context<Self>) {
        self.state.layout.remove_path(path);
        self.path_changes
            .push(PathChange::Deleted(path.to_string()));
        self.reads.forget(path);
        self.notes.remove(path);
        self.writers.remove(path);
        if let Some(files) = self.files.with_removed(path) {
            self.files = Arc::new(files);
            self.tree_rev += 1;
        }
        if self.state.last_note.as_deref() == Some(path) {
            self.state.last_note = None;
        }
        self.persist(cx);
        cx.notify();
    }

    /// Cmd+Z in the tree: rolls back the last rename, with its link updates.
    pub fn undo_rename(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.undo.take() else { return };
        let history = self.call::<Vec<HistoryRow>>(Op::History {
            path: None,
            limit: 100,
            after: None,
        });
        let engine = self.engine.clone();
        let name = self.name.clone();
        cx.spawn(async move |this, cx| {
            let r: Result<Vec<i64>, String> = async {
                let rows = history.await.map_err(|e| e.to_string())?;
                let id = rows
                    .iter()
                    .find(|r| r.group == Some(u.group))
                    .map(|r| r.id)
                    .ok_or("the rename is no longer in the history")?;
                let done = engine
                    .call::<serde_json::Value>(name.as_deref(), Op::Rollback { change: id })
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(rollback_ids(&done))
            }
            .await;
            this.update(cx, |v, cx| match r {
                Ok(ids) => {
                    let marks: Vec<Mark> = ids.into_iter().map(Mark::Record).collect();
                    if v.applied.reply(&marks) {
                        v.moved(&u.to, &u.from, true, cx);
                    }
                    v.set_notice("Rename undone".to_string(), cx);
                }
                Err(e) => v.fail(format!("Cannot undo the rename: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Folds or unfolds a folder; with `all`, every folder inside it too.
    pub fn toggle_folder(&mut self, path: &str, all: bool, cx: &mut Context<Self>) {
        let open = self.state.open_folders.contains(path);
        let inside = format!("{path}/");
        let mut nested: Vec<String> = Vec::new();
        if all {
            for f in self.files.iter() {
                let mut dir = f;
                while let Some((d, _)) = dir.rsplit_once('/') {
                    if d.starts_with(&inside) && !nested.iter().any(|n| n == d) {
                        nested.push(d.to_string());
                    }
                    dir = d;
                }
            }
        }
        if open {
            self.state.open_folders.remove(path);
            for n in &nested {
                self.state.open_folders.remove(n);
            }
        } else {
            self.state.open_folders.insert(path.to_string());
            self.state.open_folders.extend(nested);
        }
        self.tree_rev += 1;
        self.persist(cx);
        cx.notify();
    }

    pub fn set_folder_open(&mut self, path: &str, open: bool, cx: &mut Context<Self>) {
        if self.state.open_folders.contains(path) != open {
            self.toggle_folder(path, false, cx);
        }
    }

    pub fn split(&mut self, axis: Axis, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.state.layout.split(axis);
        self.persist(cx);
        cx.notify();
    }

    pub fn close_tab(&mut self, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.state.layout.close_tab();
        self.persist(cx);
        cx.notify();
    }

    pub fn select_tab(&mut self, n: usize, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.state.layout.select_tab(n);
        self.remember_current(cx);
    }

    pub fn move_focus(&mut self, dir: Dir, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.state.layout.move_focus(dir);
        self.remember_current(cx);
    }

    pub fn focus_tab(&mut self, pane: PaneId, tab: usize, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.state.layout.focus_tab(pane, tab);
        self.remember_current(cx);
    }

    pub fn focus_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if self.state.layout.focused != pane {
            self.state.layout.focus(pane);
            self.remember_current(cx);
        }
    }

    fn remember_current(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.state.layout.current() {
            self.state.last_note = Some(p.to_string());
        }
        self.persist(cx);
        cx.notify();
    }
}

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
                    rows.iter().filter_map(recent::entry),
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

    /// Adds a change to Recent and marks the backlinks it can change as stale.
    fn note_change(&mut self, record: &ChangeRecord, cx: &mut Context<Self>) {
        recent::merge(&mut self.recent, recent::entry(record), recent::CAP);
        let own = (record.kind == "write").then_some(record.path.as_str());
        for (path, b) in self.backlinks.iter_mut() {
            // A note's own text holds no link to it, so its own writes keep its backlinks.
            if Some(path.as_str()) != own {
                b.fresh = false;
            }
        }
        cx.notify();
    }

    /// The notes that link to `path`, as last read; reads them again when they are
    /// stale. The reply notifies the vault.
    pub fn backlinks(&mut self, path: &str, cx: &mut Context<Self>) -> Vec<Backlink> {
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
                            Ok(n) => {
                                note_view::cut(note_view::line_at(&n.text, at), note_view::LINE_MAX)
                            }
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
                        Some(rows) => b.rows = rows,
                        None => b.fresh = false,
                    }
                    cx.notify();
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

    /// A click on a row of Recent or the backlinks: opens the note, in a new pane with `split`.
    pub fn open_from_list(&mut self, path: &str, split: bool, cx: &mut Context<Self>) {
        if split {
            self.split(Axis::Row, cx);
        }
        self.open_note(path, cx);
    }

    /// Undo on an agent row of Recent: rolls back that change. The engine's error,
    /// such as a later edit on top or a folder rule that asks first, shows as the notice.
    pub fn undo_change(&mut self, id: i64, cx: &mut Context<Self>) {
        let rollback = self.call::<serde_json::Value>(Op::Rollback { change: id });
        cx.spawn(async move |this, cx| {
            let r = rollback.await;
            this.update(cx, |v, cx| {
                if let Err(e) = r {
                    v.set_notice(format!("Cannot undo: {e}"), cx);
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
            ("write", _) if open.contains(&r.path) && !out.contains(&r.path) => {
                out.push(r.path.clone());
            }
            ("delete", _) => {
                open.retain(|p| *p != r.path);
                out.retain(|p| *p != r.path);
            }
            ("move", Some(to)) if open.contains(&r.path) => {
                open.retain(|p| p != &r.path && p != to);
                open.push(to.clone());
                out.retain(|p| p != &r.path && p != to);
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
mod tests {
    use super::*;

    fn rec(seq: Option<i64>) -> ChangeRecord {
        ChangeRecord {
            id: 1,
            group: None,
            kind: "move".into(),
            path: "A.md".into(),
            path2: Some("B.md".into()),
            parent: None,
            new: None,
            writer: "agent:x".into(),
            reason: None,
            time_ms: 0,
            state: "done".into(),
            seq,
        }
    }

    #[test]
    fn a_record_at_or_before_the_cursor_is_not_played_again() {
        assert!(is_new(None, &rec(Some(3))));
        assert!(is_new(Some(3), &rec(Some(4))));
        assert!(!is_new(Some(3), &rec(Some(3))));
        assert!(!is_new(Some(3), &rec(Some(2))));
        assert!(is_new(Some(3), &rec(None)), "no cursor: play it");
    }

    fn seqs(rs: &[ChangeRecord]) -> Vec<Option<i64>> {
        rs.iter().map(|r| r.seq).collect()
    }

    #[test]
    fn a_second_lag_keeps_held_records_past_history_for_the_next_read() {
        let rows = vec![rec(Some(99)), rec(Some(100))];
        let held = vec![rec(Some(100)), rec(Some(102))];
        let play = to_play(rows.clone(), held.clone(), true, 90);
        assert_eq!(
            seqs(&play),
            [Some(99), Some(100)],
            "102 waits: the stream may have missed 101"
        );
        let play = to_play(rows, held, false, 90);
        assert_eq!(seqs(&play), [Some(99), Some(100), Some(102)]);
        let play = to_play(Vec::new(), vec![rec(Some(91)), rec(Some(95))], true, 90);
        assert!(play.is_empty(), "history ended at the cursor");
    }

    fn change(seq: i64, kind: &str, path: &str, path2: Option<&str>) -> ChangeRecord {
        ChangeRecord {
            kind: kind.into(),
            path: path.into(),
            path2: path2.map(str::to_string),
            ..rec(Some(seq))
        }
    }

    #[test]
    fn the_baseline_is_the_newest_seq_and_zero_only_for_no_record() {
        assert_eq!(baseline(&[rec(Some(7)), rec(Some(3))]), 7);
        assert_eq!(baseline(&[]), 0);
        assert_eq!(
            baseline(&[rec(None)]),
            0,
            "only pending records: none final"
        );
    }

    #[test]
    fn an_aborted_record_has_no_effect() {
        let mut r = change(4, "move", "A.md", Some("B.md"));
        assert!(has_effect(&r));
        r.state = "aborted".into();
        assert!(!has_effect(&r));
    }

    #[test]
    fn a_catch_up_rereads_written_and_moved_notes_at_their_final_path() {
        let open = ["A.md".to_string(), "C.md".to_string(), "D.md".to_string()];
        let rows = [
            change(1, "write", "A.md", None),
            change(2, "move", "A.md", Some("B.md")),
            change(3, "write", "Z.md", None),
            change(4, "write", "D.md", None),
            change(5, "delete", "D.md", None),
        ];
        assert_eq!(rereads(&rows, &open), ["B.md"]);
        let mut aborted = change(6, "move", "C.md", Some("E.md"));
        aborted.state = "aborted".into();
        assert!(rereads(&[aborted], &open).is_empty());
        assert_eq!(
            rereads(&[change(7, "move", "C.md", Some("E.md"))], &open),
            ["E.md"],
            "a moved note may still wait for its first read"
        );
    }

    #[test]
    fn a_record_from_both_history_and_the_stream_is_played_and_reread_once() {
        let open = ["A.md".to_string(), "C.md".to_string()];
        let moves = vec![
            change(5, "move", "A.md", Some("B.md")),
            change(6, "move", "C.md", Some("A.md")),
        ];
        let play = to_play(moves.clone(), moves, false, 4);
        assert_eq!(seqs(&play), [Some(5), Some(6)]);
        assert_eq!(rereads(&play, &open), ["B.md", "A.md"]);
        let play = to_play(vec![change(5, "write", "A.md", None)], Vec::new(), false, 5);
        assert!(play.is_empty(), "at the cursor: played before");
    }

    #[test]
    fn a_refresh_asked_for_during_a_list_runs_once_after_it() {
        let mut r = Refresh::default();
        assert!(r.begin(), "the first list runs");
        assert!(!r.begin(), "a move during the list waits");
        assert!(!r.begin(), "two moves still make one more list");
        assert!(r.end(), "the reply is stale: list again");
        assert!(r.begin());
        assert!(!r.end(), "nothing came meanwhile");
        assert!(r.begin(), "the next refresh runs at once");
    }

    #[test]
    fn a_failed_history_read_lets_notes_load_and_reload_once_it_works() {
        let mut b = Baseline::default();
        assert!(!b.lets_read(), "no read before the baseline");
        assert_eq!(b.seq(), None);
        assert!(b.failed(), "the first failure starts the reads");
        assert!(b.lets_read());
        assert!(!b.failed(), "a retry that fails again changes nothing");
        assert_eq!(b.seq(), None);
        assert!(b.known(7), "reads ran before the baseline: run them again");
        assert_eq!(b.seq(), Some(7));
        assert!(!b.failed(), "a known baseline stays");
        let mut b = Baseline::default();
        assert!(!b.known(0), "no read ran before it");
        assert_eq!(b.seq(), Some(0));
    }

    #[test]
    fn history_pages_until_a_short_page() {
        assert_eq!(next_page(&[rec(Some(5)), rec(Some(6))], 2), Some(6));
        assert_eq!(next_page(&[rec(Some(5))], 2), None);
        assert_eq!(next_page(&[], 2), None);
        assert_eq!(next_page(&[rec(None), rec(None)], 2), None, "no cursor");
    }

    fn own(id: i64, group: Option<i64>, kind: &str) -> ChangeRecord {
        ChangeRecord {
            id,
            group,
            writer: "app".into(),
            ..change(id, kind, "Untitled.md", None)
        }
    }

    #[test]
    fn an_own_delete_takes_effect_once_whichever_comes_first() {
        let mut a = Applied::default();
        assert!(a.reply(&[Mark::Record(7)]), "the reply comes first");
        assert!(!a.record(&own(7, None, "delete")), "the stream skips it");
        assert!(
            a.record(&own(7, None, "delete")),
            "a record is skipped only once"
        );
        let mut a = Applied::default();
        assert!(a.record(&own(8, None, "delete")), "the stream comes first");
        assert!(!a.reply(&[Mark::Record(8)]), "the late reply skips it");
        assert!(a.record(&own(9, None, "delete")), "another record plays");
    }

    #[test]
    fn an_own_rename_skips_every_record_of_its_group() {
        let mut a = Applied::default();
        assert!(a.reply(&[Mark::Group(3)]));
        assert!(!a.record(&own(10, Some(3), "move")));
        assert!(!a.record(&own(11, Some(3), "write")));
        assert!(a.record(&own(12, Some(4), "move")));
        assert!(!a.reply(&[Mark::Group(4)]), "the stream moved it first");
        assert!(
            !a.reply(&[Mark::Record(20), Mark::Record(12)]),
            "a rollback the stream played in part"
        );
        assert!(!a.record(&own(20, None, "move")), "its other records skip");
    }

    #[test]
    fn the_stream_keeps_a_bounded_list() {
        let mut a = Applied::default();
        for id in 0..(STREAMED_KEEP as i64 + 10) {
            a.record(&own(id, None, "write"));
        }
        assert_eq!(a.streamed.len(), STREAMED_KEEP);
        assert!(a.reply(&[Mark::Record(0)]), "too old to know");
    }

    #[test]
    fn a_read_of_a_moved_or_older_path_is_dropped() {
        let mut r = Reads::default();
        let a = r.start("A.md", false);
        r.forget("A.md");
        assert_eq!(r.finish("A.md", a), None, "the note moved away");
        let old = r.start("B.md", true);
        let new = r.start("B.md", false);
        assert_eq!(r.finish("B.md", old), None, "a newer read is on the way");
        assert_eq!(
            r.finish("B.md", new),
            Some(true),
            "the newest read takes over the editors' wish"
        );
        assert_eq!(r.finish("B.md", new), None);
        let c = r.start("dir/C.md", false);
        r.forget("dir");
        assert_eq!(r.finish("dir/C.md", c), None, "its folder moved");
    }

    #[test]
    fn a_lossy_read_shows_read_only_and_never_reaches_an_editor() {
        let read = |lossy| Read {
            text: "a\u{fffd}b".into(),
            hash: "h1".into(),
            lossy,
        };
        let (body, to_editors) = read_body(read(true));
        assert_eq!(body, NoteBody::Lossy("a\u{fffd}b".into()));
        assert_eq!(to_editors, None);
        let (body, to_editors) = read_body(read(false));
        assert_eq!(body, NoteBody::Text("a\u{fffd}b".into(), "h1".into()));
        assert_eq!(to_editors, Some(("a\u{fffd}b".into(), "h1".into())));
    }

    #[test]
    fn a_delete_refused_for_a_changed_note_says_why() {
        let e = |kind| EngineError {
            kind,
            message: "x".into(),
        };
        assert_eq!(
            delete_error("A.md", &e(Some(ErrorKind::Conflict))),
            "A.md changed since you asked to delete it, so it was not deleted."
        );
        assert_eq!(delete_error("A.md", &e(None)), "Cannot delete A.md: x");
    }

    #[test]
    fn rollback_ids_come_from_the_reply() {
        assert_eq!(rollback_ids(&serde_json::json!([4, 5])), [4, 5]);
        assert!(rollback_ids(&serde_json::json!({"ok": true})).is_empty());
    }

    #[test]
    fn a_read_of_the_agents_that_an_event_overtook_is_dropped() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut a = Agents::default();
        let first = a.registered();
        assert!(
            a.event(l(&["agent:b"])),
            "an event came before the read's reply"
        );
        assert!(!a.reply(first, l(&["agent:a"])), "the reply is older");
        assert_eq!(a.list, l(&["agent:b"]));
        let again = a.registered();
        assert!(!a.reply(first, l(&[])), "a read of an earlier stream");
        assert!(
            a.reply(again, l(&[])),
            "the stream came back: its read counts"
        );
        assert!(a.list.is_empty());
        assert!(!a.event(l(&[])), "no change");
    }
}
