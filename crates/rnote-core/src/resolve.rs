use std::collections::HashMap;

/// Where a link points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Found(String),
    /// More than one file matches when case is ignored; `path` is the one the link goes to.
    Ambiguous {
        path: String,
        matches: usize,
    },
    Missing,
}

/// The lookup key of a vault path: case-folded, without a `.md` extension.
pub fn note_key(path: &str) -> String {
    let p = path.strip_suffix(".md").unwrap_or(path);
    p.to_lowercase()
}

/// The lookup key of a link target, such as `Folder/Note` or `paper.pdf`.
pub fn link_key(target: &str) -> String {
    note_key(target.trim().trim_start_matches('/'))
}

/// Resolves link targets against the files of a vault, ignoring case as Obsidian does.
#[derive(Debug, Default, Clone)]
pub struct Resolver {
    /// Last path segment key to the vault paths with that name, sorted.
    by_name: HashMap<String, Vec<String>>,
}

fn name_of(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

impl Resolver {
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut r = Resolver::default();
        for p in paths {
            r.insert(p);
        }
        r
    }

    pub fn insert(&mut self, path: &str) {
        let key = note_key(path);
        let list = self.by_name.entry(name_of(&key).to_string()).or_default();
        if let Err(i) = list.binary_search_by(|p| p.as_str().cmp(path)) {
            list.insert(i, path.to_string());
        }
    }

    pub fn remove(&mut self, path: &str) {
        let key = note_key(path);
        let name = name_of(&key);
        if let Some(list) = self.by_name.get_mut(name) {
            list.retain(|p| p != path);
            if list.is_empty() {
                self.by_name.remove(name);
            }
        }
    }

    /// The files that a link to `target` could mean, sorted by path.
    pub fn candidates(&self, target: &str) -> Vec<&str> {
        let key = link_key(target);
        let Some(list) = self.by_name.get(name_of(&key)) else {
            return Vec::new();
        };
        list.iter()
            .map(String::as_str)
            .filter(|p| {
                let k = note_key(p);
                k == key || k.ends_with(&format!("/{key}"))
            })
            .collect()
    }

    /// The exact-case match first, else the first match by sorted path.
    pub fn resolve(&self, target: &str) -> Resolution {
        let found = self.candidates(target);
        let want = target.trim().trim_start_matches('/');
        let want = want.strip_suffix(".md").unwrap_or(want);
        let exact = found.iter().find(|p| {
            let p = p.strip_suffix(".md").unwrap_or(p);
            p == want || p.ends_with(&format!("/{want}"))
        });
        match (found.len(), exact.or(found.first())) {
            (_, None) => Resolution::Missing,
            (1, Some(p)) => Resolution::Found(p.to_string()),
            (n, Some(p)) => Resolution::Ambiguous {
                path: p.to_string(),
                matches: n,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> Resolver {
        Resolver::new([
            "Daily/2026-12-12.md",
            "Projects/DFTracer/Checkpoint.md",
            "Papers/mohan2021.pdf",
            "design.excalidraw.md",
            "a/Note.md",
            "b/note.md",
        ])
    }

    #[test]
    fn resolves_by_name_path_and_extension() {
        let r = vault();
        assert_eq!(
            r.resolve("checkpoint"),
            Resolution::Found("Projects/DFTracer/Checkpoint.md".into())
        );
        assert_eq!(
            r.resolve("DFTracer/Checkpoint"),
            Resolution::Found("Projects/DFTracer/Checkpoint.md".into())
        );
        assert_eq!(r.resolve("Tracer/Checkpoint"), Resolution::Missing);
        assert_eq!(
            r.resolve("mohan2021.pdf"),
            Resolution::Found("Papers/mohan2021.pdf".into())
        );
        assert_eq!(
            r.resolve("design.excalidraw"),
            Resolution::Found("design.excalidraw.md".into())
        );
        assert_eq!(
            r.resolve("Checkpoint.md"),
            Resolution::Found("Projects/DFTracer/Checkpoint.md".into())
        );
    }

    #[test]
    fn exact_case_first_then_sorted_path() {
        let r = vault();
        assert_eq!(
            r.resolve("note"),
            Resolution::Ambiguous {
                path: "b/note.md".into(),
                matches: 2
            }
        );
        assert_eq!(
            r.resolve("Note"),
            Resolution::Ambiguous {
                path: "a/Note.md".into(),
                matches: 2
            }
        );
        assert_eq!(
            r.resolve("NOTE"),
            Resolution::Ambiguous {
                path: "a/Note.md".into(),
                matches: 2
            }
        );
    }

    #[test]
    fn insert_and_remove() {
        let mut r = vault();
        r.remove("b/note.md");
        assert_eq!(r.resolve("note"), Resolution::Found("a/Note.md".into()));
        r.insert("c/New.md");
        assert_eq!(r.resolve("new"), Resolution::Found("c/New.md".into()));
    }
}
