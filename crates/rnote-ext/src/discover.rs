//! Finds the scripts of a vault and of the user.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use rnote_client::safe_fs::{
    RNOTE_DIR, is_symlink_in_dir, open_rnote_dir_nofollow, openat_nofollow,
    read_file_capped_in_dir, read_nested_file_capped_in_dir, read_regular_file_capped,
    write_file_atomic_in_dir,
};
use rnote_client::script::{ExtError, validate_vault_path};
use rnote_core::Hash;
use serde::Deserialize;

use crate::runtime::{ModuleFiles, ModuleSource, RNOTE_DTS};

pub(crate) const EXTENSIONS_DIR: &str = "extensions";
const EXT_CONFIG_FILE: &str = "config.ts";
pub(crate) const MANIFEST_FILE: &str = "manifest.json";
pub(crate) const RNOTE_DTS_FILE: &str = "rnote.d.ts";
pub(crate) const TSCONFIG_FILE: &str = "tsconfig.json";
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_MODULE_BYTES: usize = 1024 * 1024;
const MAX_VAULT_SCRIPTS: usize = 1000;
const MAX_VAULT_SCRIPT_BYTES: usize = 16 * 1024 * 1024;
const LIB_DIR: &str = "lib";
const EXT_SCRIPT_EXTS: &[&str] = &["ts", "mts", "mjs", "js"];
const DEFAULT_TSCONFIG_JSON: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "noEmit": true,
    "strict": true,
    "paths": {
      "rnote": ["./rnote.d.ts"],
      "lib/*": ["./lib/*"]
    }
  },
  "include": ["./**/*.ts", "./**/*.mts"]
}
"#;

/// Extension modules discovered across global and vault directories in override order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredExtensions {
    pub modules: Vec<ModuleSource>,
    /// The hash of `scripts`.
    pub vault_code: Option<Hash>,
    /// Every script in `.rnote`, when the vault has an extension or a file in `lib`.
    pub scripts: Option<Arc<ModuleFiles>>,
    /// How many of `modules` are the user's own, not the vault's. They come first.
    pub global: usize,
    /// Covers all text of the vault's scripts, but not what the user's own ones import.
    pub fingerprint: u64,
    pub has_vault_ext: bool,
}

impl DiscoveredExtensions {
    /// Leaves out the vault's own scripts.
    pub fn hold_vault_code(&mut self) {
        self.modules.truncate(self.global);
        self.scripts = None;
        self.fingerprint = fingerprint_modules(&self.modules, None);
    }
}

/// False when neither the vault nor the user has a script. It reads no file, so a `true` can
/// still find nothing to load.
pub fn may_have_scripts(root: &Path, global_dir: Option<&Path>) -> bool {
    let vault = root.join(RNOTE_DIR);
    let mut dirs = [Some(vault.as_path()), global_dir].into_iter().flatten();
    dirs.any(|dir| {
        // What cannot be read counts, so the load tells why.
        let names = sorted_dir_names(&dir.join(EXTENSIONS_DIR));
        fs::symlink_metadata(dir.join(EXT_CONFIG_FILE)).is_ok()
            || names.map_or(true, |names| names.iter().any(|n| !n.starts_with('.')))
    })
}

#[derive(Debug, Deserialize)]
struct ExtManifestFile {
    entry: Option<String>,
    enabled: Option<bool>,
}

pub(crate) fn is_ext_script_name(name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".d.ts") || lower.ends_with(".d.mts") {
        return false;
    }
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            EXT_SCRIPT_EXTS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn sorted_dir_names(dir: &Path) -> Result<Vec<String>, ExtError> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };
    let mut names = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| ExtError::Io(e.to_string()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        names.push(name);
    }
    names.sort();
    Ok(names)
}

fn parse_manifest(bytes: &[u8], display: &str) -> Result<ExtManifestFile, ExtError> {
    serde_json::from_slice(bytes).map_err(|e| ExtError::Io(format!("invalid {display}: {e}")))
}

fn decode_utf8(bytes: Vec<u8>, display: &str) -> Result<String, ExtError> {
    String::from_utf8(bytes).map_err(|e| ExtError::Io(format!("invalid UTF-8 in {display}: {e}")))
}

