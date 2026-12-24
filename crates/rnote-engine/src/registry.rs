//! Where the engine keeps things, and the map from vault IDs to vault paths.
//!
//! `vaults.json` in the data folder maps each vault name to its ID and the path
//! it was last seen at. Each vault keeps its own ID in `.rnote/vault.json`, so a
//! moved vault keeps its history and a copied one gets a fresh ID.
//! Both were TOML files before. An old one is read once and then goes.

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

pub use rnote_client::paths::{ensure_runtime_dir, runtime_dir, socket_path};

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
const OLD_VAULT_FILE: &str = ".rnote/vault.toml";

/// The ID in an old `vault.toml`, whose one line is `id = "..."`.
fn old_id(text: &str) -> Option<String> {
    text.lines().find_map(|line| old_value(line, "id"))
}

/// The value of `line` when it is `key = "value"`.
fn old_value(line: &str, key: &str) -> Option<String> {
    let value = line
        .strip_prefix(key)?
        .trim_start()
        .strip_prefix('=')?
        .trim();
    let literal = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\''));
    // A quoted string of TOML with no `\U` in it is also one of JSON.
    literal
        .map(str::to_string)
        .or_else(|| serde_json::from_str(value).ok())
}

/// The vaults in an old `vaults.toml`, as `toml::to_string` wrote it: a table per vault.
fn old_vaults(text: &str) -> Option<BTreeMap<String, Entry>> {
    let mut out = BTreeMap::new();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty()).peekable();
    while let Some(line) = lines.next() {
        if line == "[vaults]" {
            continue;
        }
        let name = line.strip_prefix("[vaults.")?.strip_suffix(']')?;
        let name = old_value(&format!("name = {name}"), "name").unwrap_or_else(|| name.into());
        let (mut id, mut path) = (None, None);
        while let Some(line) = lines.next_if(|l| !l.starts_with('[')) {
            id = id.or_else(|| old_value(line, "id"));
            path = path.or_else(|| old_value(line, "path"));
        }
        let path = PathBuf::from(path?);
        out.insert(name, Entry { id: id?, path });
    }
    Some(out)
}

fn vault_id(root: &Path) -> io::Result<Option<String>> {
    let read = |name: &str| -> io::Result<Option<String>> {
        let mut s = String::new();
        match crate::fsutil::open_in_vault(root, name) {
            Ok(mut f) => f.read_to_string(&mut s).map(|_| Some(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    };
    let id = match read(VAULT_FILE)? {
        Some(s) => serde_json::from_str::<VaultFile>(&s).map_err(bad)?.id,
        None => match read(OLD_VAULT_FILE)?.as_deref().map(old_id) {
            Some(Some(id)) => id,
            Some(None) => return Err(bad(format!("{}: bad vault id", root.display()))),
            None => return Ok(None),
        },
    };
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
    write_atomic(&root.join(VAULT_FILE), &text)?;
    remove(&root.join(OLD_VAULT_FILE))
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

impl Registry {
    pub fn load(data: &Path) -> io::Result<Registry> {
        fs::create_dir_all(data)?;
        let (file, old) = (data.join("vaults.json"), data.join("vaults.toml"));
        let read = |path: &Path| match fs::read_to_string(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            read => read.map(Some),
        };
        let mut from_old = false;
        let mut map = match read(&file)? {
            Some(s) => serde_json::from_str::<MapFile>(&s).map_err(bad)?.vaults,
            None => match read(&old)? {
                Some(s) => {
                    from_old = true;
                    old_vaults(&s).ok_or_else(|| bad("vaults.toml cannot be read"))?
                }
                None => BTreeMap::new(),
            },
        };
        map.retain(|name, e| {
            let ok = valid_id(&e.id);
            if !ok {
                eprintln!("rnote-engine: vaults.json: {name} has a bad id, skipped");
            }
            ok
        });
        let registry = Registry { file, map };
        if from_old {
            registry.save()?;
        }
        // Also what a crash after an earlier save left.
        remove(&old)?;
        Ok(registry)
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
            Some(id) => {
                match root.join(VAULT_FILE).exists() {
                    true => remove(&root.join(OLD_VAULT_FILE))?,
                    false => set_vault_id(&root, &id)?,
                }
                id
            }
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
    fn old_toml_files_keep_their_ids_and_go() {
        let d = tempfile::tempdir().unwrap();
        let (data, notes) = (d.path().join("data"), d.path().join("My \"Notes\""));
        fs::create_dir_all(notes.join(".rnote")).unwrap();
        fs::create_dir(&data).unwrap();
        let root = notes.canonicalize().unwrap();
        let (a, b) = ("0123456789abcdef".repeat(2), "ab".repeat(16));
        fs::write(notes.join(OLD_VAULT_FILE), format!("id = \"{a}\"\n")).unwrap();
        // As the toml crate writes it: a plain name, quotes when it needs them, and a literal
        // string for a path that holds quotes.
        let old = format!(
            "[vaults.\"My Notes\"]\nid = \"{a}\"\npath = '{}'\n\n[vaults.work]\nid = \"{b}\"\npath = \"/work\"\n",
            root.display()
        );
        fs::write(data.join("vaults.toml"), old).unwrap();

        let mut r = Registry::load(&data).unwrap();
        let (name, entry) = r.open(&notes).unwrap();
        assert_eq!((name.as_str(), &entry.id), ("My Notes", &a));
        assert_eq!(entry.path, root);
        let ids: Vec<_> = r
            .vaults()
            .map(|(name, e)| (name.clone(), e.id.clone()))
            .collect();
        assert_eq!(ids, [("My Notes".to_string(), a), ("work".to_string(), b)]);
        // The second round is a crash after the save.
        for _ in 0..2 {
            assert!(!data.join("vaults.toml").exists());
            assert!(!notes.join(OLD_VAULT_FILE).exists());
            fs::write(data.join("vaults.toml"), "").unwrap();
            fs::write(notes.join(OLD_VAULT_FILE), "").unwrap();
            let mut r = Registry::load(&data).unwrap();
            assert_eq!(r.vaults().count(), 2);
            r.open(&notes).unwrap();
        }
    }

    #[test]
    fn a_bad_id_or_a_linked_rnote_folder_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let mut r = Registry::load(&d.path().join("data")).unwrap();
        let v = d.path().join("V");
        fs::create_dir_all(v.join(".rnote")).unwrap();
        fs::write(v.join(VAULT_FILE), r#"{"id":"../../etc"}"#).unwrap();
        assert!(r.open(&v).is_err());
        fs::remove_file(v.join(VAULT_FILE)).unwrap();
        for old in ["id = \"../../etc\"\n", "id = 3\n", ""] {
            fs::write(v.join(OLD_VAULT_FILE), old).unwrap();
            assert!(r.open(&v).is_err(), "{old}");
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
