use super::*;
use std::time::Instant;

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
    pub(in crate::workspace) fn lock_windows(&mut self, cx: &mut Context<Self>) {
        let others = self
            .vault
            .read(cx)
            .windows()
            .filter(|w| w.entity_id() != self.id)
            .collect::<Vec<_>>();
        self.lock(cx);
        for w in others {
            w.update(cx, |w, cx| w.lock(cx));
        }
    }

    pub(crate) fn secret_focus(&mut self, cx: &mut Context<Self>) {
        self.expire_secrets(cx);
        self.secrets.main(Path::new(&self.vault.read(cx).path));
    }

    pub(crate) fn secret_input(&mut self, cx: &mut Context<Self>) {
        if self.expire_secrets(cx) {
            cx.stop_propagation();
        } else if let Some(idle) = &mut self.secrets.idle {
            idle.wall = std::time::SystemTime::now();
            idle.last = cx.background_executor().now();
        }
    }

    fn remaining(&self, cx: &App) -> Duration {
        let Some(idle) = &self.secrets.idle else {
            return Duration::ZERO;
        };
        #[cfg(target_os = "macos")]
        if idle.screen.locked() {
            return Duration::ZERO;
        }
        let ms = self
            .vault
            .read(cx)
            .config
            .lock_after_ms
            .unwrap_or(300_000)
            .max(60_000);
        Duration::from_millis(ms).saturating_sub(
            cx.background_executor()
                .now()
                .saturating_duration_since(idle.last)
                .max(idle.wall.elapsed().unwrap_or_default()),
        )
    }

    pub(in crate::workspace) fn expire_secrets(&mut self, cx: &mut Context<Self>) -> bool {
        if self.secrets.idle.is_some() && self.remaining(cx).is_zero() {
            self.lock(cx);
            return true;
        }
        false
    }

    pub(super) fn start_idle(&mut self, cx: &mut Context<Self>) {
        if self.secrets.idle.is_some() {
            return;
        }
        #[cfg(target_os = "macos")]
        let weak = cx.weak_entity();
        self.secrets.idle = Some(Idle {
            wall: std::time::SystemTime::now(),
            last: cx.background_executor().now(),
            #[cfg(target_os = "macos")]
            screen: mac::Screen::new(cx),
            #[cfg(target_os = "macos")]
            _sleep: cx.on_system_sleep(move |cx| {
                weak.update(cx, |w, cx| w.lock(cx)).ok();
            }),
            _timer: cx.spawn(async move |this, cx| {
                while let Ok(wait) = this.update(cx, |w, cx| w.remaining(cx)) {
                    if wait.is_zero() {
                        this.update(cx, |w, cx| w.expire_secrets(cx)).ok();
                        break;
                    }
                    cx.background_executor()
                        .timer(wait.min(Duration::from_secs(60)))
                        .await;
                }
            }),
        });
    }
}
