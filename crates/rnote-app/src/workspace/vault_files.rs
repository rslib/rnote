//! Files the app writes beside notes: attachments, daily notes and templates.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Component, Path, PathBuf};

use rnote_core::{RenderedTemplate, TemplateContext, VaultConfig};

use crate::sidebar::recent;

/// A local calendar date and time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
}

impl Stamp {
    /// The local time at `ms` since 1970, `offset_s` seconds east of UTC.
    pub fn at(ms: i64, offset_s: i64) -> Stamp {
        let local = ms.div_euclid(1000) + offset_s;
        let day = rnote_core::date_from_unix_days(local.div_euclid(86_400));
        let (year, month, d) = rnote_core::parse_ymd(&day).unwrap_or((1970, 1, 1));
        let s = local.rem_euclid(86_400) as u32;
        Stamp {
            year,
            month,
            day: d,
            hour: s / 3600,
            min: s % 3600 / 60,
            sec: s % 60,
        }
    }

    pub fn now() -> Stamp {
        let now = recent::now_ms();
        Stamp::at(now, recent::local_offset(now))
    }

    pub fn format(&self, pattern: &str) -> String {
        rnote_core::format_date(
            pattern, self.year, self.month, self.day, self.hour, self.min, self.sec,
        )
    }

    pub fn context(&self, title: &str, folder: &str) -> TemplateContext {
        TemplateContext {
            title: title.to_string(),
            folder: folder.to_string(),
            year: self.year,
            month: self.month,
            day: self.day,
            hour: self.hour,
            min: self.min,
            sec: self.sec,
            uuid: new_uuid(),
        }
    }
}

/// A random version 4 UUID.
fn new_uuid() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut b = [0u8; 16];
    for half in b.chunks_mut(8) {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(nanos);
        half.copy_from_slice(&h.finish().to_le_bytes());
    }
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Where a wiki link target goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkJump {
    /// A heading or block of the open note: `#Heading` or `^id`.
    Here(String),
    /// A note, and a heading or block in it when the target has `#`.
    Note { note: String, sub: Option<String> },
}

pub fn split_link(target: &str) -> LinkJump {
    if target.starts_with(['#', '^']) {
        return LinkJump::Here(target.to_string());
    }
    match target.split_once('#') {
        Some((note, sub)) => LinkJump::Note {
            note: note.to_string(),
            sub: Some(sub.to_string()),
        },
        None => LinkJump::Note {
            note: target.to_string(),
            sub: None,
        },
    }
}

/// `Pasted image YYYYMMDDHHmmss.<ext>`; an extension with anything but ASCII letters
/// and digits becomes `png`.
pub fn pasted_name(at: &Stamp, ext: &str) -> String {
    let ext = ext.trim_start_matches('.');
    let ext = if !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        ext.to_ascii_lowercase()
    } else {
        "png".to_string()
    };
    format!("Pasted image {}.{ext}", at.format("YYYYMMDDHHmmss"))
}

/// `name` with the characters that break a wiki link (`#^[]|\\/`) turned into `-`.
/// An empty name becomes `file`.
fn sanitize_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '#' | '^' | '[' | ']' | '|' | '\\' | '/' => '-',
            c => c,
        })
        .collect();
    if clean.trim().is_empty() {
        "file".to_string()
    } else {
        clean
    }
}

/// The canonical path of `p` when it exists and lies inside the canonical `root`.
fn inside(root: &Path, p: &Path) -> Option<PathBuf> {
    let canon_root = root.canonicalize().ok()?;
    let canon = p.canonicalize().ok()?;
    canon.starts_with(&canon_root).then_some(canon)
}

