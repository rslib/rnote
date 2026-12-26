use super::*;
use crate::secret::{read_check, replace_hint};
use crate::workspace::secret::convert::{
    OTHER_PASSWORD, PART_PASSWORD, PARTLY_CHANGED, SAME_PASSWORD,
};

const TOO_LARGE: &str = "This note is too large to change its password.";

// Check sizes before installation. Only the second scan needs the contents.
pub(super) fn with_secrets(
    root: &std::path::Path,
    paths: &crate::paths::Paths,
    check_only: bool,
) -> (Vec<String>, Vec<String>) {
    use rnote_client::safe_fs::{MAX_TEXT, open_in_vault, read_limit};
    let mut found = Vec::new();
    let mut large = Vec::new();
    for path in paths.iter() {
        let sealed = rnote_core::is_sealed_path(path);
        if !sealed && !is_note_path(path) {
            continue;
        }
        if sealed || check_only {
            if open_in_vault(root, path)
                .and_then(|f| f.metadata())
                .is_ok_and(|m| m.len() > read_limit(path))
            {
                if sealed
                    && read_vault_head(root, path, 512)
                        .is_some_and(|s| !s.trim_start().starts_with(AGE_HEADER))
                {
                    continue;
                }
                large.push(path.to_owned());
                if check_only {
                    break;
                }
                continue;
            }
        } else {
            match vault_files::read_in_vault(root, path, MAX_TEXT) {
                Ok(text) if rnote_core::secret_parts(&text).is_empty() => continue,
                Err(e) if e.kind() == std::io::ErrorKind::FileTooLarge => {
                    large.push(path.to_owned());
                    continue;
                }
                _ => {}
            }
        }
        if !check_only {
            found.push(path.to_owned());
        }
    }
    (found, large)
}

#[derive(Default)]
pub(in crate::workspace::secret) struct Rotation {
    pub(super) done: usize,
    pub(super) changed: usize,
    pub(super) total: usize,
    pub(super) skipped: Vec<(String, &'static str)>,
    pub(super) finished: bool,
    pub(super) moving: Option<SecretString>,
    paused: watch::Sender<bool>,
}

impl Workspace {
    pub(super) fn move_offer(&self, p: Skin, cx: &Context<Self>) -> Div {
        let me = cx.weak_entity();
        let dismiss = me.clone();
        h_flex()
            .gap(px(14.))
            .px(px(18.))
            .py(px(10.))
            .child(
                action(
                    "move-all",
                    p,
                    "Move everything this password opens to my main password",
                    move |_, cx| {
                        me.update(cx, |w, cx| w.move_everything(cx)).ok();
                    },
                )
                .debug_selector(|| "move-all".into()),
            )
            .child(action("dismiss", p, "Dismiss", move |_, cx| {
                dismiss
                    .update(cx, |w, cx| {
                        let password = w.secrets.offered().map(|(_, note)| note.password.clone());
                        w.vault.update(cx, |v, _| {
                            let hash = password.map(|p| v.secrets.hash_kept(&p));
                            v.secrets.kept.extend(hash);
                        });
                        w.secrets.offer = None;
                        cx.notify();
                    })
                    .ok();
            }))
    }

    pub(super) fn move_everything(&mut self, cx: &mut Context<Self>) {
        let Some((_, note)) = self.secrets.offered() else {
            return;
        };
        let old = note.password.clone();
        self.secrets.offer = None;
        if self.secrets.rotation.is_some() {
            self.set_notice("Finish the current password change first.".into(), cx);
            return;
        }
        self.change_main(cx);
        if let Some(r) = &mut self.secrets.rotation {
            r.moving = Some(old);
        }
    }

    pub(crate) fn change_main(&mut self, cx: &mut Context<Self>) {
        if self.vault.read(cx).config.lock_after_ms.is_none() {
            return;
        }
        if self.secrets.rotation.is_none() {
            if self.secrets.panel.is_some() {
                self.dismiss_panel(cx);
            }
            self.layout.remove_path(NEW);
            self.secrets.form = None;
            self.secrets.setup_check = None;
            self.secrets.rotation = Some(Rotation::default());
            self.load_check(true, cx);
        }
        self.layout.open(CHANGE);
        self.layout.keep(self.layout.focused, CHANGE);
        self.focus_note = true;
        self.layout_changed(cx);
    }

