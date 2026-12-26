//! The vault data that `query` blocks read: the notes and files of a background scan, with
//! the text of the open editors over them.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{App, Context, Entity, EntityId, SharedString, Task};
use rnote_core::QueryNote;
use tokio::sync::Notify;

use super::editors::EdKey;
use super::file_rows::FileRows;
use super::{Workspace, is_note_path};
use crate::editor::{EditorView, QueryData, QueryNotes, QueryProvider};
use crate::vault::{NoteBody, PropOp};

/// The most bytes that a `query` block reads of a note.
const NOTE_BYTES: u64 = 1024 * 1024;
/// A scan with more new files takes long enough to tell the reader.
const SLOW_SCAN: usize = 5_000;
/// The time between two looks for a table that reads the notes of a large vault. They go
/// after two looks in a row with none.
const LOOK_AGAIN: Duration = Duration::from_secs(5 * 60);
/// Long enough for the tables on screen to draw again.
const DRAW_TIME: Duration = Duration::from_secs(2);

/// If a drawn block read the notes since the last change of `rev`. With none, no save and
/// no edit starts a scan or a parse.
#[derive(Default)]
struct Asked {
    yes: Cell<bool>,
    wake: Notify,
}

/// The tree, recent-change, and content revisions of the vault.
type Key = (u64, Option<i64>, u64);

/// The vault data that `query` blocks read. The notes come from a scan on the background
/// executor, so a frame never reads a file; open editors' live text goes over them.
#[derive(Default)]
pub(super) struct QueryState {
    /// What the newest scan was started for.
    key: Option<Key>,
    /// The scan that runs. One at a time, so fast saves start no pile.
    scan: Option<Task<()>>,
    asked: Rc<Asked>,
    /// Draws the window again when a block asks.
    wake: Option<Task<()>>,
    /// The notes of the last scan; before the first scan ends, the loaded notes.
    base: Scanned,
    pending: Option<(Scanned, FileRows, Joined)>,
    /// True while a scan reads many files for the first time.
    reading: bool,
    unused: Option<Task<()>>,
    /// If the window drew since the last look. A covered window draws no frame.
    pub(super) drawn: bool,
    /// How many files the last scan went through.
    listed: usize,
    /// The notes of the open editors, with the editor and `edit_gen` each was read at. A
    /// note that was replaced has the same key in a new editor.
    live: HashMap<EdKey, (EntityId, u64, Arc<QueryNote>)>,
    /// The read of changed open editors. One runs at a time, so fast typing starts no pile.
    live_read: Option<Task<()>>,
    /// What the open editors' notes looked like when `diffs` was made; none to read again.
    stamp: Option<u64>,
    /// The live notes that differ from `base`.
    diffs: Vec<Arc<QueryNote>>,
    files: FileRows,
    /// What `files` gives for `base`, made by the scan.
    joined: Joined,
    /// The file note of each file that has one, by the path of the file.
    file_notes: Arc<HashMap<String, String>>,
    /// The file notes that an edit looked up or made, until a scan that started later ends.
    pub(super) found: HashMap<String, String>,
    /// The edits of files whose file note is looked up or made, by the path of the file.
    pub(super) making: HashMap<String, Vec<PropOp>>,
    /// `base` with `diffs` over it and `files` after it, and the number that changes with it.
    merged: QueryNotes,
    pub(super) rev: u64,
}

impl QueryState {
    /// Tells the blocks to read again. Those still on screen ask again when they do.
    fn new_rev(&mut self) {
        self.rev += 1;
        self.asked.yes.set(false);
    }

    #[cfg(test)]
    pub(super) fn first_note(&self) -> Option<std::sync::Weak<QueryNote>> {
        self.base.notes.first().map(Arc::downgrade)
    }

    /// Forgets the notes. `rev` goes on, because the blocks keep what they drew by its number.
    pub(super) fn reset(&mut self) {
        *self = QueryState {
            rev: self.rev,
            asked: self.asked.clone(),
            wake: self.wake.take(),
            making: std::mem::take(&mut self.making),
            ..Default::default()
        };
        self.new_rev();
    }
}