fn resolve_manifest_entry(
    manifest: Option<ExtManifestFile>,
) -> Result<(bool, Option<String>), ExtError> {
    let Some(manifest) = manifest else {
        return Ok((true, None));
    };
    if manifest.enabled == Some(false) {
        return Ok((false, None));
    }
    if let Some(entry) = manifest.entry {
        validate_vault_path(&entry)?;
        return Ok((true, Some(entry)));
    }
    Ok((true, None))
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn fingerprint_modules(modules: &[ModuleSource], vault_code: Option<&Hash>) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    if let Some(code) = vault_code {
        fnv1a_update(&mut hash, code.to_string().as_bytes());
    }
    fnv1a_update(&mut hash, &(modules.len() as u64).to_le_bytes());
    for m in modules {
        fnv1a_update(&mut hash, &(m.name.len() as u64).to_le_bytes());
        fnv1a_update(&mut hash, m.name.as_bytes());
        let base = m
            .base_dir
            .as_ref()
            .map(|p| p.as_os_str().as_encoded_bytes())
            .unwrap_or_default();
        fnv1a_update(&mut hash, &(base.len() as u64).to_le_bytes());
        fnv1a_update(&mut hash, base);
        fnv1a_update(&mut hash, &(m.source.len() as u64).to_le_bytes());
        fnv1a_update(&mut hash, m.source.as_bytes());
    }
    hash
}

fn discover_global_dir(global_dir: &Path, out: &mut Vec<ModuleSource>) -> Result<(), ExtError> {
    let ext_dir = global_dir.join(EXTENSIONS_DIR);
    for name in sorted_dir_names(&ext_dir)? {
        if name.starts_with('.') {
            continue;
        }
        let path = ext_dir.join(&name);
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            if !is_ext_script_name(&name) {
                continue;
            }
            let display = format!("global:{EXTENSIONS_DIR}/{name}");
            if let Some(bytes) = read_regular_file_capped(&path, &display, MAX_MODULE_BYTES)? {
                out.push(ModuleSource {
                    name,
                    source: decode_utf8(bytes, &display)?,
                    base_dir: Some(ext_dir.clone()),
                    files: None,
                });
            }
        } else if meta.is_dir() {
            let manifest_path = path.join(MANIFEST_FILE);
            let manifest_display = format!("global:{EXTENSIONS_DIR}/{name}/{MANIFEST_FILE}");
            let manifest =
                read_regular_file_capped(&manifest_path, &manifest_display, MAX_MANIFEST_BYTES)?
                    .map(|b| parse_manifest(&b, &manifest_display))
                    .transpose()?;
            let (enabled, explicit_entry) = resolve_manifest_entry(manifest)?;
            if !enabled {
                continue;
            }
            let candidates: Vec<&str> = match explicit_entry.as_deref() {
                Some(entry) => vec![entry],
                None => vec!["index.ts", "index.js"],
            };
            for entry in candidates {
                let entry_path = path.join(entry);
                let display = format!("global:{EXTENSIONS_DIR}/{name}/{entry}");
                if let Some(bytes) =
                    read_regular_file_capped(&entry_path, &display, MAX_MODULE_BYTES)?
                {
                    out.push(ModuleSource {
                        name: entry.to_string(),
                        source: decode_utf8(bytes, &display)?,
                        base_dir: Some(path),
                        files: None,
                    });
                    break;
                }
            }
        }
    }

    let config_path = global_dir.join(EXT_CONFIG_FILE);
    let config_display = format!("global:{EXT_CONFIG_FILE}");
    if let Some(bytes) = read_regular_file_capped(&config_path, &config_display, MAX_MODULE_BYTES)?
    {
        let source = decode_utf8(bytes, &config_display)?;
        out.push(ModuleSource {
            name: EXT_CONFIG_FILE.into(),
            source,
            base_dir: Some(global_dir.to_path_buf()),
            files: None,
        });
    }
    Ok(())
}