pub fn read_text(file: File, limit: u64) -> io::Result<String> {
    let bytes = rnote_client::safe_fs::read_limited(&file, limit)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::FileTooLarge, "file too large"))?;
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn read_in_vault(root: &Path, rel: &str, limit: u64) -> io::Result<String> {
    let file = rnote_client::safe_fs::open_in_vault(root, rel).or_else(|err| {
        if !through_symlink(root, rel) {
            return Err(err);
        }
        let root = root.canonicalize()?;
        let target = inside(&root, &root.join(rel)).ok_or(io::ErrorKind::PermissionDenied)?;
        let rel = target
            .strip_prefix(&root)
            .ok()
            .and_then(Path::to_str)
            .ok_or(io::ErrorKind::InvalidInput)?;
        rnote_client::safe_fs::open_in_vault(&root, rel)
    })?;
    read_text(file, limit)
}

/// Some folder on the way to `rel` in the vault is a symlink.
pub fn through_symlink(root: &Path, rel: &str) -> bool {
    let mut cur = root.to_path_buf();
    rel.split('/').any(|part| {
        cur.push(part);
        cur.symlink_metadata().is_ok_and(|m| m.is_symlink())
    })
}

/// A file made by `create_unique`: open for writing, its path inside the vault and its
/// path on disk.
struct Made {
    file: File,
    vault_path: String,
    disk: PathBuf,
}

