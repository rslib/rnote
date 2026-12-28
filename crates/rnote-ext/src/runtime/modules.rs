//! The files that a script can import, and how QuickJS finds and loads them.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(unix)]
use rnote_client::safe_fs::openat_nofollow;
use rnote_client::script::ExtError;
use rnote_core::Hash;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{Ctx, Module};

use super::{
    LIB_ROOT, MAX_MODULE_BYTES, MOD_PREFIX, ModuleRoot, SKINS_ROOT, VIRTUAL_EFFECT, VIRTUAL_RNOTE,
    VIRTUAL_SKIN, VIRTUAL_SKINS,
};
use crate::ts::strip_typescript_module;

const MARKS_MODULE: &str = include_str!("../../assets/marks.mjs");
const STATE_MODULE: &str = include_str!("../../assets/state.mjs");
const SKIN_MODULE: &str = include_str!("../../assets/skin.mjs");
/// The modules that only the SDK itself imports start with this.
const INTERNAL_PREFIX: &str = "rnote:";
const MARKS: &str = "rnote:marks";
const STATE: &str = "rnote:state";
const SKIN: &str = "rnote:skin";
const LIB_PREFIX: &str = "lib/";

/// The files that the user's own scripts import, as the last load saw them.
#[derive(Default)]
pub(crate) struct OwnFiles {
    files: Mutex<BTreeMap<(PathBuf, PathBuf), Option<Hash>>>,
    /// A text of them can hold a password.
    private: AtomicBool,
}

impl OwnFiles {
    /// The import `rel` took `found`. The better names for it can come later.
    pub(super) fn look(&self, dir: &Path, rel: &str, found: Option<&Path>) {
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        for name in module_candidates(rel).unwrap_or_default() {
            if found == Some(name.as_path()) {
                // A file that loads once is found again by each import.
                files.entry((dir.into(), name)).or_default();
                return;
            }
            files.insert((dir.into(), name), None);
        }
    }

    /// The user's own script `text` runs in this load.
    pub(super) fn runs(&self, text: &str) {
        let text = text.to_lowercase();
        // The first word finds a password that has a typo in its name.
        if text.contains("encryption") || text.contains("password") {
            self.private.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn is_private(&self) -> bool {
        self.private.load(Ordering::Relaxed)
    }

    pub(super) fn read(&self, dir: &Path, rel: &Path, text: &str) {
        self.runs(text);
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        let text = rnote_core::hash(text.as_bytes());
        files.insert((dir.into(), rel.into()), Some(text));
    }

    /// True when a load now would read something else.
    pub(crate) fn changed(&self) -> bool {
        let files = self.files.lock().unwrap_or_else(|e| e.into_inner()).clone();
        files.iter().any(|((dir, rel), old)| {
            let file = open_first(dir, &rel.to_string_lossy(), vec![rel.clone()]).ok();
            let text = file.and_then(|(rel, file)| read_module_handle(file, &rel).ok());
            text.map(|text| rnote_core::hash(text.as_bytes())) != *old
        })
    }
}

/// Names each module by the file that is found, so its own imports start from the right folder.
pub(crate) struct ModResolver {
    pub(crate) roots: Arc<HashMap<String, ModuleRoot>>,
}

impl Resolver for ModResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        let of_skins = base == VIRTUAL_SKINS && name.starts_with(MOD_PREFIX);
        if of_skins || [VIRTUAL_EFFECT, VIRTUAL_RNOTE, VIRTUAL_SKIN, VIRTUAL_SKINS].contains(&name)
        {
            return Ok(name.to_string());
        }
        if name.starts_with(INTERNAL_PREFIX)
            && ([VIRTUAL_RNOTE, VIRTUAL_SKIN].contains(&base) || !base.starts_with(MOD_PREFIX))
        {
            return Ok(name.to_string());
        }
        let in_lib = name.strip_prefix(LIB_PREFIX);
        if in_lib.is_some() || name.starts_with("./") || name.starts_with("../") {
            let rest = base
                .strip_prefix(MOD_PREFIX)
                .ok_or_else(|| rquickjs::Error::new_resolving(base, name))?;
            let (root_id, rel_base) = rest
                .split_once('/')
                .ok_or_else(|| rquickjs::Error::new_resolving(base, name))?;
            let from = root_id;
            let (root_id, base_dir) = match (in_lib, rel_base.rsplit_once('/')) {
                (Some(_), _) => (LIB_ROOT, ""),
                (None, Some((dir, _))) => (root_id, dir),
                (None, None) => (root_id, ""),
            };
            // The scripts of a vault may only run once `cmd` asks for each command.
            if in_lib.is_some() && self.roots.get(from).is_some_and(|r| r.own.is_some()) {
                return Err(rquickjs::Error::new_resolving_message(
                    base,
                    name,
                    "your own scripts cannot import 'lib/', which is a folder of the vault",
                ));
            }
            let mut segments: Vec<&str> = if base_dir.is_empty() {
                Vec::new()
            } else {
                base_dir.split('/').collect()
            };
            for part in in_lib.unwrap_or(name).split('/') {
                match part {
                    "" | "." => {}
                    ".." => {
                        return Err(rquickjs::Error::new_resolving_message(
                            base,
                            name,
                            "parent directory imports ('..') are not allowed",
                        ));
                    }
                    seg => segments.push(seg),
                }
            }
            if name.ends_with('/') || name.ends_with("/.") {
                segments.push("");
            }
            let rel = segments.join("/");
            // The loader says why a file cannot be read.
            let found = self.roots.get(root_id).and_then(|root| root.find(&rel));
            Ok(format!(
                "{MOD_PREFIX}{root_id}/{}",
                found.as_deref().unwrap_or(&rel)
            ))
        } else {
            Err(rquickjs::Error::new_resolving_message(
                base,
                name,
                "only 'effect', 'rnote', 'rnote/skin', 'rnote/skins', 'lib/' and relative './' imports are allowed",
            ))
        }
    }
}

