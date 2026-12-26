use super::*;
use crate::secret::read_check;
use rnote_seal::{Error, SecretString};

const ASK: &str = "The saved password did not work. Type the main password.";

enum Answer {
    Open(MainPassword),
    Forget(Work),
    Keep,
    Ask,
}

impl Remember {
    pub(crate) fn cancel_read(&self) {
        self.stop_source();
        self.run
            .generation
            .set(self.run.generation.get().wrapping_add(1));
    }

    pub(crate) fn can_read(&self) -> bool {
        !self.run.failed.get()
            && !self.run.blocked.get()
            && self.run.pending.get() == 0
            && matches!(
                *self.run.record.borrow(),
                Some(Ok(Some(Record {
                    state: State::On,
                    locked: false,
                    ..
                })))
            )
    }
}

impl Vault {
    pub(crate) fn read_password(&mut self, cx: &mut Context<Self>) {
        if self.config.password.is_some() {
            return;
        }
        let Some(records) = self.remember.records.clone() else {
            return;
        };
        let run = self.remember.run.clone();
        if run.reading.replace(true) {
            return;
        }
        let generation = run.generation.get();
        cx.spawn(async move |this, cx| {
            let current = || generation == run.generation.get() && !run.blocked.get();
            let result = records.read(&run, &current, cx).await;
            run.reading.set(false);
            if !current() {
                return;
            }
            this.update(cx, |v, cx| match result {
                _ if v.config.password.is_some() => (),
                Ok(Answer::Open(main)) => v.use_remembered(main, cx),
                Ok(Answer::Ask) => v.set_notice(ASK.into(), cx),
                Ok(Answer::Forget(work)) => v.queue_password(work, cx),
                Ok(Answer::Keep) => (),
                Err(message) => v.set_notice(message, cx),
            })
            .ok();
        })
        .detach();
    }
}

impl Records {
    async fn read(
        &self,
        run: &Run,
        current: impl Fn() -> bool,
        cx: &AsyncApp,
    ) -> Result<Answer, String> {
        let entry = self.edit(cx, |entry| *entry).await;
        run.saw(entry.clone());
        let entry = entry?;
        let Some(record) = entry.filter(|r| r.state == State::On && !r.locked) else {
            return Ok(Answer::Keep);
        };
        let root = self.key.clone();
        let Some(check) = cx
            .background_executor()
            .spawn(async move { read_check(Path::new(&root)) })
            .await
        else {
            return Ok(Answer::Keep);
        };
        if !current() {
            return Ok(Answer::Keep);
        }
        let bytes = match store::read(record.id, cx).await {
            Ok(bytes) => bytes,
            Err(()) => {
                run.failed.set(true);
                return Err("Could not read the saved password. Type it to unlock.".into());
            }
        };
        if !current() || !self.edit(cx, move |entry| *entry == Some(record)).await? {
            return Ok(Answer::Keep);
        }
        let root = self.key.clone();
        let answer = cx
            .background_executor()
            .spawn(async move {
                let root = Path::new(&root);
                if read_check(root).as_ref() != Some(&check) {
                    return Answer::Keep;
                }
                let Some(bytes) = bytes else {
                    return Answer::Forget(Work::Missing(record));
                };
                let seen = hash(check.as_bytes());
                let known =
                    seen == record.check || crate::secret::installed_check(root) == Some(seen);
                let forget = Answer::Forget(Work::Remove(record, Some(seen)));
                let Ok(password) = std::str::from_utf8(&bytes) else {
                    return if known { forget } else { Answer::Ask };
                };
                let result = MainPassword::checked(check.clone(), SecretString::from(password));
                if read_check(root).as_ref() != Some(&check) {
                    return Answer::Keep;
                }
                match result {
                    Ok(main) => Answer::Open(main),
                    Err(Error::WrongPassphrase) if known => forget,
                    Err(_) => Answer::Ask,
                }
            })
            .await;
        let check = match &answer {
            Answer::Open(main) => hash(main.check.as_bytes()),
            _ => record.check,
        };
        let is_same = move |entry: &mut Option<Record>| {
            let entry = entry.as_mut().filter(|r| **r == record);
            // Another device can have made a new check for the same password.
            entry.map(|r| r.check = check).is_some()
        };
        if current() && self.edit(cx, is_same).await? {
            Ok(answer)
        } else {
            Ok(Answer::Keep)
        }
    }
}