    pub(super) fn change_footer(
        &self,
        body: Div,
        id: PaneId,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(f) = &self.secrets.form else {
            return body.into_any_element();
        };
        let me = cx.weak_entity();
        let cancel = me.clone();
        let moving = self
            .secrets
            .rotation
            .as_ref()
            .is_some_and(|r| r.moving.is_some());
        let ready = if moving {
            self.vault.read(cx).secrets.main.is_some() || !f.old.read(cx).value().is_empty()
        } else {
            f.password_ready(false, cx) && !f.old.read(cx).value().is_empty()
        };
        let warning = "If no note fails, rnote deletes old local versions of notes changed in full. Old copies in Trash, git, sync and backups still open with the old password. Keep it until all devices are up to date.";
        let submit = if moving {
            "Move everything"
        } else {
            "Change main password"
        };
        let body = body
            .child(
                div()
                    .border_t_1()
                    .border_color(fill(p.line))
                    .pt(px(14.))
                    .mb(px(18.))
                    .text_color(fill(p.muted))
                    .child(warning),
            )
            .when_some(f.error.clone(), |d, msg| {
                d.child(div().mb(px(12.)).text_color(fill(p.error)).child(msg))
            })
            .child(
                h_flex()
                    .gap(px(16.))
                    .child(button(submit, p, ready, move |_, cx| {
                        me.update(cx, |w, cx| w.run_change(cx)).ok();
                    }))
                    .child(action("cancel", p, "Cancel", move |_, cx| {
                        cancel.update(cx, |w, cx| w.close_tab(cx)).ok();
                    })),
            );
        column(id, false, p, cx).child(body).into_any_element()
    }

    pub(super) fn progress_page(&self, id: PaneId, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = &self.secrets.rotation else {
            return div().into_any_element();
        };
        let me = cx.weak_entity();
        let done = r.finished;
        let mut body = v_flex()
            .flex_none()
            .w_full()
            .max_w(px(392.))
            .gap(px(14.))
            .child(heading(
                if done {
                    "Password changed"
                } else {
                    "Change main password"
                }
                .into(),
                p,
            ))
            .child(if done {
                format!("{} of {} notes changed in full", r.changed, r.total)
            } else if r.total == 0 {
                "Saving open notes...".into()
            } else {
                format!("{} of {} notes", r.done, r.total)
            });
        if !r.skipped.is_empty() {
            body = body.child(div().font_weight(MEDIUM).child("Check these notes"));
            for (path, why) in &r.skipped {
                body = body.child(
                    v_flex()
                        .child(path.clone())
                        .child(div().text_color(fill(p.muted)).child(*why)),
                );
            }
        }
        body = body.child(h_flex().child(button(
            if done {
                "Done"
            } else if *r.paused.borrow() {
                "Continue"
            } else {
                "Stop"
            },
            p,
            true,
            move |_, cx| {
                me.update(cx, |w, cx| {
                    if done {
                        w.close_tab(cx);
                    } else if let Some(r) = &mut w.secrets.rotation {
                        r.paused.send_modify(|paused| *paused = !*paused);
                        cx.notify();
                    }
                })
                .ok();
            },
        )));
        column(id, false, p, cx).child(body).into_any_element()
    }