pub(crate) struct ModLoader {
    pub(crate) roots: Arc<HashMap<String, ModuleRoot>>,
    /// The name and the code of each module of the app itself.
    pub(crate) sdk: Vec<(&'static str, &'static str)>,
    /// Set before the first script of the vault, as `cmd` asks for each command from then on.
    pub(crate) mixed: Arc<AtomicBool>,
}

impl Loader for ModLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, rquickjs::module::Declared>> {
        if name == MARKS {
            return Module::declare(ctx.clone(), name, MARKS_MODULE);
        }
        if name == STATE {
            return Module::declare(ctx.clone(), name, STATE_MODULE);
        }
        if name == SKIN {
            return Module::declare(ctx.clone(), name, SKIN_MODULE);
        }
        if let Some((_, code)) = self.sdk.iter().find(|(sdk, _)| *sdk == name) {
            return Module::declare(ctx.clone(), name, *code);
        }
        let rest = name
            .strip_prefix(MOD_PREFIX)
            .ok_or_else(|| rquickjs::Error::new_loading(name))?;
        let (root_id, rel) = rest
            .split_once('/')
            .ok_or_else(|| rquickjs::Error::new_loading(name))?;
        let root = self.roots.get(root_id).ok_or_else(|| {
            let why = if root_id == LIB_ROOT {
                "the scripts of this vault are not allowed yet, or it has no .rnote/lib"
            } else {
                "relative imports require a vault config directory"
            };
            rquickjs::Error::new_loading_message(name, why)
        })?;
        let is_of_vault = root.own.is_none() && root_id != SKINS_ROOT;
        if is_of_vault && !self.mixed.load(Ordering::Acquire) {
            let why = "a script of the vault cannot load here";
            return Err(rquickjs::Error::new_loading_message(name, why));
        }
        let (target, source) = root.read(rel).map_err(|e| {
            let message = match e {
                ExtError::NotFound(why) => {
                    format!("{why} (write each folder and file name as it is on the disk)")
                }
                other => other.to_string(),
            };
            rquickjs::Error::new_loading_message(name, message)
        })?;
        let is_ts = target.extension().is_some_and(|ext| {
            ["ts", "mts", "tsx"]
                .iter()
                .any(|end| ext.eq_ignore_ascii_case(end))
        });
        let code = if is_ts {
            strip_typescript_module(&source)
        } else {
            source
        };
        Module::declare(ctx.clone(), name, code)
    }
}

pub(super) fn read_module_handle(file: std::fs::File, label: &Path) -> Result<String, ExtError> {
    let mut bytes = Vec::new();
    file.take((MAX_MODULE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| ExtError::Io(format!("failed to read {}: {e}", label.display())))?;
    if bytes.len() > MAX_MODULE_BYTES {
        return Err(ExtError::Io(format!(
            "module exceeds maximum size limit ({MAX_MODULE_BYTES} bytes): {}",
            label.display()
        )));
    }
    String::from_utf8(bytes).map_err(|e| ExtError::Io(format!("module is not valid UTF-8: {e}")))
}

pub(super) fn is_js_module_name(name: &str) -> bool {
    matches!(
        Path::new(name).extension().and_then(|s| s.to_str()),
        Some("js" | "mjs")
    )
}

/// The paths that the import `rel` can mean, best first.
pub(super) fn module_candidates(rel: &str) -> Result<Vec<PathBuf>, ExtError> {
    if rel.contains('\0') {
        return Err(ExtError::Security(
            "module path contains a null byte".into(),
        ));
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(ExtError::Security(format!(
            "disallowed module import path: {rel}"
        )));
    }

    let scripts =
        |base: &Path| ["ts", "mts", "mjs", "js"].map(|ext| base.with_added_extension(ext));
    let mut candidates = Vec::new();
    if !rel.is_empty() && !rel.ends_with('/') {
        candidates.push(rel_path.to_path_buf());
        if matches!(
            rel_path.extension().and_then(|s| s.to_str()),
            Some("ts" | "mts" | "tsx" | "mjs" | "js")
        ) {
            return Ok(candidates);
        }
        candidates.extend(scripts(rel_path));
    }
    candidates.extend(scripts(&rel_path.join("index")));
    Ok(candidates)
}

pub(crate) fn matches_disk_case(base_dir: &Path, candidate: &Path) -> Result<bool, ExtError> {
    let mut dir = base_dir.to_path_buf();
    for part in candidate {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => {
                let why = format!("failed to list {}: {e}", dir.display());
                return Err(ExtError::Io(why));
            }
        };
        if !entries.flatten().any(|entry| entry.file_name() == part) {
            return Ok(false);
        }
        dir.push(part);
    }
    Ok(true)
}

