//! Where the engine keeps things, and the map from vault IDs to vault paths.
//!
//! `vaults.json` in the data folder maps each vault name to its ID and the path
//! it was last seen at. Each vault keeps its own ID in `.rnote/vault.json`, so a
//! moved vault keeps its history and a copied one gets a fresh ID.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use rnote_client::paths::{data_dir, ensure_runtime_dir, socket_path};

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

pub(crate) fn new_id() -> io::Result<String> {
    let mut b = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn bad(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// Writes `text` to `path` through a temp file and a rename, so a crash leaves the old file.
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let _ = fs::remove_file(&tmp);
    crate::fsutil::write_new(&tmp, text.as_bytes())?;
    crate::fsutil::rename_synced(&tmp, path, false)
}

/// A vault ID names the vault's data folder, so it must be 32 lowercase hex digits.
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

const VAULT_FILE: &str = ".rnote/vault.json";

pub(crate) fn vault_id(root: &Path) -> io::Result<Option<String>> {
    let bytes = match crate::fsutil::open_in_vault(root, VAULT_FILE) {
        Ok(f) => crate::vault::read_limited(&f, 4096)?
            .ok_or_else(|| bad("vault.json exceeds 4096 bytes"))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let id = serde_json::from_slice::<VaultFile>(&bytes).map_err(bad)?.id;
    if !valid_id(&id) {
        return Err(bad(format!("{}: bad vault id", root.display())));
    }
    Ok(Some(id))
}

fn set_vault_id(root: &Path, id: &str) -> io::Result<()> {
    let dir = root.join(".rnote");
    match fs::create_dir(&dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    if !fs::symlink_metadata(&dir)?.is_dir() {
        return Err(bad(format!("{} is not a folder", dir.display())));
    }
    let text = serde_json::to_string(&VaultFile { id: id.to_string() }).map_err(bad)?;
    write_atomic(&root.join(VAULT_FILE), &text)
}

impl Registry {
    pub fn load(data: &Path) -> io::Result<Registry> {
        fs::create_dir_all(data)?;
        let file = data.join("vaults.json");
        let mut map = match fs::read_to_string(&file) {
            Ok(s) => serde_json::from_str::<MapFile>(&s).map_err(bad)?.vaults,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        map.retain(|name, e| {
            let ok = valid_id(&e.id);
            if !ok {
                eprintln!("rnote-engine: vaults.json: {name} has a bad id, skipped");
            }
            ok
        });
        Ok(Registry { file, map })
    }

    fn save(&self) -> io::Result<()> {
        let vaults = self.map.clone();
        let text = serde_json::to_string_pretty(&MapFile { vaults }).map_err(bad)?;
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
    fn vault_id_refuses_a_valid_prefix_past_4096_bytes() {
        let d = tempfile::tempdir().unwrap();
        let id = new_id().unwrap();
        set_vault_id(d.path(), &id).unwrap();
        let path = d.path().join(VAULT_FILE);
        let json = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{json:4096}")).unwrap();
        assert_eq!(vault_id(d.path()).unwrap(), Some(id));
        fs::write(&path, format!("{json:4097}")).unwrap();
        assert_eq!(
            vault_id(d.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn same_moved_and_copied_vaults() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let a = d.path().join("Notes");
        fs::create_dir(&a).unwrap();
        let mut r = Registry::load(&data).unwrap();
        let (name, e) = r.open(&a).unwrap();
        assert_eq!(name, "Notes");
        assert!(valid_id(&e.id));
        assert_eq!(r.open(&a).unwrap(), (name.clone(), e.clone()));

        let copy = d.path().join("Copy");
        fs::create_dir_all(copy.join(".rnote")).unwrap();
        fs::copy(a.join(VAULT_FILE), copy.join(VAULT_FILE)).unwrap();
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

    #[test]
    fn a_bad_id_or_a_linked_rnote_folder_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let mut r = Registry::load(&d.path().join("data")).unwrap();
        let v = d.path().join("V");
        fs::create_dir_all(v.join(".rnote")).unwrap();
        for bad in [r#"{"id":"../../etc"}"#, r#"{"id":3}"#, ""] {
            fs::write(v.join(VAULT_FILE), bad).unwrap();
            assert!(r.open(&v).is_err(), "{bad}");
        }

        let w = d.path().join("W");
        fs::create_dir(&w).unwrap();
        std::os::unix::fs::symlink(d.path(), w.join(".rnote")).unwrap();
        assert!(r.open(&w).is_err());

        fs::write(
            d.path().join("data/vaults.json"),
            r#"{"vaults":{"x":{"id":"..","path":"/tmp"}}}"#,
        )
        .unwrap();
        assert_eq!(
            Registry::load(&d.path().join("data"))
                .unwrap()
                .vaults()
                .count(),
            0
        );
    }
}
