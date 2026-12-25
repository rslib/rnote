use super::*;
use crate::secret::{read_check, set_hint};

impl Form {
    pub(super) fn ready(&self, main: bool, cx: &App) -> bool {
        let name = self.name.read(cx).value();
        let pass = self.pass.read(cx).value();
        !self.busy
            && sidebar::tree::renamed_path("new.md", &name).is_some()
            && if self.setup || self.own {
                valid_hint(&pass, &self.hint.read(cx).value())
                    && self.score == zxcvbn::Score::Four
                    && pass == self.again.read(cx).value()
            } else {
                main || !pass.is_empty()
            }
    }
}

impl Workspace {
    pub(super) fn create_secret(&mut self, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        if v.config.lock_after_ms.is_none() {
            return;
        }
        let root = PathBuf::from(&v.path);
        let held = v.secrets.main.clone();
        let Some(f) = self
            .secrets
            .form
            .as_mut()
            .filter(|f| f.ready(held.is_some(), cx))
        else {
            return;
        };
        let Some(name) = sidebar::tree::renamed_path("new.md", &f.name.read(cx).value()) else {
            return;
        };
        let path = format!("{name}.enc");
        if v.has_note(&path) {
            f.error = Some("That name is in use.");
            cx.notify();
            return;
        }
        let id = f.name.entity_id();
        let pane = self.layout.focused;
        let clue = f.hint.read(cx).value().to_string();
        let hint_root = root.clone();
        let (setup, own) = (f.setup, f.own);
        let check = f.check.clone();
        let password = if setup || own {
            None
        } else {
            held.as_ref().map(|m| m.password.clone())
        }
        .unwrap_or_else(|| f.pass.read(cx).value().to_string().into());
        f.busy = true;
        f.error = None;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let changed = "The main password changed. Open this page again.";
            if read_check(&root) != check {
                return Err(changed);
            }
            let main = if setup {
                Some(MainPassword::prepare(password.clone())?)
            } else if own {
                let same = match held {
                    Some(main) => main.password.expose_secret() == password.expose_secret(),
                    None => MainPassword::verify(&root, password.clone()).is_some(),
                };
                if same {
                    return Err("Choose a password different from your main password.");
                }
                None
            } else if held.is_some() {
                held
            } else {
                let Some(check) = check.clone() else {
                    return Ok(None);
                };
                match MainPassword::checked(check, password.clone()) {
                    Ok(main) => Some(main),
                    Err(rnote_seal::Error::WrongPassphrase) => {
                        return Err("That is not the password. Try again.");
                    }
                    Err(_) => return Ok(None),
                }
            };
            let armor = if !setup && let Some(main) = &main {
                main.seal_new(&root, "")?
            } else {
                serial(|| seal("", &password)).map_err(|_| "Could not encrypt the note.")?
            };
            if read_check(&root) != check {
                return Err(changed);
            }
            if setup && let Some(main) = &main {
                main.install(&root)?;
            }
            let hint_failed = setup && set_hint(&root, None, &clue).is_err();
            Ok(Some((main, password, armor, hint_failed, clue)))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let Ok(Some((made, password, hint_failed, clue))) = this.update(cx, |w, cx| {
                if w.expire_secrets(cx) || w.vault.read(cx).config.lock_after_ms.is_none() {
                    return None;
                }
                let form = w
                    .secrets
                    .form
                    .as_mut()
                    .filter(|f| f.name.entity_id() == id)?;
                let (main, password, armor, hint_failed, clue) = match result {
                    Ok(Some(x)) => x,
                    Ok(None) => {
                        form.setup = true;
                        form.error =
                            Some("Set up the main password again. The check file is damaged.");
                        form.busy = false;
                        cx.notify();
                        return None;
                    }
                    Err(msg) => {
                        form.error = Some(msg);
                        form.busy = false;
                        cx.notify();
                        return None;
                    }
                };
                if setup {
                    form.check = main.as_ref().map(|m| m.check.clone());
                }
                if main.is_some() {
                    w.vault.update(cx, |v, cx| {
                        v.secrets.main = main;
                        cx.refresh_windows();
                    });
                    form.setup = false
                }
                Some((
                    w.vault.update(cx, |v, cx| v.create(path, armor, cx)),
                    password,
                    hint_failed,
                    clue,
                ))
            }) else {
                return;
            };
            let made = made.await;
            let hint_failed = if own && let Some(path) = made.clone() {
                cx.background_executor()
                    .spawn(async move { set_hint(&hint_root, Some(&path), &clue).is_err() })
                    .await
            } else {
                hint_failed
            };
            this.update(cx, |w, cx| {
                if w.expire_secrets(cx) {
                    return;
                }
                let Some(f) = w.secrets.form.as_mut().filter(|f| f.name.entity_id() == id) else {
                    return;
                };
                let Some(path) = made else {
                    f.busy = false;
                    f.error = Some("Could not create the note. Try again.");
                    cx.notify();
                    return;
                };
                if hint_failed {
                    w.set_notice("Could not save the hint.".into(), cx)
                }
                w.close_tab_in(pane, NEW, cx);
                w.open_note(&path, cx);
                if own {
                    w.vault.update(cx, |v, cx| {
                        v.secrets.own.insert(path, password);
                        cx.refresh_windows();
                    });
                }
            })
            .ok();
        })
        .detach();
    }
}
