use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use crate::Result;
use crate::fsutil::open_in_vault;
use crate::index::FileRow;
use crate::write::Vault;

/// Notes over this size are indexed by name and links only, get no snapshots and no live preview.
pub const LARGE_FILE: u64 = 10 * 1024 * 1024;
/// PDFs over this size are skipped for full-text extraction.
pub const MAX_PDF_BYTES: u64 = 100 * 1024 * 1024;
/// Maximum pages extracted from one PDF.
pub const MAX_PDF_PAGES: usize = 2_000;
/// Maximum UTF-8 bytes stored per extracted PDF page.
pub const MAX_PDF_PAGE_BYTES: usize = 64 * 1024;

/// Prefix of disposable files, including a write that is still incomplete.
pub const TMP_PREFIX: &str = ".rnote-tmp-";
/// Prefix of staged files that only the matching recovery record can remove.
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

pub use rnote_core::is_sealed_path as is_sealed;

/// Files whose bytes go into history when under `LARGE_FILE`.
pub fn has_text_history(rel: &str) -> bool {
    is_text(rel) || is_sealed(rel)
}

pub use rnote_client::safe_fs::MAX_SEALED;
pub(crate) use rnote_client::safe_fs::{read_limit, read_limited};

/// True when the index and the history read the bytes of `rel`.
pub fn reads_bytes(rel: &str, size: u64) -> bool {
    has_text_history(rel) && size <= read_limit(rel)
}

/// Text that may be edited in parts and passed to rules.
pub fn is_text(rel: &str) -> bool {
    let ext = rel.rsplit_once('.').map_or("", |(_, e)| e);
    is_note(rel)
        || ext.eq_ignore_ascii_case("txt")
        || ext.eq_ignore_ascii_case("canvas")
        || ext.eq_ignore_ascii_case("rboard")
        || rnote_pdf::is_highlights_sidecar(rel)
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

#[cfg(test)]
pub fn temp_files(root: &Path) -> Vec<PathBuf> {
    named_files(root, |name| name.starts_with(TMP_PREFIX))
}

/// Every file whose name `wanted` takes, the ignored ones of rnote included.
pub(crate) fn named_files(root: &Path, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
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
            } else if ft.is_file() && wanted(&name) {
                out.push(e.path());
            }
        }
    }
    out
}

/// Every file in the vault that is not ignored, in byte order of its path. It holds only the
/// names in the folders on the way to the current file, and no folder stays open.
///
/// Symlinks are skipped, files and folders alike: a link to a file inside the
/// vault would index that file twice, and a target outside the vault is not
/// part of it. The real file inside the vault is found by the walk itself.
pub fn walk(root: &Path) -> impl Iterator<Item = Entry> {
    let mut open = vec![Folder::open(root.to_path_buf(), String::new())];
    std::iter::from_fn(move || {
        loop {
            let folder = open.last_mut()?;
            let Some(name) = folder.rest.next() else {
                open.pop();
                continue;
            };
            let path = format!("{}{name}", folder.prefix);
            if is_ignored(path.trim_end_matches('/')) {
                continue;
            }
            let full = folder.dir.join(name.trim_end_matches('/'));
            if name.ends_with('/') {
                open.push(Folder::open(full, path));
            } else if let Ok(m) = fs::symlink_metadata(full)
                && m.is_file()
            {
                let meta = FileMeta::of(&m);
                return Some(Entry { path, meta });
            }
        }
    })
}

struct Folder {
    dir: PathBuf,
    /// Empty, or the path with a `/` at its end.
    prefix: String,
    rest: std::vec::IntoIter<String>,
}

impl Folder {
    fn open(dir: PathBuf, prefix: String) -> Folder {
        let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
        let mut all: Vec<_> = entries
            .filter_map(|e| {
                let mut name = e.file_name().into_string().ok()?;
                let kind = e.file_type().ok()?;
                if kind.is_dir() {
                    // Puts `a.md` before the files of `a`, as in their whole paths.
                    name.push('/');
                }
                (kind.is_dir() || kind.is_file()).then_some(name)
            })
            .collect();
        all.sort_unstable();
        Folder {
            dir,
            prefix,
            rest: all.into_iter(),
        }
    }
}

impl Vault {
    /// Extracts text for every `.pdf` file whose `(size, mtime_ns)` changed or has not
    /// been indexed yet. Stops cleanly between files and pages when `stop` is set.
    pub fn index_pending_pdfs(&self, stop: &AtomicBool) -> Result<usize> {
        let pending = self.index.pdfs_needing_index()?;
        self.index.shrink_memory();
        let mut done = 0;
        for row in pending {
            if stop.load(Ordering::Acquire) {
                break;
            }
            if self.index_pdf_row(&row, stop)? {
                done += 1;
            }
        }
        Ok(done)
    }

