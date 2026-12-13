//! One open vault as the views see it: the file list, the open notes, the pane
//! layout and the calls to the engine. Views read it and call its methods.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{App, Context, Global, SharedString, Task};
use rnote_client::proto::{ErrorKind, Event, Op};
use rnote_core::Resolution;

use crate::engine::{
    Engine, EngineError, HistoryRow, ListRow, NoteText as Read, Opened, Renamed, Watch, Written,
};
use crate::sidebar::tree;
use crate::smoke;
use crate::state::{Saved, VaultState};
use crate::workspace::layout::{Axis, Dir, PaneId};

/// How long the "Starting" mark waits for the engine before it shows.
const SLOW_START: Duration = Duration::from_secs(1);

/// How long a notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(5);

/// The engine, shared by every vault.
pub struct EngineHandle(pub Arc<Engine>);

impl Global for EngineHandle {}

/// The text of one note as far as it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteBody {
    Loading,
    /// The text and its hash on disk.
    Text(SharedString, SharedString),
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
    /// The note paths, sorted by the engine.
    pub files: Vec<String>,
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
    /// Renames since the workspace last looked, so open editors follow their note.
    pub moves: Vec<(String, String)>,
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
    refreshing: bool,
    undo: Option<RenameUndo>,
    notice_task: Option<Task<()>>,
    _slow_task: Option<Task<()>>,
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
            moves: Vec::new(),
            disk: Vec::new(),
            writers: HashMap::new(),
            focus_note: true,
            engine,
            watch: None,
            refreshing: false,
            undo: None,
            notice_task: None,
            _slow_task: None,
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
                    v.load_open_notes(cx);
                    v.refresh_tree(cx);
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

    fn set_files(&mut self, files: Vec<String>, cx: &mut Context<Self>) {
        let first = !self.fresh;
        self.fresh = true;
        if self.files != files {
            self.files = files;
            self.tree_rev += 1;
            let saved = cx.global_mut::<Saved>();
            saved
                .tree
                .trees
                .insert(self.path.clone(), self.files.clone());
            saved.save_tree();
        } else if first {
            self.tree_rev += 1;
        }
        if first {
            self.pick_first_note(cx);
        }
        cx.notify();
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

    pub fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        if self.refreshing || self.name.is_none() {
            return;
        }
        self.refreshing = true;
        let list = self.call::<Vec<ListRow>>(Op::List {
            folder: String::new(),
        });
        cx.spawn(async move |this, cx| {
            let r = list.await;
            this.update(cx, |v, cx| {
                v.refreshing = false;
                match r {
                    Ok(rows) => {
                        let files = tree::note_paths(rows.into_iter().map(|r| r.path));
                        v.set_files(files, cx);
                    }
                    Err(e) => v.fail(format!("Cannot list the vault: {e}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn watch_events(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.name.clone() else {
            return;
        };
        let (watch, mut rx) = self.engine.subscribe(&name);
        self.watch = Some(watch);
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                if this.update(cx, |v, cx| v.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::Lagged => {
                self.refresh_tree(cx);
                let open: Vec<String> = self.notes.keys().cloned().collect();
                for p in open {
                    self.read_note(&p, true, cx);
                }
            }
            Event::Change { record } => match record.kind.as_str() {
                "create" => self.refresh_tree(cx),
                "delete" => {
                    self.forget(&record.path, cx);
                    self.refresh_tree(cx);
                }
                "move" => {
                    if let Some(to) = &record.path2 {
                        self.state.layout.rename_path(&record.path, to);
                        self.moves.push((record.path.clone(), to.clone()));
                        if let Some(b) = self.notes.remove(&record.path) {
                            self.notes.insert(to.clone(), b);
                        }
                        if let Some(w) = self.writers.remove(&record.path) {
                            self.writers.insert(to.clone(), w);
                        }
                        self.persist(cx);
                    }
                    self.refresh_tree(cx);
                    cx.notify();
                }
                "write" if self.notes.contains_key(&record.path) => {
                    let outside = record.writer != "app";
                    if outside {
                        self.writers
                            .insert(record.path.clone(), record.writer.clone());
                    }
                    self.read_note(&record.path, outside, cx);
                }
                _ => {}
            },
        }
    }

    fn load_open_notes(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self
            .state
            .layout
            .paths()
            .iter()
            .map(|p| p.to_string())
            .collect();
        for p in paths {
            self.load_note(&p, cx);
        }
    }

    /// Reads a note from the engine. The text on screen stays until the reply comes.
    pub fn load_note(&mut self, path: &str, cx: &mut Context<Self>) {
        self.read_note(path, false, cx);
    }

    /// `load_note`; with `to_editors` the text also goes to `disk` for open editors.
    fn read_note(&mut self, path: &str, to_editors: bool, cx: &mut Context<Self>) {
        self.notes
            .entry(path.to_string())
            .or_insert(NoteBody::Loading);
        if self.name.is_none() {
            return;
        }
        let read = self.call::<Read>(Op::Read {
            path: path.to_string(),
        });
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let r = read.await;
            this.update(cx, |v, cx| {
                let body = match r {
                    Ok(n) => {
                        if to_editors {
                            v.disk.push((path.clone(), n.text.clone(), n.hash.clone()));
                        }
                        NoteBody::Text(n.text.into(), n.hash.into())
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
            .map(String::as_str)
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
                        v.files.push(path.clone());
                        v.files.sort();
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
                    v.moved(&from, &to, cx);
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

    /// Follows a move in the open tabs, the loaded notes and the tree.
    fn moved(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        self.state.layout.rename_path(from, to);
        self.moves.push((from.to_string(), to.to_string()));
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
        if let Some(f) = self.files.iter_mut().find(|f| *f == from) {
            *f = to.to_string();
            self.files.sort();
            self.tree_rev += 1;
        }
        self.persist(cx);
        self.refresh_tree(cx);
        cx.notify();
    }

    pub fn delete_note(&mut self, path: &str, cx: &mut Context<Self>) {
        self.error = None;
        let delete = self.call::<serde_json::Value>(Op::Delete {
            path: path.to_string(),
            base: None,
            reason: None,
        });
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let r = delete.await;
            this.update(cx, |v, cx| match r {
                Ok(_) => {
                    v.forget(&path, cx);
                    v.refresh_tree(cx);
                }
                Err(e) => v.fail(format!("Cannot delete {path}: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Drops a deleted note from the tabs, the loaded notes and the tree. Its editors
    /// go with their tabs; one with unsaved edits keeps them.
    fn forget(&mut self, path: &str, cx: &mut Context<Self>) {
        self.state.layout.remove_path(path);
        self.notes.remove(path);
        self.writers.remove(path);
        if let Some(i) = self.files.iter().position(|f| f == path) {
            self.files.remove(i);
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
            let r: Result<(), String> = async {
                let rows = history.await.map_err(|e| e.to_string())?;
                let id = rows
                    .iter()
                    .find(|r| r.group == Some(u.group))
                    .map(|r| r.id)
                    .ok_or("the rename is no longer in the history")?;
                engine
                    .call::<serde_json::Value>(name.as_deref(), Op::Rollback { change: id })
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
            .await;
            this.update(cx, |v, cx| match r {
                Ok(()) => {
                    v.moved(&u.to, &u.from, cx);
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
            for f in &self.files {
                let mut dir = f.as_str();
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