    pub(super) fn run_change(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.secrets.form.as_mut() else {
            return;
        };
        let vault = self.vault.clone();
        let v = vault.read(cx);
        let Some(rotation) = &self.secrets.rotation else {
            return;
        };
        let mut paused = Some(rotation.paused.subscribe());
        let from = rotation.moving.clone();
        let moving = from.is_some();
        if v.config.lock_after_ms.is_none()
            || f.busy
            || (!moving && (!f.password_ready(false, cx) || f.old.read(cx).value().is_empty()))
        {
            return;
        }
        if v.secrets.changing {
            f.error = Some("Another window is changing the password.".into());
            cx.notify();
            return;
        }
        if !v.fresh || !v.live {
            f.error = Some("rnote still reads the vault. Try again in a moment.".into());
            cx.notify();
            return;
        }
        let root = PathBuf::from(&v.path);
        let lifetime = Rc::downgrade(&v.secrets.lifetime);
        let typed: SecretString = f.old.read(cx).value().to_string().into();
        let checked = if moving {
            v.secrets
                .main
                .as_ref()
                .map_or_else(|| typed.clone(), |m| m.password.clone())
        } else {
            typed.clone()
        };
        let main_typed = !moving || v.secrets.main.is_none();
        let old = from.unwrap_or(typed);
        let new: SecretString = f.pass.read(cx).value().to_string().into();
        let clue = f.hint.read(cx).value().to_string();
        let id = f.name.entity_id();
        f.error = None;
        f.busy = true;
        vault.update(cx, |v, _| v.secrets.changing = true);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let closed =
                "The change stopped. Open a note or part with the old password to continue.";
            let active = |w: &Workspace| {
                lifetime.upgrade().is_some()
                    && w.secrets.rotation.is_some()
                    && w.secrets
                        .form
                        .as_ref()
                        .is_some_and(|f| f.name.entity_id() == id)
            };
            let started = std::cell::Cell::new(false);
            let result: Result<(), SharedString> = async {
                let verify = root.clone();

                let before = cx
                    .background_executor()
                    .spawn(async move { MainPassword::verify(&verify, checked) })
                    .await
                    .ok_or("That password does not open the check file.")?;
                if main_typed && lifetime.upgrade().is_some() {
                    vault.update(cx, |v, cx| v.typed_main(&before, cx));
                }
                if old.expose_secret() == new.expose_secret() {
                    return Err("Choose a different main password.".into());
                }
                let save = vault.update(cx, |v, cx| v.save_before_lock(None, cx));
                save.await?;
                let files = vault.read_with(cx, |v, _| v.files.clone());
                let folder = root.clone();
                let (_, large) = cx
                    .background_executor()
                    .spawn(async move { with_secrets(&folder, &files, true) })
                    .await;
                if let Some(path) = large.first() {
                    return Err(format!(
                        "{path} is too large. Move it out of the vault and try again."
                    )
                    .into());
                }
                if !this.read_with(cx, |w, _| active(w)).unwrap_or(false) {
                    return Err(closed.into());
                }
                let folder = root.clone();
                let (main, hint_failed) = cx
                    .background_executor()
                    .spawn(async move {
                        if moving {
                            return Ok((before, false));
                        }
                        let main = MainPassword::prepare(new)?;
                        if before.current(&folder).is_none() {
                            return Err("The main password changed. Try again.");
                        }
                        main.install(&folder)?;
                        if read_check(&folder).as_ref() != Some(&main.check) {
                            return Err("Could not verify the new check file.");
                        }
                        Ok((main, replace_hint(&folder, None, &clue).is_err()))
                    })
                    .await?;
                if !moving {
                    vault.update(cx, |v, cx| v.replace_password(main.clone(), cx));
                }
                started.set(true);
                if lifetime.upgrade().is_none() {
                    return Err(closed.into());
                }
                let files = vault.update(cx, |v, cx| {
                    v.secrets.main = Some(main.clone());
                    if hint_failed {
                        v.set_notice("Could not save the hint.".into(), cx);
                    }
                    cx.refresh_windows();
                    v.files.clone()
                });
                let folder = root.clone();
                let (paths, large) = cx
                    .background_executor()
                    .spawn(async move { with_secrets(&folder, &files, false) })
                    .await;
                let mut changed = Vec::new();
                let mut can_purge = large.is_empty();
                this.update(cx, |w, cx| {
                    if active(w)
                        && let Some(r) = &mut w.secrets.rotation
                    {
                        r.total = paths.len() + large.len();
                        r.done = large.len();
                        r.skipped
                            .extend(large.into_iter().map(|path| (path, TOO_LARGE)));
                        cx.notify();
                    }
                })
                .map_err(|_| closed)?;
                for path in paths {
                    convert::wait_for_resume(&mut paused)
                        .await
                        .map_err(|_| closed)?;
                    // A long change is work the user started, so it holds the idle lock off.
                    vault.update(cx, |v, cx| {
                        if !v.remaining(cx).is_zero() {
                            v.touch_idle(cx);
                        }
                    });
                    let outcome = vault
                        .update(cx, |v, cx| {
                            v.rekey_file(
                                path.clone(),
                                old.clone(),
                                main.password.clone(),
                                Some(main.clone()),
                                paused.clone(),
                                cx,
                            )
                        })
                        .await;
                    if let Ok((Some(_), _)) = &outcome {
                        let root = root.clone();
                        let name = path.clone();
                        if rnote_core::is_sealed_path(&path)
                            && cx
                                .background_executor()
                                .spawn(async move { replace_hint(&root, Some(&name), "") })
                                .await
                                .is_err()
                        {
                            vault.update(cx, |v, cx| {
                                v.set_notice("Could not remove an older hint.".into(), cx)
                            });
                        }
                    }
                    this.update(cx, |w, cx| {
                        if active(w)
                            && let Some(r) = &mut w.secrets.rotation
                        {
                            r.done += 1;
                            match outcome {
                                Err(reason) => {
                                    can_purge &= matches!(reason, OTHER_PASSWORD | SAME_PASSWORD);
                                    r.skipped.push((path, reason));
                                }
                                Ok((Some(hash), true)) => {
                                    changed.push((path, hash));
                                    r.changed += 1;
                                }
                                // A damaged key can look like a different password.
                                Ok((Some(_), false)) => r.skipped.push((path, PARTLY_CHANGED)),
                                Ok((None, false)) => r.skipped.push((path, PART_PASSWORD)),
                                Ok((None, true)) => {}
                            }
                            cx.notify();
                        }
                    })
                    .map_err(|_| closed)?;
                }
                if !this.read_with(cx, |w, _| active(w)).unwrap_or(false) {
                    return Err(closed.into());
                }
                if can_purge && !changed.is_empty() {
                    vault.update(cx, |v, cx| v.purge(changed, cx)).await;
                }
                Ok(())
            }
            .await;
            if lifetime.upgrade().is_some() {
                vault.update(cx, |v, _| v.secrets.changing = false);
            }
            if let Err(reason) = &result
                && started.get()
                && !this.read_with(cx, |w, _| active(w)).unwrap_or(false)
            {
                vault.update(cx, |v, cx| v.set_notice(reason.to_string(), cx));
            }
            this.update(cx, |w, cx| {
                if active(w)
                    && let Some(f) = &mut w.secrets.form
                    && let Some(r) = &mut w.secrets.rotation
                {
                    f.busy = false;
                    r.finished = result.is_ok();
                    f.error = result.err();
                    if r.finished {
                        r.moving = None;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}