#[cfg(unix)]
fn discover_vault_dir(vault_root: &Path, out: &mut Vec<ModuleSource>) -> Result<bool, ExtError> {
    let Some(rnote_fd) = open_rnote_dir_nofollow(vault_root, false)? else {
        return Ok(false);
    };
    let rnote_path = vault_root.join(RNOTE_DIR);
    let mut found = false;

    let ext_fd = match openat_nofollow(
        &rnote_fd,
        EXTENSIONS_DIR,
        libc::O_RDONLY | libc::O_DIRECTORY,
        0,
    ) {
        Ok(fd) => Some(fd),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            return Err(ExtError::Security(format!(
                "refusing non-directory or symlink {RNOTE_DIR}/{EXTENSIONS_DIR}"
            )));
        }
        Err(err) => return Err(ExtError::Io(err.to_string())),
    };

    if let Some(ext_fd) = ext_fd {
        let ext_dir = rnote_path.join(EXTENSIONS_DIR);
        for name in sorted_dir_names(&ext_dir)? {
            if name.starts_with('.') {
                continue;
            }
            if is_symlink_in_dir(&ext_fd, &name).map_err(|e| ExtError::Io(e.to_string()))? {
                return Err(ExtError::Security(format!(
                    "refusing symlink {RNOTE_DIR}/{EXTENSIONS_DIR}/{name}"
                )));
            }
            let entry_path = ext_dir.join(&name);
            let meta = match fs::symlink_metadata(&entry_path) {
                Ok(m) => m,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
            if meta.is_file() {
                if !is_ext_script_name(&name) {
                    continue;
                }
                let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}");
                if let Some(bytes) =
                    read_file_capped_in_dir(&ext_fd, &name, &display, MAX_MODULE_BYTES)?
                {
                    out.push(ModuleSource {
                        name,
                        source: decode_utf8(bytes, &display)?,
                        base_dir: Some(ext_dir.clone()),
                        files: None,
                    });
                    found = true;
                }
            } else if meta.is_dir() {
                let plugin_fd = match openat_nofollow(
                    &ext_fd,
                    &name,
                    libc::O_RDONLY | libc::O_DIRECTORY,
                    0,
                ) {
                    Ok(fd) => fd,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
                        return Err(ExtError::Security(format!(
                            "refusing symlink or non-directory {RNOTE_DIR}/{EXTENSIONS_DIR}/{name}"
                        )));
                    }
                    Err(err) => return Err(ExtError::Io(err.to_string())),
                };
                let manifest_display =
                    format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{MANIFEST_FILE}");
                let manifest = read_file_capped_in_dir(
                    &plugin_fd,
                    MANIFEST_FILE,
                    &manifest_display,
                    MAX_MANIFEST_BYTES,
                )?
                .map(|b| parse_manifest(&b, &manifest_display))
                .transpose()?;
                let (enabled, explicit_entry) = resolve_manifest_entry(manifest)?;
                if !enabled {
                    continue;
                }
                let candidates: Vec<&str> = match explicit_entry.as_deref() {
                    Some(entry) => vec![entry],
                    None => vec!["index.ts", "index.js"],
                };
                for entry in candidates {
                    let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{entry}");
                    let bytes = if entry.contains('/') {
                        read_nested_file_capped_in_dir(
                            &plugin_fd,
                            entry,
                            &display,
                            MAX_MODULE_BYTES,
                        )?
                    } else {
                        read_file_capped_in_dir(&plugin_fd, entry, &display, MAX_MODULE_BYTES)?
                    };
                    if let Some(bytes) = bytes {
                        out.push(ModuleSource {
                            name: entry.to_string(),
                            source: decode_utf8(bytes, &display)?,
                            base_dir: Some(entry_path),
                            files: None,
                        });
                        found = true;
                        break;
                    }
                }
            }
        }
    }

    let config_display = format!("{RNOTE_DIR}/{EXT_CONFIG_FILE}");
    if let Some(bytes) = read_file_capped_in_dir(
        &rnote_fd,
        EXT_CONFIG_FILE,
        &config_display,
        MAX_MODULE_BYTES,
    )? {
        let source = decode_utf8(bytes, &config_display)?;
        out.push(ModuleSource {
            name: EXT_CONFIG_FILE.into(),
            source,
            base_dir: Some(rnote_path),
            files: None,
        });
        found = true;
    }
    Ok(found)
}