pub(super) fn open_safe_module_file(
    base_dir: &Path,
    rel: &str,
) -> Result<(PathBuf, std::fs::File), ExtError> {
    open_first(base_dir, rel, module_candidates(rel)?)
}

/// Opens the file `rel` with exactly this name.
pub(super) fn open_file(base_dir: &Path, rel: &str) -> Result<(PathBuf, std::fs::File), ExtError> {
    module_candidates(rel)?;
    open_first(base_dir, rel, vec![rel.into()])
}

/// Opens the first of `candidates` that is a file. `rel` is for the errors.
fn open_first(
    base_dir: &Path,
    rel: &str,
    candidates: Vec<PathBuf>,
) -> Result<(PathBuf, std::fs::File), ExtError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let root_file = std::fs::File::open(base_dir)
            .map_err(|e| ExtError::Io(format!("invalid base directory: {e}")))?;
        let root_fd = OwnedFd::from(root_file);

        for candidate in candidates {
            let parts: Vec<&std::ffi::OsStr> = candidate
                .components()
                .filter_map(|c| match c {
                    Component::Normal(p) => Some(p),
                    _ => None,
                })
                .collect();
            if parts.is_empty() {
                continue;
            }
            let mut cur_dir: Option<OwnedFd> = None;
            let mut missing = false;
            for (idx, part) in parts.iter().enumerate() {
                let dir_ref = cur_dir.as_ref().unwrap_or(&root_fd);
                let is_last = idx + 1 == parts.len();
                let flags = if is_last {
                    libc::O_RDONLY | libc::O_NONBLOCK
                } else {
                    libc::O_RDONLY | libc::O_DIRECTORY
                };
                match openat_nofollow(dir_ref, part.as_bytes(), flags, 0) {
                    Ok(fd) => {
                        if is_last {
                            let file = std::fs::File::from(fd);
                            let meta = file
                                .metadata()
                                .map_err(|e| ExtError::Io(format!("failed to stat {rel}: {e}")))?;
                            if meta.is_file() && matches_disk_case(base_dir, &candidate)? {
                                return Ok((candidate, file));
                            }
                            missing = true;
                            break;
                        }
                        cur_dir = Some(fd);
                    }
                    Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                        return Err(ExtError::Security(format!(
                            "symlinked module imports are not allowed: {rel}"
                        )));
                    }
                    Err(err)
                        if err.kind() == std::io::ErrorKind::NotFound
                            || err.raw_os_error() == Some(libc::ENOTDIR) =>
                    {
                        missing = true;
                        break;
                    }
                    Err(err) => {
                        return Err(ExtError::Io(format!("failed to open {rel}: {err}")));
                    }
                }
            }
            if missing {
                continue;
            }
        }
        Err(ExtError::NotFound(format!("module not found: {rel}")))
    }

    #[cfg(not(unix))]
    {
        let canonical_base = base_dir
            .canonicalize()
            .map_err(|e| ExtError::Io(format!("invalid base directory: {e}")))?;
        for candidate in candidates {
            let mut cursor = canonical_base.clone();
            let mut exists = true;
            for comp in candidate.components() {
                cursor.push(comp);
                match std::fs::symlink_metadata(&cursor) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return Err(ExtError::Security(format!(
                                "symlinked module imports are not allowed: {rel}"
                            )));
                        }
                    }
                    Err(_) => {
                        exists = false;
                        break;
                    }
                }
            }
            if !exists || !cursor.is_file() || !matches_disk_case(&canonical_base, &candidate)? {
                continue;
            }
            let canonical = cursor
                .canonicalize()
                .map_err(|e| ExtError::Io(format!("failed to resolve {rel}: {e}")))?;
            if !canonical.starts_with(&canonical_base) {
                return Err(ExtError::Security(format!(
                    "module import escapes base directory: {rel}"
                )));
            }
            let file = std::fs::File::open(&canonical).map_err(|e| {
                ExtError::Io(format!("failed to open {}: {e}", canonical.display()))
            })?;
            return Ok((candidate, file));
        }
        Err(ExtError::NotFound(format!("module not found: {rel}")))
    }
}
