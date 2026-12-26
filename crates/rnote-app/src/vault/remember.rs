use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{App, AsyncApp, Context, Global, Task};

use rnote_client::trust::JsonStore;
use rnote_core::{Hash, hash};
use rnote_seal::SecretString;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::Vault;
use crate::secret::MainPassword;

mod read;
mod source;

pub(crate) fn source_name(source: &rnote_core::config::PasswordSource) -> String {
    use rnote_core::config::PasswordSource;
    match source {
        PasswordSource::Command { program } | PasswordSource::Vault { program, .. } => {
            let name = program.rsplit('/').next().unwrap_or(program);
            name.chars()
                .filter(|c| !rnote_client::is_hidden_char(*c))
                .take(48)
                .collect()
        }
        _ => "config.ts".into(),
    }
}

pub(crate) mod store;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Adding,
    Replacing,
    On,
    Removing,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: Hash,
    check: Hash,
    state: State,
    locked: bool,
}

impl Record {
    fn is_step(&self, of: &Self) -> bool {
        let locked = of.locked;
        Self { locked, ..*self } == *of
    }

    fn adding(check: &str) -> Self {
        Self {
            id: Hash(rand::random()),
            check: hash(check.as_bytes()),
            state: State::Adding,
            locked: false,
        }
    }
}

type Entries = BTreeMap<String, Record>;

#[derive(Clone)]
struct Records {
    file: JsonStore,
    key: String,
}

impl Records {
    fn new(dir: &Path, key: &str) -> Self {
        Self {
            file: JsonStore {
                path: dir.join("remembered.json"),
            },
            key: key.to_owned(),
        }
    }

    fn error(&self) -> String {
        format!(
            "Cannot read remembered.json at {}",
            self.file.path.display()
        )
    }

    fn mark(&self) -> Result<(), String> {
        self.change_kept(|entry| entry.locked = true)
    }

    /// Changes a record that is there. Most vaults have none, and then this makes no file.
    fn change_kept(&self, edit: impl FnOnce(&mut Record)) -> Result<(), String> {
        if self.load()?.is_none() {
            return Ok(());
        }
        self.change(|entry| {
            if let Some(record) = entry {
                edit(record);
            }
        })
    }

    fn load(&self) -> Result<Option<Record>, String> {
        self.file
            .load::<Entries>()
            .map(|mut entries| entries.remove(&self.key))
            .map_err(|_| self.error())
    }

    fn change(&self, edit: impl FnOnce(&mut Option<Record>)) -> Result<(), String> {
        self.file
            .update(|entries: &mut Entries| {
                let before = entries.get(&self.key).copied();
                let mut next = before;
                edit(&mut next);
                if before == next {
                    return false;
                }
                if let Some(record) = next {
                    entries.insert(self.key.clone(), record);
                } else {
                    entries.remove(&self.key);
                }
                true
            })
            .map_err(|_| match self.load() {
                Ok(_) => format!(
                    "Cannot write remembered.json at {}",
                    self.file.path.display()
                ),
                Err(why) => why,
            })
    }
}

#[derive(Default)]
struct Runs(BTreeMap<String, Rc<Run>>);
impl Global for Runs {}

#[derive(Default)]
struct Run {
    source: RefCell<source::Source>,
    own_config: Cell<Option<Hash>>,
    reading: Cell<bool>,
    failed: Cell<bool>,
    blocked: Cell<bool>,
    generation: Cell<u64>,
    tail: RefCell<Option<oneshot::Receiver<()>>>,
    pending: Cell<usize>,
    target: Cell<Option<bool>>,
    has_check: Cell<bool>,
    record: RefCell<Option<Result<Option<Record>, String>>>,
    /// The last record that could be read, to delete its entry when the file breaks.
    known: Cell<Option<Record>>,
    error: RefCell<Option<String>>,
    /// The error came from a lock or a typed password, so the next one that works ends it.
    quiet_error: Cell<bool>,
}

impl Run {
    fn saw(
        &self,
        record: Result<Option<Record>, String>,
    ) -> Option<Result<Option<Record>, String>> {
        if let Ok(record) = &record {
            self.known.set(*record);
        }
        self.record.replace(Some(record))
    }
}

#[derive(Clone)]
pub(crate) struct Remember {
    records: Option<Records>,
    run: Rc<Run>,
}

enum Work {
    Save(MainPassword),
    Replace(MainPassword),
    Remove(Record, Option<Hash>),
    Missing(Record),
    Off,
    Mark(Option<Task<Result<(), String>>>),
    Clear(Task<Option<Hash>>),
}

const SAVE_FAILED: &str = "Could not save the main password. Try again.";
const BUSY: &str = "Another copy of rnote uses the saved password now. Try again later.";
const REMOVE_FAILED: &str = "Could not remove it. Try again.";