#[cfg(not(unix))]
fn discover_vault_dir(vault_root: &Path, out: &mut Vec<ModuleSource>) -> Result<bool, ExtError> {
    let rnote_path = vault_root.join(RNOTE_DIR);
    let ext_dir = rnote_path.join(EXTENSIONS_DIR);
    let mut found = false;
    for name in sorted_dir_names(&ext_dir)? {
        if name.starts_with('.') {
            continue;
        }
        let path = ext_dir.join(&name);
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            if !is_ext_script_name(&name) {
                continue;
            }
            let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}");
            if let Some(bytes) = read_regular_file_capped(&path, &display, MAX_MODULE_BYTES)? {
                out.push(ModuleSource {
                    name,
                    source: decode_utf8(bytes, &display)?,
                    base_dir: Some(ext_dir.clone()),
                    files: None,
                });
                found = true;
            }
        } else if meta.is_dir() {
            let manifest_display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{MANIFEST_FILE}");
            let manifest = read_regular_file_capped(
                &path.join(MANIFEST_FILE),
                &manifest_display,
                MAX_MANIFEST_BYTES,
            )?
            .map(|b| parse_manifest(&b, &manifest_display))
            .transpose()?;
            let (enabled, explicit_entry) = resolve_manifest_entry(manifest)?;
            if !enabled {
                continue;
            }
            let candidates: Vec<&str> = match explicit_entry.as_deref() {
                Some(entry) => vec![entry],
                None => vec!["index.ts", "index.js"],
            };
            for entry in candidates {
                let display = format!("{RNOTE_DIR}/{EXTENSIONS_DIR}/{name}/{entry}");
                if let Some(bytes) =
                    read_regular_file_capped(&path.join(entry), &display, MAX_MODULE_BYTES)?
                {
                    out.push(ModuleSource {
                        name: entry.to_string(),
                        source: decode_utf8(bytes, &display)?,
                        base_dir: Some(path),
                        files: None,
                    });
                    found = true;
                    break;
                }
            }
        }
    }
    let config_display = format!("{RNOTE_DIR}/{EXT_CONFIG_FILE}");
    if let Some(bytes) = read_regular_file_capped(
        &rnote_path.join(EXT_CONFIG_FILE),
        &config_display,
        MAX_MODULE_BYTES,
    )? {
        let source = decode_utf8(bytes, &config_display)?;
        out.push(ModuleSource {
            name: EXT_CONFIG_FILE.into(),
            source,
            base_dir: Some(rnote_path),
            files: None,
        });
        found = true;
    }
    Ok(found)
}

/// Reads every script under `.rnote` into memory, without symlinks, dot folders and
/// `node_modules`.
fn read_vault_scripts(vault_root: &Path) -> Result<ModuleFiles, ExtError> {
    let rnote_path = vault_root.join(RNOTE_DIR);
    #[cfg(unix)]
    let Some(rnote_fd) = open_rnote_dir_nofollow(vault_root, false)? else {
        return Ok(ModuleFiles::default());
    };
    let mut out = BTreeMap::new();
    let mut total = 0;
    let mut dirs = vec![String::new()];
    while let Some(dir) = dirs.pop() {
        for name in sorted_dir_names(&rnote_path.join(&dir))? {
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let rel = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            let path = rnote_path.join(&rel);
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                dirs.push(rel);
                continue;
            }
            if !meta.is_file() || !is_importable(&path) || meta.len() > MAX_MODULE_BYTES as u64 {
                continue;
            }
            let display = format!("{RNOTE_DIR}/{rel}");
            #[cfg(unix)]
            let bytes =
                read_nested_file_capped_in_dir(&rnote_fd, &rel, &display, MAX_MODULE_BYTES)?;
            #[cfg(not(unix))]
            let bytes = read_regular_file_capped(&path, &display, MAX_MODULE_BYTES)?;
            let Some(Ok(source)) = bytes.map(String::from_utf8) else {
                continue;
            };
            total += source.len();
            if out.len() == MAX_VAULT_SCRIPTS || total > MAX_VAULT_SCRIPT_BYTES {
                return Err(ExtError::Host(format!(
                    "{RNOTE_DIR} has more than {MAX_VAULT_SCRIPTS} scripts or {MAX_VAULT_SCRIPT_BYTES} bytes of them"
                )));
            }
            out.insert(path, source);
        }
    }
    Ok(ModuleFiles {
        lib: rnote_path.join(LIB_DIR),
        files: out,
    })
}

pub(crate) fn is_importable(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        EXT_SCRIPT_EXTS
            .iter()
            .chain(&["tsx"])
            .any(|allowed| e.eq_ignore_ascii_case(allowed))
    }) && !path.ends_with(RNOTE_DTS_FILE)
}

