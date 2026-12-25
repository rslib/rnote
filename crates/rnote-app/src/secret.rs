use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rnote_client::safe_fs::{
    open_rnote_dir_nofollow, read_file_capped_in_dir, write_file_atomic_in_dir,
};
use rnote_core::{Hash, hash};
use rnote_seal::SecretString;

use crate::vault::{PathChange, followed};

const CHECK: &str = "secret-check.age";

// Only a check we installed or verified can distinguish a wrong password from damage.
static INSTALLED: Mutex<BTreeMap<PathBuf, Hash>> = Mutex::new(BTreeMap::new());

pub(crate) fn installed_check(root: &Path) -> Option<Hash> {
    INSTALLED.lock().ok()?.get(root).copied()
}

pub(crate) fn read_check(root: &Path) -> Option<String> {
    let dir = open_rnote_dir_nofollow(root, false).ok()??;
    let bytes = read_file_capped_in_dir(&dir, CHECK, CHECK, 4096).ok()??;
    String::from_utf8(bytes).ok()
}

pub(crate) fn serial<T>(work: impl FnOnce() -> T) -> T {
    static SCRYPT: Mutex<()> = Mutex::new(());
    let _guard = SCRYPT.lock().unwrap_or_else(|e| e.into_inner());
    work()
}

#[cfg(not(test))]
pub(crate) use rnote_seal::seal;
#[cfg(test)]
pub(super) fn seal(text: &str, password: &SecretString) -> Result<String, rnote_seal::Error> {
    use age::armor::{ArmoredWriter, Format};
    use std::io::Write;
    let mut recipient = age::scrypt::Recipient::new(password.clone());
    recipient.set_work_factor(10);
    let encryptor = age::Encryptor::with_recipients(std::iter::once(&recipient as _)).unwrap();
    let output = ArmoredWriter::wrap_output(Vec::new(), Format::AsciiArmor).unwrap();
    let mut writer = encryptor.wrap_output(output).unwrap();
    writer.write_all(text.as_bytes()).unwrap();
    Ok(String::from_utf8(writer.finish().unwrap().finish().unwrap()).unwrap())
}

#[derive(Clone)]
pub struct MainPassword {
    pub(crate) check: String,
    pub(crate) password: SecretString,
}

impl MainPassword {
    pub(crate) fn verify(root: &Path, password: SecretString) -> Option<Self> {
        Self::checked(read_check(root)?, password).ok()
    }

    pub(crate) fn checked(
        check: String,
        password: SecretString,
    ) -> Result<Self, rnote_seal::Error> {
        serial(|| rnote_seal::open(&check, &password))?;
        Ok(Self { check, password })
    }

    pub(crate) fn current(&self, root: &Path) -> Option<SecretString> {
        (read_check(root).as_ref() == Some(&self.check)).then(|| self.password.clone())
    }

    /// Run on a worker after the owner confirms setup.
    pub fn setup(root: &Path, password: SecretString) -> Result<Self, &'static str> {
        let main = Self::prepare(password)?;
        main.install(root)?;
        Ok(main)
    }

    pub(crate) fn prepare(password: SecretString) -> Result<Self, &'static str> {
        let error = "Could not set up the main password.";
        let random = format!("{:032x}", rand::random::<u128>());
        let check = serial(|| seal(&random, &password)).map_err(|_| error)?;
        Ok(Self { check, password })
    }

    pub(crate) fn install(&self, root: &Path) -> Result<(), &'static str> {
        let error = "Could not set up the main password.";
        let dir = open_rnote_dir_nofollow(root, true)
            .map_err(|_| error)?
            .ok_or(error)?;
        write_file_atomic_in_dir(&dir, CHECK, "secret-check", self.check.as_bytes())
            .map_err(|_| error)?;
        if let Ok(path) = root.canonicalize()
            && let Ok(mut installed) = INSTALLED.lock()
        {
            installed.insert(path, hash(self.check.as_bytes()));
        }
        Ok(())
    }

    /// Run on a worker with the same vault root used at setup.
    pub fn seal_new(&self, root: &Path, text: &str) -> Result<String, &'static str> {
        serial(|| {
            let password = self
                .current(root)
                .ok_or("Check your main password again.")?;
            seal(text, &password).map_err(|_| "Could not encrypt the note.")
        })
    }
}

