use super::*;
use crate::secret::{read_check, replace_hint};
use crate::workspace::secret::convert::{OTHER_PASSWORD, PART_PASSWORD, SAME_PASSWORD};

/// Leaves out each clear note that has no secret part.
pub(super) fn with_secrets(root: &std::path::Path, mut paths: Vec<String>) -> Vec<String> {
    paths.retain(|p| {
        rnote_core::is_sealed_path(p)
            || std::fs::read_to_string(root.join(p))
                .map_or(true, |text| !rnote_core::secret_parts(&text).is_empty())
    });
    paths
}

#[derive(Default)]
pub(in crate::workspace::secret) struct Rotation {
    pub(super) done: usize,
    changed: usize,
    pub(super) total: usize,
    pub(super) skipped: Vec<(String, &'static str)>,
    pub(super) finished: bool,
    pub(super) moving: Option<SecretString>,
    paused: bool,
}

impl Workspace {
    pub(in crate::workspace::secret) fn move_offer(&self, p: Skin, cx: &Context<Self>) -> Div {
        let me = cx.weak_entity();
        let dismiss = me.clone();
        h_flex()
            .gap(px(14.))
            .px(px(18.))
            .py(px(10.))
            .child(action(
                "move-all",
                p,
                "Move everything this password opens to my main password",
                move |_, cx| {
                    me.update(cx, |w, cx| w.move_everything(cx)).ok();
                },
            ))
            .child(action("dismiss", p, "Dismiss", move |_, cx| {
                dismiss
                    .update(cx, |w, cx| {
                        w.secrets.offer = None;
                        cx.notify();
                    })
                    .ok();
            }))
    }

    pub(super) fn move_everything(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.secrets.offer.take() else {
            return;
        };
        let Some(old) = self.secrets.open.get(&key).map(|n| n.password.clone()) else {
            return;
        };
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
        let warning = "If no note fails, rnote deletes their old local versions. Old copies in git, sync and backups still open with the old password. Keep it until all devices are up to date.";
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
            .when_some(f.error, |d, msg| {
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
            .child(if r.total == 0 && !done {
                "Saving open notes...".into()
            } else {
                let changed = if done { r.changed } else { r.done };
                format!("{changed} of {} notes", r.total)
            });
        if !r.skipped.is_empty() {
            body = body.child(div().font_weight(MEDIUM).child("Not changed"));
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
            } else if r.paused {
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
                        r.paused = !r.paused;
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
        let from = self
            .secrets
            .rotation
            .as_ref()
            .and_then(|r| r.moving.clone());
        let moving = from.is_some();
        if v.config.lock_after_ms.is_none()
            || f.busy
            || (!moving && (!f.password_ready(false, cx) || f.old.read(cx).value().is_empty()))
        {
            return;
        }
        if v.secrets.changing {
            f.error = Some("Another window is changing the password.");
            cx.notify();
            return;
        }
        if !v.fresh || !v.live {
            f.error = Some("rnote still reads the vault. Try again in a moment.");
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
                "The change stopped. Open a remaining note with the old password to continue.";
            let active = |w: &Workspace| {
                lifetime.upgrade().is_some()
                    && w.secrets.rotation.is_some()
                    && w.secrets
                        .form
                        .as_ref()
                        .is_some_and(|f| f.name.entity_id() == id)
            };
            let started = std::cell::Cell::new(false);
            let result: Result<(), &'static str> = async {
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
                    return Err("Choose a different main password.");
                }
                let save = vault.update(cx, |v, cx| v.save_before_lock(None, cx));
                save.await?;
                if !this.read_with(cx, |w, _| active(w)).unwrap_or(false) {
                    return Err(closed);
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
                    return Err(closed);
                }
                let paths = vault.update(cx, |v, cx| {
                    v.secrets.main = Some(main.clone());
                    if hint_failed {
                        v.set_notice("Could not save the hint.".into(), cx);
                    }
                    cx.refresh_windows();
                    v.files
                        .iter()
                        .filter(|p| rnote_core::is_sealed_path(p) || is_note_path(p))
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                });
                let folder = root.clone();
                let paths = cx
                    .background_executor()
                    .spawn(async move { with_secrets(&folder, paths) })
                    .await;
                let mut changed = Vec::new();
                this.update(cx, |w, cx| {
                    if active(w)
                        && let Some(r) = &mut w.secrets.rotation
                    {
                        r.total = paths.len();
                        cx.notify();
                    }
                })
                .map_err(|_| closed)?;
                for path in paths {
                    loop {
                        let paused = this
                            .read_with(cx, |w, _| {
                                active(w)
                                    .then(|| w.secrets.rotation.as_ref().is_some_and(|r| r.paused))
                            })
                            .ok()
                            .flatten()
                            .ok_or(closed)?;
                        if !paused {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                    }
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
                                cx,
                            )
                        })
                        .await;
                    if let Ok((Some(hash), _)) = &outcome {
                        changed.push((path.clone(), hash.clone()));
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
                                Err(reason) => r.skipped.push((path, reason)),
                                Ok((hash, all)) => {
                                    r.changed += usize::from(hash.is_some());
                                    if !all {
                                        r.skipped.push((path, PART_PASSWORD));
                                    }
                                }
                            }
                            cx.notify();
                        }
                    })
                    .map_err(|_| closed)?;
                }
                if !this.read_with(cx, |w, _| active(w)).unwrap_or(false) {
                    return Err(closed);
                }
                if this
                    .read_with(cx, |w, _| {
                        active(w)
                            && w.secrets.rotation.as_ref().is_some_and(|r| {
                                r.skipped.iter().all(|s| {
                                    [OTHER_PASSWORD, SAME_PASSWORD, PART_PASSWORD].contains(&s.1)
                                })
                            })
                    })
                    .unwrap_or(false)
                    && !changed.is_empty()
                    && lifetime.upgrade().is_some()
                {
                    vault.update(cx, |v, cx| v.purge(changed, cx)).await;
                }
                Ok(())
            }
            .await;
            if lifetime.upgrade().is_some() {
                vault.update(cx, |v, _| v.secrets.changing = false);
            }
            if let Err(reason) = result
                && started.get()
                && !this.read_with(cx, |w, _| active(w)).unwrap_or(false)
            {
                vault.update(cx, |v, cx| v.set_notice(reason.into(), cx));
            }
            this.update(cx, |w, cx| {
                if active(w)
                    && let Some(f) = &mut w.secrets.form
                    && let Some(r) = &mut w.secrets.rotation
                {
                    f.busy = false;
                    f.error = result.err();
                    r.finished = result.is_ok();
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
