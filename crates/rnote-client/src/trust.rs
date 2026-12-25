//! What the user allowed the scripts of each vault. The app writes the answers and
//! the script program reads them.

mod command;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rnote_core::Hash;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::safe_fs::{
    STATE_DIR, default_config_dir, ensure_gitignore, lock_file_in_dir, read_file_capped_in_dir,
    write_file_atomic_in_dir,
};
use crate::script::ExtError;

pub use command::{CommandKind, CommandTrust, command_key};

const MAX_STORE_BYTES: usize = 1024 * 1024;
const MAX_ALLOWED_CODE: usize = 5000;

/// A small JSON file in the config folder that several windows and apps share.
#[derive(Debug, Clone)]
pub struct JsonStore {
    pub path: PathBuf,
}

impl JsonStore {
    fn parent_and_name(&self) -> Result<(&Path, &str), ExtError> {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .zip(self.path.file_name().and_then(|n| n.to_str()))
            .ok_or_else(|| ExtError::Io(format!("invalid file path: {}", self.path.display())))
    }

    fn parse<T: DeserializeOwned + Default>(bytes: Option<Vec<u8>>) -> Result<T, ExtError> {
        bytes.map_or(Ok(T::default()), |b| {
            serde_json::from_slice(&b).map_err(|e| ExtError::Io(format!("invalid JSON: {e}")))
        })
    }

    pub fn load<T: DeserializeOwned + Default>(&self) -> Result<T, ExtError> {
        let (dir, name) = self.parent_and_name()?;
        let display = self.path.display().to_string();
        #[cfg(unix)]
        {
            let dir_file = match File::open(dir) {
                Ok(f) => f,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
                Err(err) => return Err(ExtError::Io(err.to_string())),
            };
            let dir_fd = std::os::fd::OwnedFd::from(dir_file);
            Self::parse(read_file_capped_in_dir(
                &dir_fd,
                name,
                &display,
                MAX_STORE_BYTES,
            )?)
        }
        #[cfg(not(unix))]
        {
            let _ = (dir, name);
            Self::parse(read_regular_file_capped(
                &self.path,
                &display,
                MAX_STORE_BYTES,
            )?)
        }
    }

    /// Reads the value again under the file's lock and saves it when `change` returns true.
    pub fn update<T: DeserializeOwned + Serialize + Default>(
        &self,
        change: impl FnOnce(&mut T) -> bool,
    ) -> Result<(), ExtError> {
        let (dir, name) = self.parent_and_name()?;
        fs::create_dir_all(dir).map_err(|e| ExtError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            let dir_file = File::open(dir).map_err(|e| ExtError::Io(e.to_string()))?;
            let dir_fd = std::os::fd::OwnedFd::from(dir_file);
            if dir.ends_with(STATE_DIR)
                && let Some(parent) = dir.parent()
            {
                let config = File::open(parent).map_err(|e| ExtError::Io(e.to_string()))?;
                ensure_gitignore(&config.into())?;
            } else {
                ensure_gitignore(&dir_fd)?;
            }
            let _flock = lock_file_in_dir(&dir_fd, &format!("{name}.lock"))?;
            let display = self.path.display().to_string();
            let mut value = Self::parse(read_file_capped_in_dir(
                &dir_fd,
                name,
                &display,
                MAX_STORE_BYTES,
            )?)?;
            if !change(&mut value) {
                return Ok(());
            }
            let bytes = serde_json::to_vec(&value).map_err(|e| ExtError::Io(e.to_string()))?;
            if bytes.len() > MAX_STORE_BYTES {
                return Err(ExtError::Io(format!("{display} is too large")));
            }
            write_file_atomic_in_dir(&dir_fd, name, "json", &bytes)
        }
        #[cfg(not(unix))]
        {
            let _ = name;
            let mut value = self.load()?;
            if !change(&mut value) {
                return Ok(());
            }
            let bytes = serde_json::to_vec(&value).map_err(|e| ExtError::Io(e.to_string()))?;
            let tmp = dir.join(tmp_name("trust"));
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .map_err(|e| ExtError::Io(e.to_string()))?;
            f.write_all(&bytes)
                .and_then(|()| f.sync_all())
                .map_err(|e| ExtError::Io(e.to_string()))?;
            drop(f);
            fs::rename(&tmp, &self.path).map_err(|e| {
                let _ = fs::remove_file(&tmp);
                ExtError::Io(e.to_string())
            })
        }
    }
}