/// What tells that a file is as it was: its inode, size and the times of its last changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp((u64, u64), u64, (i64, i64), (i64, i64));

impl FileStamp {
    fn of(meta: &std::fs::Metadata) -> FileStamp {
        FileStamp(
            (meta.dev(), meta.ino()),
            meta.size(),
            (meta.mtime(), meta.mtime_nsec()),
            (meta.ctime(), meta.ctime_nsec()),
        )
    }

    pub(crate) fn at(root: &Path, path: &str) -> Option<FileStamp> {
        let meta = std::fs::symlink_metadata(root.join(path)).ok()?;
        Some(FileStamp::of(&meta))
    }
}

/// The notes and after them the files with the properties of their file notes, and the file
/// note of each file that has one.
pub(super) type Joined = (QueryNotes, Arc<HashMap<String, String>>);

/// `list` with `diffs` over its first `notes` rows, which are sorted by path.
fn with_diffs(list: &QueryNotes, mut notes: usize, diffs: &[Arc<QueryNote>]) -> QueryNotes {
    let mut all = list.to_vec();
    for note in diffs {
        match all[..notes].binary_search_by(|n| n.path.cmp(&note.path)) {
            Ok(at) => all[at] = note.clone(),
            Err(at) => {
                all.insert(at, note.clone());
                notes += 1;
            }
        }
    }
    Arc::new(all)
}

/// The notes of a scan, sorted by path.
#[derive(Clone, Default)]
pub(super) struct Scanned {
    pub notes: QueryNotes,
    /// The file that each note was read from; `None` for a loaded text.
    stamps: Arc<Vec<Option<FileStamp>>>,
}

impl Scanned {
    fn find(&self, path: &str) -> Option<usize> {
        let notes = &self.notes;
        notes.binary_search_by(|n| n.path.as_str().cmp(path)).ok()
    }

    /// Each note of `files`: from its loaded text, else from its file. A file that did not
    /// change since this scan is not read again.
    pub fn next(
        &self,
        root: &Path,
        files: &crate::paths::Paths,
        loaded: &HashMap<String, SharedString>,
    ) -> Scanned {
        let mut out = Vec::new();
        for path in files.iter().filter(|p| is_note_path(p)) {
            let read = match loaded.get(path) {
                Some(text) => Some((Arc::new(QueryNote::read(path, text)), None)),
                None => self.kept(root, path).or_else(|| read_note(root, path)),
            };
            out.extend(read);
        }
        out.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path));
        let (notes, stamps) = out.into_iter().unzip();
        Scanned {
            notes: Arc::new(notes),
            stamps: Arc::new(stamps),
        }
    }

    /// The note of `path` when its file is as this scan read it.
    fn kept(&self, root: &Path, path: &str) -> Option<(Arc<QueryNote>, Option<FileStamp>)> {
        let at = self.find(path)?;
        let was = self.stamps[at]?;
        (Some(was) == FileStamp::at(root, path)).then(|| (self.notes[at].clone(), Some(was)))
    }
}

/// The first `NOTE_BYTES` of a note and what its file was then.
pub(crate) fn read_stamped(root: &Path, path: &str) -> Option<(String, FileStamp)> {
    let file = rnote_client::safe_fs::open_in_vault(root, path).ok()?;
    // Taken before the read, so a write during it is seen by the next scan.
    let stamp = FileStamp::of(&file.metadata().ok()?);
    let mut text = Vec::new();
    file.take(NOTE_BYTES).read_to_end(&mut text).ok()?;
    Some((String::from_utf8_lossy(&text).into_owned(), stamp))
}

fn read_note(root: &Path, path: &str) -> Option<(Arc<QueryNote>, Option<FileStamp>)> {
    let (text, stamp) = read_stamped(root, path)?;
    Some((Arc::new(QueryNote::read(path, &text)), Some(stamp)))
}