/// Makes `attachments_dir/name`, or `stem-1.ext`, `stem-2.ext` and so on while the name
/// is taken. The folder must stay inside the vault once symlinks are followed.
fn create_unique(root: &Path, attachments_dir: &str, name: &str) -> io::Result<Made> {
    let outside = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the attachments folder is outside the vault",
        )
    };
    let rel = attachments_dir.trim_matches('/');
    let escapes = Path::new(rel).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    });
    if escapes {
        return Err(outside());
    }
    let mut cur = root.to_path_buf();
    for part in Path::new(rel).components() {
        if let Component::Normal(seg) = part {
            cur.push(seg);
            if cur.symlink_metadata().is_ok() && inside(root, &cur).is_none() {
                return Err(outside());
            }
        }
    }
    let dir = root.join(rel);
    std::fs::create_dir_all(&dir)?;
    let canon_dir = inside(root, &dir).ok_or_else(outside)?;
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = p.extension().and_then(|s| s.to_str());
    for n in 0.. {
        let candidate = match (n, ext) {
            (0, _) => name.to_string(),
            (n, Some(e)) => format!("{stem}-{n}.{e}"),
            (n, None) => format!("{stem}-{n}"),
        };
        let disk = canon_dir.join(&candidate);
        match OpenOptions::new().write(true).create_new(true).open(&disk) {
            Ok(file) => {
                let vault_path = if rel.is_empty() {
                    candidate.clone()
                } else {
                    format!("{rel}/{candidate}")
                };
                return Ok(Made {
                    file,
                    vault_path,
                    disk,
                });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    unreachable!("the loop only ends by returning")
}

/// Writes a pasted image into the attachments folder. Gives its vault path.
pub fn store_pasted(
    root: &Path,
    attachments_dir: &str,
    at: &Stamp,
    ext: &str,
    bytes: &[u8],
) -> io::Result<String> {
    let path = store_unique(root, attachments_dir, &pasted_name(at, ext), bytes)?;
    sync_parent(root, &path).ok();
    Ok(path)
}

/// The caller syncs the folder with [`sync_parent`].
pub(super) fn store_unique(root: &Path, dir: &str, name: &str, bytes: &[u8]) -> io::Result<String> {
    use io::Write;
    let mut made = create_unique(root, dir, name)?;
    if let Err(e) = (made.file.write_all(bytes)).and_then(|()| made.file.sync_all()) {
        drop(made.file);
        std::fs::remove_file(&made.disk).ok();
        return Err(e);
    }
    Ok(made.vault_path)
}

/// Keeps the name of the new file `path` after a power loss.
pub(super) fn sync_parent(root: &Path, path: &str) -> io::Result<()> {
    let disk = root.join(path);
    File::open(disk.parent().unwrap_or(root))?.sync_all()
}

/// Copies the PDF `source`, from anywhere, to the vault path `target`, or to a free name
/// like it, and gives that path. A file at `target` with the same bytes is used as it is.
pub fn store_pdf(root: &Path, target: &str, source: &Path) -> io::Result<String> {
    let not_pdf = || io::Error::new(io::ErrorKind::InvalidData, "the file is not a PDF");
    // The open of a pipe would block for good, so look first.
    if !std::fs::metadata(source)?.is_file() {
        return Err(not_pdf());
    }
    let mut from = File::open(source)?;
    let mut head = [0; 5];
    if !from.metadata()?.is_file() || from.read_exact(&mut head).is_err() || head != *b"%PDF-" {
        return Err(not_pdf());
    }
    if !through_symlink(root, target) && same_file(&root.join(target), &mut from).unwrap_or(false) {
        return Ok(target.to_string());
    }
    from.seek(SeekFrom::Start(0))?;
    let (dir, name) = target.rsplit_once('/').unwrap_or(("", target));
    let mut made = create_unique(root, dir, name)?;
    if let Err(e) = io::copy(&mut from, &mut made.file) {
        drop(made.file);
        std::fs::remove_file(&made.disk).ok();
        return Err(e);
    }
    Ok(made.vault_path)
}

/// True when `a` is a plain file with the bytes of `b`.
fn same_file(a: &Path, b: &mut File) -> io::Result<bool> {
    let meta = a.symlink_metadata()?;
    if !meta.is_file() || meta.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let mut a = File::open(a)?;
    b.seek(SeekFrom::Start(0))?;
    let (mut x, mut y) = (vec![0; 64 << 10], vec![0; 64 << 10]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// The embed text of each file dropped on a note and the files that failed. A file
/// inside the vault embeds by its vault path; another is copied into the attachments
/// folder first and embeds by its path there. A folder and a missing path are skipped.
pub fn store_dropped(
    root: &Path,
    attachments_dir: &str,
    paths: &[PathBuf],
) -> (Vec<String>, Vec<String>) {
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut embeds = Vec::new();
    let mut errors = Vec::new();
    for src in paths {
        if !src.is_file() {
            continue;
        }
        match embed_for(root, &canon_root, attachments_dir, src) {
            Ok(target) => embeds.push(format!("![[{target}]]")),
            Err(e) => errors.push(format!("Cannot add {}: {e}", src.display())),
        }
    }
    (embeds, errors)
}

fn embed_for(
    root: &Path,
    canon_root: &Path,
    attachments_dir: &str,
    src: &Path,
) -> io::Result<String> {
    if let Ok(real) = src.canonicalize()
        && let Ok(rel) = real.strip_prefix(canon_root)
        && let Some(rel) = rel.to_str()
    {
        return Ok(rel.replace(std::path::MAIN_SEPARATOR, "/"));
    }
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the name is not UTF-8"))?;
    let mut made = create_unique(root, attachments_dir, &sanitize_name(name))?;
    let copied = File::open(src).and_then(|mut from| io::copy(&mut from, &mut made.file));
    if let Err(e) = copied {
        drop(made.file);
        std::fs::remove_file(&made.disk).ok();
        return Err(e);
    }
    Ok(made.vault_path)
}

/// The vault path of the daily note of `at`. None when the format gives a path that
/// leaves the daily folder.
pub fn daily_path(cfg: &VaultConfig, at: &Stamp) -> Option<String> {
    let name = at.format(&cfg.daily_format);
    let path = format!("{}/{name}.md", cfg.daily_dir.trim_matches('/'));
    let path = path.trim_start_matches('/').to_string();
    let ok = !name.is_empty()
        && !name.starts_with('/')
        && !path.split('/').any(|s| s.is_empty() || s == "..");
    ok.then_some(path)
}

/// The file `cfg.daily_template` names: under the templates folder first, else under
/// the vault root.
pub fn daily_template_file(root: &Path, cfg: &VaultConfig) -> Option<PathBuf> {
    let name = cfg.daily_template.as_deref()?.trim_matches('/');
    [Path::new(&cfg.templates_dir), Path::new("")]
        .iter()
        .map(|dir| root.join(dir).join(name))
        .find(|p| inside(root, p).is_some_and(|c| c.is_file()))
}

/// The text of the daily template, when `cfg.daily_template` names a file that reads.
pub fn daily_template_source(root: &Path, cfg: &VaultConfig) -> Option<String> {
    let file = daily_template_file(root, cfg)?;
    read_in_vault(
        root,
        file.strip_prefix(root).ok()?.to_str()?,
        rnote_client::safe_fs::MAX_TEXT,
    )
    .ok()
}

/// A daily note that is not made yet.
#[derive(Debug, PartialEq, Eq)]
pub struct DailyNote {
    pub path: String,
    pub text: RenderedTemplate,
    /// `cfg.daily_template` names a file that cannot be read, so `text` is the plain heading.
    pub template_missing: bool,
}

/// Matches `path` against existing vault files case-insensitively. Returns the existing
/// file path if today's daily note is already there under another case (such as `Daily/`),
/// or reuses an existing folder's spelling so the engine never rejects a second spelling.
pub fn resolve_daily_case<'a>(files: impl IntoIterator<Item = &'a str>, path: &str) -> String {
    let mut folder_match = None;
    let folder = path
        .rsplit_once('/')
        .map(|(dir, rest)| (format!("{dir}/"), rest));
    for f in files {
        if f.eq_ignore_ascii_case(path) {
            return f.to_string();
        }
        if folder_match.is_none()
            && let Some((prefix, rest)) = &folder
            && let Some(existing_prefix) = f.get(..prefix.len())
            && existing_prefix.eq_ignore_ascii_case(prefix)
        {
            folder_match = Some(format!("{existing_prefix}{rest}"));
        }
    }
    folder_match.unwrap_or_else(|| path.to_string())
}

/// The path and first text of the daily note of `at`: the expanded daily template, or
/// `# <date>` when there is none. None when `daily_path` is none.
pub fn daily_note(
    root: &Path,
    cfg: &VaultConfig,
    at: &Stamp,
    vars: &BTreeMap<String, String>,
) -> Option<DailyNote> {
    let path = daily_path(cfg, at)?;
    let title = at.format(&cfg.daily_format);
    let ctx = at.context(&title, cfg.daily_dir.trim_matches('/'));
    let from_template = daily_template_source(root, cfg)
        .map(|src| render_with(&src, &ctx, &prompt_defaults(&src), vars));
    let template_missing = cfg.daily_template.is_some() && from_template.is_none();
    let text = from_template.unwrap_or_else(|| RenderedTemplate {
        text: format!("# {title}\n\n"),
        cursor: None,
    });
    Some(DailyNote {
        path,
        text,
        template_missing,
    })
}

/// The files of the templates folder, as vault paths, in byte order. Names that start
/// with a dot and folders of such names are left out.
pub fn template_files(root: &Path, cfg: &VaultConfig) -> Vec<String> {
    let base = cfg.templates_dir.trim_matches('/');
    let mut out = Vec::new();
    if inside(root, &root.join(base)).is_none() {
        return out;
    }
    let mut stack = vec![base.to_string()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&dir)) else {
            continue;
        };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let rel = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(rel),
                Ok(t) if t.is_file() && crate::vault::is_template_path(&rel) => out.push(rel),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// The prompts of `src`, each at its default.
pub fn prompt_defaults(src: &str) -> HashMap<String, String> {
    rnote_core::find_prompts(src)
        .into_iter()
        .map(|p| (p.name, p.default.unwrap_or_default()))
        .collect()
}

/// The names of `src` that are neither built in nor in `prompts`.
pub fn unknown_names(
    src: &str,
    ctx: &TemplateContext,
    prompts: &HashMap<String, String>,
) -> Vec<String> {
    let names = std::cell::RefCell::new(Vec::new());
    let _ = rnote_core::render_template(src, ctx, prompts, |name| {
        let mut list = names.borrow_mut();
        if !list.iter().any(|n| n == name) {
            list.push(name.to_string());
        }
        None
    });
    names.into_inner()
}

/// Expands `src` with the answers in `prompts`, then each unknown name from `vars`.
pub fn render_with(
    src: &str,
    ctx: &TemplateContext,
    prompts: &HashMap<String, String>,
    vars: &BTreeMap<String, String>,
) -> RenderedTemplate {
    rnote_core::render_template(src, ctx, prompts, |name| vars.get(name).cloned())
}

/// The first text of `.rnote/config.ts`.
pub const CONFIG_STARTER: &str = r#"import { block, config } from "rnote";

export default config(function* () {
  yield* block("hello", (source) => `Hello, ${source || "rnote"}`);
});
"#;

/// Makes `.rnote/config.ts` with `CONFIG_STARTER` when it is not there. Gives its path.
pub fn ensure_config(root: &Path) -> io::Result<PathBuf> {
    let outside = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            ".rnote/config.ts is outside the vault",
        )
    };
    let dir = root.join(".rnote");
    if dir.symlink_metadata().is_ok() && inside(root, &dir).is_none() {
        return Err(outside());
    }
    let path = dir.join("config.ts");
    if let Ok(meta) = path.symlink_metadata() {
        if meta.file_type().is_symlink() && inside(root, &path).is_none() {
            return Err(outside());
        }
        return Ok(path);
    }
    std::fs::create_dir_all(&dir)?;
    let canon_dir = inside(root, &dir).ok_or_else(outside)?;
    let disk = canon_dir.join("config.ts");
    std::fs::write(&disk, CONFIG_STARTER)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(src: &str, ctx: &TemplateContext) -> RenderedTemplate {
        render_with(src, ctx, &prompt_defaults(src), &BTreeMap::new())
    }

    fn at() -> Stamp {
        Stamp {
            year: 2026,
            month: 12,
            day: 20,
            hour: 9,
            min: 5,
            sec: 42,
        }
    }

    #[test]
    fn a_stamp_follows_the_local_offset() {
        let ms = 1_797_204_600_000;
        assert_eq!(
            Stamp::at(ms, 0).format("YYYY-MM-DD HH:mm"),
            "2026-12-13 23:30"
        );
        assert_eq!(
            Stamp::at(ms, 3600).format("YYYY-MM-DD HH:mm"),
            "2026-12-14 00:30"
        );
        assert_eq!(
            Stamp::at(ms, 3 * 3600).format("YYYY-MM-DD HH:mm"),
            "2026-12-14 02:30"
        );
    }

    #[test]
    fn a_uuid_has_the_v4_shape_and_differs_each_time() {
        let (a, b) = (new_uuid(), new_uuid());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[14], b'4');
        assert!(matches!(a.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
    }

    #[test]
    fn a_target_splits_at_the_first_hash() {
        assert_eq!(split_link("#Intro"), LinkJump::Here("#Intro".into()));
        assert_eq!(split_link("^abc"), LinkJump::Here("^abc".into()));
        assert_eq!(
            split_link("Note#Intro"),
            LinkJump::Note {
                note: "Note".into(),
                sub: Some("Intro".into())
            }
        );
        assert_eq!(
            split_link("Note#A#B"),
            LinkJump::Note {
                note: "Note".into(),
                sub: Some("A#B".into())
            }
        );
        assert_eq!(
            split_link("Note#^id"),
            LinkJump::Note {
                note: "Note".into(),
                sub: Some("^id".into())
            }
        );
        assert_eq!(
            split_link("Note"),
            LinkJump::Note {
                note: "Note".into(),
                sub: None
            }
        );
    }

    #[test]
    fn a_pasted_image_is_named_by_the_second() {
        assert_eq!(pasted_name(&at(), "png"), "Pasted image 20261220090542.png");
        assert_eq!(
            pasted_name(&at(), ".JPG"),
            "Pasted image 20261220090542.jpg"
        );
        assert_eq!(
            pasted_name(&at(), "../x"),
            "Pasted image 20261220090542.png"
        );
    }

    #[test]
    fn a_pasted_image_never_overwrites_one_in_the_same_second() {
        let d = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..3)
            .map(|i| store_pasted(d.path(), "attachments", &at(), "png", &[i]).unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "attachments/Pasted image 20261220090542.png",
                "attachments/Pasted image 20261220090542-1.png",
                "attachments/Pasted image 20261220090542-2.png",
            ]
        );
        let first = std::fs::read(d.path().join(&names[0])).unwrap();
        assert_eq!(first, [0]);
    }

    #[test]
    fn a_dropped_file_outside_the_vault_is_copied_and_one_inside_is_linked() {
        let vault = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(vault.path().join("img")).unwrap();
        std::fs::write(vault.path().join("img/in.png"), b"in").unwrap();
        std::fs::write(other.path().join("out.png"), b"out").unwrap();
        std::fs::create_dir(other.path().join("folder")).unwrap();
        let paths = vec![
            vault.path().join("img/in.png"),
            other.path().join("out.png"),
            other.path().join("out.png"),
            other.path().join("folder"),
            other.path().join("missing.png"),
        ];
        let (embeds, errors) = store_dropped(vault.path(), "attachments", &paths);
        assert!(errors.is_empty());
        assert_eq!(
            embeds,
            [
                "![[img/in.png]]",
                "![[attachments/out.png]]",
                "![[attachments/out-1.png]]"
            ]
        );
        let copied = vault.path().join("attachments/out-1.png");
        assert_eq!(std::fs::read(copied).unwrap(), b"out");
    }

    #[test]
    fn a_dropped_file_never_embeds_as_a_root_file_of_the_same_name() {
        let vault = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(vault.path().join("pic.png"), b"root").unwrap();
        std::fs::write(other.path().join("pic.png"), b"new").unwrap();
        let (embeds, errors) =
            store_dropped(vault.path(), "attachments", &[other.path().join("pic.png")]);
        assert!(errors.is_empty());
        assert_eq!(embeds, ["![[attachments/pic.png]]"]);
        assert_eq!(
            std::fs::read(vault.path().join("pic.png")).unwrap(),
            b"root"
        );
    }

    #[test]
    fn file_names_that_break_wiki_links_are_sanitized_before_embedding() {
        assert_eq!(sanitize_name("a#b^c[d]e|f\\g.png"), "a-b-c-d-e-f-g.png");
        assert_eq!(sanitize_name("#.png"), "-.png");
        assert_eq!(sanitize_name(""), "file");
        let vault = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let src = other.path().join("my#pic[1]|x.png");
        std::fs::write(&src, b"x").unwrap();
        let (embeds, errors) = store_dropped(vault.path(), "attachments", &[src]);
        assert!(errors.is_empty());
        assert_eq!(embeds, ["![[attachments/my-pic-1--x.png]]"]);
        assert!(vault.path().join("attachments/my-pic-1--x.png").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_attachments_folder_never_takes_a_file_out_of_the_vault() {
        let vault = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), vault.path().join("attachments")).unwrap();
        let err = store_pasted(vault.path(), "attachments", &at(), "png", b"x").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let src_dir = tempfile::tempdir().unwrap();
        let src = src_dir.path().join("a.png");
        std::fs::write(&src, b"x").unwrap();
        let (embeds, errors) = store_dropped(vault.path(), "attachments", &[src]);
        assert!(embeds.is_empty());
        assert_eq!(errors.len(), 1);
        assert!(files(outside.path()).is_empty());
    }

    fn files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn an_attachments_folder_that_leaves_the_vault_is_refused() {
        let vault = tempfile::tempdir().unwrap();
        let err = store_pasted(vault.path(), "../x", &at(), "png", b"x").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_copy_leaves_no_empty_attachment_behind() {
        let vault = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let src = other.path().join("a.png");
        std::fs::write(&src, b"x").unwrap();
        let mut perm = std::fs::metadata(&src).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o000);
        std::fs::set_permissions(&src, perm).unwrap();
        if File::open(&src).is_ok() {
            return;
        }
        let (embeds, errors) = store_dropped(vault.path(), "attachments", &[src]);
        assert!(embeds.is_empty());
        assert_eq!(errors.len(), 1);
        assert!(files(&vault.path().join("attachments")).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_template_or_templates_folder_is_not_read() {
        let vault = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("day.md"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.path(), vault.path().join("templates")).unwrap();
        let cfg = VaultConfig {
            daily_template: Some("day.md".into()),
            ..VaultConfig::default()
        };
        assert_eq!(daily_template_file(vault.path(), &cfg), None);
        assert!(template_files(vault.path(), &cfg).is_empty());
        assert!(read_in_vault(vault.path(), "templates/day.md", 1024).is_err());
    }

    #[test]
    fn the_daily_path_follows_the_config() {
        let mut cfg = VaultConfig::default();
        assert_eq!(
            daily_path(&cfg, &at()).as_deref(),
            Some("daily/2026-12-20.md")
        );
        cfg.daily_dir = "journal/days".into();
        cfg.daily_format = "YYYY/MM/DD".into();
        assert_eq!(
            daily_path(&cfg, &at()).as_deref(),
            Some("journal/days/2026/12/20.md")
        );
        cfg.daily_format = "../x".into();
        assert_eq!(daily_path(&cfg, &at()), None);
        cfg.daily_format = "".into();
        assert_eq!(daily_path(&cfg, &at()), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_template_link_inside_the_vault_keeps_the_read_limit() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir(root.join("templates")).unwrap();
        std::fs::write(root.join("note.md"), "inside").unwrap();
        std::os::unix::fs::symlink("../note.md", root.join("templates/day.md")).unwrap();
        let cfg = VaultConfig {
            daily_template: Some("day.md".into()),
            ..Default::default()
        };
        assert_eq!(daily_template_source(root, &cfg).as_deref(), Some("inside"));
        assert_eq!(
            read_in_vault(root, "templates/day.md", 6).unwrap(),
            "inside"
        );
        assert_eq!(
            read_in_vault(root, "templates/day.md", 5)
                .unwrap_err()
                .kind(),
            io::ErrorKind::FileTooLarge
        );
    }

    #[test]
    fn an_oversized_daily_template_is_unavailable() {
        let d = tempfile::tempdir().unwrap();
        File::create(d.path().join("day.md"))
            .unwrap()
            .set_len((64 << 20) + 1)
            .unwrap();
        let cfg = VaultConfig {
            daily_template: Some("day.md".into()),
            ..Default::default()
        };
        assert!(daily_template_source(d.path(), &cfg).is_none());
    }

    #[test]
    fn the_daily_template_is_found_under_templates_then_the_root() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = VaultConfig {
            daily_template: Some("day.md".into()),
            ..VaultConfig::default()
        };
        assert_eq!(daily_template_file(d.path(), &cfg), None);
        std::fs::write(d.path().join("day.md"), "root").unwrap();
        assert_eq!(
            daily_template_file(d.path(), &cfg),
            Some(d.path().join("day.md"))
        );
        std::fs::create_dir(d.path().join("templates")).unwrap();
        std::fs::write(d.path().join("templates/day.md"), "tpl").unwrap();
        assert_eq!(
            daily_template_file(d.path(), &cfg),
            Some(d.path().join("templates/day.md"))
        );
        cfg.daily_template = None;
        assert_eq!(daily_template_file(d.path(), &cfg), None);
    }

    #[test]
    fn a_new_daily_note_is_its_heading_or_the_rendered_template() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = VaultConfig::default();
        let plain = daily_note(d.path(), &cfg, &at(), &BTreeMap::new()).unwrap();
        assert_eq!(plain.path, "daily/2026-12-20.md");
        assert_eq!(plain.text.text, "# 2026-12-20\n\n");
        assert_eq!(plain.text.cursor, None);
        assert!(!plain.template_missing);

        cfg.daily_template = Some("day.md".into());
        let missing = daily_note(d.path(), &cfg, &at(), &BTreeMap::new()).unwrap();
        assert_eq!(missing.text.text, "# 2026-12-20\n\n");
        assert!(missing.template_missing);

        std::fs::create_dir(d.path().join("templates")).unwrap();
        std::fs::write(
            d.path().join("templates/day.md"),
            "# {{title}}\n\n## Plan\n{{cursor}}\n",
        )
        .unwrap();
        let made = daily_note(d.path(), &cfg, &at(), &BTreeMap::new()).unwrap();
        assert_eq!(made.text.text, "# 2026-12-20\n\n## Plan\n\n");
        assert_eq!(made.text.cursor, Some("# 2026-12-20\n\n## Plan\n".len()));
        assert!(!made.template_missing);

        cfg.daily_format = "../x".into();
        assert_eq!(daily_note(d.path(), &cfg, &at(), &BTreeMap::new()), None);
    }

    #[test]
    fn templates_are_the_files_of_plain_text_that_are_not_hidden() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("templates");
        std::fs::create_dir_all(t.join("sub")).unwrap();
        std::fs::create_dir_all(t.join(".git")).unwrap();
        for f in [
            "a.md", "b.typ", "c.tex", "sub/d.py", ".hidden", ".git/x", "e.md.enc", "f.rboard",
        ] {
            std::fs::write(t.join(f), "").unwrap();
        }
        assert_eq!(
            template_files(d.path(), &VaultConfig::default()),
            [
                "templates/a.md",
                "templates/b.typ",
                "templates/c.tex",
                "templates/sub/d.py"
            ]
        );
    }

    #[test]
    fn a_daily_template_renders_with_the_date_a_title_and_a_cursor() {
        let ctx = at().context("2026-12-20", "daily");
        let out = render(
            "# {{title}}\n{{date:YYYY/MM}} {{date}} in {{folder}}\n{{?who:me}}\n{{cursor}}\n",
            &ctx,
        );
        assert_eq!(
            out.text,
            "# 2026-12-20\n2026/12 2026-12-20 in daily\nme\n\n"
        );
        assert_eq!(out.cursor, Some(out.text.len() - 1));
    }

    #[test]
    fn typed_answers_replace_the_prompt_defaults() {
        let ctx = at().context("t", "");
        let src = "{{?reviewer:alice}} {{?reviewer}} {{?team}}";
        assert_eq!(render(src, &ctx).text, "alice alice ");
        let answers = HashMap::from([
            ("reviewer".to_string(), "bob".to_string()),
            ("team".to_string(), "red".to_string()),
        ]);
        assert_eq!(
            render_with(src, &ctx, &answers, &BTreeMap::new()).text,
            "bob bob red"
        );
    }

    #[test]
    fn a_new_config_gets_the_starter_and_an_old_one_stays() {
        let d = tempfile::tempdir().unwrap();
        let path = ensure_config(d.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), CONFIG_STARTER);
        std::fs::write(&path, "export default {};\n").unwrap();
        ensure_config(d.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "export default {};\n"
        );
    }

    #[test]
    fn resolve_daily_case_reuses_existing_folder_and_file_spelling() {
        let files = ["Daily/2026-12-19.md", "Notes/a.md"];
        assert_eq!(
            resolve_daily_case(files, "daily/2026-12-20.md"),
            "Daily/2026-12-20.md"
        );
        let with_today = ["Daily/2026-12-20.md"];
        assert_eq!(
            resolve_daily_case(with_today, "daily/2026-12-20.md"),
            "Daily/2026-12-20.md"
        );
        assert_eq!(
            resolve_daily_case(files, "journal/2026-12-20.md"),
            "journal/2026-12-20.md"
        );
    }

    #[cfg(unix)]
    #[test]
    fn nested_symlink_attachments_dir_does_not_create_folder_outside_vault() {
        let vault = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), vault.path().join("link")).unwrap();
        let err = store_pasted(vault.path(), "link/new", &at(), "png", b"abc").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            !outside.path().join("new").exists(),
            "nested dir must not be created outside the vault"
        );
    }
}