impl Remember {
    pub(super) fn new(path: &str, cx: &mut App) -> Self {
        if cx.has_global::<crate::shell::Scripted>() {
            return Self {
                records: None,
                run: Rc::default(),
            };
        }
        let key = super::folder_key(path);
        let records = crate::settings_view::own_config_dir(cx).map(|dir| Records::new(&dir, &key));
        let run = cx
            .default_global::<Runs>()
            .0
            .entry(key)
            .or_default()
            .clone();
        Self { records, run }
    }

    pub(crate) fn on(&self) -> bool {
        matches!(
            *self.run.record.borrow(),
            Some(Ok(Some(Record {
                state: State::On,
                ..
            })))
        )
    }
}

impl Vault {
    pub(super) fn recover_password(&mut self, cx: &mut Context<Self>) {
        let Some(records) = &self.remember.records else {
            return;
        };
        let result = records.load();
        let pending = result
            .as_ref()
            .ok()
            .copied()
            .flatten()
            .filter(|r| r.state != State::On);
        self.remember.run.saw(result);
        if let Some(record) = pending {
            self.queue_password(Work::Remove(record, None), cx);
        }
    }

    pub(crate) fn save_password(&mut self, main: Option<MainPassword>, cx: &mut Context<Self>) {
        if main.is_none() || self.config.password.is_none() {
            self.queue_password(main.map_or(Work::Off, Work::Save), cx);
        }
    }

    pub(crate) fn replace_password(&mut self, main: MainPassword, cx: &mut Context<Self>) {
        if self.config.password.is_none() {
            self.queue_password(Work::Replace(main), cx);
        }
    }

    fn queue_password(&mut self, work: Work, cx: &mut Context<Self>) {
        let Some(records) = self.remember.records.clone() else {
            return;
        };
        self.remember.cancel_read();
        let run = self.remember.run.clone();
        let (done, rx) = oneshot::channel();
        let previous = run.tail.replace(Some(rx));
        match &work {
            Work::Save(_) => run.target.set(Some(true)),
            Work::Off | Work::Remove(..) | Work::Missing(_) => run.target.set(Some(false)),
            _ => (),
        }
        run.pending.set(run.pending.get() + 1);
        // A lock or a typed password says nothing about the last change of the switch.
        let quiet = matches!(work, Work::Mark(_) | Work::Clear(_));
        let forget = matches!(work, Work::Remove(_, Some(_)) | Work::Missing(_));
        if !quiet {
            run.error.take();
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let result = records.apply(work, run.known.get(), cx).await;
            let latest = cx
                .background_executor()
                .spawn(async move { records.load() })
                .await;
            let forgotten = forget && matches!(latest, Ok(None));
            run.saw(latest);
            run.pending.set(run.pending.get() - 1);
            if run.pending.get() == 0 {
                run.target.set(None);
            }
            let error = result.err();
            if error.is_some() || !quiet || run.quiet_error.get() {
                run.quiet_error.set(error.is_some() && quiet);
                run.error.replace(error.clone());
            }
            this.update(cx, |v, cx| {
                if let Some(error) = error {
                    v.set_notice(error, cx);
                } else if forgotten {
                    v.set_notice("rnote no longer remembers the main password.".into(), cx);
                }
                cx.notify();
                cx.refresh_windows();
            })
            .ok();
            let _ = done.send(());
        })
        .detach();
    }
}

impl Records {
    // Lock now must still be able to change the JSON while the Keychain waits.
    async fn writer(&self, cx: &AsyncApp) -> Result<Option<File>, String> {
        let records = self.clone();
        self.edit(cx, move |_| {
            let dir = records.file.path.parent().ok_or_else(|| records.error())?;
            let dir = File::open(dir).map_err(|_| records.error())?;
            let name = format!("remembered.writer.{}.lock", hash(records.key.as_bytes()));
            let file = rnote_client::safe_fs::open_lock_file_in_dir(&dir.into(), &name)
                .map_err(|_| records.error())?;
            match file.try_lock() {
                Ok(()) => Ok(Some(file)),
                Err(TryLockError::WouldBlock) => Ok(None),
                Err(TryLockError::Error(_)) => Err(records.error()),
            }
        })
        .await?
    }