/// One hash over the paths inside the vault and the text of `scripts`.
fn hash_scripts(vault_root: &Path, scripts: &ModuleFiles) -> Hash {
    let mut bytes = Vec::new();
    for (path, source) in &scripts.files {
        let rel = path.strip_prefix(vault_root).unwrap_or(path);
        for part in [rel.as_os_str().as_encoded_bytes(), source.as_bytes()] {
            bytes.extend_from_slice(&(part.len() as u64).to_le_bytes());
            bytes.extend_from_slice(part);
        }
    }
    rnote_core::hash(&bytes)
}

/// Discovers global and vault extension modules in override order.
///
/// Later entries override earlier ones: global extensions, global `config.ts`,
/// vault `.rnote/extensions`, then vault `.rnote/config.ts`. Vault symlinks are refused.
pub fn discover_extensions(
    vault_root: &Path,
    global_dir: Option<&Path>,
) -> Result<DiscoveredExtensions, ExtError> {
    let mut modules = Vec::new();
    if let Some(global_dir) = global_dir {
        discover_global_dir(global_dir, &mut modules)?;
    }
    let global = modules.len();
    let has_vault_ext = discover_vault_dir(vault_root, &mut modules)?;
    let mut vault_code = None;
    let mut kept = None;
    let has_lib = fs::symlink_metadata(vault_root.join(RNOTE_DIR).join(LIB_DIR))
        .is_ok_and(|meta| meta.is_dir());
    if has_vault_ext || has_lib {
        let scripts = Arc::new(read_vault_scripts(vault_root)?);
        vault_code = Some(hash_scripts(vault_root, &scripts));
        // The hash covers these bytes, so the modules take their text from them too.
        for m in &mut modules[global..] {
            let path = m.base_dir.clone().unwrap_or_default().join(&m.name);
            m.source = scripts.files.get(&path).cloned().ok_or_else(|| {
                ExtError::Io(format!(
                    "{} changed while it was read, or is in `node_modules` or a dot folder",
                    path.display()
                ))
            })?;
            m.files = Some(scripts.clone());
        }
        kept = Some(scripts);
    }
    let fingerprint = fingerprint_modules(&modules, vault_code.as_ref());
    Ok(DiscoveredExtensions {
        modules,
        vault_code,
        scripts: kept,
        global,
        fingerprint,
        has_vault_ext,
    })
}

