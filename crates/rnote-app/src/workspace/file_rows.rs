//! The rows of a query table for files that are not notes: what the disk says of them, the
//! file note that holds their properties, and the edits of their cells.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use gpui_kit::{Context, Task};
use rnote_core::{FileKind, QueryFile, QueryNote, Resolution, link_key, link_matches, name_key};

use super::{Workspace, is_note_path};
use crate::editor::QueryNotes;
use crate::paths::Paths;
use crate::sidebar::recent::local_offset;
use crate::vault::PropOp;

/// The most files that are not notes a table reads the size and date of.
pub(super) const FILE_SCAN: usize = 5_000;

/// The files of the vault that are not notes, sorted by path.
#[derive(Default)]
pub(super) struct FileRows {
    rows: Vec<Arc<QueryNote>>,
    /// The paths by the name that a link looks up, with those past the cap: a link to one
    /// of them must not fall through to the next link of its note.
    by_name: HashMap<String, Vec<String>>,
    /// How many files there are when the scan stopped at its cap.
    pub truncated: Option<usize>,
}

/// `YYYY-MM-DD HH:MM` in local time.
fn minute_text(secs: i64) -> String {
    let local = secs + local_offset(secs * 1000);
    let day = rnote_core::date_from_unix_days(local.div_euclid(86_400));
    let minute = local.rem_euclid(86_400) / 60;
    format!("{day} {:02}:{:02}", minute / 60, minute % 60)
}

impl FileRows {
    pub fn scan(root: &Path, files: &Paths, cap: usize) -> FileRows {
        let shown = |p: &&str| !is_note_path(p) && !p.split('/').any(|part| part.starts_with('.'));
        let mut paths: Vec<&str> = files.iter().filter(shown).collect();
        let truncated = (paths.len() > cap).then_some(paths.len());
        let mut out = FileRows {
            truncated,
            ..Default::default()
        };
        for path in &paths {
            let name = name_key(&link_key(path)).to_string();
            let named = out.by_name.entry(name).or_default();
            named.push(path.to_string());
        }
        // A note such as `a.pdf.md` can take a link that names `a.pdf`.
        for path in files.iter().filter(|p| is_note_path(p)) {
            if let Some(named) = out.by_name.get_mut(name_key(&link_key(path))) {
                named.push(path.to_string());
            }
        }
        paths.truncate(cap);
        paths.sort_unstable();
        for path in paths {
            let Ok(meta) = std::fs::symlink_metadata(root.join(path)) else {
                continue;
            };
            let since = meta.modified().ok().map(|t| t.duration_since(UNIX_EPOCH));
            let modified = since.and_then(Result::ok);
            out.rows.push(Arc::new(QueryNote {
                path: path.to_string(),
                title: path.rsplit('/').next().unwrap_or(path).to_string(),
                file: Some(QueryFile {
                    kind: FileKind::of(path),
                    size: meta.len(),
                    modified: modified.map_or(String::new(), |d| minute_text(d.as_secs() as i64)),
                    modified_ns: modified.map_or(0, |d| d.as_nanos()),
                }),
                ..Default::default()
            }));
        }
        out
    }

    /// The file that a link to `target` goes to.
    fn find(&self, target: &str) -> Option<String> {
        let key = link_key(target);
        let named = self.by_name.get(name_key(&key))?;
        let mut found: Vec<&str> = named
            .iter()
            .map(String::as_str)
            .filter(|p| link_matches(&key, p))
            .collect();
        found.sort_unstable();
        match rnote_core::pick(target, &found) {
            Resolution::Found(path) | Resolution::Ambiguous { path, .. } => {
                (!is_note_path(&path)).then_some(path)
            }
            Resolution::Missing => None,
        }
    }

    /// `notes` and after them each file with the properties of its file note, the first by
    /// path. The map names the file note of each file that has one.
    pub fn join(&self, notes: QueryNotes) -> (QueryNotes, HashMap<String, String>) {
        if self.rows.is_empty() {
            return (notes, HashMap::new());
        }
        let mut holders: HashMap<String, &QueryNote> = HashMap::new();
        for note in notes.iter().filter(|n| !n.holds.is_empty()) {
            if let Some(path) = note.holds.iter().find_map(|t| self.find(t)) {
                let first = holders.entry(path).or_insert(note);
                if note.path < first.path {
                    *first = note;
                }
            }
        }
        let mut all = Vec::with_capacity(notes.len() + self.rows.len());
        all.extend(notes.iter().cloned());
        for row in &self.rows {
            let mut row = row.clone();
            if let Some(note) = holders.get(&row.path) {
                let row = Arc::make_mut(&mut row);
                row.props = note.props.clone();
                row.tags = note.tags.clone();
            }
            all.push(row);
        }
        let by_file = holders
            .into_iter()
            .map(|(file, note)| (file, note.path.clone()))
            .collect();
        (Rc::new(all), by_file)
    }
}