    async fn edit<T: Send + 'static>(
        &self,
        cx: &AsyncApp,
        edit: impl FnOnce(&mut Option<Record>) -> T + Send + 'static,
    ) -> Result<T, String> {
        let records = self.clone();
        cx.background_executor()
            .spawn(async move {
                let mut result = None;
                records.change(|entry| result = Some(edit(entry)))?;
                result.ok_or_else(|| records.error())
            })
            .await
    }

    async fn apply(&self, work: Work, known: Option<Record>, cx: &AsyncApp) -> Result<(), String> {
        match work {
            Work::Save(main) => self.save(main, false, cx).await,
            Work::Replace(main) => self.save(main, true, cx).await,
            Work::Remove(expected, check) => {
                let Some(_writer) = self.writer(cx).await? else {
                    return Ok(());
                };
                self.remove(Some(expected), check, cx).await
            }
            Work::Off => self.remove(None, None, cx).await,
            Work::Missing(record) => {
                self.edit(cx, move |entry| {
                    if entry.is_some_and(|r| r.is_step(&record)) {
                        *entry = None;
                    }
                })
                .await
            }
            Work::Mark(early) => {
                if let Some(early) = early {
                    let _ = early.await;
                }
                let records = self.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { records.mark() })
                    .await;
                if result.is_err()
                    && let Some(Record { id, .. }) = known
                {
                    store::delete(id, cx)
                        .await
                        .map_err(|_| REMOVE_FAILED.to_owned())?;
                }
                result
            }
            Work::Clear(verified) => {
                let Some(check) = verified.await else {
                    return Ok(());
                };
                let records = self.clone();
                let root = PathBuf::from(&self.key);
                let clear = move |entry: &mut Record| {
                    if entry.check == check {
                        entry.locked = false;
                    } else if entry.state == State::On
                        && crate::secret::read_check(&root)
                            .is_some_and(|s| hash(s.as_bytes()) == check)
                    {
                        // The next read can test the saved password against this verified check.
                        entry.check = check;
                        entry.locked = false;
                    }
                };
                cx.background_executor()
                    .spawn(async move { records.change_kept(clear) })
                    .await
            }
        }
    }

    async fn remove(
        &self,
        expected: Option<Record>,
        check: Option<Hash>,
        cx: &AsyncApp,
    ) -> Result<(), String> {
        let root = PathBuf::from(&self.key);
        let claimed = self
            .edit(cx, move |entry| {
                // A lock can mark the record at any time.
                if expected.is_some_and(|e| entry.is_none_or(|r| !r.is_step(&e))) {
                    return None;
                }
                if let Some(check) = check
                    && crate::secret::read_check(&root).is_none_or(|s| hash(s.as_bytes()) != check)
                {
                    return None;
                }
                let r = entry.as_mut()?;
                Some((r.id, std::mem::replace(&mut r.state, State::Removing)))
            })
            .await?;
        if let Some((id, before)) = claimed {
            if store::delete(id, cx).await.is_err() {
                // The switch is on for a record in removal, and a first save has nothing on.
                if before == State::Adding {
                    self.edit(cx, move |entry| {
                        if let Some(r) = entry
                            && r.id == id
                            && r.state == State::Removing
                        {
                            r.state = before;
                        }
                    })
                    .await?;
                    return Err(SAVE_FAILED.into());
                }
                return Err(REMOVE_FAILED.into());
            }
            self.edit(cx, move |entry| {
                if entry.is_some_and(|r| r.id == id && r.state == State::Removing) {
                    *entry = None;
                }
            })
            .await?;
        }
        Ok(())
    }

    async fn save(&self, main: MainPassword, replace: bool, cx: &AsyncApp) -> Result<(), String> {
        let load = || {
            let records = self.clone();
            cx.background_executor()
                .spawn(async move { records.load() })
        };
        if replace && load().await?.is_none() {
            return Ok(());
        }
        let Some(_writer) = self.writer(cx).await? else {
            return Err(BUSY.into());
        };
        let kept = load().await?;
        if let Some(rest) = kept.filter(|r| r.state == State::Adding && !replace) {
            self.remove(Some(rest), None, cx).await?;
        }
        let mut record = Record::adding(&main.check);
        let key = self.key.clone();
        let added = self
            .edit(cx, move |entry| {
                if crate::secret::read_check(Path::new(&key)).as_ref() != Some(&main.check) {
                    return Err("Check the main password again.");
                }
                match (*entry, replace) {
                    (Some(previous), true) if previous.state == State::On => {
                        record.id = previous.id;
                        record.state = State::Replacing;
                        record.locked = previous.locked;
                    }
                    (None, false) => (),
                    // Another window or another rnote was first.
                    (Some(previous), false)
                        if previous.state == State::On && previous.check == record.check =>
                    {
                        return Ok(None);
                    }
                    (_, true) => return Ok(None),
                    _ => return Err(REMOVE_FAILED),
                }
                *entry = Some(record);
                Ok(Some(record))
            })
            .await?;
        let record = match added {
            Ok(Some(record)) => record,
            Ok(None) => return Ok(()),
            Err(_) if replace => return Ok(()),
            Err(why) => return Err(why.into()),
        };
        if store::write(record.id, &main.password, cx).await.is_err() {
            // A slow store can still have saved it. A record that stays goes at the next start.
            if replace {
                self.remove(Some(record), None, cx).await?;
            } else if store::delete(record.id, cx).await.is_ok() {
                self.edit(cx, move |entry| {
                    if entry.is_some_and(|r| r.is_step(&record)) {
                        *entry = None;
                    }
                })
                .await?;
            }
            return Err(SAVE_FAILED.into());
        }
        let root = PathBuf::from(&self.key);
        let kept = self
            .edit(cx, move |entry| {
                let Some(r) = entry.as_mut().filter(|r| r.is_step(&record)) else {
                    return false;
                };
                // The password can change in another rnote while the store waits.
                if crate::secret::read_check(&root)
                    .is_none_or(|s| hash(s.as_bytes()) != record.check)
                {
                    r.state = State::Removing;
                    return false;
                }
                r.state = State::On;
                true
            })
            .await;
        if !matches!(kept, Ok(true)) {
            store::delete(record.id, cx)
                .await
                .map_err(|_| REMOVE_FAILED.to_owned())?;
            kept?;
            self.edit(cx, move |entry| {
                if entry.is_some_and(|r| r.id == record.id && r.state == State::Removing) {
                    *entry = None;
                }
            })
            .await?;
            return Err(SAVE_FAILED.into());
        }
        Ok(())
    }
}

