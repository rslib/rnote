//! Where the engine keeps things, and the map from vault IDs to vault paths.
//!
//! `vaults.toml` in the data folder maps each vault name to its ID and the path
//! it was last seen at. Each vault keeps its own ID in `.rnote/vault.toml`, so a
//! moved vault keeps its history and a copied one gets a fresh ID.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The data folder: `RNOTE_DATA_DIR`, else the platform's app data folder.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RNOTE_DATA_DIR") {
        return PathBuf::from(d);
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/rnote")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("rnote")
    }
}

/// The runtime folder for the socket and the lock: `RNOTE_RUNTIME_DIR`, else a
/// per-user folder. Socket paths are short on macOS (104 bytes), so it stays near `/`.
pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RNOTE_RUNTIME_DIR") {
        return PathBuf::from(d);
    }
    let uid = unsafe { libc::geteuid() };
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !cfg!(target_os = "macos") => PathBuf::from(d).join("rnote"),
        _ => PathBuf::from(format!("/tmp/rnote-{uid}")),
    }
}

pub fn socket_path(runtime: &Path) -> PathBuf {
    runtime.join("engine.sock")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub path: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct MapFile {
    #[serde(default)]
    vaults: BTreeMap<String, Entry>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct VaultFile {
    id: String,
}

pub struct Registry {
    file: PathBuf,
    map: BTreeMap<String, Entry>,
}

fn new_id() -> io::Result<String> {
    let mut b = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn bad(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// Writes `text` to `path` through a temp file and a rename, so a crash leaves the old file.
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("toml.tmp");
    let _ = fs::remove_file(&tmp);
    crate::fsutil::write_new(&tmp, text.as_bytes())?;
    crate::fsutil::rename_synced(&tmp, path, false)
}

fn vault_id(root: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(root.join(".rnote/vault.toml")) {
        Ok(s) => Ok(Some(toml::from_str::<VaultFile>(&s).map_err(bad)?.id)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn set_vault_id(root: &Path, id: &str) -> io::Result<()> {
    fs::create_dir_all(root.join(".rnote"))?;
    let text = toml::to_string(&VaultFile { id: id.to_string() }).map_err(bad)?;
    write_atomic(&root.join(".rnote/vault.toml"), &text)
}

impl Registry {
    pub fn load(data: &Path) -> io::Result<Registry> {
        fs::create_dir_all(data)?;
        let file = data.join("vaults.toml");
        let map = match fs::read_to_string(&file) {
            Ok(s) => toml::from_str::<MapFile>(&s).map_err(bad)?.vaults,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        Ok(Registry { file, map })
    }

    fn save(&self) -> io::Result<()> {
        let text = toml::to_string(&MapFile {
            vaults: self.map.clone(),
        })
        .map_err(bad)?;
        write_atomic(&self.file, &text)
    }

    pub fn vaults(&self) -> impl Iterator<Item = (&String, &Entry)> {
        self.map.iter()
    }

    /// Registers the vault at `path` and returns its name and entry, with the
    /// design's rules for a vault that moved or was copied.
    pub fn open(&mut self, path: &Path) -> io::Result<(String, Entry)> {
        let root = path.canonicalize()?;
        if !root.is_dir() {
            return Err(bad(format!("{} is not a folder", root.display())));
        }
        let id = match vault_id(&root)? {
            Some(id) => id,
            None => {
                let id = new_id()?;
                set_vault_id(&root, &id)?;
                id
            }
        };
        let found = self
            .map
            .iter()
            .find(|(_, e)| e.id == id)
            .map(|(n, e)| (n.clone(), e.clone()));
        let (name, entry) = match found {
            Some((n, e)) if e.path == root => (n, e),
            Some((n, e)) => {
                let copy = e.path.is_dir() && vault_id(&e.path)?.as_deref() == Some(id.as_str());
                if copy {
                    let id = new_id()?;
                    set_vault_id(&root, &id)?;
                    (self.free_name(&root), Entry { id, path: root })
                } else {
                    (n, Entry { id, path: root })
                }
            }
            None => (self.free_name(&root), Entry { id, path: root }),
        };
        self.map.insert(name.clone(), entry.clone());
        self.save()?;
        Ok((name, entry))
    }

    /// The folder name, with `-2`, `-3` and so on when another vault has it.
    fn free_name(&self, root: &Path) -> String {
        let base = root
            .file_name()
            .map_or("vault".into(), |n| n.to_string_lossy().into_owned());
        let mut name = base.clone();
        let mut i = 2;
        while self.map.contains_key(&name) {
            name = format!("{base}-{i}");
            i += 1;
        }
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_moved_and_copied_vaults() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let a = d.path().join("Notes");
        fs::create_dir(&a).unwrap();
        let mut r = Registry::load(&data).unwrap();
        let (name, e) = r.open(&a).unwrap();
        assert_eq!(name, "Notes");
        assert_eq!(r.open(&a).unwrap(), (name.clone(), e.clone()));

        let copy = d.path().join("Copy");
        fs::create_dir_all(copy.join(".rnote")).unwrap();
        fs::copy(a.join(".rnote/vault.toml"), copy.join(".rnote/vault.toml")).unwrap();
        let (cname, ce) = r.open(&copy).unwrap();
        assert_eq!(cname, "Copy");
        assert_ne!(ce.id, e.id);

        let moved = d.path().join("Moved");
        fs::rename(&a, &moved).unwrap();
        let (mname, me) = r.open(&moved).unwrap();
        assert_eq!((mname.as_str(), me.id.as_str()), ("Notes", e.id.as_str()));
        assert_eq!(me.path, moved.canonicalize().unwrap());

        let r2 = Registry::load(&data).unwrap();
        assert_eq!(r2.vaults().count(), 2);
    }
}
