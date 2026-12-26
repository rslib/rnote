use super::*;
use std::time::Instant;

#[derive(Clone, Copy)]
pub(super) enum Reason {
    Hand,
    Idle,
    #[cfg(any(target_os = "macos", test))]
    Sleep,
    Changed,
    Quit,
}

pub(super) struct Idle {
    last: Instant,
    pub(super) wall: std::time::SystemTime,
    _timer: Task<()>,
    #[cfg(target_os = "macos")]
    pub(super) screen: mac::Screen,
    #[cfg(target_os = "macos")]
    _sleep: Subscription,
}

impl Workspace {
    /// Closes the secret notes of this window. The last window of a vault also locks it.
    pub(crate) fn lock_window(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault.clone();
        let shared = vault.read(cx).windows().any(|w| w.entity_id() != self.id);
        if shared {
            self.close_secrets(cx);
        } else {
            self.lock(cx);
        }
    }

    pub(crate) fn lock_windows(&mut self, cx: &mut Context<Self>) {
        self.lock_for(Reason::Hand, cx);
    }

    pub(crate) fn lock_for_quit(&mut self, cx: &mut Context<Self>) {
        self.lock_for(Reason::Quit, cx);
    }

    pub(super) fn lock_for(&mut self, reason: Reason, cx: &mut Context<Self>) {
        let others = self
            .vault
            .read(cx)
            .windows()
            .filter(|w| w.entity_id() != self.id)
            .collect::<Vec<_>>();
        if matches!(reason, Reason::Hand) {
            self.vault.update(cx, |v, cx| v.mark_locked(cx));
        } else if others.iter().any(|w| w.read(cx).has_secrets()) {
            self.vault.read(cx).remember.block();
        }
        self.lock(cx);
        cx.refresh_windows();
        for w in others {
            w.update(cx, |w, cx| w.close_secrets(cx));
        }
    }

    pub(crate) fn secret_focus(&mut self, cx: &mut Context<Self>) {
        self.expire_secrets(cx);
        if self.vault.read(cx).secrets.main.is_some() {
            self.load_check(false, cx);
        }
    }

    pub(super) fn load_check(&mut self, setup: bool, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.vault.read(cx).path);
        let before = self
            .vault
            .read(cx)
            .secrets
            .main
            .as_ref()
            .map(|m| m.check.clone());
        let job = cx
            .background_executor()
            .spawn(async move { crate::secret::read_check(&root) });
        let task = cx.spawn(async move |this, cx| {
            let check = job.await;
            this.update(cx, |w, cx| {
                let v = w.vault.read(cx);
                if !v.secrets.changing
                    && before.is_some()
                    && before != check
                    && v.secrets.main.as_ref().map(|m| &m.check) == before.as_ref()
                {
                    w.lock_for(Reason::Changed, cx);
                    w.vault.update(cx, |v, cx| {
                        v.set_notice(
                            "The main password was changed on another device. Type the new one."
                                .into(),
                            cx,
                        )
                    });
                    return;
                }
                if setup {
                    w.focus_note = matches!(w.layout.current(), Some(NEW | CHANGE));
                    w.secrets.setup_check = Some(check);
                    w.secrets.checking = None;
                }
                cx.notify();
            })
            .ok();
        });
        if setup {
            self.secrets.checking = Some(task);
        } else {
            task.detach();
        }
    }

    pub(crate) fn secret_input(&mut self, cx: &mut Context<Self>) {
        if self.expire_secrets(cx) {
            cx.stop_propagation();
        } else if self.vault.read(cx).secrets.idle.is_some() {
            self.vault.update(cx, |v, cx| v.touch_idle(cx));
        }
    }

    pub(in crate::workspace) fn expire_secrets(&mut self, cx: &mut Context<Self>) -> bool {
        let v = self.vault.read(cx);
        if v.secrets.idle.is_some() && v.remaining(cx).is_zero() {
            self.lock_for(Reason::Idle, cx);
            return true;
        }
        false
    }

    pub(crate) fn start_idle(&mut self, cx: &mut Context<Self>) {
        if self.vault.read(cx).secrets.idle.is_none() {
            self.vault.update(cx, Vault::start_idle);
        }
    }
}

impl Vault {
    pub(crate) fn can_lock(&self, cx: &App) -> bool {
        self.remember.on()
            || self.remember.source_pending()
            || self.secrets.has_password()
            || self.windows().any(|w| w.read(cx).has_secrets())
    }

    pub(super) fn touch_idle(&mut self, cx: &App) {
        if let Some(idle) = &mut self.secrets.idle {
            idle.wall = std::time::SystemTime::now();
            idle.last = cx.background_executor().now();
        }
    }

    pub(super) fn remaining(&self, cx: &App) -> Duration {
        let Some(idle) = &self.secrets.idle else {
            return Duration::ZERO;
        };
        #[cfg(target_os = "macos")]
        if idle.screen.locked() {
            return Duration::ZERO;
        }
        let ms = self.config.lock_after_ms.unwrap_or(300_000).max(60_000);
        Duration::from_millis(ms).saturating_sub(
            cx.background_executor()
                .now()
                .saturating_duration_since(idle.last)
                .max(idle.wall.elapsed().unwrap_or_default()),
        )
    }

    fn start_idle(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let weak = cx.weak_entity();
        self.secrets.idle = Some(Idle {
            wall: std::time::SystemTime::now(),
            last: cx.background_executor().now(),
            #[cfg(target_os = "macos")]
            screen: mac::Screen::new(cx),
            #[cfg(target_os = "macos")]
            _sleep: cx.on_system_sleep(move |cx| {
                if let Some(w) = weak.upgrade().and_then(|v| v.read(cx).windows().next()) {
                    w.update(cx, |w, cx| w.lock_for(Reason::Sleep, cx));
                }
            }),
            _timer: cx.spawn(async move |this, cx| {
                while let Ok(wait) = this.update(cx, |w, cx| w.remaining(cx)) {
                    if wait.is_zero() {
                        if let Ok(Some(w)) = this.read_with(cx, |v, _| v.windows().next()) {
                            w.update(cx, |w, cx| w.expire_secrets(cx));
                        }
                        break;
                    }
                    cx.background_executor()
                        .timer(wait.min(Duration::from_secs(60)))
                        .await;
                    if let Ok(Some(w)) = this.read_with(cx, |v, _| v.windows().next()) {
                        w.update(cx, |w, cx| w.secret_focus(cx));
                    }
                }
            }),
        });
    }
}