impl Remember {
    pub(crate) fn block(&self) {
        self.cancel_read();
        self.run.blocked.set(true);
    }
}

impl Vault {
    pub(crate) fn mark_locked(&mut self, cx: &mut Context<Self>) {
        self.remember.block();
        let Some(records) = self.remember.records.clone() else {
            return;
        };
        // The step before it can wait for a question of the Keychain, and a quit does not.
        let early = (self.remember.run.pending.get() > 0).then(|| {
            cx.background_executor()
                .spawn(async move { records.mark() })
        });
        self.queue_password(Work::Mark(early), cx);
    }

    /// A password opened an old version. The main one ends the mark of a lock.
    pub(crate) fn typed_password(&mut self, password: SecretString, cx: &mut Context<Self>) {
        let Some(records) = self.remember.records.clone() else {
            return;
        };
        let root = PathBuf::from(&self.path);
        let pending = self.remember.run.pending.get() > 0;
        let job = cx.background_executor().spawn(async move {
            if !pending {
                records.load().ok().flatten().filter(|r| r.locked)?;
            }
            let main = MainPassword::verify(&root, password)?;
            Some(hash(main.check.as_bytes()))
        });
        self.queue_password(Work::Clear(job), cx);
    }

    pub(crate) fn typed_main(&mut self, main: &MainPassword, cx: &mut Context<Self>) {
        let check = hash(main.check.as_bytes());
        self.queue_password(Work::Clear(Task::ready(Some(check))), cx);
    }
}

/// What a new start of the app does.
#[cfg(test)]
pub(crate) fn forget_runs(cx: &mut App) {
    cx.set_global(Runs::default());
}

pub(crate) fn writes_pending(cx: &App) -> bool {
    cx.try_global::<Runs>()
        .is_some_and(|runs| runs.0.values().any(|run| run.pending.get() > 0))
}

impl Remember {
    pub(crate) fn refresh(&self, vault: gpui_kit::WeakEntity<Vault>, cx: &App) {
        let Some(records) = self.records.clone() else {
            return;
        };
        let run = self.run.clone();
        let generation = run.generation.get();
        cx.spawn(async move |cx| {
            let (record, check) = cx
                .background_executor()
                .spawn(async move {
                    (
                        records.load(),
                        crate::secret::read_check(Path::new(&records.key)).is_some(),
                    )
                })
                .await;
            if run.pending.get() == 0 && run.generation.get() == generation {
                let changed = run.saw(record.clone()) != Some(record);
                if run.has_check.replace(check) != check || changed {
                    vault.update(cx, |_, cx| cx.notify()).ok();
                }
            }
        })
        .detach();
    }

    pub(crate) fn switch(&self) -> (bool, bool, Option<String>) {
        let state = self.run.record.borrow();
        let on = self
            .run
            .target
            .get()
            .unwrap_or(matches!(&*state, Some(Ok(Some(r))) if r.state != State::Adding));
        let why = match state.as_ref() {
            Some(Err(why)) => Some(why.clone()),
            None => Some("Cannot find the config folder.".into()),
            _ if !on && !self.run.has_check.get() => Some("Set up the main password first.".into()),
            _ => None,
        };
        (
            on,
            why.is_none(),
            why.or_else(|| self.run.error.borrow().clone()),
        )
    }
}