/// Answers in a file, or in memory for this session when there is none.
#[derive(Debug, Clone, Default)]
struct Answers<T> {
    store: Option<JsonStore>,
    session: Arc<Mutex<T>>,
}

impl<T: Clone + Default + Serialize + DeserializeOwned> Answers<T> {
    fn new(path: Option<PathBuf>) -> Self {
        Self {
            store: path.map(|path| JsonStore { path }),
            session: Arc::default(),
        }
    }

    fn load(&self) -> Result<T, ExtError> {
        match &self.store {
            Some(store) => store.load(),
            None => Ok(self.session.lock().unwrap().clone()),
        }
    }

    /// Saves the value when `change` returns true.
    fn update(&self, change: impl FnOnce(&mut T) -> bool) -> Result<(), ExtError> {
        match &self.store {
            Some(store) => store.update(change),
            None => {
                change(&mut self.session.lock().unwrap());
                Ok(())
            }
        }
    }
}

/// The key of a vault in the trust files: its real path.
fn vault_key(vault_root: &Path) -> Result<String, ExtError> {
    fs::canonicalize(vault_root)
        .map_err(|e| ExtError::Io(e.to_string()))?
        .into_os_string()
        .into_string()
        .map_err(|_| ExtError::Io("vault path is not valid UTF-8".into()))
}

/// Persistent allow-list of canonical vault roots granted network access.
#[derive(Debug, Clone)]
pub struct TrustStore(JsonStore);

impl TrustStore {
    pub fn new(path: PathBuf) -> Self {
        Self(JsonStore { path })
    }

    pub fn default_path() -> Option<PathBuf> {
        default_config_dir().map(|dir| dir.join("trusted-vaults.json"))
    }

    pub fn is_trusted(&self, vault_root: &Path) -> bool {
        let Ok(key) = vault_key(vault_root) else {
            return false;
        };
        self.0
            .load::<BTreeSet<String>>()
            .is_ok_and(|set| set.contains(&key))
    }

    pub fn trust(&self, vault_root: &Path) -> Result<(), ExtError> {
        let key = vault_key(vault_root)?;
        self.0.update(|set: &mut BTreeSet<String>| set.insert(key))
    }

    pub fn untrust(&self, vault_root: &Path) -> Result<(), ExtError> {
        let key = vault_key(vault_root)?;
        self.0.update(|set: &mut BTreeSet<String>| set.remove(&key))
    }
}

/// What the user allowed the scripts of one vault.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct CodeGrant {
    /// Every script of the vault may run, also after a change.
    always: bool,
    /// The versions that may run, oldest first.
    hashes: Vec<String>,
    /// How often the user took the answers back.
    revoked: u64,
}

type CodeGrants = BTreeMap<String, CodeGrant>;

/// A moment of the answers for one vault, for [`CodeTrust::follow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Since {
    epoch: u64,
    revoked: u64,
}

/// Which code of which vault may run. Code that is not here does not run.
#[derive(Debug, Clone, Default)]
pub struct CodeTrust {
    grants: Answers<CodeGrants>,
    /// Goes up when the answers that were read before count no more.
    epoch: Arc<AtomicU64>,
}

