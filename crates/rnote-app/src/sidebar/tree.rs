//! The Files tree as data: rows from a flat file list and the fold state.

use std::collections::{BTreeSet, HashMap};

use crate::paths::Paths;
use crate::style::TREE_DEEPEST;

/// What a row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// A folder, with the count of notes under it.
    Folder {
        open: bool,
        count: usize,
    },
    Note,
    /// A note with the folder of the same name beside it, such as `X.md` and `X/`, in one row.
    Pair {
        folder: String,
        open: bool,
        count: usize,
    },
}

/// One visible row of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Vault-relative path, for a pair the one of its note; a folder has no trailing slash.
    pub path: String,
    /// What the row shows: the folder name, or the note name without `.md`.
    pub name: String,
    pub depth: usize,
    pub kind: RowKind,
}

impl Row {
    pub fn is_folder(&self) -> bool {
        matches!(self.kind, RowKind::Folder { .. })
    }

    /// The folder whose content goes under the row.
    pub fn folder(&self) -> Option<&str> {
        match &self.kind {
            RowKind::Folder { .. } => Some(&self.path),
            RowKind::Note => None,
            RowKind::Pair { folder, .. } => Some(folder),
        }
    }

    /// Whether the content of the folder shows, and the number of notes in it.
    pub fn fold(&self) -> Option<(bool, usize)> {
        match self.kind {
            RowKind::Folder { open, count } | RowKind::Pair { open, count, .. } => {
                Some((open, count))
            }
            RowKind::Note => None,
        }
    }

    /// The row stands for the note or the folder `path`.
    pub fn is_of(&self, path: &str) -> bool {
        self.path == path || self.folder() == Some(path)
    }
}

/// Whether a path names a note: a file name ending in `.md` in any case, as the
/// engine reads it, with a name before it.
pub fn is_note(path: &str) -> bool {
    let name = file_name(path);
    let stem = rnote_core::strip_md(name);
    stem.len() < name.len() && !stem.is_empty()
}

/// The path of the folder that belongs to the note `path`: `A/X` for `A/X.md`. The folder on the
/// disk can have another case.
pub fn folder_of(path: &str) -> Option<&str> {
    let plain = rnote_core::strip_enc(path);
    is_note(plain).then(|| rnote_core::strip_md(plain))
}

/// The folder in `paths` that shows in the row of the note `path`, and not `hidden`.
pub fn folder_beside(paths: &Paths, path: &str, hidden: &str) -> Option<String> {
    let mut entries = children(paths, parent(path), hidden).into_iter();
    let (folder, _) = entries.find(|e| e.path == path)?.under?;
    Some(folder.to_string())
}

/// The files in `folder`, at any depth.
pub fn files_in(paths: &Paths, folder: &str) -> Vec<String> {
    let files = paths.prefix_range(0..paths.len(), &format!("{folder}/"));
    files.map(|i| paths[i].to_string()).collect()
}

fn stem(name: &str) -> &str {
    let s = rnote_core::strip_md(rnote_core::strip_enc(name));
    if s.is_empty() { name } else { s }
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

pub fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, n)| n)
}

/// What a list shows for a note: its file name without `.md`.
pub fn title(path: &str) -> &str {
    stem(file_name(path))
}

/// A folder or a note directly under one folder.
struct Entry<'a> {
    path: &'a str,
    /// The notes under a folder; none for a note.
    count: Option<usize>,
    /// The folder that belongs to a note, and the number of notes in it.
    under: Option<(&'a str, usize)>,
}

/// Puts each folder with the note of its name. One spelled the same goes first.
fn pair(entries: &mut Vec<Entry>, hidden: &str) {
    let mut folders: HashMap<String, Vec<(&str, usize)>> = HashMap::new();
    for e in entries.iter().filter(|e| e.path != hidden) {
        if let Some(count) = e.count {
            let same = folders
                .entry(rnote_core::fold(e.path).into_owned())
                .or_default();
            same.push((e.path, count));
        }
    }
    if folders.is_empty() {
        return;
    }
    let mut taken = BTreeSet::new();
    for is_exact in [true, false] {
        for e in entries
            .iter_mut()
            .filter(|e| e.count.is_none() && e.under.is_none())
        {
            let Some(folder) = folder_of(e.path) else {
                continue;
            };
            let same = folders
                .get(&*rnote_core::fold(folder))
                .into_iter()
                .flatten();
            let mut free = same.filter(|(path, _)| !taken.contains(path));
            e.under = free.find(|(path, _)| !is_exact || *path == folder).copied();
            taken.extend(e.under.map(|(path, _)| path));
        }
    }
    entries.retain(|e| e.count.is_none() || !taken.contains(e.path));
}