impl Workspace {
    /// Where the `query` blocks of the editors read the vault's notes. A change of the file
    /// list or of a loaded note starts a scan off the UI thread, once a block asks for the
    /// notes; until it ends the blocks read the notes of the last scan, with the text of the
    /// open editors over them.
    pub(super) fn query_provider(&mut self, cx: &mut Context<Self>) -> QueryProvider {
        if self.query_shown() {
            let key = self.query_key(cx);
            if self.query.key != Some(key) && self.query.scan.is_none() {
                self.start_query_scan(cx);
                self.query.key = Some(key);
            }
            self.overlay_open_editors(cx);
        }
        let asked = self.query.asked.clone();
        if self.query.wake.is_none() {
            let asked = asked.clone();
            self.query.wake = Some(cx.spawn(async move |this, cx| {
                loop {
                    asked.wake.notified().await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
        let q = &self.query;
        let (rev, notes, reading) = (q.rev, q.merged.clone(), q.reading);
        Rc::new(move || {
            if !asked.yes.replace(true) {
                asked.wake.notify_one();
            }
            QueryData {
                rev,
                notes: notes.clone(),
                reading,
            }
        })
    }

    fn query_key(&self, cx: &App) -> Key {
        let v = self.vault.read(cx);
        (v.tree_rev, v.recent.first().map(|r| r.id), v.content_rev())
    }

    /// The file note of `path`, when an edit found it or the last scan read the vault as it
    /// is now.
    pub(super) fn known_file_note(&self, path: &str, cx: &App) -> Option<String> {
        let q = &self.query;
        let fresh = q.scan.is_none() && q.live_read.is_none() && q.key == Some(self.query_key(cx));
        let scanned = q.file_notes.get(path).filter(|_| fresh);
        q.found.get(path).or(scanned).cloned()
    }

    /// True when a drawn block read the newest notes.
    pub(super) fn query_shown(&self) -> bool {
        self.query.asked.yes.get()
    }

    /// Reads the notes of the vault on the background executor. The loaded notes are
    /// copied first, so the scan sees one moment of the vault.
    fn start_query_scan(&mut self, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        let (root, files) = (PathBuf::from(&v.path), v.files.clone());
        let loaded: HashMap<String, SharedString> = v
            .notes
            .iter()
            .filter_map(|(path, body)| match body {
                NoteBody::Text(t, _) => Some((path.clone(), t.clone())),
                _ => None,
            })
            .collect();
        if self.query.key.is_none() {
            let mut first: Vec<_> = loaded
                .iter()
                .filter(|(p, _)| is_note_path(p))
                .take(32)
                .map(|(p, t)| Arc::new(QueryNote::read(p, t)))
                .collect();
            first.sort_by(|a, b| a.path.cmp(&b.path));
            self.query.base = Scanned {
                stamps: Arc::new(vec![None; first.len()]),
                notes: Arc::new(first),
            };
            self.query.joined = (self.query.base.notes.clone(), Arc::default());
            self.query.merged = self.query.base.notes.clone();
            self.query.new_rev();
        }
        // The first scan can find an empty list, because the tree of the vault comes later.
        let listed = files.len();
        let reading = listed > self.query.listed + SLOW_SCAN;
        if self.query.reading != reading {
            self.query.reading = reading;
            self.query.new_rev();
        }
        let found: Vec<String> = self.query.found.keys().cloned().collect();
        let last = self.query.base.clone();
        let read = cx.background_executor().spawn(async move {
            let rows = FileRows::scan(&root, &files);
            let notes = last.next(&root, &files, &loaded);
            let joined = rows.join(notes.notes.clone());
            (notes, rows, joined)
        });
        self.query.scan = Some(cx.spawn(async move |this, cx| {
            let scan = read.await;
            this.update(cx, |this, cx| {
                this.query.scan = None;
                this.query.listed = listed;
                this.query.found.retain(|file, _| !found.contains(file));
                this.set_query_base(scan);
                this.overlay_open_editors(cx);
                this.redraw_query_blocks(cx);
                this.drop_unused_notes(cx);
            })
            .ok();
        }));
    }

    /// Forgets the notes of a large vault once no table on screen read them for a while.
    fn drop_unused_notes(&mut self, cx: &mut Context<Self>) {
        if self.query.listed <= SLOW_SCAN {
            self.query.unused = None;
            return;
        }
        self.query.unused = Some(cx.spawn(async move |this, cx| {
            let mut unused = false;
            loop {
                cx.background_executor().timer(LOOK_AGAIN).await;
                let looked = this.update(cx, |this, cx| {
                    unused &= !this.query.asked.yes.replace(false);
                    this.query.drawn = false;
                    this.redraw_query_blocks(cx);
                });
                if looked.is_err() {
                    return;
                }
                cx.background_executor().timer(DRAW_TIME).await;
                let done = this.update(cx, |this, cx| {
                    let q = &this.query;
                    let none = q.drawn && !q.asked.yes.get() && q.scan.is_none();
                    let done = none && unused;
                    unused = none;
                    if done {
                        this.drop_notes(cx);
                    }
                    done
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    /// Forgets the notes, also where a hidden tab would hold them until it draws again.
    fn drop_notes(&mut self, cx: &mut Context<Self>) {
        self.query.reset();
        for view in self.editor_views() {
            view.update(cx, |e, _| e.set_query_provider(None));
        }
        for board in self.boards.values() {
            board.view.update(cx, |b, _| b.forget_query());
        }
        cx.notify();
    }

    pub(super) fn redraw_query_blocks(&self, cx: &mut Context<Self>) {
        for ed in self.eds.open.values() {
            ed.view.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    fn set_query_base(&mut self, scan: (Scanned, FileRows, Joined)) {
        let q = &mut self.query;
        q.pending = Some(scan);
        q.stamp = None;
    }

    /// Puts the notes of the open editors over the scanned notes, so an edit that is not
    /// saved yet shows in the tables. An editor is read again only after it changed, off the
    /// UI thread because a parse of a long note is slower than a frame.
    pub(super) fn overlay_open_editors(&mut self, cx: &mut Context<Self>) -> bool {
        let v = self.vault.read(cx);
        let mut stamp = 0u64;
        let mut open = Vec::new();
        for ed in self.eds.open.values() {
            let path = &ed.key.1;
            if ed.orphan || ed.gone.is_some() || !is_note_path(path) || !v.has_note(path) {
                continue;
            }
            let gen_ = ed.view.read(cx).edit_gen();
            let mut h = DefaultHasher::new();
            (&ed.key, ed.view.entity_id(), gen_).hash(&mut h);
            stamp = stamp.wrapping_add(h.finish());
            open.push((ed.key.clone(), gen_, ed.view.clone()));
        }
        if self.query.stamp == Some(stamp) {
            return false;
        }
        let q = &mut self.query;
        q.live.retain(|k, (id, generation, _)| {
            open.iter()
                .any(|(o, g, view)| o == k && g == generation && view.entity_id() == *id)
        });
        let changed: Vec<_> = open
            .iter()
            .filter(|(key, ..)| !q.live.contains_key(key))
            .cloned()
            .collect();
        q.stamp = changed.is_empty().then_some(stamp);
        if !changed.is_empty() {
            if q.live_read.is_none() {
                self.start_live_read(changed, cx);
            }
            // Keep the last table until the editors have a current result.
            return false;
        }
        let scanned = q.pending.is_some();
        if let Some(scan) = q.pending.take() {
            (q.base, q.files, q.joined) = scan;
            q.reading = false;
        }
        let mut diffs = Vec::new();
        for (key, ..) in &open {
            let Some((_, _, note)) = q.live.get(key) else {
                continue;
            };
            let in_base = q.base.find(&note.path).map(|i| &q.base.notes[i]);
            if in_base != Some(note) && !diffs.iter().any(|d: &Arc<QueryNote>| d.path == note.path)
            {
                diffs.push(note.clone());
            }
        }
        if !scanned && diffs == q.diffs {
            return false;
        }
        let was = |d: &Arc<QueryNote>| q.base.find(&d.path).map(|i| &q.base.notes[i]);
        let holds =
            |d: &Arc<QueryNote>| !d.holds.is_empty() || was(d).is_some_and(|n| !n.holds.is_empty());
        (q.merged, q.file_notes) = if diffs.is_empty() {
            q.joined.clone()
        } else if diffs.iter().any(holds) {
            q.files
                .join(with_diffs(&q.base.notes, q.base.notes.len(), &diffs))
        } else {
            let (all, file_notes) = &q.joined;
            (
                with_diffs(all, q.base.notes.len(), &diffs),
                file_notes.clone(),
            )
        };
        q.diffs = diffs;
        q.new_rev();
        true
    }

    /// Parses the text of the `changed` editors on the background executor.
    fn start_live_read(
        &mut self,
        changed: Vec<(EdKey, u64, Entity<EditorView>)>,
        cx: &mut Context<Self>,
    ) {
        let texts: Vec<_> = changed
            .into_iter()
            .map(|(key, gen_, view)| {
                (
                    key,
                    gen_,
                    view.entity_id(),
                    view.read(cx).editor().buffer().snapshot(),
                )
            })
            .collect();
        let read = cx.background_executor().spawn(async move {
            texts
                .into_iter()
                .map(|(key, gen_, id, text)| {
                    let note = Arc::new(QueryNote::read(&key.1, &text.to_string()));
                    (key, gen_, id, note)
                })
                .collect::<Vec<_>>()
        });
        self.query.live_read = Some(cx.spawn(async move |this, cx| {
            let notes = read.await;
            this.update(cx, |this, cx| {
                this.query.live_read = None;
                for (key, gen_, id, note) in notes {
                    if this.eds.open.get(&key).is_some_and(|ed| {
                        ed.view.entity_id() == id && ed.view.read(cx).edit_gen() == gen_
                    }) {
                        this.query.live.insert(key, (id, gen_, note));
                    }
                }
                if this.overlay_open_editors(cx) {
                    this.redraw_query_blocks(cx);
                }
            })
            .ok();
        }));
    }
}

#[gpui_kit::test]
fn live_queries_only_publish_the_current_revision_without_copying_on_edit(
    cx: &mut gpui_kit::TestAppContext,
) {
    use super::windows::{draw, setup, window};
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(win, cx);
    let key = (0, "A.md".to_string());
    let view = ws.read_with(cx, |w, _| w.eds.open[&key].view.clone());
    view.update(cx, |v, cx| v.insert("first", cx));
    ws.update(cx, |w, cx| {
        view.read(cx).text_copies.set(0);
        w.overlay_open_editors(cx);
        assert_eq!(view.read(cx).text_copies.get(), 0);
    });
    view.update(cx, |v, cx| v.insert("second", cx));
    cx.run_until_parked();
    ws.update(cx, |w, cx| {
        let (_, gen_, note) = &w.query.live[&key];
        assert_eq!(*gen_, view.read(cx).edit_gen());
        assert_eq!(**note, QueryNote::read("A.md", &view.read(cx).text()));
        view.update(cx, |v, cx| v.insert(" #third ", cx));
        w.overlay_open_editors(cx);
        assert!(!w.query.live.contains_key(&key));
        let displayed = w.query.merged.clone();
        let rev = w.query.rev;
        let saved = Scanned {
            notes: Arc::new(vec![Arc::new(QueryNote::read("A.md", "# Saved\n#saved"))]),
            stamps: Arc::new(vec![None]),
        };
        let joined = (saved.notes.clone(), Arc::default());
        w.set_query_base((saved, FileRows::default(), joined));
        w.overlay_open_editors(cx);
        assert_eq!(w.query.merged, displayed);
        assert_eq!(w.query.rev, rev);
    });
    cx.run_until_parked();
    ws.read_with(cx, |w, cx| {
        assert_eq!(
            *w.query.merged[0],
            QueryNote::read("A.md", &view.read(cx).text())
        );
    });
}

#[test]
fn open_notes_go_among_the_notes_and_not_the_files() {
    let note = |path: &str, text: &str| Arc::new(QueryNote::read(path, text));
    let list = Arc::new(vec![
        note("b.md", "old"),
        note("d.md", ""),
        note("a.pdf", ""),
    ]);
    let diffs = [
        note("e.md", ""),
        note("b.md", "#new"),
        note("c.md", ""),
        note("a.md", ""),
    ];
    let all = with_diffs(&list, 2, &diffs);
    let paths: Vec<&str> = all.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(paths, ["a.md", "b.md", "c.md", "d.md", "e.md", "a.pdf"]);
    assert_eq!(all[1], diffs[1]);
}