/// Ensures `.rnote/rnote.d.ts` matches the bundled types and creates `.rnote/tsconfig.json` if missing.
pub fn ensure_vault_ext_types(vault_root: &Path) -> Result<(), ExtError> {
    let dts_bytes = RNOTE_DTS.as_bytes();
    #[cfg(unix)]
    {
        let dir_fd = open_rnote_dir_nofollow(vault_root, true)?
            .ok_or_else(|| ExtError::Io(format!("cannot open {RNOTE_DIR}")))?;
        let existing_dts = read_file_capped_in_dir(
            &dir_fd,
            RNOTE_DTS_FILE,
            &format!("{RNOTE_DIR}/{RNOTE_DTS_FILE}"),
            MAX_MODULE_BYTES,
        )?;
        if existing_dts.as_deref() != Some(dts_bytes) {
            write_file_atomic_in_dir(&dir_fd, RNOTE_DTS_FILE, "rnote-dts", dts_bytes)?;
        }
        if is_symlink_in_dir(&dir_fd, TSCONFIG_FILE).map_err(|e| ExtError::Io(e.to_string()))? {
            return Err(ExtError::Security(format!(
                "refusing symlink {RNOTE_DIR}/{TSCONFIG_FILE}"
            )));
        }
        let tsconfig_exists =
            match openat_nofollow(&dir_fd, TSCONFIG_FILE, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
                Ok(_) => true,
                Err(err) if err.kind() == io::ErrorKind::NotFound => false,
                Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                    return Err(ExtError::Security(format!(
                        "refusing symlink {RNOTE_DIR}/{TSCONFIG_FILE}"
                    )));
                }
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
        if !tsconfig_exists {
            write_file_atomic_in_dir(
                &dir_fd,
                TSCONFIG_FILE,
                "tsconfig",
                DEFAULT_TSCONFIG_JSON.as_bytes(),
            )?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let dir = vault_root.join(RNOTE_DIR);
        fs::create_dir_all(&dir).map_err(|e| ExtError::Io(e.to_string()))?;
        let dts_path = dir.join(RNOTE_DTS_FILE);
        if fs::read(&dts_path).ok().as_deref() != Some(dts_bytes) {
            fs::write(&dts_path, dts_bytes).map_err(|e| ExtError::Io(e.to_string()))?;
        }
        let tsconfig_path = dir.join(TSCONFIG_FILE);
        if !tsconfig_path.exists() {
            fs::write(&tsconfig_path, DEFAULT_TSCONFIG_JSON.as_bytes())
                .map_err(|e| ExtError::Io(e.to_string()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn vault_code_covers_every_script_and_loads_from_memory() {
        let vault = tempfile::tempdir().unwrap();
        let rnote = vault.path().join(".rnote");
        fs::create_dir_all(rnote.join("extensions/parts")).unwrap();
        let write = |rel: &str, text: &str| fs::write(rnote.join(rel), text).unwrap();
        write("extensions/a.ts", "import './parts/b';\n");
        write("extensions/parts/b.ts", "export const b = 1;\n");
        write("config.ts", "export default function* () {}");
        let code = || {
            discover_extensions(vault.path(), None)
                .unwrap()
                .vault_code
                .unwrap()
        };
        let first = code();
        write("notes.md", "not a script");
        write("rnote.d.ts", "types");
        assert_eq!(code(), first);
        write("extensions/parts/b.ts", "export const b = 2;\n");
        assert_ne!(code(), first);
        let second = code();
        write("config.ts", "export default function* () { }");
        assert_ne!(code(), second);

        let mut found = discover_extensions(vault.path(), None).unwrap();
        let files = found.modules[0].files.clone().unwrap();
        assert_eq!(
            files.files[&rnote.join("extensions/parts/b.ts")],
            "export const b = 2;\n"
        );
        found.hold_vault_code();
        assert!(found.modules.is_empty());
    }

    #[test]
    fn a_script_of_the_vault_or_of_the_user_may_be_there() {
        let (vault, global) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let found = || may_have_scripts(vault.path(), Some(global.path()));
        assert!(!found());
        let config = global.path().join(EXT_CONFIG_FILE);
        fs::write(&config, "").unwrap();
        assert!(found());
        fs::remove_file(config).unwrap();
        let extensions = vault.path().join(".rnote/extensions");
        fs::create_dir_all(&extensions).unwrap();
        assert!(!found());
        fs::write(extensions.join("a.ts"), "").unwrap();
        assert!(found());
    }

    #[test]
    fn discovers_global_and_vault_single_file_and_folder_plugins_in_order() {
        let global = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();

        fs::create_dir_all(global.path().join("extensions/g-plug")).unwrap();
        fs::write(
            global.path().join("extensions/a-global.ts"),
            "export const from = 'g-single';\n",
        )
        .unwrap();
        fs::write(
            global.path().join("extensions/g-plug/manifest.json"),
            r#"{"id":"g-plug","name":"Global Plug","version":"1.0.0","entry":"main.js"}"#,
        )
        .unwrap();
        fs::write(
            global.path().join("extensions/g-plug/main.js"),
            "export const from = 'g-plug';\n",
        )
        .unwrap();
        fs::write(
            global.path().join("config.ts"),
            r#"import { config } from "rnote"; export default config(function* () {});"#,
        )
        .unwrap();

        let vext = vault.path().join(".rnote/extensions");
        fs::create_dir_all(vext.join("b-plug/sub")).unwrap();
        fs::create_dir_all(vext.join("c-off")).unwrap();
        fs::create_dir_all(vext.join("d-default")).unwrap();
        fs::write(
            vext.join("a-vault.mjs"),
            "export const from = 'v-single';\n",
        )
        .unwrap();
        fs::write(vext.join("README.md"), "ignored").unwrap();
        fs::write(
            vext.join("b-plug/manifest.json"),
            r#"{"id":"b-plug","entry":"sub/entry.ts","enabled":true}"#,
        )
        .unwrap();
        fs::write(
            vext.join("b-plug/sub/entry.ts"),
            "export const from = 'v-plug';\n",
        )
        .unwrap();
        fs::write(
            vext.join("c-off/manifest.json"),
            r#"{"id":"c-off","entry":"index.ts","enabled":false}"#,
        )
        .unwrap();
        fs::write(vext.join("c-off/index.ts"), "should not load").unwrap();
        fs::write(
            vext.join("d-default/index.js"),
            "export const from = 'v-default';\n",
        )
        .unwrap();
        fs::write(
            vault.path().join(".rnote/config.ts"),
            r#"export default function* () {}"#,
        )
        .unwrap();

        let first = discover_extensions(vault.path(), Some(global.path())).unwrap();
        let second = discover_extensions(vault.path(), Some(global.path())).unwrap();
        assert!(first.has_vault_ext);
        assert_eq!(first.fingerprint, second.fingerprint);
        let names: Vec<&str> = first.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "a-global.ts",
                "main.js",
                "config.ts",
                "a-vault.mjs",
                "sub/entry.ts",
                "index.js",
                "config.ts",
            ]
        );
        assert_eq!(first.modules[3].base_dir.as_deref(), Some(vext.as_path()));
        assert_eq!(
            first.modules[4].base_dir.as_deref(),
            Some(vext.join("b-plug").as_path())
        );

        fs::write(vext.join("a-vault.mjs"), "export const from = 'changed';\n").unwrap();
        let changed = discover_extensions(vault.path(), Some(global.path())).unwrap();
        assert_ne!(changed.fingerprint, first.fingerprint);

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let secret = outside.path().join("evil.ts");
            fs::write(&secret, "export const x = 1;").unwrap();

            let sym_entry_vault = tempfile::tempdir().unwrap();
            fs::create_dir_all(sym_entry_vault.path().join(".rnote/extensions")).unwrap();
            std::os::unix::fs::symlink(
                &secret,
                sym_entry_vault.path().join(".rnote/extensions/evil.ts"),
            )
            .unwrap();
            assert!(matches!(
                discover_extensions(sym_entry_vault.path(), None),
                Err(ExtError::Security(_))
            ));

            let sym_dir_vault = tempfile::tempdir().unwrap();
            fs::create_dir_all(sym_dir_vault.path().join(".rnote/extensions")).unwrap();
            std::os::unix::fs::symlink(
                outside.path(),
                sym_dir_vault.path().join(".rnote/extensions/plug"),
            )
            .unwrap();
            assert!(matches!(
                discover_extensions(sym_dir_vault.path(), None),
                Err(ExtError::Security(_))
            ));

            let sym_rnote_vault = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), sym_rnote_vault.path().join(".rnote"))
                .unwrap();
            assert!(matches!(
                discover_extensions(sym_rnote_vault.path(), None),
                Err(ExtError::Security(_))
            ));
        }
    }

    #[test]
    fn ensure_vault_ext_types_writes_dts_and_preserves_user_tsconfig() {
        let vault = tempfile::tempdir().unwrap();
        ensure_vault_ext_types(vault.path()).unwrap();

        let dts_path = vault.path().join(".rnote/rnote.d.ts");
        let tsconfig_path = vault.path().join(".rnote/tsconfig.json");
        assert_eq!(fs::read_to_string(&dts_path).unwrap(), RNOTE_DTS);
        let tsconfig: Value =
            serde_json::from_str(&fs::read_to_string(&tsconfig_path).unwrap()).unwrap();
        assert_eq!(
            tsconfig["compilerOptions"]["paths"]["rnote"],
            json!(["./rnote.d.ts"])
        );
        assert_eq!(tsconfig["compilerOptions"]["target"], json!("ES2022"));
        assert_eq!(tsconfig["compilerOptions"]["module"], json!("ESNext"));
        assert_eq!(
            tsconfig["compilerOptions"]["moduleResolution"],
            json!("Bundler")
        );
        assert_eq!(tsconfig["compilerOptions"]["noEmit"], json!(true));
        assert_eq!(tsconfig["compilerOptions"]["strict"], json!(true));

        let custom_tsconfig = r#"{"compilerOptions":{"strict":false}}"#;
        fs::write(&dts_path, "stale").unwrap();
        fs::write(&tsconfig_path, custom_tsconfig).unwrap();
        ensure_vault_ext_types(vault.path()).unwrap();
        assert_eq!(fs::read_to_string(&dts_path).unwrap(), RNOTE_DTS);
        assert_eq!(fs::read_to_string(&tsconfig_path).unwrap(), custom_tsconfig);
    }
}