impl CodeTrust {
    /// With no `path` the answers are for this session only.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            grants: Answers::new(path),
            epoch: Arc::default(),
        }
    }

    pub fn default_path() -> Option<PathBuf> {
        default_config_dir().map(|dir| dir.join("trusted-code.json"))
    }

    pub fn allows(&self, vault_root: &Path, code: &Hash) -> bool {
        self.allows_any(vault_root, &[*code])
    }

    /// True when one of `codes` may run.
    pub fn allows_any(&self, vault_root: &Path, codes: &[Hash]) -> bool {
        let Ok(key) = vault_key(vault_root) else {
            return false;
        };
        self.grant(&key).ok().flatten().is_some_and(|g| {
            let mut codes = codes.iter().map(Hash::to_string);
            g.always || codes.any(|code| g.hashes.contains(&code))
        })
    }

    /// True when the scripts of the vault may run after each change.
    pub fn always_allows(&self, vault_root: &Path) -> bool {
        let grant = vault_key(vault_root).and_then(|key| self.grant(&key));
        grant.ok().flatten().is_some_and(|g| g.always)
    }

    fn grant(&self, key: &str) -> Result<Option<CodeGrant>, ExtError> {
        Ok(self.grants.load()?.remove(key))
    }

    /// Allows the version `code`.
    pub fn allow(&self, vault_root: &Path, code: &Hash) -> Result<(), ExtError> {
        self.allow_when(vault_root, code, |_| true)
    }

    /// The number that `since` takes.
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// Makes each `follow` from before do nothing.
    pub fn end_epoch(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// What `follow` takes. It must come before the read of the code and of the answers.
    pub fn since(&self, vault_root: &Path, epoch: u64) -> Result<Since, ExtError> {
        let grant = self.grant(&vault_key(vault_root)?)?;
        let revoked = grant.map_or(0, |g| g.revoked);
        Ok(Since { epoch, revoked })
    }

    /// Allows `code` when one of `from` is still allowed. With no `from`, the user allowed it.
    /// Does nothing when this app or another one took the answers back after `since`.
    pub fn follow(
        &self,
        vault_root: &Path,
        code: &Hash,
        from: Option<&[Hash]>,
        since: Since,
    ) -> Result<(), ExtError> {
        self.allow_when(vault_root, code, |g| {
            let is_there = |h: &Hash| g.hashes.contains(&h.to_string());
            let same = self.epoch() == since.epoch && g.revoked == since.revoked;
            same && from.is_none_or(|from| from.iter().any(is_there))
        })
    }

    /// `when` runs under the lock of the file, so no other app can change the answers after it.
    fn allow_when(
        &self,
        vault_root: &Path,
        code: &Hash,
        when: impl FnOnce(&CodeGrant) -> bool,
    ) -> Result<(), ExtError> {
        let code = code.to_string();
        self.change(vault_root, |g| {
            if g.always || g.hashes.contains(&code) || !when(g) {
                return;
            }
            if g.hashes.len() >= MAX_ALLOWED_CODE {
                g.hashes.remove(0);
            }
            g.hashes.push(code);
        })
    }

    /// Allows all code of the vault, also after a change.
    pub fn allow_always(&self, vault_root: &Path) -> Result<(), ExtError> {
        self.change(vault_root, |g| g.always = true)
    }

    /// Takes back every answer for the vault.
    pub fn revoke(&self, vault_root: &Path) -> Result<(), ExtError> {
        self.end_epoch();
        self.change(vault_root, |g| {
            *g = CodeGrant {
                revoked: g.revoked.wrapping_add(1),
                ..CodeGrant::default()
            }
        })
    }

    fn change(
        &self,
        vault_root: &Path,
        change: impl FnOnce(&mut CodeGrant),
    ) -> Result<(), ExtError> {
        let key = vault_key(vault_root)?;
        self.grants.update(|grants| {
            let before = grants.get(&key).cloned().unwrap_or_default();
            let mut grant = before.clone();
            change(&mut grant);
            if grant == before {
                return false;
            }
            if grant == CodeGrant::default() {
                grants.remove(&key);
            } else {
                grants.insert(key, grant);
            }
            true
        })
    }
}

/// The names that only the holder of a key may use, for all vaults. A name with no hash is
/// blocked, so nobody takes it over after its key is gone.
#[derive(Debug, Clone)]
pub struct BotKeys(Option<JsonStore>);

type Bots = BTreeMap<String, Option<Hash>>;

const KEY_PREFIX: &str = "rnote_";
const MAX_BOT_NAME: usize = 64;