    fn index_pdf_row(&self, row: &FileRow, stop: &AtomicBool) -> Result<bool> {
        let Ok(file) = open_in_vault(&self.root, &row.path) else {
            return Ok(false);
        };
        let meta = FileMeta::of(&file.metadata()?);
        if meta.size != row.size || meta.mtime_ns != row.mtime_ns {
            return Ok(false);
        }
        if meta.size == 0 {
            self.index.put_pdf_pages(
                row.id,
                &row.path,
                meta.size,
                meta.mtime_ns,
                "no-text",
                &[],
            )?;
            return Ok(true);
        }
        if meta.size > MAX_PDF_BYTES {
            self.index
                .put_pdf_pages(row.id, &row.path, meta.size, meta.mtime_ns, "error", &[])?;
            return Ok(true);
        }

        let mut bytes = Vec::with_capacity(meta.size.min(MAX_PDF_BYTES) as usize);
        if file
            .take(MAX_PDF_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return Ok(false);
        }
        if bytes.len() as u64 > MAX_PDF_BYTES {
            self.index
                .put_pdf_pages(row.id, &row.path, meta.size, meta.mtime_ns, "error", &[])?;
            return Ok(true);
        }

        let (pages, had_error) = match rnote_pdf::extract_pages_from_bytes(
            &bytes,
            MAX_PDF_PAGES,
            MAX_PDF_PAGE_BYTES,
            stop,
        ) {
            Ok(res) => res,
            Err(e) if e == "stopped" => return Ok(false),
            Err(_) => {
                self.index.put_pdf_pages(
                    row.id,
                    &row.path,
                    meta.size,
                    meta.mtime_ns,
                    "error",
                    &[],
                )?;
                return Ok(true);
            }
        };
        let status = if !pages.is_empty() {
            "ok"
        } else if had_error {
            "error"
        } else {
            "no-text"
        };
        self.index
            .put_pdf_pages(row.id, &row.path, meta.size, meta.mtime_ns, status, &pages)?;
        Ok(true)
    }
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
            ".rnote/config.ts",
            "f/.rnote-tmp-1",
            "p.pdf",
        ] {
            let p = r.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        std::os::unix::fs::symlink(r.join("a.md"), r.join("link.md")).unwrap();
        std::os::unix::fs::symlink(r.join("f"), r.join("linkdir")).unwrap();
        let paths: Vec<_> = walk(r).map(|e| e.path).collect();
        assert_eq!(paths, ["a.md", "f/b.md", "p.pdf"]);
    }

    #[test]
    fn walk_goes_in_byte_order_of_the_paths() {
        let d = tempfile::tempdir().unwrap();
        let mut want = [
            "a.md",
            "a/b.md",
            "a/b/c.md",
            "a/b-c.md",
            "a-b/x.md",
            "a0.md",
            "a b.md",
            "B/z.md",
            "a/\u{e9}.md",
            "z/y/x/w.md",
        ];
        for f in want {
            let p = d.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        fs::create_dir(d.path().join("empty")).unwrap();
        want.sort_unstable();
        let paths: Vec<_> = walk(d.path()).map(|e| e.path).collect();
        assert_eq!(paths, want);
        assert_eq!(walk(&d.path().join("gone")).count(), 0);
    }

    #[test]
    fn walk_skips_a_file_that_became_a_link_or_a_folder() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for f in ["a.md", "b.md", "c.md", "d.md"] {
            fs::write(r.join(f), "x").unwrap();
        }
        let mut files = walk(r).map(|e| e.path);
        assert_eq!(files.next().as_deref(), Some("a.md"));
        fs::remove_file(r.join("b.md")).unwrap();
        std::os::unix::fs::symlink(r.join("a.md"), r.join("b.md")).unwrap();
        fs::remove_file(r.join("c.md")).unwrap();
        fs::create_dir(r.join("c.md")).unwrap();
        assert_eq!(files.collect::<Vec<_>>(), ["d.md"]);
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

    #[test]
    fn highlights_sidecar_is_text_not_note() {
        let side = ".paper.pdf.highlights.json";
        assert!(is_text(side));
        assert!(is_text("papers/.paper.pdf.highlights.json"));
        assert!(!is_note(side));
        assert!(!is_ignored(side));
        assert!(is_ignored(".obsidian/.paper.pdf.highlights.json"));
        assert!(!is_text("paper.pdf.highlights.json"));
    }
}
