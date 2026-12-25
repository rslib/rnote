use unicode_normalization::UnicodeNormalization;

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

/// The lookup key of a vault path: case-folded, without trailing .enc and .md.
pub fn note_key(path: &str) -> String {
    strip_md(strip_enc(path)).to_lowercase()
}

/// `path` in the one spelling that all names of a file on a disk that ignores case share, for a
/// comparison.
pub fn fold(path: &str) -> std::borrow::Cow<'_, str> {
    if path.is_ascii() {
        return match path.bytes().any(|b| b.is_ascii_uppercase()) {
            true => path.to_ascii_lowercase().into(),
            false => path.into(),
        };
    }
    // The way over upper case folds letters such as the long s.
    let folded: String = path.nfd().collect::<String>().to_uppercase().to_lowercase();
    folded.nfd().collect::<String>().into()
}

/// True when `path` is the file or folder `at` or lies in it. Both come from [`fold`].
pub fn is_at_or_in(path: &str, at: &str) -> bool {
    let rest = path.strip_prefix(at);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `path` without a `.md` extension in any case.
pub fn strip_md(path: &str) -> &str {
    match path.len().checked_sub(3) {
        Some(n) if path.is_char_boundary(n) && path[n..].eq_ignore_ascii_case(".md") => &path[..n],
        _ => path,
    }
}

/// Removes one trailing .enc suffix in any case.
pub fn strip_enc(path: &str) -> &str {
    match path.split_at_checked(path.len().saturating_sub(4)) {
        Some((inner, suffix)) if suffix.eq_ignore_ascii_case(".enc") => inner,
        _ => path,
    }
}

/// Includes conflict copies and files with unknown inner formats. FAT ignores trailing dots
/// and spaces, so a name with them can open the sealed file.
pub fn is_sealed_path(path: &str) -> bool {
    let name = path.trim_end_matches(['.', ' ']);
    strip_enc(name).len() != name.len()
}

/// The lookup key of a link target, such as `Folder/Note` or `paper.pdf`.
pub fn link_key(target: &str) -> String {
    note_key(target.trim().trim_start_matches('/'))
}

/// The last segment of a key, which an index can look up first.
pub fn name_key(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

/// True when a link with key `key` can mean the vault file `path`.
pub fn link_matches(key: &str, path: &str) -> bool {
    let k = note_key(path);
    k == key || (k.ends_with(key) && k.as_bytes()[k.len() - key.len() - 1] == b'/')
}

/// Picks the target of a link among `found`, the files it can mean, sorted by path.
/// An ordinary file goes before a sealed one, except for a link with .enc or the full path.
pub fn pick(target: &str, found: &[&str]) -> Resolution {
    let want = target.trim().trim_start_matches('/');
    let explicit = is_sealed_path(want).then(|| want.to_lowercase());
    let key = note_key(want);
    let exact = |sealed| {
        let mut same = found.iter().filter(|p| is_sealed_path(p) == sealed);
        same.any(|p| note_key(p) == key)
    };
    let any_kind = found.iter().all(|p| is_sealed_path(p))
        || (want.contains('/') && exact(true) && !exact(false));
    let candidates = found.iter().copied().filter(|p| {
        if let Some(key) = &explicit {
            return p
                .to_lowercase()
                .strip_suffix(key)
                .is_some_and(|s| s.is_empty() || s.ends_with('/'));
        }
        any_kind || !is_sealed_path(p)
    });
    let want = strip_md(strip_enc(want));
    let mut matches = 0;
    let best = candidates.inspect(|_| matches += 1).min_by_key(|p| {
        let path = strip_md(strip_enc(p));
        let suffix = path.strip_suffix(want).is_some_and(|s| s.ends_with('/'));
        (path != want, !suffix)
    });
    match (matches, best) {
        (_, None) => Resolution::Missing,
        (1, Some(p)) => Resolution::Found(p.to_string()),
        (n, Some(p)) => Resolution::Ambiguous {
            path: p.to_string(),
            matches: n,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAULT: [&str; 6] = [
        "Daily/2026-12-12.md",
        "Projects/DFTracer/Checkpoint.md",
        "Papers/mohan2021.pdf",
        "design.excalidraw.md",
        "a/Note.md",
        "b/note.md",
    ];

    fn resolve(target: &str) -> Resolution {
        let key = link_key(target);
        let mut found: Vec<&str> = VAULT
            .iter()
            .copied()
            .filter(|p| name_key(&note_key(p)) == name_key(&key) && link_matches(&key, p))
            .collect();
        found.sort();
        pick(target, &found)
    }

    fn found(p: &str) -> Resolution {
        Resolution::Found(p.into())
    }

    #[test]
    fn sealed_paths_strip_only_the_final_suffix() {
        for path in ["Diary.md.enc", "A/Diary.md.sync-conflict-1.EnC", ".ENC"] {
            assert!(is_sealed_path(path) && is_sealed_path(&format!("{path}. .")));
            assert_eq!(strip_enc(path), &path[..path.len() - 4]);
        }
        for path in ["", "a.enc/x", "A.enc.md", "a\u{e9}ab"] {
            assert!(!is_sealed_path(path));
            assert_eq!(strip_enc(path), path);
        }
    }

    #[test]
    fn sealed_links_use_the_plain_note_first_unless_explicit() {
        let sealed = "Diary.md.EnC";
        let plain = "logs/diary.md";
        assert_eq!(pick("Diary", &[sealed, plain]), found(plain));
        assert_eq!(pick("Diary", &[sealed]), found(sealed));
        assert_eq!(pick("Diary.md.enc", &[sealed, plain]), found(sealed));
        assert_eq!(pick("Diary.md.enc", &[plain]), Resolution::Missing);
        assert_eq!(pick("Diary.enc", &[sealed]), Resolution::Missing);
        let both = ["Private/Diary.md.enc", "old/Private/Diary.md"];
        let ambiguous = |path: &str| Resolution::Ambiguous {
            path: path.into(),
            matches: 2,
        };
        assert_eq!(pick("private/diary", &both), ambiguous(both[0]));
        assert_eq!(pick("Diary", &both), found(both[1]));
    }

    #[test]
    fn resolves_by_name_path_and_extension() {
        let ckpt = "Projects/DFTracer/Checkpoint.md";
        assert_eq!(resolve("checkpoint"), found(ckpt));
        assert_eq!(resolve("DFTracer/Checkpoint"), found(ckpt));
        assert_eq!(resolve("Checkpoint.md"), found(ckpt));
        assert_eq!(resolve("Checkpoint.MD"), found(ckpt));
        assert_eq!(strip_md("Note.Md"), "Note");
        assert_eq!(strip_md("é"), "é");
        assert_eq!(resolve("Tracer/Checkpoint"), Resolution::Missing);
        assert_eq!(resolve("mohan2021.pdf"), found("Papers/mohan2021.pdf"));
        assert_eq!(resolve("design.excalidraw"), found("design.excalidraw.md"));
    }

    #[test]
    fn exact_case_first_then_sorted_path() {
        let amb = |p: &str| Resolution::Ambiguous {
            path: p.into(),
            matches: 2,
        };
        assert_eq!(resolve("note"), amb("b/note.md"));
        assert_eq!(resolve("Note"), amb("a/Note.md"));
        assert_eq!(resolve("NOTE"), amb("a/Note.md"));
    }

    #[test]
    fn full_path_beats_a_suffix_match() {
        assert_eq!(
            pick("New", &["A/New.md", "New.md"]),
            Resolution::Ambiguous {
                path: "New.md".into(),
                matches: 2
            }
        );
    }

    #[test]
    fn multibyte_names_do_not_panic() {
        assert!(!link_matches("é", "aé.md"));
        assert!(link_matches("é", "a/é.md"));
        assert_eq!(pick("é", &["a/É.md"]), found("a/É.md"));
    }
}