impl BotKeys {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self(path.map(|path| JsonStore { path }))
    }

    pub fn default_path() -> Option<PathBuf> {
        default_config_dir().map(|dir| dir.join("bots.json"))
    }

    fn store(&self) -> Result<&JsonStore, ExtError> {
        let store = self.0.as_ref();
        store.ok_or_else(|| ExtError::Io("no config folder for the keys of the bots".into()))
    }

    /// Each name, and if it has a key.
    pub fn list(&self) -> Result<Vec<(String, bool)>, ExtError> {
        let bots = self.store()?.load::<Bots>()?;
        Ok(bots
            .into_iter()
            .map(|(n, key)| (n, key.is_some()))
            .collect())
    }

    /// Makes the key of `name`, which ends an older one. Only its hash is kept.
    pub fn add(&self, name: &str) -> Result<String, ExtError> {
        let fits = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        if name.is_empty() || name.len() > MAX_BOT_NAME || !name.chars().all(fits) {
            return Err(ExtError::Io(format!(
                "the name of a bot has 1 to {MAX_BOT_NAME} letters, digits, -, _ or ., not \"{name}\""
            )));
        }
        let mut secret = [0u8; 32];
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut secret))
            .map_err(|e| ExtError::Io(e.to_string()))?;
        let key = format!("{KEY_PREFIX}{}", Hash(secret));
        let hash = rnote_core::hash(key.as_bytes());
        self.store()?.update(|bots: &mut Bots| {
            bots.insert(name.into(), Some(hash));
            true
        })?;
        Ok(key)
    }

    /// Ends the key of `name` and keeps the name blocked. False when the name is not known.
    pub fn block(&self, name: &str) -> Result<bool, ExtError> {
        let mut known = false;
        self.store()?.update(|bots: &mut Bots| {
            let Some(key) = bots.get_mut(name) else {
                return false;
            };
            known = true;
            key.take().is_some()
        })?;
        Ok(known)
    }

    /// Checks the hash of the key that a client gave for `name`. Gives true for a bot with its
    /// key and false for a name that needs none.
    pub fn check(&self, name: &str, given: Option<&Hash>) -> Result<bool, String> {
        let bots = match &self.0 {
            Some(store) => store.load::<Bots>().map_err(|e| e.to_string())?,
            None => Bots::new(),
        };
        match (bots.get(name), given) {
            (None, None) => Ok(false),
            (None, Some(_)) => Err(format!(
                "{name} has no key here; make one with: rnote bots add {name}"
            )),
            (Some(Some(hash)), Some(given)) if hash == given => Ok(true),
            (Some(Some(_)), None) => {
                Err(format!("{name} is a bot with a key; set it in RNOTE_KEY"))
            }
            (Some(_), _) => Err(format!("this is not the key of {name}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_store_defaults_to_denied_and_persists_trust_and_untrust() {
        let dir = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let store = TrustStore::new(dir.path().join("trusted-vaults.json"));

        assert!(!store.is_trusted(vault.path()));

        store.trust(vault.path()).unwrap();
        assert!(store.is_trusted(vault.path()));

        let reloaded = TrustStore::new(dir.path().join("trusted-vaults.json"));
        assert!(reloaded.is_trusted(vault.path()));

        reloaded.untrust(vault.path()).unwrap();
        assert!(!reloaded.is_trusted(vault.path()));
    }

    #[test]
    fn a_name_with_a_key_needs_the_newest_one_and_stays_blocked_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bots.json");
        let keys = BotKeys::new(Some(path.clone()));
        let hash = |key: &str| rnote_core::hash(key.as_bytes());
        assert_eq!(keys.check("codex", None), Ok(false));
        assert!(keys.check("codex", Some(&hash("x"))).is_err());

        let old = keys.add("review-bot").unwrap();
        assert_eq!(keys.check("review-bot", Some(&hash(&old))), Ok(true));
        assert!(keys.check("review-bot", None).is_err());
        assert!(keys.check("codex", Some(&hash(&old))).is_err());
        assert!(!fs::read_to_string(&path).unwrap().contains(&old[10..]));
        let new = keys.add("review-bot").unwrap();
        assert!(keys.check("review-bot", Some(&hash(&old))).is_err());
        assert_eq!(keys.check("review-bot", Some(&hash(&new))), Ok(true));

        assert!(keys.block("review-bot").unwrap());
        assert!(!keys.block("codex").unwrap());
        assert_eq!(keys.list().unwrap(), [("review-bot".to_string(), false)]);
        for given in [None, Some(&hash(&new))] {
            assert!(keys.check("review-bot", given).is_err());
        }
        for bad in ["", "a b", "caf\u{e9}", &"x".repeat(65)] {
            assert!(keys.add(bad).is_err(), "{bad}");
        }
        fs::write(&path, "not json").unwrap();
        assert!(keys.check("codex", None).is_err());
    }

    #[test]
    fn code_trust_allows_one_version_or_always_until_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let (a, b) = (rnote_core::hash(b"a"), rnote_core::hash(b"b"));
        let path = dir.path().join("trusted-code.json");
        for trust in [CodeTrust::default(), CodeTrust::new(Some(path.clone()))] {
            assert!(!trust.allows(vault.path(), &a));
            trust.allow(vault.path(), &a).unwrap();
            assert!(trust.allows(vault.path(), &a));
            assert!(!trust.allows(vault.path(), &b));
            assert!(!trust.allows(other.path(), &a));
            trust.allow_always(vault.path()).unwrap();
            assert!(trust.allows(vault.path(), &b));
            assert!(!trust.allows(other.path(), &b));
            trust.revoke(vault.path()).unwrap();
            assert!(!trust.allows(vault.path(), &a));
        }
        fs::write(&path, "not json").unwrap();
        let trust = CodeTrust::new(Some(path));
        assert!(!trust.allows(vault.path(), &a));
        assert!(trust.allow(vault.path(), &a).is_err());
    }

    #[test]
    fn answers_given_at_the_same_time_are_all_kept() {
        let (vault, config) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for round in 0..20 {
            let trust = CodeTrust::new(Some(config.path().join(format!("{round}/code.json"))));
            let codes: Vec<Hash> = (0..8u8).map(|i| rnote_core::hash(&[i])).collect();
            std::thread::scope(|s| {
                for code in &codes {
                    s.spawn(|| trust.allow(vault.path(), code).unwrap());
                }
            });
            assert!(codes.iter().all(|c| trust.allows(vault.path(), c)));
        }
    }

    #[test]
    fn an_edit_of_allowed_code_is_not_saved_after_the_answer_was_taken_back() {
        let (vault, config) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let open = || CodeTrust::new(Some(config.path().join("code.json")));
        let [first, edit, typed] = [1u8, 2, 3].map(|i| rnote_core::hash(&[i]));
        let (ours, other_app) = (open(), open());
        let root = vault.path();
        let now = |trust: &CodeTrust| trust.since(root, trust.epoch()).unwrap();
        ours.allow(root, &first).unwrap();
        ours.follow(root, &edit, Some(&[first]), now(&ours))
            .unwrap();
        assert!(ours.allows(root, &edit));

        other_app.revoke(root).unwrap();
        ours.follow(root, &edit, Some(&[first]), now(&ours))
            .unwrap();
        assert!(!ours.allows(root, &edit), "another app took it back");

        let before = now(&ours);
        ours.revoke(root).unwrap();
        ours.follow(root, &typed, None, before).unwrap();
        assert!(!ours.allows(root, &typed), "this app took it back");
        ours.follow(root, &typed, None, now(&ours)).unwrap();
        assert!(ours.allows(root, &typed));

        // Also in a vault with no answer yet.
        let new = tempfile::tempdir().unwrap();
        let before = ours.since(new.path(), ours.epoch()).unwrap();
        other_app.revoke(new.path()).unwrap();
        ours.follow(new.path(), &first, None, before).unwrap();
        assert!(!ours.allows(new.path(), &first), "another app took it back");
        let now = ours.since(new.path(), ours.epoch()).unwrap();
        ours.follow(new.path(), &first, None, now).unwrap();
        ours.follow(new.path(), &edit, Some(&[first]), now).unwrap();
        ours.follow(new.path(), &typed, Some(&[typed]), now)
            .unwrap();
        assert!(ours.allows(new.path(), &edit));
        assert!(!ours.allows(new.path(), &typed));
    }
}
