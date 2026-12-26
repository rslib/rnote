use super::*;

impl Workspace {
    pub(in crate::workspace) fn try_remembered(&mut self, path: &str, cx: &mut Context<Self>) {
        if !rnote_core::is_sealed_path(path)
            || history_view::is_history_tab(path)
            || self.expire_secrets(cx)
        {
            return;
        }
        let key = (self.layout.focused, path.to_owned());
        if self.secrets.wait_for_click.remove(&key) {
            cx.notify();
        }
        if self.is_unlocked(path) {
            return;
        }
        if !*self.ext.ready.borrow() {
            let mut ready = self.ext.ready.subscribe();
            let path = path.to_owned();
            let vault = self.vault.clone();
            let generation = vault.read(cx).remember.generation();
            cx.spawn(async move |this, cx| {
                if ready.wait_for(|ready| *ready).await.is_ok() {
                    this.update(cx, |w, cx| {
                        if !w.ext.left
                            && w.layout.focused == key.0
                            && !w.secrets.wait_for_click.contains(&key)
                            && w.layout.current() == Some(path.as_str())
                            && w.vault == vault
                            && vault.read(cx).remember.generation() == generation
                        {
                            w.try_remembered(&path, cx);
                        }
                    })
                    .ok();
                }
            })
            .detach();
            return;
        }
        let vault = self.vault.read(cx);
        if vault.can_open_alone()
            && !vault.secrets.own.contains_key(path)
            && !vault.secrets.changing
        {
            if vault.config.password.is_some() {
                self.retry_password(cx);
            } else {
                self.start_idle(cx);
                self.vault.update(cx, Vault::read_password);
            }
        }
    }

    pub(in crate::workspace) fn retry_password(&mut self, cx: &mut Context<Self>) {
        self.run_source(None, cx);
    }

    fn run_source(
        &mut self,
        approved: Option<&rnote_client::script::CommandAsk>,
        cx: &mut Context<Self>,
    ) {
        let v = self.vault.read(cx);
        if v.config.password.is_none()
            || v.secrets.main.is_some()
            || v.secrets.changing
            || self.expire_secrets(cx)
        {
            return;
        }
        self.start_idle(cx);
        let trust = self.ext.command_trust.clone();
        self.vault
            .update(cx, |v, cx| v.read_source(self.id, trust, approved, cx));
    }

    pub(in crate::workspace) fn answer_password(
        &mut self,
        ask: &rnote_client::script::CommandAsk,
        yes: bool,
        cx: &mut Context<Self>,
    ) {
        let v = self.vault.read(cx);
        if v.remember.source_ask().as_ref() != Some(ask) {
            return;
        }
        if !yes {
            v.refuse_source();
            cx.refresh_windows();
            return;
        }
        if let Err(e) = self
            .ext
            .command_trust
            .allow(&self.vault_root(cx), &ask.password_key())
        {
            return self.set_notice(format!("Could not save the answer: {e}"), cx);
        }
        self.run_source(Some(ask), cx);
    }
}

impl Vault {
    /// The saved password is not in memory yet, and a click may read it.
    pub(super) fn can_open_alone(&self) -> bool {
        self.secrets.main.is_none()
            && if self.config.password.is_some() {
                self.remember.can_source()
            } else {
                self.remember.can_read()
            }
    }

    pub(crate) fn use_remembered(&mut self, main: MainPassword, cx: &mut Context<Self>) {
        if self.secrets.main.is_none() && !self.secrets.changing && !self.remaining(cx).is_zero() {
            self.secrets.main = Some(main);
            cx.notify();
            cx.refresh_windows();
        }
    }
}

impl Workspace {
    /// The next click opens the note of this pane with no password.
    pub(in crate::workspace) fn opens_alone(&self, v: &PaneView, cx: &App) -> bool {
        let shown = v.tabs.get(v.active);
        shown.is_some_and(|p| rnote_core::is_sealed_path(p) && !history_view::is_history_tab(p))
            && self.vault.read(cx).can_open_alone()
    }

    pub(super) fn has_secrets(&self) -> bool {
        self.secrets.part.is_some() || !self.secrets.open.is_empty()
    }
}

impl Session {
    pub(crate) fn has_password(&self) -> bool {
        self.main.is_some() || !self.own.is_empty() || !self.kept.is_empty()
    }

    pub(crate) fn lifetime(&self) -> std::rc::Weak<()> {
        Rc::downgrade(&self.lifetime)
    }

    pub(crate) fn main(&self) -> Option<MainPassword> {
        self.main.clone()
    }
}
