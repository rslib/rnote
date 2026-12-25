use super::*;
use crate::secret::read_check;
use rnote_seal::{Error, SecretString};

enum Answer {
    Open(MainPassword),
    Forget(Work),
    Keep,
}

impl Remember {
    pub(crate) fn cancel_read(&self) {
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
                Ok(Answer::Open(main)) => v.use_remembered(main, cx),
                Ok(Answer::Forget(work)) => {
                    v.queue_password(work, cx);
                    v.set_notice("rnote no longer remembers the main password.".into(), cx);
                }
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
                let forget = if bytes.is_none() {
                    Work::Missing(record)
                } else {
                    Work::Remove(record)
                };
                let password = bytes
                    .as_ref()
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .map(SecretString::from);
                let same = hash(check.as_bytes()) == record.check;
                if same && password.is_none() {
                    return Answer::Forget(forget);
                }
                let result =
                    MainPassword::checked(check.clone(), password.unwrap_or_else(|| "".into()));
                if read_check(root).as_ref() != Some(&check) {
                    return Answer::Keep;
                }
                match result {
                    Ok(main) if same => Answer::Open(main),
                    Ok(_) | Err(Error::WrongPassphrase) => Answer::Forget(forget),
                    Err(_) => Answer::Keep,
                }
            })
            .await;
        if current() && self.edit(cx, move |entry| *entry == Some(record)).await? {
            Ok(answer)
        } else {
            Ok(Answer::Keep)
        }
    }
}
