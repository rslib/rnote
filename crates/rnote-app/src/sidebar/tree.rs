//! The Files tree as data: rows from a flat file list and the fold state.

use std::collections::BTreeSet;

/// What a row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// A folder, with the count of notes under it.
    Folder {
        open: bool,
        count: usize,
    },
    Note,
}

/// One visible row of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Vault-relative path; a folder has no trailing slash.
    pub path: String,
    /// What the row shows: the folder name, or the note name without `.md`.
    pub name: String,
    pub depth: usize,
    pub kind: RowKind,
}

/// The notes of a `list` reply, in vault order. Other files stay out of the tree.
pub fn note_paths(rows: impl IntoIterator<Item = String>) -> Vec<String> {
    rows.into_iter().filter(|p| is_note(p)).collect()
}

/// Whether a path names a note.
pub fn is_note(path: &str) -> bool {
    path.len() > 3 && path.ends_with(".md")
}

fn stem(name: &str) -> &str {
    name.strip_suffix(".md").unwrap_or(name)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, n)| n)
}

/// What a list shows for a note: its file name without `.md`.
pub fn title(path: &str) -> &str {
    stem(file_name(path))
}

/// A folder or a note directly under one folder.
struct Entry<'a> {
    path: &'a str,
    folder: bool,
}

/// The paths directly under `dir`, folders first, then names ignoring case.
fn children<'a>(paths: &'a [String], dir: &str) -> Vec<Entry<'a>> {
    let skip = if dir.is_empty() { 0 } else { dir.len() + 1 };
    let mut out: Vec<Entry<'a>> = Vec::new();
    for p in paths {
        let inside =
            dir.is_empty() || (p.starts_with(dir) && p.as_bytes().get(dir.len()) == Some(&b'/'));
        if !inside {
            continue;
        }
        match p[skip..].split_once('/') {
            Some((folder, _)) => {
                let path = &p[..skip + folder.len()];
                if !out.iter().any(|e| e.folder && e.path == path) {
                    out.push(Entry { path, folder: true });
                }
            }
            None => out.push(Entry {
                path: p,
                folder: false,
            }),
        }
    }
    out.sort_by_cached_key(|e| {
        (
            !e.folder,
            stem(file_name(e.path)).to_lowercase(),
            e.path.to_string(),
        )
    });
    out
}

fn walk(paths: &[String], open: &BTreeSet<String>, dir: &str, depth: usize, out: &mut Vec<Row>) {
    for e in children(paths, dir) {
        let name = file_name(e.path);
        if e.folder {
            let is_open = open.contains(e.path);
            let under = format!("{}/", e.path);
            let count = paths.iter().filter(|p| p.starts_with(&under)).count();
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
                walk(paths, open, e.path, depth + 1, out);
            }
        } else {
            out.push(Row {
                path: e.path.to_string(),
                name: stem(name).to_string(),
                depth,
                kind: RowKind::Note,
            });
        }
    }
}

/// The visible rows: folders first, then names ignoring case; a closed folder hides its content.
pub fn rows(paths: &[String], open: &BTreeSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    walk(paths, open, "", 0, &mut out);
    out
}

/// The first free `Untitled.md`, `Untitled 2.md`, ... in the vault root.
pub fn untitled(paths: &[String]) -> String {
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
    let base = if is_note(from) { stem(name) } else { name }.trim();
    if base.is_empty() || base.contains('/') || base.starts_with('.') {
        return None;
    }
    let ext = if is_note(from) { ".md" } else { "" };
    Some(match parent(from) {
        "" => format!("{base}{ext}"),
        dir => format!("{dir}/{base}{ext}"),
    })
}

/// The first note in tree order, for a vault that has no last note.
pub fn first_note(paths: &[String]) -> Option<&str> {
    let mut dir = "";
    loop {
        let e = children(paths, dir).into_iter().next()?;
        if !e.folder {
            return Some(e.path);
        }
        dir = e.path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| format!("{}{}", " ".repeat(r.depth), r.name))
            .collect()
    }

    #[test]
    fn list_reply_keeps_only_notes() {
        let json = r#"[{"path":"a.md","size":3,"mtime_ns":1},{"path":"img/x.png","size":9,"mtime_ns":2},{"path":"Dir/b.md","size":1,"mtime_ns":3}]"#;
        let rows: Vec<crate::engine::ListRow> = serde_json::from_str(json).unwrap();
        let got = note_paths(rows.into_iter().map(|r| r.path));
        assert_eq!(got, p(&["a.md", "Dir/b.md"]));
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
        let r = rows(&files, &open);
        assert_eq!(
            names(&r),
            ["alpha", " A", " z", "Zeta", " n", "a", "b", "B2"]
        );
    }

    #[test]
    fn closed_folders_hide_content_and_count_notes() {
        let files = p(&["d/a.md", "d/e/b.md", "d/e/c.md"]);
        let r = rows(&files, &BTreeSet::new());
        assert_eq!(r.len(), 1);
        assert_eq!(
            r[0].kind,
            RowKind::Folder {
                open: false,
                count: 3
            }
        );
        let open: BTreeSet<String> = ["d".to_string()].into();
        let r = rows(&files, &open);
        assert_eq!(names(&r), ["d", " e", " a"]);
        let open: BTreeSet<String> = ["d".to_string(), "d/e".to_string()].into();
        let r = rows(&files, &open);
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
    fn an_open_folder_under_a_closed_one_stays_hidden() {
        let files = p(&["d/e/b.md"]);
        let open: BTreeSet<String> = ["d/e".to_string()].into();
        assert_eq!(names(&rows(&files, &open)), ["d"]);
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
        assert_eq!(first_note(&p(&["b.md", "z/a.md", "a.md"])), Some("z/a.md"));
        assert_eq!(first_note(&p(&["b.md", "A.md"])), Some("A.md"));
        assert_eq!(first_note(&[]), None);
    }
}
