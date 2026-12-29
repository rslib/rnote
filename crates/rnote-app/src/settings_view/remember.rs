use super::rows::{Control, Row};
use super::*;
use crate::secret::MainPassword;
use crate::vault::remember::{Remember, store};

#[cfg(target_os = "macos")]
const LABEL: &str = "Remember on this Mac";
#[cfg(target_os = "macos")]
const HELP: &str = "Keeps the main password in your Keychain. After a lock, you type it again.";
#[cfg(target_os = "linux")]
const LABEL: &str = "Remember on this computer";
#[cfg(target_os = "linux")]
const HELP: &str = "Keeps the main password in your system keyring, where your other programs can read it. After a lock, you type it again.";

pub(super) struct Password {
    pub input: Entity<InputState>,
    pub lifetime: std::rc::Weak<()>,
    _submit: Subscription,
}

impl SettingsView {
    pub(super) fn remember_rows(&self, remember: &Remember, rows: &mut Vec<Row>) {
        let (on, enabled, why) = remember.switch();
        if let Some(source) = &self.facts.config.password {
            use rnote_core::config::PasswordSource;
            let help = match source {
                PasswordSource::Command { .. } | PasswordSource::Vault { .. } => {
                    "Not needed. A command gives the password."
                }
                _ => "Not needed. config.ts gives the password.",
            };
            let why = why.filter(|_| on);
            let help = why.map_or_else(|| help.to_owned(), |why| format!("{help} {why}"));
            // An entry that is there from before can still go.
            let act = if on && enabled {
                Act::Remember(false)
            } else {
                Act::Disabled
            };
            rows.push(Row::new(
                "remember",
                LABEL,
                help,
                Control::Switch { on, act },
            ));
            return;
        }
        let help = why.map_or_else(|| HELP.to_owned(), |why| format!("{HELP} {why}"));
        let act = if enabled {
            Act::Remember(!on)
        } else {
            Act::Disabled
        };
        rows.push(Row::new(
            "remember",
            LABEL,
            help,
            Control::Switch { on, act },
        ));
        if self.password.is_some() && !on {
            rows.push(Row::new(
                "remember-input",
                "Main password",
                if cfg!(target_os = "macos") {
                    "Press Return to save or Esc to cancel."
                } else {
                    "Press Enter to save or Esc to cancel."
                },
                Control::Password,
            ));
        }
    }

    pub(crate) fn toggle_remember(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &self.open else { return };
        let vault = open.vault.clone();
        if on && vault.read(cx).config.password.is_some() {
            return;
        }
        self.toast = None;
        if !on {
            self.password = None;
            vault.update(cx, |v, cx| v.save_password(None, cx));
            return;
        }
        if self.password.take().is_some() {
            self.show(window, cx);
            return;
        }
        let workspace = open.workspace.clone();
        if self.page != Page::Secret || !self.query.is_empty() {
            self.go_to(Page::Secret, window, cx);
        }
        let lifetime = vault.read(cx).secrets.lifetime();
        cx.spawn_in(window, async move |this, cx| {
            let available = store::available(cx).await;
            this.update_in(cx, |this, window, cx| {
                if vault.read(cx).config.password.is_some()
                    || this.closed
                    || this.scope != ConfigScope::Vault
                    || this.page != Page::Secret
                    || lifetime.upgrade().is_none()
                {
                    return;
                }
                if !available {
                    return this.say("The system keyring is not available.".into(), true, cx);
                }
                // A second click got here first.
                if vault.read(cx).remember.switch().0 {
                    return;
                }
                if let Some(main) = vault.read(cx).secrets.main() {
                    vault.update(cx, |v, cx| v.save_password(Some(main), cx));
                    return;
                }
                let input = workspace.update(cx, |w, cx| {
                    w.start_idle(cx);
                    w.password_input("Main password", window, cx)
                });
                let submit =
                    cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            this.submit_password(window, cx);
                        }
                    });
                let focus = input.focus_handle(cx);
                this.password = Some(Password {
                    input,
                    lifetime,
                    _submit: submit,
                });
                this.show(window, cx);
                window.focus(&focus, cx);
            })
            .ok();
        })
        .detach();
    }

    fn submit_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = &self.password else { return };
        let Some(open) = &self.open else { return };
        let root = open.root.clone();
        let vault = open.vault.clone();
        let input = ask.input.clone();
        let password = input.read(cx).value().to_string().into();
        input.update(cx, |i, cx| i.set_value("", window, cx));
        let job = cx
            .background_executor()
            .spawn(async move { MainPassword::verify(&root, password) });
        cx.spawn_in(window, async move |this, cx| {
            let checked = job.await;
            this.update_in(cx, |this, window, cx| {
                if vault.read(cx).config.password.is_some()
                    || this.closed
                    || this
                        .password
                        .as_ref()
                        .is_none_or(|ask| ask.input != input || ask.lifetime.upgrade().is_none())
                {
                    return;
                }
                let Some(main) = checked else {
                    this.say("Check the main password and try again.".into(), true, cx);
                    window.focus(&input.focus_handle(cx), cx);
                    return;
                };
                this.password = None;
                this.toast = None;
                vault.update(cx, |v, cx| v.save_password(Some(main), cx));
                this.show(window, cx);
            })
            .ok();
        })
        .detach();
    }
}