/// The paths directly under `dir`, folders first, then names ignoring case. A folder that
/// belongs to a note is no entry of its own, except the one `hidden`. The
/// list is sorted by bytes, so `dir` and each folder in it are one range of it.
fn children<'a>(paths: &'a Paths, dir: &str, hidden: &str) -> Vec<Entry<'a>> {
    let (range, skip) = if dir.is_empty() {
        (0..paths.len(), 0)
    } else {
        (
            paths.prefix_range(0..paths.len(), &format!("{dir}/")),
            dir.len() + 1,
        )
    };
    let mut out: Vec<Entry<'a>> = Vec::new();
    let mut i = range.start;
    while i < range.end {
        let p = &paths[i];
        match p[skip..].split_once('/') {
            Some((folder, _)) => {
                let path = &p[..skip + folder.len()];
                let under = paths.prefix_range(i..range.end, &format!("{path}/"));
                out.push(Entry {
                    path,
                    count: Some(under.len()),
                    under: None,
                });
                i = under.end.max(i + 1);
            }
            None => {
                out.push(Entry {
                    path: p,
                    count: None,
                    under: None,
                });
                i += 1;
            }
        }
    }
    pair(&mut out, hidden);
    out.sort_by_cached_key(|e| {
        (
            e.count.is_none(),
            stem(file_name(e.path)).to_lowercase(),
            e.path.to_string(),
        )
    });
    out
}

fn walk(
    paths: &Paths,
    open: &BTreeSet<String>,
    hidden: &str,
    dir: &str,
    depth: usize,
    out: &mut Vec<Row>,
) {
    for e in children(paths, dir, hidden) {
        if e.path == hidden {
            continue;
        }
        let name = file_name(e.path);
        if let Some(count) = e.count {
            let is_open = open.contains(e.path);
            out.push(Row {
                path: e.path.to_string(),
                name: name.to_string(),
                depth,
                kind: RowKind::Folder {
                    open: is_open,
                    count,
                },
            });
            if is_open {
                walk(paths, open, hidden, e.path, depth + 1, out);
            }
        } else {
            let (folder, count) = e.under.unwrap_or_default();
            let is_open = open.contains(folder);
            out.push(Row {
                path: e.path.to_string(),
                name: stem(name).to_string(),
                depth,
                kind: match e.under {
                    Some(_) => RowKind::Pair {
                        folder: folder.to_string(),
                        open: is_open,
                        count,
                    },
                    None => RowKind::Note,
                },
            });
            if is_open && e.under.is_some() {
                walk(paths, open, hidden, folder, depth + 1, out);
            }
        }
    }
}

/// The visible rows: folders first, then names ignoring case; a closed folder hides its
/// content. The folder `hidden`, such as the attachments folder, has no row.
pub fn rows(paths: &Paths, open: &BTreeSet<String>, hidden: &str) -> Vec<Row> {
    let mut out = Vec::new();
    walk(paths, open, hidden, "", 0, &mut out);
    out
}

/// For each row the levels whose line goes on under it, as bits: a later row of the same
/// folder follows. Bit 0 is the top level, which has no line. Rows deeper than `TREE_DEEPEST`
/// count as rows of that level.
pub fn lines(rows: &[Row]) -> Vec<u64> {
    let mut below = 0_u64;
    let mut out: Vec<_> = (rows.iter().rev())
        .map(|row| {
            let at = 1 << row.depth.min(TREE_DEEPEST);
            let on = below & ((at << 1) - 1);
            below = on | at;
            on
        })
        .collect();
    out.reverse();
    out
}

/// The folder `path` and each folder above it, outermost first: `A/B` gives `A`, `A/B`.
pub fn folders_to(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(|(i, _)| &path[..i])
        .chain(std::iter::once(path))
}

