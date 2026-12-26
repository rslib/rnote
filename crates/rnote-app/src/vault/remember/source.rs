use super::*;
use crate::secret::{hint, read_check};
use gpui_kit::EntityId;
use rnote_client::command::{Reason, password_command, run_password};
use rnote_client::script::CommandAsk;
use rnote_client::trust::CommandTrust;
use rnote_core::config::PasswordSource;

#[derive(Default)]
pub(super) enum Source {
    #[default]
    Ready,
    Running(EntityId, oneshot::Sender<()>),
    Asking(EntityId, CommandAsk, Hash),
    Stopped,
    Refused(PasswordSource),
    Failed(String, Option<String>, PasswordSource),
}

enum Outcome {
    Missing,
    Ask(CommandAsk, Hash),
    Open(MainPassword),
    Failed(&'static str),
}

impl Remember {
    pub(crate) fn can_source(&self) -> bool {
        !self.run.blocked.get() && matches!(*self.run.source.borrow(), Source::Ready)
    }

    pub(crate) fn source_pending(&self) -> bool {
        matches!(
            *self.run.source.borrow(),
            Source::Running(..) | Source::Asking(..)
        )
    }

    pub(crate) fn source_running(&self) -> bool {
        matches!(*self.run.source.borrow(), Source::Running(..))
    }

    pub(crate) fn source_ask(&self) -> Option<CommandAsk> {
        match &*self.run.source.borrow() {
            Source::Asking(_, ask, _) => Some(ask.clone()),
            _ => None,
        }
    }

    pub(crate) fn source_failure(&self) -> Option<(String, Option<String>)> {
        match &*self.run.source.borrow() {
            Source::Failed(why, hint, _) => Some((why.clone(), hint.clone())),
            _ => None,
        }
    }

    /// Keep failures and refusals across a switch of vaults.
    pub(crate) fn change_source(&self, new: Option<&PasswordSource>) {
        let keep = match &*self.run.source.borrow() {
            Source::Refused(of) | Source::Failed(.., of) => new.is_none_or(|new| new == of),
            _ => false,
        };
        if !keep {
            self.reset_source();
        }
    }

    pub(crate) fn loaded_config(&self, hash: Option<Hash>) {
        if self.run.own_config.replace(hash) != hash
            && matches!(&*self.run.source.borrow(), Source::Failed(.., of) if !matches!(of, PasswordSource::Vault { .. }))
        {
            self.reset_source();
        }
    }

    pub(crate) fn reset_source(&self) {
        if self.run.reading.get() || self.source_pending() {
            self.cancel_read();
        }
        self.run.source.replace(Source::Ready);
    }

    pub(super) fn stop_source(&self) {
        if self.source_pending()
            && let Source::Running(_, cancel) = self.run.source.replace(Source::Stopped)
        {
            let _ = cancel.send(());
        }
    }

    pub(crate) fn leave_source(&self, id: EntityId) {
        let leaving = match &*self.run.source.borrow() {
            Source::Running(owner, _) | Source::Asking(owner, ..) => *owner == id,
            _ => false,
        };
        if leaving {
            self.cancel_read();
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.run.generation.get()
    }
}

impl Vault {
    pub(crate) fn refuse_source(&self) {
        self.remember.cancel_read();
        if let Some(source) = &self.config.password {
            self.remember
                .run
                .source
                .replace(Source::Refused(source.clone()));
        }
    }

    pub(crate) fn read_source(
        &mut self,
        owner: EntityId,
        trust: CommandTrust,
        approved: Option<&CommandAsk>,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.config.password.clone() else {
            return;
        };
        let run = self.remember.run.clone();
        let expected = match (&*run.source.borrow(), approved) {
            (Source::Asking(_, ask, check), Some(saved)) if ask == saved => Some(*check),
            (Source::Running(..) | Source::Asking(..), _) | (_, Some(_)) => return,
            _ => None,
        };
        let root = PathBuf::from(&self.path);
        let generation = run.generation.get();
        let own_config = run.own_config.get();
        let (cancel, stop) = oneshot::channel();
        run.source.replace(Source::Running(owner, cancel));
        let job = cx.background_executor().spawn(async move {
            let result = unlock(&root, &source, &trust, expected, stop);
            let clue = matches!(result, Outcome::Failed(_))
                .then(|| hint(&root, ""))
                .flatten();
            (result, clue, source)
        });
        cx.spawn(async move |this, cx| {
            let (result, clue, source) = job.await;
            this.update(cx, |v, cx| {
                if generation != run.generation.get() || v.config.password.as_ref() != Some(&source)
                {
                    return;
                }
                let state = match result {
                    Outcome::Missing => Source::Ready,
                    Outcome::Ask(ask, check) => Source::Asking(owner, ask, check),
                    Outcome::Open(main) => {
                        v.use_remembered(main, cx);
                        Source::Stopped
                    }
                    // The own config changed during the run, so the next open tries the new one.
                    Outcome::Failed(_)
                        if own_config != run.own_config.get()
                            && !matches!(source, PasswordSource::Vault { .. }) =>
                    {
                        Source::Ready
                    }
                    Outcome::Failed(reason) => {
                        let name = super::source_name(&source);
                        let why = format!("{name} did not give a password. {reason}");
                        Source::Failed(why, clue, source)
                    }
                };
                run.source.replace(state);
                cx.notify();
                cx.refresh_windows();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

fn unlock(
    root: &Path,
    source: &PasswordSource,
    trust: &CommandTrust,
    expected: Option<Hash>,
    mut stop: oneshot::Receiver<()>,
) -> Outcome {
    let Some(check) = read_check(root) else {
        return Outcome::Missing;
    };
    if expected.is_some_and(|before| before != hash(check.as_bytes()))
        || stop.try_recv() != Err(oneshot::error::TryRecvError::Empty)
    {
        return Outcome::Failed("The check changed.");
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Outcome::Failed("It could not start.");
    };
    let result = if let PasswordSource::Vault { program, args } = source {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let Some(home) = home else {
            return Outcome::Failed("There is no home folder.");
        };
        let Ok(ask) = password_command(root, &home, program, args) else {
            return Outcome::Failed("The command was not found.");
        };
        if !trust.allows(root, &ask.password_key()) {
            return Outcome::Ask(ask, hash(check.as_bytes()));
        }
        let stopped = async {
            let _ = stop.await;
        };
        rt.block_on(run_password(root, trust, &ask, stopped))
    } else {
        #[cfg(not(test))]
        {
            rt.block_on(rnote_client::command::own_password(root, stop))
        }
        #[cfg(test)]
        {
            Err(Reason::Failed)
        }
    };
    let password = match result {
        Ok(text) if text.is_empty() => return Outcome::Failed("It gave no text."),
        Ok(text) => SecretString::from(text.as_str()),
        Err(reason) => {
            return Outcome::Failed(match reason {
                Reason::NotFound => "The command was not found.",
                Reason::TimedOut => "It took too long.",
                Reason::TooMuch => "It gave too much text.",
                Reason::NotText => "It did not give text.",
                Reason::NotAllowed => "It was stopped.",
                Reason::Failed => "It ended with an error.",
            });
        }
    };
    if read_check(root).as_ref() != Some(&check) {
        return Outcome::Failed("The check changed.");
    }
    match MainPassword::checked(check, password) {
        Ok(main) if read_check(root).as_ref() == Some(&main.check) => Outcome::Open(main),
        Err(rnote_seal::Error::WrongPassphrase) => Outcome::Failed("The password was wrong."),
        _ => Outcome::Failed("The password could not be checked."),
    }
}