#[test]
fn hints_are_public_short_and_follow_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for bad in ["DOGS", "red\nblue", "note-Dogs", "second", &"x".repeat(101)] {
        assert!(!valid_hint("note-Dogs-second", bad));
    }
    assert!(!valid_hint("abc", "abc"));
    assert!(valid_hint("abc-def", "abc"));
    assert!(valid_hint("abc-def", &"a".repeat(100)));
    set_hint(root, None, "main").unwrap();
    set_hint(root, Some("a.enc"), "own").unwrap();
    let moved = |from: &str, to: &str| PathChange::Moved(from.into(), to.into());
    follow_hints(root, &moved("a.enc", "in/b.enc")).unwrap();
    assert_eq!(hint(root, "in/b.enc").as_deref(), Some("own"));
    assert_eq!(hint(root, "a.enc").as_deref(), Some("main"));
    follow_hints(root, &moved("in", "out")).unwrap();
    assert_eq!(hint(root, "out/b.enc").as_deref(), Some("own"));
    follow_hints(root, &PathChange::Deleted("out".into())).unwrap();
    assert_eq!(hint(root, "out/b.enc").as_deref(), Some("main"));
}

const HINTS: &str = "secret-hints.json";
static HINTS_FILE: Mutex<()> = Mutex::new(());

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Hints {
    main: Option<String>,
    notes: std::collections::BTreeMap<String, String>,
}

pub(crate) fn valid_hint(password: &str, hint: &str) -> bool {
    if hint.chars().count() > 100 || hint.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return false;
    }
    let hint = hint.to_lowercase();
    let pass = password.to_lowercase();
    (pass.is_empty() || !hint.contains(&pass))
        && !pass
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.chars().count() >= 4 && hint.contains(word))
}

fn read_hints(root: &Path) -> Result<Hints, ()> {
    let Some(dir) = open_rnote_dir_nofollow(root, false).map_err(|_| ())? else {
        return Ok(Hints::default());
    };
    let Some(bytes) = read_file_capped_in_dir(&dir, HINTS, HINTS, 1 << 20).map_err(|_| ())? else {
        return Ok(Hints::default());
    };
    serde_json::from_slice(&bytes).map_err(|_| ())
}

pub(crate) fn hint(root: &Path, path: &str) -> Option<String> {
    let mut hints = read_hints(root).ok()?;
    hints
        .notes
        .remove(path)
        .or(hints.main)
        .filter(|h| !h.is_empty() && valid_hint("", h))
}

fn write_hints(root: &Path, hints: Hints) -> Result<(), ()> {
    let dir = open_rnote_dir_nofollow(root, true)
        .map_err(|_| ())?
        .ok_or(())?;
    let bytes = serde_json::to_vec(&hints).map_err(|_| ())?;
    if bytes.len() > 1 << 20 {
        return Err(());
    }
    write_file_atomic_in_dir(&dir, HINTS, "secret-hints", &bytes).map_err(|_| ())
}

pub(crate) fn set_hint(root: &Path, path: Option<&str>, hint: &str) -> Result<(), ()> {
    let saved = replace_hint(root, path, hint);
    if hint.is_empty() { Ok(()) } else { saved }
}

pub(crate) fn replace_hint(root: &Path, path: Option<&str>, hint: &str) -> Result<(), ()> {
    let _guard = HINTS_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut hints = read_hints(root)?;
    if hint.is_empty() {
        let removed = if let Some(path) = path {
            hints.notes.remove(path)
        } else {
            hints.main.take()
        };
        if removed.is_none() {
            return Ok(());
        }
    } else if let Some(path) = path {
        hints.notes.insert(path.into(), hint.into());
    } else {
        hints.main = Some(hint.into());
    }
    write_hints(root, hints)
}

pub(crate) fn follow_hints(root: &Path, change: &PathChange) -> Result<(), ()> {
    let _guard = HINTS_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut hints = read_hints(root)?;
    let old = std::mem::take(&mut hints.notes);
    for (path, text) in &old {
        if let Some(next) = followed(path, std::slice::from_ref(change)) {
            hints.notes.insert(next, text.clone());
        }
    }
    if hints.notes == old {
        return Ok(());
    }
    write_hints(root, hints)
}

#[test]
fn empty_hints_leave_even_a_damaged_file_untouched() {
    let root = tempfile::tempdir().unwrap();
    set_hint(root.path(), None, "").unwrap();
    let dir = root.path().join(".rnote");
    assert!(!dir.join(HINTS).exists());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(HINTS), "broken").unwrap();
    set_hint(root.path(), Some("own.enc"), "").unwrap();
    assert!(set_hint(root.path(), None, "new clue").is_err());
    assert!(std::fs::read_to_string(dir.join(HINTS)).is_ok_and(|s| s == "broken"));
}