/// The first free note path beside `path`: its name with `.md`, then with ` 2.md`.
fn free_note_path(files: &Paths, path: &str) -> String {
    let dir = path.rfind('/').map_or(0, |i| i + 1);
    let stem = match path[dir..].rfind('.') {
        Some(dot) if dot > 0 => &path[..dir + dot],
        _ => path,
    };
    let taken = |name: &str| {
        files
            .iter()
            .any(|f| caseless::default_caseless_match_str(f, name))
    };
    std::iter::once(format!("{stem}.md"))
        .chain((2..).map(|n| format!("{stem} {n}.md")))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

impl Workspace {
    /// Edits a property of the file `path` in its file note, and makes that note first when
    /// the file has none.
    pub(super) fn set_file_cell(&mut self, path: &str, op: PropOp, cx: &mut Context<Self>) {
        // One note per file: an edit during the lookup waits for its end.
        if let Some(waiting) = self.query.making.get_mut(path) {
            // The table still shows the old value, so a second edit of a cell replaces the first.
            if let Some(column) = op.column() {
                let same = |c: &str| c.eq_ignore_ascii_case(column);
                waiting.retain(|w| !w.column().is_some_and(same));
            }
            waiting.push(op);
            return;
        }
        let known = self.known_file_note(path, cx);
        if let Some(note) = known.filter(|n| self.vault.read(cx).has_note(n)) {
            self.set_cell(&note, op, cx);
            return;
        }
        self.query.making.insert(path.to_string(), vec![op]);
        // The scan reads only part of a large vault, so the index has the last word.
        let found = self.vault.update(cx, |v, cx| v.file_note_of(path, cx));
        let path = path.to_string();
        cx.spawn(async move |this, cx| {
            let note = match found.await {
                Ok(Some(note)) => Some(note),
                Ok(None) => {
                    let Ok(made) = this.update(cx, |w, cx| w.make_file_note(&path, cx)) else {
                        return;
                    };
                    made.await
                }
                Err(why) => {
                    let why = format!("Cannot look for the note of {path}: {why}");
                    this.update(cx, |w, cx| w.set_notice(why, cx)).ok();
                    None
                }
            };
            this.update(cx, |w, cx| {
                let waiting = w.query.making.remove(&path).unwrap_or_default();
                let Some(note) = note else {
                    return;
                };
                w.query.found.insert(path, note.clone());
                if !waiting.is_empty() {
                    // As one write, because two at a time would race for the note.
                    w.set_cell(&note, PropOp::All(waiting), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Makes the file note of `path` with the edits that wait for it.
    fn make_file_note(&mut self, path: &str, cx: &mut Context<Self>) -> Task<Option<String>> {
        let Some(text) = rnote_core::file_note(path) else {
            let why = format!("Rename {path} first: a link cannot hold # | [ ] or ^.");
            self.set_notice(why, cx);
            return Task::ready(None);
        };
        let waiting = self.query.making.get_mut(path);
        let edits = PropOp::All(waiting.map(std::mem::take).unwrap_or_default());
        let text = match edits.try_apply(&text, &crate::tasks_view::today_ymd()) {
            Ok(text) => text,
            Err(why) => {
                self.set_notice(why.into(), cx);
                return Task::ready(None);
            }
        };
        self.vault.update(cx, |v, cx| {
            let note = free_note_path(&v.files, path);
            v.create(note, text, cx)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(path: &str, text: &str) -> Arc<QueryNote> {
        Arc::new(QueryNote::read(path, text))
    }

    #[test]
    fn a_file_row_takes_the_properties_of_its_first_file_note() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("in")).unwrap();
        let names = ["a.pdf", "in/a.pdf", "b.png", ".hidden.json", "gone.pdf"];
        for name in &names[..4] {
            std::fs::write(root.join(name), "1234").unwrap();
        }
        let files: Paths = names.iter().chain(&["n.md"]).collect();
        let rows = FileRows::scan(root, &files, 10);
        let notes = vec![
            note("z.md", "---\nabout: file\nstatus: late\n---\n[[in/a.pdf]]"),
            note(
                "n.md",
                "---\nabout: file\nstatus: read\n---\n[[no.pdf]] [[in/a.pdf]]",
            ),
            note("m.md", "---\nstatus: other\n---\n[[b.png]]"),
        ];
        let (all, by_file) = rows.join(Rc::new(notes));
        let got: Vec<_> = all[3..]
            .iter()
            .map(|r| (r.path.as_str(), r.props.last().map(|p| p.1.as_str())))
            .collect();
        assert_eq!(
            got,
            [("a.pdf", None), ("b.png", None), ("in/a.pdf", Some("read"))]
        );
        assert_eq!(all[3].file.as_ref().unwrap().size, 4);
        assert_eq!(by_file, [("in/a.pdf".into(), "n.md".into())].into());

        let cut = FileRows::scan(root, &files, 1);
        assert_eq!(cut.truncated, Some(4));
        let two = note("p.md", "---\ncitekey: p\n---\n[[in/a.pdf]] [[a.pdf]]");
        let (all, by_file) = cut.join(Rc::new(vec![two]));
        assert_eq!((all.len(), all[1].path.as_str()), (2, "a.pdf"));
        assert!(all[1].props.is_empty(), "the note is about the unread file");
        assert_eq!(by_file["in/a.pdf"], "p.md");

        let shadowed: Paths = ["a.pdf.md", "in/a.pdf", "b.png"].into_iter().collect();
        let rows = FileRows::scan(root, &shadowed, 10);
        let (_, by_file) = rows.join(Rc::new(vec![note(
            "n.md",
            "---\nabout: file\n---\n[[a.pdf]] [[b.png]]",
        )]));
        assert_eq!(by_file, [("b.png".into(), "n.md".into())].into());
    }

    #[test]
    fn a_file_note_gets_the_first_free_name_beside_its_file() {
        let files: Paths = ["in/a.pdf", "in/A.md", "in/a 2.md"].into_iter().collect();
        assert_eq!(free_note_path(&files, "in/a.pdf"), "in/a 3.md");
        assert_eq!(free_note_path(&files, "v1.2/b"), "v1.2/b.md");
        assert_eq!(minute_text(0).len(), 16);
    }
}
