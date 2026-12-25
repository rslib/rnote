use super::*;

impl Workspace {
    pub(in crate::workspace) fn try_remembered(&mut self, path: &str, cx: &mut Context<Self>) {
        if !rnote_core::is_sealed_path(path)
            || history_view::is_history_tab(path)
            || self.is_unlocked(path)
            || self.expire_secrets(cx)
        {
            return;
        }
        let vault = self.vault.read(cx);
        if vault.can_open_alone()
            && !vault.secrets.own.contains_key(path)
            && !vault.secrets.changing
        {
            self.start_idle(cx);
            self.vault.update(cx, Vault::read_password);
        }
    }
}

impl Vault {
    /// The saved password is not in memory yet, and a click may read it.
    pub(super) fn can_open_alone(&self) -> bool {
        self.secrets.main.is_none() && self.remember.can_read()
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
        self.main.is_some() || !self.own.is_empty()
    }

    pub(crate) fn lifetime(&self) -> std::rc::Weak<()> {
        Rc::downgrade(&self.lifetime)
    }

    pub(crate) fn main(&self) -> Option<MainPassword> {
        self.main.clone()
    }
}
