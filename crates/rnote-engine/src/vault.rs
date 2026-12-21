use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Notes over this size are indexed by name and links only, get no snapshots and no live preview.
pub const LARGE_FILE: u64 = 10 * 1024 * 1024;

/// Prefix of the temp file each write renames over its target.
pub const TMP_PREFIX: &str = ".rnote-tmp-";
/// Prefix of the temporary name a case-only move passes through. Recovery never deletes these blindly.
pub const MOVE_PREFIX: &str = ".rnote-mv-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMeta {
    pub size: u64,
    pub mtime_ns: i64,
}

impl FileMeta {
    pub fn of(m: &fs::Metadata) -> Self {
        let mtime_ns = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i64);
        FileMeta {
            size: m.len(),
            mtime_ns,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// Path inside the vault with `/` separators.
    pub path: String,
    pub meta: FileMeta,
}

/// True for paths the index, the watch and the history never look at.
/// Case is ignored, so `.RNOTE/` on a case-insensitive disk is still `.rnote/`.
pub fn is_ignored(rel: &str) -> bool {
    rel.split('/').any(|part| {
        let p = part.to_ascii_lowercase();
        matches!(
            p.as_str(),
            ".rnote" | ".obsidian" | ".git" | ".trash" | ".ds_store"
        ) || p.starts_with(TMP_PREFIX)
            || p.starts_with(MOVE_PREFIX)
    })
}

pub fn is_note(rel: &str) -> bool {
    rnote_core::strip_md(rel).len() < rel.len()
}

/// Files that get snapshots, when under `LARGE_FILE`.
pub fn is_text(rel: &str) -> bool {
    let ext = rel.rsplit_once('.').map_or("", |(_, e)| e);
    is_note(rel)
        || ext.eq_ignore_ascii_case("txt")
        || ext.eq_ignore_ascii_case("canvas")
        || ext.eq_ignore_ascii_case("rboard")
}

/// Joins a vault path to the vault root. The path must be in the form the index
/// keeps: `/` separators, no empty, `.` or `..` segment, no leading `/`.
pub fn join(root: &Path, rel: &str) -> Option<PathBuf> {
    let safe = !rel.is_empty()
        && !rel.contains('\0')
        && rel
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..");
    safe.then(|| root.join(rel))
}

/// Every `.rnote-tmp-*` file in the vault, for recovery to delete.
pub fn temp_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && !matches!(&*name, ".rnote" | ".obsidian" | ".git" | ".trash") {
                stack.push(e.path());
            } else if ft.is_file() && name.starts_with(TMP_PREFIX) {
                out.push(e.path());
            }
        }
    }
    out
}

/// Every file in the vault that is not ignored.
///
/// Symlinks are skipped, files and folders alike: a link to a file inside the
/// vault would index that file twice, and a target outside the vault is not
/// part of it. The real file inside the vault is found by the walk itself.
pub fn walk(root: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if is_ignored(&rel) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push((e.path(), rel));
            } else if ft.is_file()
                && let Ok(m) = e.metadata()
            {
                out.push(Entry {
                    path: rel,
                    meta: FileMeta::of(&m),
                });
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_skips_ignored_and_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for f in [
            "a.md",
            "f/b.md",
            ".obsidian/x.json",
            ".rnote/rules.toml",
            "f/.rnote-tmp-1",
            "p.pdf",
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        std::os::unix::fs::symlink(r.join("a.md"), r.join("link.md")).unwrap();
        std::os::unix::fs::symlink(r.join("f"), r.join("linkdir")).unwrap();
        let paths: Vec<_> = walk(r).into_iter().map(|e| e.path).collect();
        assert_eq!(paths, ["a.md", "f/b.md", "p.pdf"]);
    }

    #[test]
    fn join_refuses_escape() {
        let r = Path::new("/v");
        assert!(join(r, "../x.md").is_none());
        assert!(join(r, "/etc/passwd").is_none());
        assert!(join(r, "").is_none());
        assert!(join(r, "a//b.md").is_none());
        assert!(join(r, "a/./b.md").is_none());
        assert!(join(r, "a/").is_none());
        assert_eq!(join(r, "a/b.md").unwrap(), Path::new("/v/a/b.md"));
    }

    #[test]
    fn rboard_is_text() {
        assert!(is_text("arch.rboard"));
        assert!(is_text("folder/ARCH.RBOARD"));
        assert!(!is_text("image.png"));
    }
}