/// The first free `Untitled.md`, `Untitled 2.md`, ... in the vault root.
pub fn untitled(paths: &Paths) -> String {
    let taken = |name: &str| {
        paths
            .iter()
            .any(|p| !p.contains('/') && p.eq_ignore_ascii_case(name))
    };
    let first = "Untitled.md".to_string();
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|n| format!("Untitled {n}.md"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

/// The path that a rename of `from` to the typed `name` gives, or `None` for a name that cannot be a note.
pub fn renamed_path(from: &str, name: &str) -> Option<String> {
    let name = name.trim();
    let sealed = rnote_core::is_sealed_path(from);
    let base = if sealed {
        stem(name)
    } else if is_note(from) {
        rnote_core::strip_md(name)
    } else {
        name
    }
    .trim();
    if base.is_empty() || base.contains('/') || base.starts_with('.') {
        return None;
    }
    let ext = if sealed {
        &file_name(from)[title(from).len()..]
    } else if is_note(from) {
        ".md"
    } else {
        ""
    };
    Some(match parent(from) {
        "" => format!("{base}{ext}"),
        dir => format!("{dir}/{base}{ext}"),
    })
}

/// The first openable file in tree order, for a vault that has no last note. Skips
/// `hidden` (such as `attachments`), prefers Markdown notes, then `.rboard` boards.
pub fn first_note<'a>(paths: &'a Paths, hidden: &str) -> Option<&'a str> {
    first_matching(paths, hidden, "", is_note)
        .or_else(|| first_matching(paths, hidden, "", rnote_core::is_board_path))
}

fn first_matching<'a>(
    paths: &'a Paths,
    hidden: &str,
    dir: &str,
    pred: impl Fn(&str) -> bool + Copy,
) -> Option<&'a str> {
    for e in children(paths, dir, hidden) {
        if !hidden.is_empty() && e.path == hidden {
            continue;
        }
        if e.count.is_none() {
            if pred(e.path) {
                return Some(e.path);
            }
            let under = (e.under).and_then(|(dir, _)| first_matching(paths, hidden, dir, pred));
            if under.is_some() {
                return under;
            }
        } else if let Some(found) = first_matching(paths, hidden, e.path, pred) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_to_a_path_start_at_the_outermost() {
        assert_eq!(
            folders_to("Projects/DFTracer").collect::<Vec<_>>(),
            ["Projects", "Projects/DFTracer"]
        );
        assert_eq!(folders_to("Projects").collect::<Vec<_>>(), ["Projects"]);
    }

    /// A list in the engine's order: sorted by bytes.
    fn p(v: &[&str]) -> Paths {
        let mut v = v.to_vec();
        v.sort_unstable();
        v.iter().collect()
    }

    #[test]
    fn a_line_goes_on_to_the_last_row_of_its_folder() {
        let paths = ["A/B/c.md", "A/B/d.md", "A/e.md", "f.md"];
        let open = ["A", "A/B"].map(String::from).into();
        let rows = rows(&paths.into_iter().collect(), &open, "");
        // A, B, c, d, e, f
        assert_eq!(lines(&rows), [0b1, 0b11, 0b111, 0b11, 0b1, 0]);

        let row = |depth| Row {
            path: String::new(),
            name: String::new(),
            depth,
            kind: RowKind::Note,
        };
        let last = 1 << TREE_DEEPEST;
        let deep = [6, 7, 90, 5].map(row);
        let goes_on: Vec<_> = lines(&deep).iter().map(|on| on & last != 0).collect();
        assert_eq!(goes_on, [true, true, false, false]);
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| format!("{}{}", " ".repeat(r.depth), r.name))
            .collect()
    }

    #[test]
    fn sorts_folders_first_then_names_ignoring_case() {
        let files = p(&[
            "b.md",
            "Zeta/n.md",
            "a.md",
            "alpha/z.md",
            "B2.md",
            "alpha/A.md",
        ]);
        let open: BTreeSet<String> = ["alpha".to_string(), "Zeta".to_string()].into();
        let r = rows(&files, &open, "");
        assert_eq!(
            names(&r),
            ["alpha", " A", " z", "Zeta", " n", "a", "b", "B2"]
        );
    }

    #[test]
    fn closed_folders_hide_content_and_count_notes() {
        let files = p(&["d/a.md", "d/e/b.md", "d/e/c.md"]);
        let r = rows(&files, &BTreeSet::new(), "");
        assert_eq!(r.len(), 1);
        assert_eq!(
            r[0].kind,
            RowKind::Folder {
                open: false,
                count: 3
            }
        );
        let open: BTreeSet<String> = ["d".to_string()].into();
        let r = rows(&files, &open, "");
        assert_eq!(names(&r), ["d", " e", " a"]);
        let open: BTreeSet<String> = ["d".to_string(), "d/e".to_string()].into();
        let r = rows(&files, &open, "");
        assert_eq!(names(&r), ["d", " e", "  b", "  c", " a"]);
        assert_eq!(r[2].path, "d/e/b.md");
        assert_eq!(
            r[1].kind,
            RowKind::Folder {
                open: true,
                count: 2
            }
        );
    }

    #[test]
    fn the_hidden_folder_has_no_row_at_any_depth() {
        let files = p(&["attachments/a.md", "assets/img/b.md", "assets/c.md", "d.md"]);
        let open: BTreeSet<String> = ["assets".to_string()].into();
        let paths = |hidden: &str| -> Vec<String> {
            rows(&files, &open, hidden)
                .into_iter()
                .map(|r| r.path)
                .collect()
        };
        assert_eq!(
            paths("attachments"),
            ["assets", "assets/img", "assets/c.md", "d.md"]
        );
        assert_eq!(
            paths("assets/img"),
            ["assets", "assets/c.md", "attachments", "d.md"]
        );
        assert_eq!(paths("").len(), 5);
    }

    #[test]
    fn an_open_folder_under_a_closed_one_stays_hidden() {
        let files = p(&["d/e/b.md"]);
        let open: BTreeSet<String> = ["d/e".to_string()].into();
        assert_eq!(names(&rows(&files, &open, "")), ["d"]);
    }

    #[test]
    fn untitled_picks_the_first_free_name_in_the_root() {
        assert_eq!(untitled(&p(&[])), "Untitled.md");
        assert_eq!(untitled(&p(&["Untitled.md"])), "Untitled 2.md");
        assert_eq!(
            untitled(&p(&["Untitled.md", "Untitled 2.md", "Untitled 3.md"])),
            "Untitled 4.md"
        );
        assert_eq!(
            untitled(&p(&["Untitled.md", "Untitled 3.md"])),
            "Untitled 2.md"
        );
        assert_eq!(untitled(&p(&["sub/Untitled.md"])), "Untitled.md");
        assert_eq!(untitled(&p(&["untitled.md"])), "Untitled 2.md");
    }

    #[test]
    fn rename_keeps_the_folder_and_the_extension() {
        assert_eq!(renamed_path("d/a.md", "b").as_deref(), Some("d/b.md"));
        assert_eq!(renamed_path("a.md", " b c ").as_deref(), Some("b c.md"));
        assert_eq!(renamed_path("a.md", "b.md").as_deref(), Some("b.md"));
        assert_eq!(renamed_path("d", "e").as_deref(), Some("e"));
        assert_eq!(renamed_path("x/d", "e").as_deref(), Some("x/e"));
        assert_eq!(renamed_path("a.md", ""), None);
        assert_eq!(renamed_path("a.md", "x/y"), None);
        assert_eq!(renamed_path("a.md", ".."), None);
    }

    #[test]
    fn first_note_follows_tree_order() {
        assert_eq!(
            first_note(&p(&["b.md", "z/a.md", "a.md"]), ""),
            Some("z/a.md")
        );
        assert_eq!(first_note(&p(&["b.md", "A.md"]), ""), Some("A.md"));
        assert_eq!(
            first_note(&p(&["a.png", "b.rboard", "z.md"]), ""),
            Some("z.md"),
            "prefers markdown notes over boards and other files"
        );
        assert_eq!(
            first_note(&p(&["a.png", "b.rboard"]), ""),
            Some("b.rboard"),
            "falls back to board when no markdown note exists"
        );
        assert_eq!(
            first_note(&p(&["attachments/a.md", "b.md"]), "attachments"),
            Some("b.md"),
            "skips hidden attachments folder"
        );
        assert_eq!(first_note(&p(&["a.png"]), ""), None);
        assert_eq!(first_note(&p(&[]), ""), None);
    }

    #[test]
    fn non_markdown_files_keep_their_extension_in_the_tree() {
        let files = p(&["Design.md", "Arch.rboard", "notes.typ", "attachments/a.png"]);
        let r = rows(&files, &BTreeSet::new(), "attachments");
        assert_eq!(names(&r), ["Arch.rboard", "Design", "notes.typ"]);
    }

    #[test]
    fn a_note_has_md_in_any_case_after_a_name() {
        assert!(is_note("a.md") && is_note("d/README.MD") && is_note("x.Md"));
        assert!(!is_note(".md") && !is_note("d/.MD") && !is_note("a.mdx") && !is_note("md"));
        assert_eq!(title("d/README.MD"), "README");
        assert_eq!(renamed_path("README.MD", "b").as_deref(), Some("b.md"));
    }

    #[test]
    fn folders_count_their_notes_at_any_depth_among_lookalike_names() {
        let files = p(&[
            "d.md",
            "d/a.md",
            "d/e/b.md",
            "d0/c.md",
            "d/e.md",
            "e/f/g/h.md",
        ]);
        let open: BTreeSet<String> = ["d".to_string(), "e".to_string()].into();
        let r = rows(&files, &open, "");
        assert_eq!(names(&r), ["d0", "e", " f", "d", " a", " e"]);
        let counts: Vec<usize> = r.iter().filter_map(|r| Some(r.fold()?.1)).collect();
        assert_eq!(counts, [1, 1, 1, 3, 1]);
    }

    #[test]
    fn a_note_and_its_folder_are_one_row() {
        let files = p(&[
            "A/X.md",
            "A/X/a.md",
            "A/X/b/c.md",
            "S.md.enc",
            "S/s.md",
            "x.md",
            "X/n.md",
            "y.md",
        ]);
        let rows = |open: &[&str], hidden: &str| {
            rows(
                &files,
                &open.iter().map(|s| s.to_string()).collect(),
                hidden,
            )
        };
        let closed = rows(&["A"], "");
        assert_eq!(names(&closed), ["A", " X", "S", "x", "y"]);
        let x = &closed[1];
        assert_eq!((x.path.as_str(), x.folder()), ("A/X.md", Some("A/X")));
        assert_eq!(x.fold(), Some((false, 2)));
        assert!(x.is_of("A/X") && x.is_of("A/X.md") && !x.is_of("A"));
        assert_eq!(closed[2].folder(), Some("S"));
        // A disk of macOS ignores case, so this does.
        assert_eq!(closed[3].folder(), Some("X"));
        assert_eq!(folder_beside(&files, "x.md", "").as_deref(), Some("X"));
        assert_eq!(folder_beside(&files, "x.md", "X"), None);
        assert_eq!(folder_beside(&files, "y.md", ""), None);
        assert_eq!(files_in(&files, "A/X"), ["A/X/a.md", "A/X/b/c.md"]);
        assert_eq!(closed[4].kind, RowKind::Note);
        let open = rows(&["A", "A/X", "S"], "");
        assert_eq!(names(&open), ["A", " X", "  b", "  a", "S", " s", "x", "y"]);
        // The hidden folder stays hidden, also beside a note of its name.
        assert_eq!(
            names(&rows(&["A", "A/X"], "A/X")),
            ["A", " X", "S", "x", "y"]
        );
        assert_eq!(rows(&["A"], "A/X")[1].kind, RowKind::Note);
        assert_eq!(
            first_note(&p(&["B/b.md", "B.rboard", "C.md", "C/c.md"]), ""),
            Some("B/b.md")
        );
        assert_eq!(first_note(&p(&["C.md", "C/c.md"]), ""), Some("C.md"));
    }

    #[test]
    fn a_wide_vault_lists_fast() {
        let mut v: Vec<String> = (0..100_000)
            .map(|i| format!("f{}/n{i}.md", i % 2_000))
            .collect();
        v.sort_unstable();
        let files: Paths = v.iter().collect();
        let open: BTreeSet<String> = (0..2_000).map(|i| format!("f{i}")).collect();
        let t = std::time::Instant::now();
        let r = rows(&files, &open, "");
        assert_eq!(r.len(), 102_000);
        assert!(
            t.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            t.elapsed()
        );
    }
}

#[test]
fn secret_names_hide_both_suffixes_and_keep_them_on_rename() {
    assert_eq!(title("book/Diary.md.enc"), "Diary");
    for typed in ["Diary", "Diary.md", "Diary.enc", "Diary.md.enc"] {
        let path = renamed_path("new.md.enc", typed);
        assert_eq!(path.as_deref(), Some("Diary.md.enc"));
    }
    assert_eq!(
        renamed_path("book/Diary.md.enc", "Letters").as_deref(),
        Some("book/Letters.md.enc")
    );
    assert_eq!(
        renamed_path("book/Diary.EnC", "Letters").as_deref(),
        Some("book/Letters.EnC")
    );
}
